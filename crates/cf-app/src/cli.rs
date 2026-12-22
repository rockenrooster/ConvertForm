//! `ConvertForm.exe convert ...`: the same engine as the window, from the command line (scripts, benchmarks).
//!
//! The saved settings are the starting point (`--defaults` ignores them); each option changes one setting.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use cf_core::audio::{AudioFormat, Channels, Normalize};
use cf_core::batch::Status;
use cf_core::image::{OutputFormat, Resize, Subsampling};
use cf_core::input::{self, Kind};
use cf_core::plan::{Existing, Layout};
use cf_core::settings::Settings;
use cf_core::util::{human_bytes, human_elapsed};
use cf_core::video::{Accel, Container, Preset, VideoCodec};
use cf_core::win::Priority;
use cf_core::{PRODUCT_NAME, VERSION, engine};

const HELP: &str = "\
ConvertForm VERSION: images, audio and video converted in batches.

  ConvertForm.exe convert <files or folders...> --out <folder> [options]
  ConvertForm.exe probe <file>          media facts as JSON
  ConvertForm.exe --self-check          checks the codecs and the updater's cryptography

Common:
  --out <folder>          where outputs go (or --layout beside)
  --layout keep|full|flat|beside        folder layout (default: keep dropped folders)
  --existing replace|skip|rename        an output that exists already
  --suffix <text>         added to output names
  --only-smaller          where the result is larger than the original, copy the original instead
  --only image|audio|video              convert only this kind
  --threads <n>           worker threads for images and audio (default: all)
  --priority low|below|normal
  --defaults              start from the defaults, not the saved settings
  --quiet

Images:
  --image-format jpg|webp|jxl|png|tiff|bmp|gif|ico
  --quality <1-100>       --webp-effort <0-6>   --png-level <0-9>   --jxl-effort <1-9>
  --fit <W>x<H>           --percent <p>         --long-edge <px>
  --subsampling auto|444|422|420    --progressive    --optimize
  --metadata all|color|none         --strip-gps

Audio:
  --audio-format mp3|aac|opus|ogg|flac|alac|wav|aiff|wma
  --mp3-vbr <0-9>         --bitrate <kbps>      --vorbis-q <-1..10>  --flac-level <0-12>
  --rate <hz>             --channels keep|mono|stereo     --bits <16|24|32>
  --normalize off|streaming|podcast|broadcast   --no-copy

Video:
  --preset balanced|compatible|smallest|gpu|fast1080|web|remux
  --codec h264|h265|av1|vp9|copy    --accel cpu|nvidia|amd|intel
  --container mp4|mkv|webm|mov      --crf <q>     --speed <0-6>    --max <W>x<H>
  --ten-bit | --eight-bit           (10-bit: H.265 and AV1; no banding, keeps HDR)
  --video-audio auto|copy|aac|opus|ac3|mp3|flac   --video-audio-bitrate <kbps>
  --size <MB>             each file at most this large (the picture is made smaller when the size needs it)
  --video-bitrate <kbps>  an average bitrate    --two-pass
  --encoder-params <k=v:k=v>        added to x264-params, x265-params or svtav1-params (CPU encoders)
  --rotate 90|180|270     clockwise   --flip   --sharpen off|light|medium|strong   --grayscale
  --start <time>          --end <time>          each file's range, as 1:30 or 90 (seconds)
  --jobs <n>              simultaneous encodes (default: from the cores)
";

fn fail(message: &str) -> i32 {
    eprintln!("{message}");
    2
}

fn value<'a>(args: &'a [String], i: &mut usize, name: &str) -> Result<&'a str, String> {
    *i += 1;
    args.get(*i).map(String::as_str).ok_or_else(|| format!("{name} needs a value"))
}

fn number<T: std::str::FromStr>(text: &str, name: &str) -> Result<T, String> {
    text.parse().map_err(|_| format!("{name}: '{text}' is not a number"))
}

fn size(text: &str, name: &str) -> Result<(u32, u32), String> {
    let (w, h) = text.split_once(['x', 'X']).ok_or_else(|| format!("{name}: use WIDTHxHEIGHT, e.g. 3840x2160"))?;
    Ok((number(w, name)?, number(h, name)?))
}

