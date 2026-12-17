//! The video converter, VidCoder-style: presets, then every setting under them. Each file is encoded by the ffmpeg
//! program compiled into ConvertForm.exe, run as a worker process (as VidCoder runs HandBrake's engine): a crash
//! takes one file down, not the app, and several encodes run at once, sized to the machine's cores.

use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::batch::{Ctx, Job, Outcome};
use crate::media::{MediaInfo, Stream};
use crate::win::Priority;
use crate::{Error, Result, media, util};

/// The environment variable that makes ConvertForm.exe run as the ffmpeg program.
pub const WORKER_ENV: &str = "CONVERTFORM_FFMPEG";

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default, Hash)]
pub enum Container {
    #[default]
    Mp4,
    Mkv,
    Webm,
    Mov,
}

impl Container {
    pub const ALL: [Container; 4] = [Container::Mp4, Container::Mkv, Container::Webm, Container::Mov];

    pub fn extension(self) -> &'static str {
        match self {
            Container::Mp4 => "mp4",
            Container::Mkv => "mkv",
            Container::Webm => "webm",
            Container::Mov => "mov",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Container::Mp4 => "MP4",
            Container::Mkv => "MKV",
            Container::Webm => "WebM",
            Container::Mov => "MOV",
        }
    }

    fn allows_video(self, codec: VideoCodec) -> bool {
        match self {
            Container::Webm => matches!(codec, VideoCodec::Av1 | VideoCodec::Vp9),
            _ => true,
        }
    }

    /// The source video codec can be copied into this container as it is.
    fn allows_video_stream(self, codec: &str) -> bool {
        match self {
            Container::Webm => matches!(codec, "vp8" | "vp9" | "av1"),
            _ => true,
        }
    }

    /// The source audio codec can go into this container as it is.
    fn allows_audio(self, codec: &str) -> bool {
        match self {
            Container::Mkv => true,
            Container::Webm => matches!(codec, "opus" | "vorbis"),
            Container::Mp4 | Container::Mov => matches!(codec, "aac" | "mp3" | "ac3" | "eac3" | "opus" | "flac" | "alac" | "mp2"),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default, Hash)]
pub enum VideoCodec {
    H264,
    #[default]
    H265,
    Av1,
    Vp9,
    /// Keep the video stream as it is (change container, audio or subtitles only).
    Copy,
}

impl VideoCodec {
    pub const ALL: [VideoCodec; 5] = [VideoCodec::H264, VideoCodec::H265, VideoCodec::Av1, VideoCodec::Vp9, VideoCodec::Copy];

    pub fn label(self) -> &'static str {
        match self {
            VideoCodec::H264 => "H.264 (AVC)",
            VideoCodec::H265 => "H.265 (HEVC)",
            VideoCodec::Av1 => "AV1",
            VideoCodec::Vp9 => "VP9",
            VideoCodec::Copy => "Keep video as is",
        }
    }

    /// The quality setting's range and its usual value (CRF or constant-quality scale of the encoder).
    pub fn quality_range(self, accel: Accel) -> (f32, f32, f32) {
        match (self, accel) {
            (VideoCodec::H264, Accel::Cpu) => (0.0, 51.0, 22.0),
            (VideoCodec::H265, Accel::Cpu) => (0.0, 51.0, 24.0),
            (VideoCodec::Av1, Accel::Cpu) => (1.0, 63.0, 32.0),
            (VideoCodec::Vp9, _) => (0.0, 63.0, 32.0),
            (VideoCodec::H264, _) => (1.0, 51.0, 23.0),
            (VideoCodec::H265, _) => (1.0, 51.0, 25.0),
            (VideoCodec::Av1, _) => (1.0, 51.0, 30.0),
            (VideoCodec::Copy, _) => (0.0, 0.0, 0.0),
        }
    }
}

/// Which hardware encodes: the processor, or a graphics card's encoder.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default, Hash)]
pub enum Accel {
    #[default]
    Cpu,
    Nvidia,
    Amd,
    Intel,
}

impl Accel {
    pub const ALL: [Accel; 4] = [Accel::Cpu, Accel::Nvidia, Accel::Amd, Accel::Intel];

    pub fn label(self) -> &'static str {
        match self {
            Accel::Cpu => "CPU (best quality per size)",
            Accel::Nvidia => "NVIDIA NVENC",
            Accel::Amd => "AMD AMF",
            Accel::Intel => "Intel Quick Sync",
        }
    }

    /// FFmpeg's encoder for this codec on this hardware.
    pub fn encoder(self, codec: VideoCodec) -> Option<&'static str> {
        Some(match (self, codec) {
            (_, VideoCodec::Copy) => "copy",
            (Accel::Cpu, VideoCodec::H264) => "libx264",
            (Accel::Cpu, VideoCodec::H265) => "libx265",
            (Accel::Cpu, VideoCodec::Av1) => "libsvtav1",
            (_, VideoCodec::Vp9) => "libvpx-vp9",
            (Accel::Nvidia, VideoCodec::H264) => "h264_nvenc",
            (Accel::Nvidia, VideoCodec::H265) => "hevc_nvenc",
            (Accel::Nvidia, VideoCodec::Av1) => "av1_nvenc",
            (Accel::Amd, VideoCodec::H264) => "h264_amf",
            (Accel::Amd, VideoCodec::H265) => "hevc_amf",
            (Accel::Amd, VideoCodec::Av1) => "av1_amf",
            (Accel::Intel, VideoCodec::H264) => "h264_qsv",
            (Accel::Intel, VideoCodec::H265) => "hevc_qsv",
            (Accel::Intel, VideoCodec::Av1) => return None,
        })
    }
}

/// Speed against compression: 0 fastest .. 6 slowest (smallest files).
pub const SPEED_LABELS: [&str; 7] = ["Fastest", "Faster", "Fast", "Balanced", "Slow", "Slower", "Slowest"];

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
pub enum RateControl {
    /// Constant quality: each scene gets the bits it needs (recommended).
    #[default]
    Quality,
    /// An average bitrate (for a size budget or a device limit).
    Bitrate,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
pub enum Deinterlace {
    Off,
    /// Only video the file marks as interlaced (TV recordings, DVDs).
    #[default]
    Auto,
    Always,
}

impl Deinterlace {
    pub const ALL: [Deinterlace; 3] = [Deinterlace::Off, Deinterlace::Auto, Deinterlace::Always];

