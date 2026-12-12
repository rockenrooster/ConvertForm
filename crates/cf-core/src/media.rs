//! What FFmpeg says about a media file: its length, streams, codecs, picture size, HDR and audio layout.

use std::path::Path;

use serde::Deserialize;

use crate::{Error, Result};

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct MediaInfo {
    pub format: String,
    pub format_long: String,
    pub duration: f64,
    pub start: f64,
    pub bit_rate: i64,
    pub chapters: i64,
    pub tags: std::collections::BTreeMap<String, String>,
    pub streams: Vec<Stream>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Stream {
    pub index: usize,
    #[serde(rename = "type")]
    pub kind: String,
    pub codec: String,
    pub codec_long: String,
    pub profile: String,
    pub bit_rate: i64,
    pub duration: f64,
    pub default: i64,
    pub forced: i64,
    pub attached_pic: i64,
    pub width: u32,
    pub height: u32,
    pub sar: f64,
    pub fps: f64,
    pub pix_fmt: String,
    pub bit_depth: u32,
    pub color_transfer: String,
    pub color_primaries: String,
    pub color_space: String,
    pub field_order: String,
    pub rotation: f64,
    pub frames: i64,
    pub sample_rate: u32,
    pub channels: u32,
    pub layout: String,
    pub sample_fmt: String,
    pub bits: u32,
    pub language: String,
    pub title: String,
}

impl Stream {
    pub fn is_video(&self) -> bool {
        self.kind == "video" && self.attached_pic == 0
    }

    pub fn is_audio(&self) -> bool {
        self.kind == "audio"
    }

    pub fn is_subtitle(&self) -> bool {
        self.kind == "subtitle"
    }

    pub fn is_cover(&self) -> bool {
        self.kind == "video" && self.attached_pic != 0
    }

    /// HDR10 or HLG (PQ or HLG transfer).
    pub fn is_hdr(&self) -> bool {
        matches!(self.color_transfer.as_str(), "smpte2084" | "arib-std-b67")
    }

    /// Bitmap subtitles (DVD, Blu-ray) cannot become text subtitles.
    pub fn is_bitmap_subtitle(&self) -> bool {
        matches!(self.codec.as_str(), "hdmv_pgs_subtitle" | "dvd_subtitle" | "dvb_subtitle" | "xsub" | "dvb_teletext")
    }

    /// The picture size as displayed (rotation applied).
    pub fn display_size(&self) -> (u32, u32) {
        let w = if self.sar > 0.0 && (self.sar - 1.0).abs() > 0.01 { (self.width as f64 * self.sar).round() as u32 } else { self.width };
        let quarter = ((self.rotation / 90.0).round() as i64).rem_euclid(4);
        if quarter % 2 == 1 { (self.height, w) } else { (w, self.height) }
    }
}

impl MediaInfo {
    pub fn video(&self) -> Option<&Stream> {
        self.streams.iter().find(|s| s.is_video())
    }

    pub fn audio(&self) -> impl Iterator<Item = &Stream> {
        self.streams.iter().filter(|s| s.is_audio())
    }

    pub fn subtitles(&self) -> impl Iterator<Item = &Stream> {
        self.streams.iter().filter(|s| s.is_subtitle())
    }

    pub fn has_audio(&self) -> bool {
        self.audio().next().is_some()
    }

    /// A one-line summary for lists: "1920x1080 · H.264 · 30 fps · 2 audio".
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if let Some(v) = self.video() {
            let (w, h) = v.display_size();
            parts.push(format!("{w}x{h}"));
            parts.push(codec_name(&v.codec).to_string());
            if v.fps > 0.0 {
                let fps = if (v.fps - v.fps.round()).abs() < 0.01 { format!("{:.0}", v.fps) } else { format!("{:.2}", v.fps) };
                parts.push(format!("{fps} fps"));
            }
            if v.is_hdr() {
                parts.push("HDR".into());
            } else if v.bit_depth > 8 {
                parts.push(format!("{}-bit", v.bit_depth));
            }
        }
        let audio: Vec<&Stream> = self.audio().collect();
        if let [a] = audio.as_slice() {
            let rate = if a.sample_rate > 0 { format!(" {:.1} kHz", a.sample_rate as f64 / 1000.0) } else { String::new() };
            let channels = match a.channels {
                1 => " mono".to_string(),
                2 => " stereo".to_string(),
                0 => String::new(),
                n => format!(" {n} ch"),
            };
            parts.push(format!("{}{rate}{channels}", codec_name(&a.codec)));
        } else if audio.len() > 1 {
            parts.push(format!("{} audio", audio.len()));
        }
        let subs = self.subtitles().count();
        if subs > 0 {
            parts.push(format!("{subs} sub{}", if subs == 1 { "" } else { "s" }));
        }
        parts.join(" · ")
    }
}

/// A codec's everyday name.
pub fn codec_name(codec: &str) -> &str {
    match codec {
        "h264" => "H.264",
        "hevc" => "H.265",
        "av1" => "AV1",
        "vp9" => "VP9",
        "vp8" => "VP8",
        "mpeg2video" => "MPEG-2",
        "mpeg4" => "MPEG-4",
        "prores" => "ProRes",
        "aac" => "AAC",
        "mp3" | "mp3float" => "MP3",
        "opus" => "Opus",
        "vorbis" => "Vorbis",
        "flac" => "FLAC",
        "alac" => "ALAC",
        "ac3" => "AC-3",
        "eac3" => "E-AC-3",
        "dts" => "DTS",
        "truehd" => "TrueHD",
        "pcm_s16le" | "pcm_s24le" | "pcm_s32le" | "pcm_f32le" | "pcm_s16be" | "pcm_s24be" => "PCM",
        "wmav2" | "wmapro" => "WMA",
        other => other,
    }
}

pub fn probe(path: &Path) -> Result<MediaInfo> {
    let json = cf_native::av::probe_json(&path.to_string_lossy()).map_err(Error::msg)?;
    serde_json::from_str(&json).map_err(|e| Error::msg(format!("Unexpected media facts: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_json_parses_and_summarises() {
        let json = r#"{"format":"mov,mp4","duration":12.5,"tags":{"title":"x"},"streams":[
            {"index":0,"type":"video","codec":"hevc","width":3840,"height":2160,"sar":1.0,"fps":23.976,"bit_depth":10,"color_transfer":"smpte2084","rotation":0},
            {"index":1,"type":"audio","codec":"eac3","sample_rate":48000,"channels":6},
            {"index":2,"type":"audio","codec":"aac","sample_rate":48000,"channels":2},
            {"index":3,"type":"subtitle","codec":"subrip","language":"eng"},
            {"index":4,"type":"video","codec":"mjpeg","attached_pic":1}]}"#;
        let info: MediaInfo = serde_json::from_str(json).unwrap();
        assert_eq!(info.video().unwrap().index, 0);
        assert!(info.video().unwrap().is_hdr());
        assert_eq!(info.audio().count(), 2);
        assert_eq!(info.summary(), "3840x2160 · H.265 · 23.98 fps · HDR · 2 audio · 1 sub");
        let rotated = Stream { kind: "video".into(), width: 1920, height: 1080, sar: 1.0, rotation: -90.0, ..Default::default() };
        assert_eq!(rotated.display_size(), (1080, 1920));
    }
}
