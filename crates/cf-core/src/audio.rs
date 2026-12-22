//! The audio converter: FFmpeg in process, one file per worker thread. Tags and cover art come along; a file already
//! in the target format is copied, not re-encoded, when nothing about it would change; loudness can be evened out
//! (EBU R128, measured first, then a plain gain that keeps the true peak under -1 dBTP).

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::batch::{Ctx, Job, Outcome};
use crate::{Error, Result, media};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default, Hash)]
pub enum AudioFormat {
    #[default]
    Mp3,
    Aac,
    Opus,
    Vorbis,
    Flac,
    Alac,
    Wav,
    Aiff,
    Wma,
}

impl AudioFormat {
    pub const ALL: [AudioFormat; 9] = [
        AudioFormat::Mp3,
        AudioFormat::Aac,
        AudioFormat::Opus,
        AudioFormat::Vorbis,
        AudioFormat::Flac,
        AudioFormat::Alac,
        AudioFormat::Wav,
        AudioFormat::Aiff,
        AudioFormat::Wma,
    ];

    pub fn label(self) -> &'static str {
        match self {
            AudioFormat::Mp3 => "MP3",
            AudioFormat::Aac => "AAC (.m4a)",
            AudioFormat::Opus => "Opus",
            AudioFormat::Vorbis => "Ogg Vorbis",
            AudioFormat::Flac => "FLAC (lossless)",
            AudioFormat::Alac => "ALAC (Apple lossless)",
            AudioFormat::Wav => "WAV (uncompressed)",
            AudioFormat::Aiff => "AIFF (uncompressed)",
            AudioFormat::Wma => "WMA",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            AudioFormat::Mp3 => "Plays everywhere. VBR V0 is indistinguishable from the original for nearly everyone.",
            AudioFormat::Aac => "Apple devices and most players; better than MP3 at the same size.",
            AudioFormat::Opus => "The most efficient: 128-160 kbps sounds like the original. Newer players.",
            AudioFormat::Vorbis => "Open format for games and Linux players.",
            AudioFormat::Flac => "Lossless and about half the size of WAV. Tags and covers kept.",
            AudioFormat::Alac => "Lossless for Apple devices.",
            AudioFormat::Wav => "Uncompressed, for editing software.",
            AudioFormat::Aiff => "Uncompressed, for Mac software.",
            AudioFormat::Wma => "Old Windows Media players.",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            AudioFormat::Mp3 => "mp3",
            AudioFormat::Aac | AudioFormat::Alac => "m4a",
            AudioFormat::Opus => "opus",
            AudioFormat::Vorbis => "ogg",
            AudioFormat::Flac => "flac",
            AudioFormat::Wav => "wav",
            AudioFormat::Aiff => "aiff",
            AudioFormat::Wma => "wma",
        }
    }

    fn muxer(self) -> &'static str {
        match self {
            AudioFormat::Mp3 => "mp3",
            AudioFormat::Aac | AudioFormat::Alac => "ipod",
            AudioFormat::Opus => "opus",
            AudioFormat::Vorbis => "ogg",
            AudioFormat::Flac => "flac",
            AudioFormat::Wav => "wav",
            AudioFormat::Aiff => "aiff",
            AudioFormat::Wma => "asf",
        }
    }

    /// The codec name FFmpeg's probe reports for files this format makes (for "already in this format").
    fn codec(self) -> &'static str {
        match self {
            AudioFormat::Mp3 => "mp3",
            AudioFormat::Aac => "aac",
            AudioFormat::Opus => "opus",
            AudioFormat::Vorbis => "vorbis",
            AudioFormat::Flac => "flac",
            AudioFormat::Alac => "alac",
            AudioFormat::Wav | AudioFormat::Aiff => "pcm",
            AudioFormat::Wma => "wmav2",
        }
    }

    pub fn lossless(self) -> bool {
        matches!(self, AudioFormat::Flac | AudioFormat::Alac | AudioFormat::Wav | AudioFormat::Aiff)
    }

    /// The bitrate setting applies (constant or average).
    pub fn uses_bitrate(self, mp3_vbr: bool) -> bool {
        match self {
            AudioFormat::Mp3 => !mp3_vbr,
            AudioFormat::Aac | AudioFormat::Opus | AudioFormat::Wma => true,
            _ => false,
        }
    }

    pub fn has_bit_depth(self) -> bool {
        matches!(self, AudioFormat::Flac | AudioFormat::Alac | AudioFormat::Wav | AudioFormat::Aiff)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
pub enum Channels {
    #[default]
    Keep,
    Mono,
    Stereo,
}

impl Channels {
    pub const ALL: [Channels; 3] = [Channels::Keep, Channels::Mono, Channels::Stereo];

    pub fn label(self) -> &'static str {
        match self {
            Channels::Keep => "Same as source",
            Channels::Mono => "Mono",
            Channels::Stereo => "Stereo",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
pub enum Normalize {
    #[default]
    Off,
    /// -14 LUFS: what Spotify and YouTube play at.
    Streaming,
    /// -16 LUFS: Apple Music and podcasts.
    Podcast,
    /// -23 LUFS: EBU R128 broadcast.
    Broadcast,
}

impl Normalize {
    pub const ALL: [Normalize; 4] = [Normalize::Off, Normalize::Streaming, Normalize::Podcast, Normalize::Broadcast];

    pub fn label(self) -> &'static str {
        match self {
            Normalize::Off => "Off",
            Normalize::Streaming => "-14 LUFS (streaming)",
            Normalize::Podcast => "-16 LUFS (podcasts, Apple)",
            Normalize::Broadcast => "-23 LUFS (broadcast)",
        }
    }

    pub fn target(self) -> Option<f64> {
        match self {
            Normalize::Off => None,
            Normalize::Streaming => Some(-14.0),
            Normalize::Podcast => Some(-16.0),
            Normalize::Broadcast => Some(-23.0),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioOptions {
    pub format: AudioFormat,
    /// MP3: variable bitrate by quality (else constant bitrate).
    pub mp3_vbr: bool,
    /// LAME V0 (best) to V9.
    pub mp3_quality: u8,
    /// kbps for MP3 CBR, AAC, Opus and WMA.
    pub bitrate: u32,
    /// Vorbis quality -1..10 (6 is about 192 kbps).
    pub vorbis_quality: i8,
    /// FLAC 0-12 (only size and speed change), used only when `flac_custom_level` is on.
    pub flac_level: u8,
    /// The FLAC level is chosen (Settings). Off: always 5, the standard every player handles; above 5 some car stereos
    /// and other hardware players cannot play the files.
    pub flac_custom_level: bool,
    /// 0 = same as source (16 or 24); 16, 24 or 32 (float, WAV only).
    pub bit_depth: u32,
    /// 0 = same as source.
    pub sample_rate: u32,
    pub channels: Channels,
    pub normalize: Normalize,
    pub keep_tags: bool,
    pub keep_cover: bool,
    /// Copy files that are already in the target format instead of re-encoding them (no quality lost).
    pub smart_copy: bool,
    /// High-quality resampling (SoX) when the sample rate changes.
    pub soxr: bool,
}

impl AudioOptions {
    /// The FLAC compression level the encoder gets: 5 unless a level was chosen in Settings.
    pub fn flac_level_used(&self) -> u8 {
        if self.flac_custom_level { self.flac_level.min(12) } else { DEFAULT_FLAC_LEVEL }
    }
}

/// FLAC's standard level: every hardware player handles it.
pub const DEFAULT_FLAC_LEVEL: u8 = 5;

impl Default for AudioOptions {
    fn default() -> Self {
        Self {
            format: AudioFormat::Mp3,
            mp3_vbr: true,
            mp3_quality: 0,
            bitrate: 256,
            vorbis_quality: 6,
            flac_level: DEFAULT_FLAC_LEVEL,
            flac_custom_level: false,
            bit_depth: 0,
            sample_rate: 0,
            channels: Channels::Keep,
            normalize: Normalize::Off,
            keep_tags: true,
            keep_cover: true,
            smart_copy: true,
            soxr: true,
        }
    }
}

impl AudioOptions {
    pub fn extension(&self) -> &'static str {
        self.format.extension()
    }

    /// The bitrate used for a format that takes one (Opus defaults lower: it needs less).
    fn effective_bitrate(&self) -> u32 {
        self.bitrate.clamp(8, 512)
    }

    fn encoder(&self, source_bits: u32) -> (&'static str, u32) {
        let bits = if self.bit_depth > 0 { self.bit_depth } else if source_bits > 16 { 24 } else { 16 };
        match self.format {
            AudioFormat::Mp3 => ("libmp3lame", 0),
            AudioFormat::Aac => ("aac", 0),
            AudioFormat::Opus => ("libopus", 0),
            AudioFormat::Vorbis => ("libvorbis", 0),
            AudioFormat::Flac => ("flac", if self.bit_depth > 0 { self.bit_depth.min(24) } else { 0 }),
            AudioFormat::Alac => ("alac", if self.bit_depth > 0 { self.bit_depth.min(24) } else { 0 }),
            AudioFormat::Wav => match bits {
                32 => ("pcm_f32le", 32),
                24 => ("pcm_s24le", 24),
                _ => ("pcm_s16le", 16),
            },
            AudioFormat::Aiff => match bits {
                24 | 32 => ("pcm_s24be", 24),
                _ => ("pcm_s16be", 16),
            },
            AudioFormat::Wma => ("wmav2", 0),
        }
    }

    /// True when `source` can go into the new file unchanged: same codec, nothing to resample or remix, no gain,
    /// and (for lossy formats) not a higher bitrate than asked for.
    fn can_copy(&self, source: &media::Stream) -> bool {
        if !self.smart_copy || self.normalize != Normalize::Off || self.channels != Channels::Keep || self.sample_rate != 0 {
            return false;
        }
        let codec = source.codec.as_str();
        let same = match self.format {
            AudioFormat::Wav | AudioFormat::Aiff => false, // PCM endianness and depth differ by container: re-encode is free anyway
            f => codec == f.codec() || (f == AudioFormat::Mp3 && codec == "mp3float"),
        };
        if !same {
            return false;
        }
        if self.format.lossless() {
            return self.bit_depth == 0;
        }
        let asked = match self.format {
            AudioFormat::Mp3 if self.mp3_vbr => [245, 225, 190, 175, 165, 130, 115, 100, 85, 65][self.mp3_quality.min(9) as usize],
            // libvorbis' own figures for a 44.1 kHz stereo song.
            AudioFormat::Vorbis => [64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 500][self.vorbis_quality.clamp(0, 10) as usize],
            _ => self.effective_bitrate(),
        } as i64
            * 1000;
        source.bit_rate > 0 && source.bit_rate <= asked + asked / 10
    }
}

/// Converts one audio (or video) file's sound into `temp`.
pub fn convert_file(job: &Job, temp: &Path, options: &AudioOptions, ctx: &Ctx) -> Result<Outcome> {
    let input = job.input.path.to_string_lossy().into_owned();
    let info = media::probe(&job.input.path)?;
    let source = info.audio().find(|s| s.default != 0).or_else(|| info.audio().next()).ok_or_else(|| Error::msg("The file has no audio."))?.clone();

    let mut gain_db = 0.0;
    let mut span = (0.0, 1.0);
    if let Some(target) = options.normalize.target() {
        let measured = cf_native::av::measure_loudness(&input, &mut |f| {
            if f >= 0.0 {
                ctx.set_fraction(f * 0.4);
            }
            ctx.wait_while_paused()
        })
        .map_err(Error::msg)?;
        let Some((lufs, true_peak)) = measured else { return Ok(Outcome::default()) };
        if lufs.is_finite() && lufs > -70.0 {
            // Up to the target, but never past -1 dBTP at the loudest peak.
            gain_db = (target - lufs).min(-1.0 - true_peak);
        }
        span = (0.4, 0.6);
    }

    let copy = options.can_copy(&source);
    let (encoder, bits) = if copy { ("copy", 0) } else { options.encoder(source.bits) };
    let format = options.format;
    let audio_job = cf_native::av::AudioJob {
        input,
        output: temp.to_string_lossy().into_owned(),
        muxer: format.muxer().into(),
        encoder: encoder.into(),
        bit_rate: if format.uses_bitrate(options.mp3_vbr) { options.effective_bitrate() as i64 * 1000 } else { 0 },
        vbr_quality: match format {
            AudioFormat::Mp3 if options.mp3_vbr => Some(options.mp3_quality.min(9) as i32),
            AudioFormat::Vorbis => Some(options.vorbis_quality.clamp(-1, 10) as i32),
            _ => None,
        },
        compression_level: (format == AudioFormat::Flac).then_some(options.flac_level_used() as i32),
        sample_rate: options.sample_rate,
        channels: match options.channels {
            Channels::Keep => 0,
            Channels::Mono => 1,
            Channels::Stereo => 2,
        },
        bits,
        gain_db,
        copy_metadata: options.keep_tags,
        copy_cover: options.keep_cover,
        soxr: options.soxr,
        threads: 1,
        encoder_options: match format {
            AudioFormat::Opus => "vbr=on:application=audio".into(),
            _ => String::new(),
        },
        muxer_options: match format {
            // ID3v2.3: what Windows Explorer and most car stereos read.
            AudioFormat::Mp3 => "id3v2_version=3".into(),
            AudioFormat::Aac | AudioFormat::Alac => "movflags=+faststart".into(),
            _ => String::new(),
        },
    };
    let outcome = cf_native::av::audio_transcode(&audio_job, &mut |f| {
        if f >= 0.0 {
            ctx.set_fraction(span.0 + f * span.1);
        }
        ctx.wait_while_paused()
    })
    .map_err(Error::msg)?;
    let mut notes = Vec::new();
    if copy {
        notes.push("Copied without re-encoding (already in this format).".to_string());
    }
    if gain_db != 0.0 {
        notes.push(format!("Loudness evened out ({gain_db:+.1} dB)."));
    }
    if let cf_native::av::Outcome::Done { damaged } = outcome
        && damaged > 0
    {
        notes.push(format!("{damaged} damaged packet{} skipped.", if damaged == 1 { " was" } else { "s were" }));
    }
    let as_it_was = options.normalize == Normalize::Off && options.sample_rate == 0 && options.channels == Channels::Keep && options.keep_tags && info.video().is_none();
    Ok(Outcome { note: (!notes.is_empty()).then(|| notes.join(" ")), original_will_do: as_it_was, too_large: false })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(codec: &str, kbps: i64) -> media::Stream {
        media::Stream { kind: "audio".into(), codec: codec.into(), bit_rate: kbps * 1000, ..Default::default() }
    }

    #[test]
    fn copies_only_when_nothing_changes() {
        let mut o = AudioOptions::default(); // MP3 V0
        assert!(o.can_copy(&stream("mp3", 192)));
        assert!(!o.can_copy(&stream("mp3", 320)), "a 320 kbps MP3 is re-encoded to V0");
        assert!(!o.can_copy(&stream("flac", 900)));
        o.normalize = Normalize::Streaming;
        assert!(!o.can_copy(&stream("mp3", 128)));
        o.normalize = Normalize::Off;
        o.format = AudioFormat::Flac;
        assert!(o.can_copy(&stream("flac", 900)));
        o.bit_depth = 16;
        assert!(!o.can_copy(&stream("flac", 900)));
        o = AudioOptions { format: AudioFormat::Opus, bitrate: 160, ..Default::default() };
        assert!(o.can_copy(&stream("opus", 128)));
        o.smart_copy = false;
        assert!(!o.can_copy(&stream("opus", 128)));
    }

    #[test]
    fn encoders_follow_the_depth() {
        let mut o = AudioOptions { format: AudioFormat::Wav, ..Default::default() };
        assert_eq!(o.encoder(24), ("pcm_s24le", 24));
        assert_eq!(o.encoder(16), ("pcm_s16le", 16));
        o.bit_depth = 32;
        assert_eq!(o.encoder(16), ("pcm_f32le", 32));
        o.format = AudioFormat::Flac;
        o.bit_depth = 0;
        assert_eq!(o.encoder(24), ("flac", 0));
    }
}