    pub fn label(self) -> &'static str {
        match self {
            Deinterlace::Off => "Off",
            Deinterlace::Auto => "When interlaced",
            Deinterlace::Always => "Always",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
pub enum Denoise {
    #[default]
    Off,
    Light,
    Medium,
    Strong,
}

impl Denoise {
    pub const ALL: [Denoise; 4] = [Denoise::Off, Denoise::Light, Denoise::Medium, Denoise::Strong];

    pub fn label(self) -> &'static str {
        match self {
            Denoise::Off => "Off",
            Denoise::Light => "Light",
            Denoise::Medium => "Medium",
            Denoise::Strong => "Strong",
        }
    }

    fn filter(self) -> Option<&'static str> {
        match self {
            Denoise::Off => None,
            Denoise::Light => Some("hqdn3d=2:1:2:3"),
            Denoise::Medium => Some("hqdn3d=3:2:3:4"),
            Denoise::Strong => Some("hqdn3d=7:7:5:5"),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
pub enum Rotate {
    #[default]
    None,
    Right,
    Half,
    Left,
}

impl Rotate {
    pub const ALL: [Rotate; 4] = [Rotate::None, Rotate::Right, Rotate::Half, Rotate::Left];

    pub fn label(self) -> &'static str {
        match self {
            Rotate::None => "None",
            Rotate::Right => "90° clockwise",
            Rotate::Half => "180°",
            Rotate::Left => "90° counter-clockwise",
        }
    }

    fn filter(self) -> Option<&'static str> {
        match self {
            Rotate::None => None,
            Rotate::Right => Some("transpose=clock"),
            Rotate::Half => Some("hflip,vflip"),
            Rotate::Left => Some("transpose=cclock"),
        }
    }

    fn quarter_turn(self) -> bool {
        matches!(self, Rotate::Right | Rotate::Left)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
pub enum Sharpen {
    #[default]
    Off,
    Light,
    Medium,
    Strong,
}

impl Sharpen {
    pub const ALL: [Sharpen; 4] = [Sharpen::Off, Sharpen::Light, Sharpen::Medium, Sharpen::Strong];

    pub fn label(self) -> &'static str {
        match self {
            Sharpen::Off => "Off",
            Sharpen::Light => "Light",
            Sharpen::Medium => "Medium",
            Sharpen::Strong => "Strong",
        }
    }

    /// Unsharp masking of the brightness only, at the output size.
    fn filter(self) -> Option<&'static str> {
        match self {
            Sharpen::Off => None,
            Sharpen::Light => Some("unsharp=5:5:0.4"),
            Sharpen::Medium => Some("unsharp=5:5:0.8"),
            Sharpen::Strong => Some("unsharp=5:5:1.2"),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
pub enum Crop {
    #[default]
    Off,
    /// Black bars found by sampling the video and removed.
    Auto,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
pub enum AudioTracks {
    #[default]
    All,
    First,
    None,
}

impl AudioTracks {
    pub const ALL: [AudioTracks; 3] = [AudioTracks::All, AudioTracks::First, AudioTracks::None];

    pub fn label(self) -> &'static str {
        match self {
            AudioTracks::All => "All tracks",
            AudioTracks::First => "First track",
            AudioTracks::None => "No audio",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
pub enum AudioCodecChoice {
    /// Copy tracks the container takes as they are; encode the others (AAC, or Opus in WebM).
    #[default]
    Auto,
    Copy,
    Aac,
    Opus,
    Ac3,
    Mp3,
    Flac,
}

impl AudioCodecChoice {
    pub const ALL: [AudioCodecChoice; 7] =
        [AudioCodecChoice::Auto, AudioCodecChoice::Copy, AudioCodecChoice::Aac, AudioCodecChoice::Opus, AudioCodecChoice::Ac3, AudioCodecChoice::Mp3, AudioCodecChoice::Flac];

    pub fn label(self) -> &'static str {
        match self {
            AudioCodecChoice::Auto => "Auto (copy when possible)",
            AudioCodecChoice::Copy => "Copy",
            AudioCodecChoice::Aac => "AAC",
            AudioCodecChoice::Opus => "Opus",
            AudioCodecChoice::Ac3 => "AC-3 (Dolby Digital)",
            AudioCodecChoice::Mp3 => "MP3",
            AudioCodecChoice::Flac => "FLAC",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
pub enum Mixdown {
    #[default]
    Keep,
    Stereo,
    Mono,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
pub enum Subtitles {
    None,
    /// Every subtitle track the container can hold (text becomes the container's text format).
    #[default]
    Copy,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
pub enum FrameRate {
    #[default]
    Keep,
    /// At most this many frames a second (faster sources are reduced; slower ones kept).
    Limit(u32),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VideoOptions {
    pub container: Container,
    pub codec: VideoCodec,
    pub accel: Accel,
    /// 0..=6 (see SPEED_LABELS).
    pub speed: u8,
    pub rate_control: RateControl,
    /// In the encoder's own scale (CRF / CQ).
    pub quality: f32,
    pub bitrate_kbps: u32,
    /// Two passes for an exact average bitrate (processor encoders).
    pub two_pass: bool,
    /// 10-bit output: no banding, keeps HDR (not for H.264).
    pub ten_bit: bool,
    /// 0 = keep.
    pub max_width: u32,
    pub max_height: u32,
    pub frame_rate: FrameRate,
    pub deinterlace: Deinterlace,
    pub denoise: Denoise,
    pub crop: Crop,
    pub rotate: Rotate,
    /// Mirrored left to right.
    pub flip: bool,
    pub sharpen: Sharpen,
    /// Black and white.
    pub grayscale: bool,
    /// The part of every file converted, in seconds from its start: from `start` to `end` (0: to its end).
    pub start: f64,
    pub end: f64,
    pub audio_tracks: AudioTracks,
    pub audio_codec: AudioCodecChoice,
    /// kbps per stereo track (more channels get proportionally more).
    pub audio_bitrate: u32,
    pub mixdown: Mixdown,
    pub subtitles: Subtitles,
    pub chapters: bool,
    pub metadata: bool,
    /// Decoding on the graphics card, for processor encoders only. Off by default: the frames come back to the
    /// processor for the filters, which made graphics-card encodes 2.8 times slower (and timed the driver out) and
    /// processor encodes no faster on the benchmark PC. (Named gpu_decode, not hw_decode, so settings saved with the
    /// old default on start off.)
    pub gpu_decode: bool,
    /// Simultaneous encodes; 0 = decided from the cores and the video size.
    pub parallel: u32,
    /// The encoder's own parameters, "key=value:key=value", added to ConvertForm's (advanced): x264-params,
    /// x265-params or svtav1-params, for the processor encoders.
    pub encoder_params: String,
    /// H.264 level ("4.0", "4.1", ...; empty: none). A level also caps the bitrate at its limit (HandBrake's figures),
    /// as players rated for that level need.
    pub h264_level: String,
    /// Extra ffmpeg options added before the output (advanced).
    pub extra_args: String,
    pub priority: Priority,
}

impl Default for VideoOptions {
    fn default() -> Self {
        Preset::Balanced.options()
    }
}

/// Starting points, VidCoder-style; any setting can be changed after picking one.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default, Hash)]
pub enum Preset {
    /// H.265 10-bit, constant quality 24, medium: about half the size of H.264 at the same quality.
    #[default]
    Balanced,
    /// H.264 for every player and editor.
    Compatible,
    /// AV1 (SVT-AV1) 10-bit: the smallest files at the same quality.
    Smallest,
    /// The graphics card's H.265 encoder: many times faster.
    GpuFast,
    /// HandBrake/VidCoder's default ("Fast 1080p30"): H.264 RF 22, fast, 1080p, 30 fps peak.
    Fast1080,
    /// VP9 in WebM, for the web.
    Web,
    /// No re-encoding: change the container, keep every stream.
    Remux,
}

impl Preset {
    pub const ALL: [Preset; 7] = [Preset::Balanced, Preset::Compatible, Preset::Smallest, Preset::GpuFast, Preset::Fast1080, Preset::Web, Preset::Remux];

    pub fn label(self) -> &'static str {
        match self {
            Preset::Balanced => "Balanced: H.265",
            Preset::Compatible => "Compatible: H.264",
            Preset::Smallest => "Smallest: AV1",
            Preset::GpuFast => "Fastest: graphics card H.265",
            Preset::Fast1080 => "Fast 1080p (HandBrake default)",
            Preset::Web => "Web: VP9 WebM",
            Preset::Remux => "Remux: no re-encoding",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Preset::Balanced => "About half the size of H.264 at the same quality; 10-bit keeps HDR. Plays on modern devices.",
            Preset::Compatible => "Plays everywhere, edits everywhere. Larger files.",
            Preset::Smallest => "The smallest files at the same quality. Newer devices and browsers.",
            Preset::GpuFast => "Your graphics card's encoder: many times faster, files somewhat larger.",
            Preset::Fast1080 => "What HandBrake and VidCoder do by default: 1080p, H.264 RF 22, fast.",
            Preset::Web => "VP9 and Opus in WebM, for websites.",
            Preset::Remux => "Only the container changes: instant, no quality lost.",
        }
    }

    pub fn options(self) -> VideoOptions {
        let base = VideoOptions {
            container: Container::Mp4,
            codec: VideoCodec::H265,
            accel: Accel::Cpu,
            speed: 3,
            rate_control: RateControl::Quality,
            quality: 24.0,
            bitrate_kbps: 5000,
            two_pass: false,
            ten_bit: true,
            max_width: 0,
            max_height: 0,
            frame_rate: FrameRate::Keep,
            deinterlace: Deinterlace::Auto,
            denoise: Denoise::Off,
            crop: Crop::Off,
            rotate: Rotate::None,
            flip: false,
            sharpen: Sharpen::Off,
            grayscale: false,
            start: 0.0,
            end: 0.0,
            audio_tracks: AudioTracks::All,
            audio_codec: AudioCodecChoice::Auto,
            audio_bitrate: 192,
            mixdown: Mixdown::Keep,
            subtitles: Subtitles::Copy,
            chapters: true,
            metadata: true,
            gpu_decode: false,
            parallel: 0,
            h264_level: String::new(),
            encoder_params: String::new(),
            extra_args: String::new(),
            priority: Priority::BelowNormal,
        };
        match self {
            Preset::Balanced => base,
            Preset::Compatible => VideoOptions { codec: VideoCodec::H264, quality: 21.0, ten_bit: false, ..base },
            Preset::Smallest => VideoOptions { codec: VideoCodec::Av1, quality: 32.0, audio_codec: AudioCodecChoice::Auto, ..base },
            Preset::GpuFast => VideoOptions { accel: best_gpu().unwrap_or(Accel::Cpu), quality: 25.0, ..base },
            Preset::Fast1080 => VideoOptions {
                // HandBrake's Fast 1080p30 is H.264 level 4.0, which caps the peak bitrate.
                h264_level: "4.0".into(),
                codec: VideoCodec::H264,
                quality: 22.0,
                speed: 2,
                ten_bit: false,
                max_width: 1920,
                max_height: 1080,
                frame_rate: FrameRate::Limit(30),
                crop: Crop::Auto,
                audio_tracks: AudioTracks::First,
                audio_codec: AudioCodecChoice::Aac,
                audio_bitrate: 160,
                mixdown: Mixdown::Stereo,
                ..base
            },
            Preset::Web => VideoOptions { container: Container::Webm, codec: VideoCodec::Vp9, quality: 32.0, ten_bit: false, audio_bitrate: 128, ..base },
            Preset::Remux => VideoOptions { container: Container::Mkv, codec: VideoCodec::Copy, audio_codec: AudioCodecChoice::Copy, ..base },
        }
    }
}

/// The graphics-card encoders this PC really has, tested once by encoding a few frames (a driver can list an
/// encoder its hardware lacks). In order of preference: NVIDIA, AMD, Intel.
pub fn available_gpus() -> &'static [Accel] {
    static FOUND: OnceLock<Vec<Accel>> = OnceLock::new();
    FOUND.get_or_init(|| {
        [Accel::Nvidia, Accel::Amd, Accel::Intel]
            .into_iter()
            .filter(|accel| accel.encoder(VideoCodec::H265).is_some_and(|encoder| encoder_works(encoder, false)))
            .collect()
    })
}

/// True once [available_gpus] has finished its test (so the window does not wait on it).
pub fn gpus_known() -> bool {
    static DONE: AtomicBool = AtomicBool::new(false);
    DONE.load(Ordering::Relaxed)
}

pub fn best_gpu() -> Option<Accel> {
    available_gpus().first().copied()
}

/// AV1 on this graphics card (NVIDIA RTX 40+, AMD RX 7000+, Intel Arc).
pub fn gpu_av1(accel: Accel) -> bool {
    static CACHE: Mutex<Vec<(Accel, bool)>> = Mutex::new(Vec::new());
    if let Some(&(_, ok)) = CACHE.lock().ok().and_then(|c| c.iter().find(|(a, _)| *a == accel).copied()).as_ref() {
        return ok;
    }
    let ok = accel.encoder(VideoCodec::Av1).is_some_and(|e| e != "libsvtav1" && encoder_works(e, false));
    if let Ok(mut c) = CACHE.lock() {
        c.push((accel, ok));
    }
    ok
}

/// Encodes a tenth of a second of black with `encoder` in a worker process.
fn encoder_works(encoder: &str, ten_bit: bool) -> bool {
    let pix = if ten_bit { "p010le" } else { "nv12" };
    let args: Vec<String> = [
        "-hide_banner",
        "-loglevel",
        "error",
        "-filter_complex",
        "color=black:s=640x480:r=10:d=0.5",
        "-pix_fmt",
        pix,
        "-c:v",
        encoder,
        "-frames:v",
        "3",
        "-f",
        "null",
        "-",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let Ok(mut child) = worker_command(&args, Priority::Normal).stdout(Stdio::null()).stderr(Stdio::null()).spawn() else { return false };
    // A broken driver can hang: give it a few seconds.
    for _ in 0..80 {
        if let Ok(Some(status)) = child.try_wait() {
            return status.success();
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    false
}

/// Starts the GPU test in the background (the window shows the GPU choices once it is done).
pub fn detect_gpus_in_background() {
    std::thread::spawn(|| {
        let _ = available_gpus();
        static DONE: AtomicBool = AtomicBool::new(false);
        DONE.store(true, Ordering::Relaxed);
        GPUS_DONE.store(true, Ordering::Relaxed);
    });
}

static GPUS_DONE: AtomicBool = AtomicBool::new(false);

pub fn gpu_detection_done() -> bool {
    GPUS_DONE.load(Ordering::Relaxed)
}

/// A worker process: this exe, as the ffmpeg program.
pub fn worker_command(args: &[String], priority: Priority) -> Command {
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("ConvertForm.exe"));
    let mut command = Command::new(exe);
    command.args(args).env(WORKER_ENV, "1").stdin(Stdio::null());
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW | priority.class());
    }
    command
}

impl VideoOptions {
    pub fn extension(&self) -> &'static str {
        self.container.extension()
    }

    /// The class of the picture made from a `width` x `height` one (as displayed): its shorter side once the size
    /// limit applies, so 1080 for 1080p whether it was filmed upright or not.
    pub fn output_class(&self, width: u32, height: u32) -> u32 {
        let (w, h) = even_fit(width, height, self.max_width, self.max_height);
        w.min(h)
    }

    /// Simultaneous encodes for a batch of `files`: processor encoders scale to a point per file, so a 32-thread PC
    /// runs several 1080p encodes at once; graphics cards have one or two encoder engines; remuxing waits on the disk.
    /// `largest_output_class`: the batch's largest [VideoOptions::output_class].
    pub fn parallel_jobs(&self, largest_output_class: u32, cpu_threads: usize, files: usize) -> usize {
        if self.parallel > 0 {
            return self.parallel as usize;
        }
        let most = if self.codec == VideoCodec::Copy {
            4
        } else if self.accel != Accel::Cpu && self.codec != VideoCodec::Vp9 {
            2
        } else {
            let per_job = match largest_output_class {
                0..=576 => 6,
                577..=800 => 8,
                801..=1200 => 12,
                1201..=1600 => 16,
                _ => 24,
            };
            // SVT-AV1 keeps fewer threads busy per encode than x264 and x265: two 1080p encodes used 77% of a
            // 32-thread PC, three 92% (and finished 15% sooner).
            let per_job = if self.codec == VideoCodec::Av1 { per_job * 2 / 3 } else { per_job };
            (cpu_threads / per_job).clamp(1, 8)
        };
        balanced_rounds(most, files)
    }
}

/// The most encodes at once, up to `most`, that split `files` into full rounds: 6 files at up to 4 at once run as
/// 3 and 3 (each with more threads), not 4 and then 2 (the second round leaving half the processor idle).
fn balanced_rounds(most: usize, files: usize) -> usize {
    if files == 0 {
        return most;
    }
    files.div_ceil(files.div_ceil(most))
}

/// Everything decided about one file before its encode starts.
pub struct Plan {
    pub args: Vec<String>,
    /// The second pass of a two-pass encode.
    pub second_pass: Option<Vec<String>>,
    pub duration: f64,
    pub notes: Vec<String>,
}

/// The peak bitrate and buffer, in kbps, of an H.264 level (HandBrake's figures, from the standard's Main profile).
fn h264_level_limits(level: &str) -> Option<(u32, u32)> {
    Some(match level {
        "3.0" => (10_000, 10_000),
        "3.1" => (14_000, 14_000),
        "3.2" => (20_000, 20_000),
        "4.0" => (20_000, 25_000),
        "4.1" | "4.2" => (50_000, 62_500),
        "5.0" => (135_000, 135_000),
        "5.1" | "5.2" => (240_000, 240_000),
        _ => return None,
    })
}

fn speed_name(codec: VideoCodec, accel: Accel, speed: u8) -> String {
    let s = speed.min(6) as usize;
    match (accel, codec) {
        (Accel::Cpu, VideoCodec::H264 | VideoCodec::H265) => ["veryfast", "faster", "fast", "medium", "slow", "slower", "veryslow"][s].into(),
        (Accel::Cpu, VideoCodec::Av1) => ["12", "10", "8", "6", "5", "4", "2"][s].into(),
        (_, VideoCodec::Vp9) => ["8", "6", "5", "4", "3", "2", "1"][s].into(),
        (Accel::Nvidia, _) => format!("p{}", s + 1),
        (Accel::Amd, _) => ["speed", "speed", "balanced", "balanced", "quality", "quality", "quality"][s].into(),
        (Accel::Intel, _) => ["veryfast", "faster", "fast", "medium", "slow", "slower", "veryslow"][s].into(),
        _ => String::new(),
    }
}

fn even_fit(width: u32, height: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    let (mw, mh) = (if max_w == 0 { u32::MAX } else { max_w }, if max_h == 0 { u32::MAX } else { max_h });
    if width <= mw && height <= mh {
        return (width & !1, height & !1);
    }
    let scale = (mw as f64 / width as f64).min(mh as f64 / height as f64);
    (((width as f64 * scale) as u32).max(2) & !1, ((height as f64 * scale) as u32).max(2) & !1)
}

/// The ffmpeg arguments that convert `input` into `output` (a temporary path whose extension is the container's).
pub fn plan(input: &Path, output: &Path, info: &MediaInfo, options: &VideoOptions, crop: Option<(u32, u32, u32, u32)>, threads: u32) -> Result<Plan> {
    let mut a: Vec<String> = Vec::new();
    let mut notes = Vec::new();
    let push = |a: &mut Vec<String>, items: &[&str]| a.extend(items.iter().map(|s| s.to_string()));
    push(&mut a, &["-hide_banner", "-nostdin", "-y", "-loglevel", "error", "-progress", "pipe:1", "-stats_period", "0.5"]);
    let video = info.video();
    let codec = if video.is_none() { VideoCodec::Copy } else { options.codec };
    if codec == VideoCodec::Copy {
        if let Some(v) = video
            && !options.container.allows_video_stream(&v.codec)
        {
            let what = media::codec_name(&v.codec);
            return Err(Error::msg(format!("{} cannot hold {what} as it is: copy it into MKV or MP4, or encode AV1/VP9 for WebM.", options.container.label())));
        }
    } else if !options.container.allows_video(codec) {
        return Err(Error::msg(format!("{} cannot hold {}: choose MKV or MP4, or AV1/VP9 for WebM.", options.container.label(), codec.label())));
    }
    let encoder = options.accel.encoder(codec).ok_or_else(|| Error::msg(format!("{} has no {} encoder.", options.accel.label(), codec.label())))?;
    let reencode = codec != VideoCodec::Copy;
    // Only for processor encoders: decoding and encoding on the card together ran slower, lost quality and, two
    // at once, made the AMD driver time out twice on the benchmark PC.
    if options.gpu_decode && reencode && options.accel == Accel::Cpu {
        push(&mut a, &["-hwaccel", "auto"]);
    }
    // The range: a seek before opening (fast, and exact when re-encoding), a length after.
    let full = info.duration.max(0.0);
    let start = options.start.max(0.0);
    if full > 0.0 && start >= full {
        return Err(Error::msg(format!("The range starts at {}, after the end of the file ({}).", util::clock(start), util::clock(full))));
    }
    if options.end > 0.0 && options.end <= start {
        return Err(Error::msg("The range ends before it starts."));
    }
    let stop = match (options.end > 0.0, full > 0.0) {
        (true, true) => options.end.min(full),
        (true, false) => options.end,
        (false, _) => full,
    };
    if start > 0.0 {
        push(&mut a, &["-ss", &format!("{start:.3}")]);
    }
    push(&mut a, &["-i", &input.to_string_lossy()]);
    if options.end > 0.0 {
        push(&mut a, &["-t", &format!("{:.3}", options.end - start)]);
    }

    // Streams: video first, then audio, then subtitles.
    let mut maps: Vec<String> = Vec::new();
    if let Some(v) = video {
        maps.extend(["-map".into(), format!("0:{}", v.index)]);
    }
    let audio: Vec<&Stream> = match options.audio_tracks {
        AudioTracks::None => Vec::new(),
        AudioTracks::First => info.audio().take(1).collect(),
        AudioTracks::All => info.audio().collect(),
    };
    for s in &audio {
        maps.extend(["-map".into(), format!("0:{}", s.index)]);
    }
    let text_sub = |s: &&Stream| !s.is_bitmap_subtitle();
    let subtitles: Vec<&Stream> = match (options.subtitles, options.container) {
        (Subtitles::None, _) => Vec::new(),
        (Subtitles::Copy, Container::Mkv) => info.subtitles().collect(),
        (Subtitles::Copy, _) => info.subtitles().filter(text_sub).collect(),
    };
    let dropped = info.subtitles().count() - subtitles.len();
    if options.subtitles == Subtitles::Copy && dropped > 0 {
        notes.push(format!("{dropped} picture subtitle track{} left out ({} holds text subtitles only; MKV keeps them).", if dropped == 1 { " was" } else { "s were" }, options.container.label()));
    }
    for s in &subtitles {
        maps.extend(["-map".into(), format!("0:{}", s.index)]);
    }
    a.extend(maps);

    // Video
    if let Some(v) = video {
        if reencode {
            let mut filters: Vec<String> = Vec::new();
            let interlaced = v.field_order == "interlaced";
            match options.deinterlace {
                Deinterlace::Always => filters.push("bwdif=mode=send_frame:deint=all".into()),
                Deinterlace::Auto if interlaced => filters.push("bwdif=mode=send_frame:deint=interlaced".into()),
                _ => {}
            }
            if let Some((w, h, x, y)) = crop {
                filters.push(format!("crop={w}:{h}:{x}:{y}"));
            }
            if let Some(f) = options.denoise.filter() {
                filters.push(f.into());
            }
            // The frames as the filters get them: ffmpeg turns a picture upright first when the file says it is
            // rotated (phone videos), and the crop is measured on the upright picture.
            let upright = ((v.rotation / 90.0).round() as i64).rem_euclid(4) % 2 == 1;
            let (mut frame_w, mut frame_h) = match crop {
                Some((w, h, _, _)) => (w, h),
                None if upright => (v.height, v.width),
                None => (v.width, v.height),
            };
            let mut sar = if v.sar > 0.0 { v.sar } else { 1.0 };
            if upright {
                sar = 1.0 / sar;
            }
            if let Some(f) = options.rotate.filter() {
                filters.push(f.into());
            }
            if options.flip {
                filters.push("hflip".into());
            }
            if options.rotate.quarter_turn() {
                (frame_w, frame_h, sar) = (frame_h, frame_w, 1.0 / sar);
            }
            let display_w = (frame_w as f64 * sar).round() as u32;
            let (out_w, out_h) = even_fit(display_w, frame_h, options.max_width, options.max_height);
            if out_w != frame_w || out_h != frame_h || (sar - 1.0).abs() > 0.01 {
                filters.push(format!("scale={out_w}:{out_h}:flags=lanczos"));
                filters.push("setsar=1".into());
            }
            if let FrameRate::Limit(limit) = options.frame_rate
                && v.fps > limit as f64 + 0.5
            {
                filters.push(format!("fps={limit}"));
            }
            if let Some(f) = options.sharpen.filter() {
                filters.push(f.into());
            }
            if options.grayscale {
                filters.push("hue=s=0".into());
            }
            let ten_bit = options.ten_bit && codec != VideoCodec::H264;
            let pix = match (options.accel, ten_bit) {
                (Accel::Cpu, true) => "yuv420p10le",
                (Accel::Cpu, false) => "yuv420p",
                (_, true) if codec == VideoCodec::Vp9 => "yuv420p10le",
                (_, false) if codec == VideoCodec::Vp9 => "yuv420p",
                (_, true) => "p010le",
                (_, false) => "nv12",
            };
            filters.push(format!("format={pix}"));
            if v.is_hdr() && !ten_bit {
                notes.push("HDR video made 8-bit: colors will look washed out. Use 10-bit H.265 or AV1 to keep HDR.".into());
            }
            a.extend(["-filter:v:0".into(), filters.join(",")]);
            a.extend(["-c:v:0".into(), encoder.into()]);
            let speed = speed_name(codec, options.accel, options.speed);
            let q = options.quality;
            let bitrate = format!("{}k", options.bitrate_kbps.max(100));
            let by_bitrate = options.rate_control == RateControl::Bitrate;
            let extra_params = options.encoder_params.trim().trim_matches(':');
            match (options.accel, codec) {
                (Accel::Cpu, VideoCodec::H264) => {
                    push(&mut a, &["-preset:v", &speed, "-profile:v", "high", "-threads:v", &threads.to_string()]);
                    if by_bitrate {
                        push(&mut a, &["-b:v", &bitrate]);
                    } else {
                        push(&mut a, &["-crf", &format!("{q:.1}")]);
                    }
                    if let Some((peak, buffer)) = h264_level_limits(options.h264_level.trim()) {
                        push(&mut a, &["-level:v", options.h264_level.trim(), "-maxrate", &format!("{peak}k"), "-bufsize", &format!("{buffer}k")]);
                    }
                    if !extra_params.is_empty() {
                        push(&mut a, &["-x264-params", extra_params]);
                    }
                }
                (Accel::Cpu, VideoCodec::H265) => {
                    let mut params = format!("pools={threads}:log-level=error");
                    if !by_bitrate {
                        params.push_str(&format!(":crf={q:.1}"));
                    }
                    if !extra_params.is_empty() {
                        params.push(':');
                        params.push_str(extra_params);
                    }
                    push(&mut a, &["-preset:v", &speed, "-x265-params", &params]);
                    if by_bitrate {
                        push(&mut a, &["-b:v", &bitrate]);
                    }
                    if matches!(options.container, Container::Mp4 | Container::Mov) {
                        push(&mut a, &["-tag:v", "hvc1"]);
                    }
                }
                (Accel::Cpu, VideoCodec::Av1) => {
                    // The encoder's own tune (PSNR), as HandBrake uses it; extra parameters after ConvertForm's.
                    let mut params = format!("lp={threads}");
                    if !extra_params.is_empty() {
                        params.push(':');
                        params.push_str(extra_params);
                    }
                    push(&mut a, &["-preset:v", &speed, "-svtav1-params", &params]);
                    if by_bitrate {
                        push(&mut a, &["-b:v", &bitrate]);
                    } else {
                        push(&mut a, &["-crf", &format!("{:.0}", q.clamp(1.0, 63.0))]);
                    }
                }
                (_, VideoCodec::Vp9) => {
                    push(&mut a, &["-deadline", "good", "-cpu-used", &speed, "-row-mt", "1", "-threads", &threads.min(16).to_string()]);
                    if by_bitrate {
                        push(&mut a, &["-b:v", &bitrate]);
                    } else {
                        push(&mut a, &["-crf", &format!("{:.0}", q.clamp(0.0, 63.0)), "-b:v", "0"]);
                    }
                    if ten_bit {
                        push(&mut a, &["-profile:v", "2"]);
                    }
                }
                (Accel::Nvidia, _) => {
                    push(&mut a, &["-preset:v", &speed, "-tune:v", "hq", "-rc:v", "vbr", "-spatial-aq", "1"]);
                    if by_bitrate {
                        push(&mut a, &["-b:v", &bitrate]);
                    } else {
                        push(&mut a, &["-cq:v", &format!("{:.0}", q), "-b:v", "0"]);
                    }
                    if codec == VideoCodec::H265 && ten_bit {
                        push(&mut a, &["-profile:v", "main10"]);
                    }
                }
                (Accel::Amd, _) => {
                    push(&mut a, &["-quality:v", &speed]);
                    if by_bitrate {
                        push(&mut a, &["-rc:v", "vbr_peak", "-b:v", &bitrate]);
                    } else {
                        // Predicted pictures a little coarser than key pictures, as HandBrake sets them (+2 for H.264
                        // and H.265; +8 and +16 on AV1's 0-255 scale): about a quarter smaller at the same look.
                        let (qp, max, p_step, b_step): (f32, f32, f32, f32) = if codec == VideoCodec::Av1 { (q * 5.0, 255.0, 8.0, 16.0) } else { (q, 51.0, 2.0, 2.0) };
                        let value = |offset: f32| format!("{:.0}", (qp + offset).round().clamp(0.0, max));
                        push(&mut a, &["-rc:v", "cqp", "-qp_i", &value(0.0), "-qp_p", &value(p_step)]);
                        // HEVC on AMD has no B pictures (and no qp_b).
                        if codec != VideoCodec::H265 {
                            push(&mut a, &["-qp_b", &value(b_step)]);
                        }
                    }
                    if codec == VideoCodec::H265 && ten_bit {
                        push(&mut a, &["-profile:v", "main10"]);
                    }
                }
                (Accel::Intel, _) => {
                    push(&mut a, &["-preset:v", &speed]);
                    if by_bitrate {
                        push(&mut a, &["-b:v", &bitrate]);
                    } else {
                        push(&mut a, &["-global_quality:v", &format!("{:.0}", q)]);
                    }
                }
                (Accel::Cpu, VideoCodec::Copy) => {}
            }
            if matches!((options.accel, codec), (_, VideoCodec::H265)) && options.accel != Accel::Cpu && matches!(options.container, Container::Mp4 | Container::Mov) {
                push(&mut a, &["-tag:v", "hvc1"]);
            }
        } else {
            push(&mut a, &["-c:v:0", "copy"]);
        }
    }

    // Audio. WebM holds only Opus and Vorbis.
    let webm = options.container == Container::Webm;
    let fallback = if webm { AudioCodecChoice::Opus } else { AudioCodecChoice::Aac };
    let mut wanted = options.audio_codec;
    if webm && !audio.is_empty() && matches!(wanted, AudioCodecChoice::Aac | AudioCodecChoice::Ac3 | AudioCodecChoice::Mp3 | AudioCodecChoice::Flac) {
        notes.push(format!("{} cannot go into WebM: the audio was encoded as Opus.", wanted.label()));
        wanted = AudioCodecChoice::Opus;
    }
    for (i, s) in audio.iter().enumerate() {
        let n = i.to_string();
        let copy_ok = options.container.allows_audio(&s.codec) && options.mixdown == Mixdown::Keep;
        let choice = match wanted {
            AudioCodecChoice::Auto if copy_ok => AudioCodecChoice::Copy,
            AudioCodecChoice::Auto => fallback,
            AudioCodecChoice::Copy if !options.container.allows_audio(&s.codec) => {
                notes.push(format!("{} audio cannot go into {}: encoded as {}.", media::codec_name(&s.codec), options.container.label(), fallback.label()));
                fallback
            }
            other => other,
        };
        if choice == AudioCodecChoice::Copy {
            a.extend([format!("-c:a:{n}"), "copy".into()]);
            continue;
        }
        let channels = match options.mixdown {
            Mixdown::Keep => s.channels.clamp(1, 8),
            Mixdown::Stereo => s.channels.clamp(1, 2),
            Mixdown::Mono => 1,
        };
        let channels = match choice {
            AudioCodecChoice::Mp3 => channels.min(2),
            AudioCodecChoice::Ac3 => channels.min(6),
            _ => channels,
        };
        let kbps = (options.audio_bitrate.max(32) as f64 * (channels as f64 / 2.0).max(0.5)).round() as u32;
        let (encoder, needs_rate) = match choice {
            AudioCodecChoice::Aac => ("aac", true),
            AudioCodecChoice::Opus => ("libopus", true),
            AudioCodecChoice::Ac3 => ("ac3", true),
            AudioCodecChoice::Mp3 => ("libmp3lame", true),
            AudioCodecChoice::Flac => ("flac", false),
            _ => ("aac", true),
        };
        a.extend([format!("-c:a:{n}"), encoder.into()]);
        if needs_rate {
            let kbps = match choice {
                AudioCodecChoice::Ac3 => kbps.min(640),
                AudioCodecChoice::Mp3 => kbps.min(320),
                _ => kbps,
            };
            a.extend([format!("-b:a:{n}"), format!("{kbps}k")]);
        }
        if channels != s.channels {
            a.extend([format!("-ac:a:{n}"), channels.to_string()]);
        }
        if choice == AudioCodecChoice::Opus && s.sample_rate != 48000 {
            a.extend([format!("-ar:a:{n}"), "48000".into()]);
        }
    }

    // Subtitles
    for (i, s) in subtitles.iter().enumerate() {
        let codec = match options.container {
            Container::Mkv => "copy",
            Container::Webm => "webvtt",
            _ => {
                if s.codec == "mov_text" {
                    "copy"
                } else {
                    "mov_text"
                }
            }
        };
        a.extend([format!("-c:s:{i}"), codec.into()]);
    }

    push(&mut a, &["-map_metadata", if options.metadata { "0" } else { "-1" }, "-map_chapters", if options.chapters { "0" } else { "-1" }]);
    if matches!(options.container, Container::Mp4 | Container::Mov) {
        push(&mut a, &["-movflags", "+faststart"]);
    }
    push(&mut a, &["-max_muxing_queue_size", "4096"]);
    if !options.extra_args.trim().is_empty() {
        a.extend(split_args(&options.extra_args));
    }

    // Two passes: the first writes only its statistics.
    let two_pass = options.two_pass && options.rate_control == RateControl::Bitrate && options.accel == Accel::Cpu && reencode;
    let mut second_pass = None;
    if two_pass {
        let log = output.with_extension("cfpass");
        let log = log.to_string_lossy().into_owned();
        let mut first = a.clone();
        let mut second = a.clone();
        let pass_args = |pass: &str, list: &mut Vec<String>| {
            if codec == VideoCodec::H265 {
                // x265 takes its pass through its own parameters.
                if let Some(p) = list.iter().position(|s| s == "-x265-params") {
                    list[p + 1] = format!("{}:pass={pass}:stats='{}'", list[p + 1], log.replace('\\', "/"));
                }
            } else {
                list.extend(["-pass".into(), pass.into(), "-passlogfile".into(), log.clone()]);
            }
        };
        pass_args("1", &mut first);
        first.extend(["-an".into(), "-sn".into(), "-f".into(), "null".into(), "NUL".into()]);
        pass_args("2", &mut second);
        second.push(output.to_string_lossy().into_owned());
        a = first;
        second_pass = Some(second);
    } else {
        a.push(output.to_string_lossy().into_owned());
    }
    Ok(Plan { args: a, second_pass, duration: (stop - start).max(0.0), notes })
}

/// Splits extra options like a command line ("-x265-params \"a=1:b=2\"" -> two items).
pub fn split_args(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut any = false;
    for c in text.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            c if c.is_whitespace() && !quoted => {
                if any {
                    out.push(std::mem::take(&mut current));
                    any = false;
                }
            }
            c => {
                current.push(c);
                any = true;
            }
        }
    }
    if any {
        out.push(current);
    }
    out
}

/// Finds black bars by sampling the video at several points; None when there are none worth removing.
pub fn detect_crop(input: &Path, info: &MediaInfo, priority: Priority) -> Option<(u32, u32, u32, u32)> {
    let video = info.video()?;
    let duration = info.duration;
    if duration <= 0.0 || video.width == 0 {
        return None;
    }
    let mut boxes: Vec<(u32, u32, u32, u32)> = Vec::new();
    for k in 1..=6 {
        let at = duration * k as f64 / 7.0;
        let args: Vec<String> = [
            "-hide_banner".to_string(),
            "-nostdin".into(),
            "-ss".into(),
            format!("{at:.2}"),
            "-i".into(),
            input.to_string_lossy().into_owned(),
            "-map".into(),
            format!("0:{}", video.index),
            "-vf".into(),
            "cropdetect=limit=24:round=2:reset=0".into(),
            "-frames:v".into(),
            "12".into(),
            "-an".into(),
            "-sn".into(),
            "-f".into(),
            "null".into(),
            "-".into(),
        ]
        .into();
        let Ok(out) = worker_command(&args, priority).stdout(Stdio::null()).stderr(Stdio::piped()).output() else { continue };
        let text = String::from_utf8_lossy(&out.stderr);
        if let Some(found) = text.lines().rev().find_map(|line| line.split("crop=").nth(1)).and_then(|spec| {
            let n: Vec<u32> = spec.trim().split(':').filter_map(|p| p.trim().parse().ok()).collect();
            (n.len() == 4).then(|| (n[0], n[1], n[2], n[3]))
        }) {
            boxes.push(found);
        }
    }
    if boxes.len() < 3 {
        return None;
    }
    // The union of every sample's picture: a dark scene never crops into a bright one.
    let left = boxes.iter().map(|b| b.2).min()?;
    let top = boxes.iter().map(|b| b.3).min()?;
    let right = boxes.iter().map(|b| b.2 + b.0).max()?;
    let bottom = boxes.iter().map(|b| b.3 + b.1).max()?;
    let (w, h) = ((right - left) & !1, (bottom - top) & !1);
    // Ignore crops of a few pixels (encoder padding, not bars). The samples are of the upright picture.
    let upright = ((video.rotation / 90.0).round() as i64).rem_euclid(4) % 2 == 1;
    let (full_w, full_h) = if upright { (video.height, video.width) } else { (video.width, video.height) };
    if full_w.saturating_sub(w) < 8 && full_h.saturating_sub(h) < 8 {
        return None;
    }
    (w >= 64 && h >= 64).then_some((w, h, left, top))
}

/// The last error lines of a worker's output, for the user.
fn error_text(lines: &[String]) -> String {
    let useful: Vec<&String> = lines.iter().filter(|l| !l.trim().is_empty()).collect();
    let tail: Vec<String> = useful.iter().rev().take(3).rev().map(|s| s.trim().to_string()).collect();
    if tail.is_empty() { "The encoder stopped with an error.".into() } else { tail.join("; ") }
}

/// Runs one ffmpeg worker to the end, reporting progress (0..1 of `span`), honouring pause and cancel.
fn run_worker(args: &[String], duration: f64, span: (f64, f64), ctx: &Ctx, priority: Priority, job_object: Option<&crate::win::Job>) -> Result<bool> {
    let mut child: Child = worker_command(args, priority)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| Error::from(e).context("The encoder could not start"))?;
    if let Some(job) = job_object {
        job.assign(&child);
    }
    let out_us = Arc::new(AtomicU64::new(0));
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let progress = Arc::clone(&out_us);
    let reader = std::thread::spawn(move || {
        if let Some(stdout) = stdout {
            for line in BufReader::new(stdout).lines().map_while(std::result::Result::ok) {
                if let Some(v) = line.strip_prefix("out_time_us=").or_else(|| line.strip_prefix("out_time_ms=")) {
                    if let Ok(us) = v.trim().parse::<i64>() {
                        progress.store(us.max(0) as u64, Ordering::Relaxed);
                    }
                }
            }
        }
    });
    let errors = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = Arc::clone(&errors);
    let error_reader = std::thread::spawn(move || {
        if let Some(mut stderr) = stderr {
            let mut text = String::new();
            let _ = stderr.read_to_string(&mut text);
            if let Ok(mut lines) = sink.lock() {
                lines.extend(text.lines().map(str::to_string));
            }
        }
    });
    let mut suspended = false;
    let status = loop {
        if ctx.canceled() {
            if suspended {
                crate::win::resume_process(&child);
            }
            let _ = child.kill();
            let _ = child.wait();
            let _ = reader.join();
            let _ = error_reader.join();
            return Ok(false);
        }
        let paused = ctx.shared().is_paused();
        if paused != suspended {
            suspended = if paused { crate::win::suspend_process(&child) } else { !crate::win::resume_process(&child) };
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(e) => return Err(e.into()),
        }
        if duration > 0.0 {
            let done = out_us.load(Ordering::Relaxed) as f64 / 1_000_000.0 / duration;
            ctx.set_fraction(span.0 + done.clamp(0.0, 1.0) * span.1);
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let _ = reader.join();
    let _ = error_reader.join();
    if !status.success() {
        let lines = errors.lock().map(|l| l.clone()).unwrap_or_default();
        return Err(Error::msg(error_text(&lines)));
    }
    Ok(true)
}

/// Converts one video file into `temp`.
pub fn convert_file(job: &Job, temp: &Path, options: &VideoOptions, ctx: &Ctx, job_object: Option<&crate::win::Job>) -> Result<Outcome> {
    let info = media::probe(&job.input.path)?;
    if info.video().is_none() && !info.has_audio() {
        return Err(Error::msg("The file has no video or audio."));
    }
    let crop = if options.crop == Crop::Auto && options.codec != VideoCodec::Copy { detect_crop(&job.input.path, &info, options.priority) } else { None };
    let plan = plan(&job.input.path, temp, &info, options, crop, ctx.threads.max(1))?;
    let ok = match &plan.second_pass {
        Some(second) => {
            run_worker(&plan.args, plan.duration, (0.0, 0.5), ctx, options.priority, job_object)?
                && run_worker(second, plan.duration, (0.5, 0.5), ctx, options.priority, job_object)?
        }
        None => run_worker(&plan.args, plan.duration, (0.0, 1.0), ctx, options.priority, job_object)?,
    };
    if plan.second_pass.is_some() {
        let log = temp.with_extension("cfpass");
        for suffix in ["", "-0.log", "-0.log.mbtree", ".cutree", ".log", ".log.mbtree"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", log.display()));
        }
    }
    if !ok {
        return Ok(Outcome::default());
    }
    let mut notes = plan.notes;
    if let Some((w, h, _, _)) = crop {
        notes.push(format!("Black bars removed ({w}x{h})."));
    }
    Ok(Outcome { note: (!notes.is_empty()).then(|| notes.join(" ")) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info_1080p() -> MediaInfo {
        serde_json::from_str(
            r#"{"duration":60.0,"streams":[
            {"index":0,"type":"video","codec":"h264","width":1920,"height":1080,"sar":1.0,"fps":59.94,"field_order":"progressive","color_transfer":"bt709"},
            {"index":1,"type":"audio","codec":"aac","channels":2,"sample_rate":48000},
            {"index":2,"type":"audio","codec":"dts","channels":6,"sample_rate":48000},
            {"index":3,"type":"subtitle","codec":"subrip"},
            {"index":4,"type":"subtitle","codec":"hdmv_pgs_subtitle"}]}"#,
        )
        .unwrap()
    }

    fn joined(plan: &Plan) -> String {
        plan.args.join(" ")
    }

    #[test]
    fn webm_gets_only_what_it_can_hold() {
        let webm = VideoOptions { container: Container::Webm, codec: VideoCodec::Vp9, ..Preset::Balanced.options() };
        for audio_codec in [AudioCodecChoice::Copy, AudioCodecChoice::Aac, AudioCodecChoice::Flac] {
            let options = VideoOptions { audio_codec, ..webm.clone() };
            let plan = plan(Path::new("in.mkv"), Path::new("out.webm"), &info_1080p(), &options, None, 8).unwrap();
            let args = joined(&plan);
            assert!(args.contains("-c:a:0 libopus") && args.contains("-c:a:1 libopus"), "{audio_codec:?}: {args}");
            assert!(!plan.notes.is_empty(), "{audio_codec:?}: the change is told");
        }
        // H.264 copied as it is cannot go into WebM either: a clear message, not FFmpeg's.
        let copy = VideoOptions { codec: VideoCodec::Copy, ..webm };
        let Err(error) = plan(Path::new("in.mkv"), Path::new("out.webm"), &info_1080p(), &copy, None, 8) else { panic!("H.264 was copied into WebM") };
        assert!(error.to_string().contains("WebM"), "{error}");
    }

    #[test]
    fn the_balanced_preset_encodes_hevc_10_bit_and_copies_compatible_audio() {
        let plan = plan(Path::new("C:\\in.mkv"), Path::new("C:\\out.cftmp.mp4"), &info_1080p(), &Preset::Balanced.options(), None, 8).unwrap();
        let args = joined(&plan);
        assert!(args.contains("-c:v:0 libx265"), "{args}");
        assert!(args.contains("format=yuv420p10le"), "{args}");
        assert!(args.contains("crf=24.0"), "{args}");
        assert!(args.contains("-tag:v hvc1"), "{args}");
        assert!(args.contains("-c:a:0 copy"), "AAC goes into MP4 as it is: {args}");
        assert!(args.contains("-c:a:1 aac") && args.contains("-b:a:1 576k"), "DTS 5.1 becomes AAC 5.1: {args}");
        assert!(args.contains("-map 0:3") && !args.contains("-map 0:4"), "PGS cannot go into MP4: {args}");
        assert!(args.contains("-c:s:0 mov_text"), "{args}");
        assert!(args.ends_with("C:\\out.cftmp.mp4"));
        assert_eq!(plan.notes.len(), 1);
        assert!(!args.contains("scale="), "the size is kept: {args}");
    }

    #[test]
    fn the_handbrake_default_scales_limits_and_mixes_down() {
        let mut info = info_1080p();
        info.streams[0].width = 3840;
        info.streams[0].height = 2160;
        let plan = plan(Path::new("in.mp4"), Path::new("out.mp4"), &info, &Preset::Fast1080.options(), Some((3840, 1600, 0, 280)), 8).unwrap();
        let args = joined(&plan);
        assert!(args.contains("crop=3840:1600:0:280"), "{args}");
        assert!(args.contains("scale=1920:800"), "{args}");
        assert!(args.contains("fps=30"), "{args}");
        assert!(args.contains("-c:v:0 libx264") && args.contains("-crf 22.0") && args.contains("-preset:v fast"), "{args}");
        assert!(args.contains("-level:v 4.0 -maxrate 20000k -bufsize 25000k"), "level 4.0 caps the bitrate as HandBrake does: {args}");
        assert!(args.contains("format=yuv420p,") || args.ends_with("format=yuv420p") || args.contains("format=yuv420p "), "{args}");
        assert!(args.contains("-c:a:0 aac") && !args.contains("-map 0:2"), "first track only, AAC: {args}");
    }

    #[test]
    fn gpu_and_remux_and_two_pass() {
        let gpu = VideoOptions { accel: Accel::Amd, ..Preset::Balanced.options() };
        let args = joined(&plan(Path::new("in.mp4"), Path::new("out.mp4"), &info_1080p(), &gpu, None, 4).unwrap());
        assert!(args.contains("hevc_amf") && args.contains("-rc:v cqp") && args.contains("p010le"), "{args}");
        // HandBrake's steps between key and predicted pictures; decoded on the processor unless asked.
        assert!(args.contains("-qp_i 24 -qp_p 26") && !args.contains("-qp_b") && !args.contains("-hwaccel"), "{args}");
        let av1 = VideoOptions { codec: VideoCodec::Av1, ..gpu.clone() };
        let args = joined(&plan(Path::new("in.mp4"), Path::new("out.mp4"), &info_1080p(), &av1, None, 4).unwrap());
        assert!(args.contains("av1_amf") && args.contains("-qp_i 120 -qp_p 128 -qp_b 136"), "{args}");
        // Decoding on the card only feeds processor encoders: never together with the card's encoder.
        let decoded = VideoOptions { gpu_decode: true, ..gpu.clone() };
        assert!(!joined(&plan(Path::new("in.mp4"), Path::new("out.mp4"), &info_1080p(), &decoded, None, 4).unwrap()).contains("-hwaccel"));
        let cpu_decoded = VideoOptions { gpu_decode: true, ..Preset::Balanced.options() };
        assert!(joined(&plan(Path::new("in.mp4"), Path::new("out.mp4"), &info_1080p(), &cpu_decoded, None, 4).unwrap()).contains("-hwaccel auto"));
        let remux = Preset::Remux.options();
        let args = joined(&plan(Path::new("in.mp4"), Path::new("out.mkv"), &info_1080p(), &remux, None, 4).unwrap());
        assert!(args.contains("-c:v:0 copy") && args.contains("-map 0:4") && !args.contains("-hwaccel"), "{args}");
        let two = VideoOptions { rate_control: RateControl::Bitrate, two_pass: true, codec: VideoCodec::H264, ..Preset::Balanced.options() };
        let p = plan(Path::new("in.mp4"), Path::new("C:\\o\\out.cftmp.mp4"), &info_1080p(), &two, None, 4).unwrap();
        assert!(joined(&p).contains("-pass 1") && joined(&p).ends_with("-f null NUL"));
        assert!(p.second_pass.as_ref().unwrap().join(" ").contains("-pass 2"));
        let webm = VideoOptions { container: Container::Webm, codec: VideoCodec::H264, ..Preset::Balanced.options() };
        assert!(plan(Path::new("in.mp4"), Path::new("out.webm"), &info_1080p(), &webm, None, 4).is_err());
    }

    #[test]
    fn rotated_sources_ranges_and_picture_filters() {
        // A 4K phone video stored landscape with a quarter turn: fitted upright, never squashed.
        let mut info = info_1080p();
        info.streams[0].width = 3840;
        info.streams[0].height = 2160;
        info.streams[0].rotation = -90.0;
        let o = VideoOptions { max_width: 1920, max_height: 1080, ..Preset::Balanced.options() };
        let args = joined(&plan(Path::new("in.mp4"), Path::new("out.mp4"), &info, &o, None, 8).unwrap());
        assert!(args.contains("scale=606:1080"), "{args}");
        // Turned back by the user, mirrored, sharpened and made black and white.
        let o = VideoOptions { rotate: Rotate::Right, flip: true, sharpen: Sharpen::Light, grayscale: true, ..o };
        let args = joined(&plan(Path::new("in.mp4"), Path::new("out.mp4"), &info, &o, None, 8).unwrap());
        assert!(args.contains("transpose=clock,hflip,scale=1920:1080:flags=lanczos,setsar=1,unsharp=5:5:0.4,hue=s=0,format="), "{args}");
        // A range: a seek before the input, a length after; progress counts the range only.
        let o = VideoOptions { start: 10.0, end: 25.5, ..Preset::Balanced.options() };
        let p = plan(Path::new("in.mp4"), Path::new("out.mp4"), &info_1080p(), &o, None, 8).unwrap();
        assert!(joined(&p).contains("-ss 10.000 -i in.mp4 -t 15.500"), "{}", joined(&p));
        assert_eq!(p.duration, 15.5);
        let to_end = VideoOptions { start: 50.0, ..Preset::Balanced.options() };
        assert_eq!(plan(Path::new("in.mp4"), Path::new("out.mp4"), &info_1080p(), &to_end, None, 8).unwrap().duration, 10.0);
        let late = VideoOptions { start: 60.0, ..Preset::Balanced.options() };
        assert!(plan(Path::new("in.mp4"), Path::new("out.mp4"), &info_1080p(), &late, None, 8).is_err());
        let backwards = VideoOptions { start: 5.0, end: 5.0, ..Preset::Balanced.options() };
        assert!(plan(Path::new("in.mp4"), Path::new("out.mp4"), &info_1080p(), &backwards, None, 8).is_err());
    }

    #[test]
    fn parallel_jobs_fit_the_machine() {
        let o = Preset::Balanced.options();
        assert_eq!(o.parallel_jobs(1080, 32, 100), 2);
        assert_eq!(o.parallel_jobs(720, 32, 100), 4);
        assert_eq!(o.parallel_jobs(2160, 32, 100), 1);
        assert_eq!(o.parallel_jobs(480, 4, 100), 1);
        assert_eq!(VideoOptions { parallel: 3, ..o.clone() }.parallel_jobs(2160, 32, 100), 3);
        assert_eq!(Preset::Remux.options().parallel_jobs(2160, 32, 100), 4);
        // SVT-AV1 runs more at once; rounds are kept full: 6 files at up to 4 run 3 and 3; one file gets every thread.
        let av1 = Preset::Smallest.options();
        assert_eq!(av1.parallel_jobs(1080, 32, 100), 4);
        assert_eq!(av1.parallel_jobs(1080, 32, 6), 3);
        assert_eq!(av1.parallel_jobs(1080, 32, 1), 1);
        assert_eq!(o.parallel_jobs(720, 32, 5), 3);
        // An upright phone video is 1080p like a landscape one; a size limit lowers the class.
        assert_eq!(o.output_class(1080, 1920), 1080);
        assert_eq!(VideoOptions { max_width: 1280, max_height: 720, ..o.clone() }.output_class(3840, 2160), 720);
        assert_eq!(VideoOptions { max_width: 1920, max_height: 1080, ..o.clone() }.output_class(2160, 3840), 606);
    }

    #[test]
    fn extra_arguments_split_like_a_command_line() {
        assert_eq!(split_args(r#"-x265-params "aq-mode=3:psy-rd=2" -g 120"#), vec!["-x265-params", "aq-mode=3:psy-rd=2", "-g", "120"]);
        assert!(split_args("   ").is_empty());
    }
}