pub fn run(args: &[String]) -> i32 {
    match args.first().map(String::as_str) {
        Some("convert") => match convert(&args[1..]) {
            Ok(code) => code,
            Err(message) => fail(&message),
        },
        Some("probe") => match args.get(1) {
            Some(path) => match cf_native::av::probe_json(path) {
                Ok(json) => {
                    println!("{json}");
                    0
                }
                Err(e) => fail(&e),
            },
            None => fail("probe needs a file"),
        },
        Some("version" | "--version") => {
            println!("{PRODUCT_NAME} {VERSION} (FFmpeg {})", cf_native::av::version());
            0
        }
        _ => {
            println!("{}", HELP.replace("VERSION", VERSION));
            0
        }
    }
}

fn convert(args: &[String]) -> Result<i32, String> {
    let mut settings = if args.iter().any(|a| a == "--defaults") { Settings::default() } else { Settings::load() };
    let mut inputs: Vec<PathBuf> = Vec::new();
    let mut only: Option<Kind> = None;
    let mut quiet = false;
    let mut out: Option<PathBuf> = None;
    let mut layout: Option<Layout> = None;
    let mut existing: Option<Existing> = None;
    let mut suffix: Option<String> = None;
    let mut only_smaller = false;
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        let img = &mut settings.images.options;
        let aud = &mut settings.audio.options;
        match arg {
            "--defaults" => {}
            "--quiet" => quiet = true,
            "--out" => out = Some(PathBuf::from(value(args, &mut i, arg)?)),
            "--layout" => {
                layout = Some(match value(args, &mut i, arg)? {
                    "keep" => Layout::KeepFolders,
                    "full" => Layout::FullPath,
                    "flat" => Layout::Flat,
                    "beside" => Layout::BesideOriginal,
                    other => return Err(format!("--layout: unknown '{other}'")),
                })
            }
            "--existing" => {
                existing = Some(match value(args, &mut i, arg)? {
                    "replace" => Existing::Replace,
                    "skip" => Existing::Skip,
                    "rename" => Existing::Rename,
                    other => return Err(format!("--existing: unknown '{other}'")),
                })
            }
            "--only-smaller" => only_smaller = true,
            "--suffix" => suffix = Some(value(args, &mut i, arg)?.to_string()),
            "--only" => {
                only = Some(match value(args, &mut i, arg)? {
                    "image" | "images" => Kind::Image,
                    "audio" => Kind::Audio,
                    "video" | "videos" => Kind::Video,
                    other => return Err(format!("--only: unknown '{other}'")),
                })
            }
            "--threads" => settings.threads = number(value(args, &mut i, arg)?, arg)?,
            "--priority" => {
                settings.priority = match value(args, &mut i, arg)? {
                    "low" => Priority::Low,
                    "below" => Priority::BelowNormal,
                    "normal" => Priority::Normal,
                    other => return Err(format!("--priority: unknown '{other}'")),
                }
            }
            "--image-format" => {
                let name = value(args, &mut i, arg)?;
                img.format = OutputFormat::ALL
                    .into_iter()
                    .find(|f| f.extension() == name || (name == "jpeg" && *f == OutputFormat::Jpeg) || (name == "tif" && *f == OutputFormat::Tiff))
                    .ok_or_else(|| format!("--image-format: unknown '{name}'"))?;
            }
            "--quality" => img.quality = number::<u8>(value(args, &mut i, arg)?, arg)?.clamp(1, 100),
            "--webp-effort" => img.webp_effort = number::<u8>(value(args, &mut i, arg)?, arg)?.min(6),
            "--png-level" => img.png_compression = number::<u8>(value(args, &mut i, arg)?, arg)?.min(9),
            "--jxl-effort" => img.jxl_effort = number::<u8>(value(args, &mut i, arg)?, arg)?.clamp(1, 9),
            "--fit" => {
                let (w, h) = size(value(args, &mut i, arg)?, arg)?;
                img.resize = Resize::Fit;
                img.max_width = w;
                img.max_height = h;
            }
            "--percent" => {
                img.resize = Resize::Percent;
                img.percent = number(value(args, &mut i, arg)?, arg)?;
            }
            "--long-edge" => {
                img.resize = Resize::LongEdge;
                img.edge = number(value(args, &mut i, arg)?, arg)?;
            }
            "--subsampling" => {
                img.jpeg_subsampling = match value(args, &mut i, arg)? {
                    "auto" => Subsampling::Auto,
                    "444" => Subsampling::S444,
                    "422" => Subsampling::S422,
                    "420" => Subsampling::S420,
                    other => return Err(format!("--subsampling: unknown '{other}'")),
                }
            }
            "--progressive" => img.jpeg_progressive = true,
            "--optimize" => img.jpeg_optimize = true,
            "--metadata" => {
                img.metadata = match value(args, &mut i, arg)? {
                    "all" => cf_core::image::Metadata::KeepAll,
                    "color" => cf_core::image::Metadata::ColorOnly,
                    "none" => cf_core::image::Metadata::StripAll,
                    other => return Err(format!("--metadata: unknown '{other}'")),
                }
            }
            "--strip-gps" => img.strip_gps = true,
            "--audio-format" => {
                let name = value(args, &mut i, arg)?;
                aud.format = match name {
                    "mp3" => AudioFormat::Mp3,
                    "aac" | "m4a" => AudioFormat::Aac,
                    "opus" => AudioFormat::Opus,
                    "ogg" | "vorbis" => AudioFormat::Vorbis,
                    "flac" => AudioFormat::Flac,
                    "alac" => AudioFormat::Alac,
                    "wav" => AudioFormat::Wav,
                    "aiff" => AudioFormat::Aiff,
                    "wma" => AudioFormat::Wma,
                    other => return Err(format!("--audio-format: unknown '{other}'")),
                };
            }
            "--mp3-vbr" => {
                aud.mp3_vbr = true;
                aud.mp3_quality = number::<u8>(value(args, &mut i, arg)?, arg)?.min(9);
            }
            "--bitrate" => {
                aud.bitrate = number(value(args, &mut i, arg)?, arg)?;
                aud.mp3_vbr = false;
            }
            "--vorbis-q" => aud.vorbis_quality = number(value(args, &mut i, arg)?, arg)?,
            "--flac-level" => {
                // Asking for a level on the command line chooses it (Settings' switch in the window).
                aud.flac_level = number::<u8>(value(args, &mut i, arg)?, arg)?.min(12);
                aud.flac_custom_level = true;
                if aud.flac_level > cf_core::audio::DEFAULT_FLAC_LEVEL {
                    eprintln!("Note: FLAC levels above 5 can make files some car stereos and other hardware players cannot play.");
                }
            }
            "--rate" => aud.sample_rate = number(value(args, &mut i, arg)?, arg)?,
            "--bits" => aud.bit_depth = number(value(args, &mut i, arg)?, arg)?,
            "--channels" => {
                aud.channels = match value(args, &mut i, arg)? {
                    "keep" => Channels::Keep,
                    "mono" => Channels::Mono,
                    "stereo" => Channels::Stereo,
                    other => return Err(format!("--channels: unknown '{other}'")),
                }
            }
            "--normalize" => {
                aud.normalize = match value(args, &mut i, arg)? {
                    "off" => Normalize::Off,
                    "streaming" => Normalize::Streaming,
                    "podcast" => Normalize::Podcast,
                    "broadcast" => Normalize::Broadcast,
                    other => return Err(format!("--normalize: unknown '{other}'")),
                }
            }
            "--no-copy" => aud.smart_copy = false,
            "--preset" => {
                let preset = match value(args, &mut i, arg)? {
                    "balanced" => Preset::Balanced,
                    "compatible" => Preset::Compatible,
                    "smallest" => Preset::Smallest,
                    "gpu" => Preset::GpuFast,
                    "fast1080" => Preset::Fast1080,
                    "web" => Preset::Web,
                    "remux" => Preset::Remux,
                    other => return Err(format!("--preset: unknown '{other}'")),
                };
                settings.video.preset = preset;
                settings.video.options = preset.options();
            }
            "--codec" => {
                settings.video.options.codec = match value(args, &mut i, arg)? {
                    "h264" => VideoCodec::H264,
                    "h265" | "hevc" => VideoCodec::H265,
                    "av1" => VideoCodec::Av1,
                    "vp9" => VideoCodec::Vp9,
                    "copy" => VideoCodec::Copy,
                    other => return Err(format!("--codec: unknown '{other}'")),
                };
                let (_, _, q) = settings.video.options.codec.quality_range(settings.video.options.accel);
                settings.video.options.quality = q;
            }
            "--accel" => {
                settings.video.options.accel = match value(args, &mut i, arg)? {
                    "cpu" => Accel::Cpu,
                    "nvidia" => Accel::Nvidia,
                    "amd" => Accel::Amd,
                    "intel" => Accel::Intel,
                    other => return Err(format!("--accel: unknown '{other}'")),
                }
            }
            "--container" => {
                settings.video.options.container = match value(args, &mut i, arg)? {
                    "mp4" => Container::Mp4,
                    "mkv" => Container::Mkv,
                    "webm" => Container::Webm,
                    "mov" => Container::Mov,
                    other => return Err(format!("--container: unknown '{other}'")),
                }
            }
            "--crf" => settings.video.options.quality = number(value(args, &mut i, arg)?, arg)?,
            "--size" => {
                settings.video.options.rate_control = cf_core::video::RateControl::Size;
                settings.video.options.target_mb = number(value(args, &mut i, arg)?, arg)?;
            }
            "--video-bitrate" => {
                settings.video.options.rate_control = cf_core::video::RateControl::Bitrate;
                settings.video.options.bitrate_kbps = number(value(args, &mut i, arg)?, arg)?;
            }
            "--two-pass" => settings.video.options.two_pass = true,
            "--speed" => settings.video.options.speed = number::<u8>(value(args, &mut i, arg)?, arg)?.min(6),
            "--max" => {
                let (w, h) = size(value(args, &mut i, arg)?, arg)?;
                settings.video.options.max_width = w;
                settings.video.options.max_height = h;
            }
            "--jobs" => settings.video.options.parallel = number(value(args, &mut i, arg)?, arg)?,
            "--video-audio" => {
                use cf_core::video::AudioCodecChoice as A;
                settings.video.options.audio_codec = match value(args, &mut i, arg)?.to_ascii_lowercase().as_str() {
                    "auto" => A::Auto,
                    "copy" => A::Copy,
                    "aac" => A::Aac,
                    "opus" => A::Opus,
                    "ac3" => A::Ac3,
                    "mp3" => A::Mp3,
                    "flac" => A::Flac,
                    other => return Err(format!("--video-audio: unknown '{other}'")),
                };
            }
            "--video-audio-bitrate" => settings.video.options.audio_bitrate = number(value(args, &mut i, arg)?, arg)?,
            "--encoder-params" => settings.video.options.encoder_params = value(args, &mut i, arg)?.to_string(),
            "--rotate" => {
                use cf_core::video::Rotate;
                settings.video.options.rotate = match value(args, &mut i, arg)? {
                    "0" => Rotate::None,
                    "90" => Rotate::Right,
                    "180" => Rotate::Half,
                    "270" | "-90" => Rotate::Left,
                    other => return Err(format!("--rotate: use 90, 180 or 270, not '{other}'")),
                }
            }
            "--flip" => settings.video.options.flip = true,
            "--sharpen" => {
                use cf_core::video::Sharpen;
                settings.video.options.sharpen = match value(args, &mut i, arg)? {
                    "off" => Sharpen::Off,
                    "light" => Sharpen::Light,
                    "medium" => Sharpen::Medium,
                    "strong" => Sharpen::Strong,
                    other => return Err(format!("--sharpen: unknown '{other}'")),
                }
            }
            "--grayscale" => settings.video.options.grayscale = true,
            "--start" | "--end" => {
                let text = value(args, &mut i, arg)?;
                let seconds = cf_core::util::parse_time(text).ok_or_else(|| format!("{arg}: '{text}' is not a time (1:30, or 90 seconds)"))?;
                if arg == "--start" {
                    settings.video.options.start = seconds;
                } else {
                    settings.video.options.end = seconds;
                }
            }
            "--ten-bit" => settings.video.options.ten_bit = true,
            "--eight-bit" => settings.video.options.ten_bit = false,
            flag if flag.starts_with("--") => return Err(format!("Unknown option {flag} (see ConvertForm.exe --help)")),
            path => inputs.push(PathBuf::from(path)),
        }
        i += 1;
    }
    if inputs.is_empty() {
        return Err("Nothing to convert: give files or folders.".into());
    }
    for kind in Kind::ALL {
        let destination = settings.destination_mut(kind);
        if let Some(out) = &out {
            destination.folder = out.clone();
        }
        if let Some(layout) = layout {
            destination.layout = layout;
        }
        if let Some(existing) = existing {
            destination.existing = existing;
        }
        destination.only_smaller |= only_smaller;
        if let Some(suffix) = &suffix {
            destination.name_suffix = suffix.clone();
        }
    }

    let cancel = AtomicBool::new(false);
    let accept = |k: Kind| only.is_none_or(|o| o == k);
    let files = input::collect(&inputs, &accept, &cancel);
    if files.is_empty() {
        return Err("No images, audio or video found in what was given.".into());
    }
    let mut code = 0;
    for kind in Kind::ALL {
        let mine: Vec<_> = files.iter().filter(|f| f.kind == kind).cloned().collect();
        if mine.is_empty() {
            continue;
        }
        let shared = engine::prepare(kind, &mine, &settings).map_err(|e| e.message)?;
        if !quiet {
            println!("{}: {} {}", kind.label(), mine.len(), kind.noun(mine.len()));
        }
        let started = Instant::now();
        // The runner wakes this thread the moment the batch ends (no polling delay in the timing).
        let done = std::sync::Arc::new(AtomicBool::new(false));
        let runner = {
            let (shared, settings, done) = (shared.clone(), settings.clone(), done.clone());
            let main = std::thread::current();
            std::thread::spawn(move || {
                engine::run(kind, &shared, &settings);
                done.store(true, Ordering::Release);
                main.unpark();
            })
        };
        let mut last = Instant::now();
        while !done.load(Ordering::Acquire) {
            std::thread::park_timeout(Duration::from_millis(250));
            if !quiet && !done.load(Ordering::Acquire) && last.elapsed() >= Duration::from_secs(1) {
                last = Instant::now();
                print!("\r  {:5.1}%  {}/{}   ", shared.progress() * 100.0, shared.finished_count(), shared.total());
                use std::io::Write;
                let _ = std::io::stdout().flush();
            }
        }
        let _ = runner.join();
        let seconds = started.elapsed().as_secs_f64().max(1e-6);
        let done = shared.done.load(Ordering::Relaxed);
        let failed = shared.failed.load(Ordering::Relaxed);
        let skipped = shared.skipped.load(Ordering::Relaxed);
        let before = shared.input_bytes_done.load(Ordering::Relaxed);
        let after = shared.output_bytes_done.load(Ordering::Relaxed);
        if !quiet {
            print!("\r");
        }
        println!(
            "{}: {done} converted, {skipped} skipped, {failed} failed in {} ({:.2} files/s, {:.1} MB/s); {} -> {}",
            kind.label(),
            human_elapsed(started.elapsed()),
            mine.len() as f64 / seconds,
            shared.input_bytes_finished.load(Ordering::Relaxed) as f64 / 1_048_576.0 / seconds,
            human_bytes(before),
            human_bytes(after),
        );
        for (index, message) in shared.messages() {
            if shared.status(index) == Status::Failed || !quiet {
                println!("  {}: {message}", shared.jobs[index].input.path.display());
            }
        }
        if failed > 0 {
            code = 1;
        }
    }
    Ok(code)
}
