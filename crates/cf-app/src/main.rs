//! ConvertForm.exe: the window, the command line (`convert`, `probe`), the self-check, and, started with
//! CONVERTFORM_FFMPEG=1, the ffmpeg program itself (the video worker).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

// Printing never panics here: output piped into a reader that stops early (`| Select-Object -First 5`) closes the
// pipe, and std's macros would then panic and end a batch half-way. These shadow them in every module below.
macro_rules! println {
    ($($t:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stdout(), $($t)*);
    }};
}
macro_rules! print {
    ($($t:tt)*) => {{
        use std::io::Write as _;
        let _ = write!(std::io::stdout(), $($t)*);
    }};
}
macro_rules! eprintln {
    ($($t:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr(), $($t)*);
    }};
}

mod app;
mod cli;
mod list;
mod panels;
mod tab;
mod theme;

use std::sync::Arc;

use eframe::egui;

use cf_core::{PRODUCT_ID, PRODUCT_NAME, VERSION, win};

fn main() {
    win::no_dlls_from_the_current_folder();
    // The video worker: this exe as the ffmpeg program, nothing else.
    if std::env::var_os(cf_core::video::WORKER_ENV).is_some_and(|v| v == "1") {
        let args: Vec<String> = std::env::args().collect();
        std::process::exit(cf_native::av::ffmpeg_main(&args));
    }
    cf_core::log::install_panic_hook();
    cf_native::av::quiet();
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--self-check") => {
            win::attach_parent_console();
            std::process::exit(self_check());
        }
        Some("convert" | "probe" | "version" | "--version" | "help" | "--help" | "-h" | "/?") => {
            win::attach_parent_console();
            std::process::exit(cli::run(&args));
        }
        _ => {}
    }
    gui(args);
}

fn gui(args: Vec<String>) {
    let instance = match cf_core::dev_instance() {
        Some(dev) => format!("{PRODUCT_ID}-dev-{dev}"),
        None => PRODUCT_ID.to_string(),
    };
    let paths: Vec<std::path::PathBuf> = args.into_iter().filter(|a| !a.starts_with("--")).map(Into::into).collect();
    if !win::single_instance(&instance) {
        // Already open (Send to, a double-click): the open window takes the files and comes to the front.
        if !paths.is_empty() && !win::send_to_running(&instance, &paths) {
            cf_core::log::write("files could not be handed to the open window");
        }
        return;
    }
    cf_core::log::write(&format!("{PRODUCT_NAME} {VERSION} started"));
    let title = match cf_core::dev_instance() {
        Some(dev) => format!("{PRODUCT_NAME} (dev: {dev})"),
        None => PRODUCT_NAME.to_string(),
    };
    win::put_window_thread_first();
    let icon = egui::IconData { rgba: include_bytes!("../assets/icon_48.rgba").to_vec(), width: 48, height: 48 };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(title)
            .with_app_id(instance.clone())
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([980.0, 600.0])
            .with_icon(Arc::new(icon))
            .with_drag_and_drop(true),
        persist_window: true,
        centered: true,
        ..Default::default()
    };
    let result = eframe::run_native(
        &instance.clone(),
        options,
        Box::new(move |cc| {
            let mut app = app::App::new(cc);
            app.listen_for_paths(&instance, &cc.egui_ctx);
            if !paths.is_empty() {
                app.open_paths(paths);
            }
            Ok(Box::new(app))
        }),
    );
    if let Err(error) = result {
        cf_core::log::write(&format!("the window could not open: {error}"));
        win::message_box(PRODUCT_NAME, &format!("{PRODUCT_NAME} could not open its window:\n\n{error}"));
    }
}

/// Checks this build on this machine: the updater's cryptography, the codecs, a round trip through each image
/// encoder, and the ffmpeg worker. Exit code 0 when all pass (build.ps1 runs it).
fn self_check() -> i32 {
    let mut failures = Vec::new();
    let mut check = |ok: bool, what: &str| {
        println!("{} {what}", if ok { "ok  " } else { "FAIL" });
        if !ok {
            failures.push(what.to_string());
        }
    };
    check(cf_core::update::crypto::self_test(), "update signatures (CNG RSA/SHA-256)");
    check(cf_core::update::Version::parse(VERSION).is_some(), "version");
    for encoder in ["libx264", "libx265", "libsvtav1", "libvpx-vp9", "aac", "libopus", "libmp3lame", "libvorbis", "flac", "alac", "pcm_s24le", "wmav2", "ac3", "mov_text", "webvtt", "srt", "ass"] {
        check(cf_native::av::has_encoder(encoder), &format!("encoder {encoder}"));
    }
    for muxer in ["mp4", "matroska", "webm", "mov", "mp3", "ipod", "ogg", "opus", "flac", "wav", "aiff", "asf"] {
        check(cf_native::av::has_muxer(muxer), &format!("muxer {muxer}"));
    }
    // Every image encoder, and back through the decoders. The pixels are compared: a codec library that was damaged on its
    // way into the build still made files of the right size, with the wrong colors.
    let picture = check_picture();
    let png = png_bytes(&picture);
    let as_png = |bytes: &[u8], extension: &str| {
        let options = cf_core::image::ImageOptions { format: cf_core::image::OutputFormat::Png, ..Default::default() };
        cf_core::image::convert(bytes, extension, &options, 2).ok().and_then(|c| difference(&c.bytes, &picture))
    };
    for format in cf_core::image::OutputFormat::ALL {
        use cf_core::image::OutputFormat as F;
        let options = cf_core::image::ImageOptions { format, ..Default::default() };
        let ok = cf_core::image::convert(&png, "png", &options, 2).is_ok_and(|converted| match format {
            // Squares of several sizes: read back, not compared.
            F::Ico => cf_core::image::convert(&converted.bytes, "ico", &Default::default(), 2).is_ok(),
            F::Jpeg | F::Webp | F::Jxl => as_png(&converted.bytes, format.extension()).is_some_and(|d| d < 3.0),
            _ => as_png(&converted.bytes, format.extension()) == Some(0.0),
        });
        check(ok, &format!("image round trip through {}", format.label()));
    }
    let small = cf_core::image::ImageOptions { format: cf_core::image::OutputFormat::Bmp, resize: cf_core::image::Resize::LongEdge, edge: 640, ..Default::default() };
    let heic = cf_core::image::convert(cf_core::image::CHECK_HEIC, "heic", &small, 2);
    check(heic.is_ok_and(|c| as_png(&c.bytes, "bmp").is_some_and(|d| d < 2.0)), "HEIC photos");
    // The ffmpeg worker answers.
    let worker = cf_core::video::worker_command(&["-hide_banner".into(), "-version".into()], win::Priority::Normal).output();
    check(worker.as_ref().is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).contains("ffmpeg version")), "ffmpeg worker");
    if failures.is_empty() {
        println!("all checks passed");
        0
    } else {
        println!("{} check(s) failed", failures.len());
        1
    }
}

/// Red, green, blue and a gray ramp of 64 steps, 320x240 each: what cf_core::image::CHECK_HEIC was made from.
fn check_picture() -> cf_core::image::Raster {
    let pixels = (0..640u32 * 480)
        .flat_map(|i| {
            let (x, y) = (i % 640, i / 640);
            let [r, g, b] = match (x / 320, y / 240) {
                (0, 0) => [200, 40, 40],
                (1, 0) => [40, 170, 60],
                (0, _) => [50, 70, 210],
                _ => [((x - 320) / 5 * 4) as u8; 3],
            };
            [r, g, b, 255]
        })
        .collect();
    cf_core::image::Raster::new(640, 480, 4, pixels).unwrap_or_else(|_| unreachable!())
}

/// How far a PNG's colors are from the picture's on average, in steps of 255; None when it cannot be compared.
fn difference(png: &[u8], picture: &cf_core::image::Raster) -> Option<f64> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(png));
    decoder.set_transformations(png::Transformations::EXPAND);
    let mut reader = decoder.read_info().ok()?;
    let mut pixels = vec![0; reader.output_buffer_size()?];
    let frame = reader.next_frame(&mut pixels).ok()?;
    let channels = frame.color_type.samples();
    if (frame.width, frame.height) != (picture.width, picture.height) || channels < 3 {
        return None;
    }
    let off: u64 = pixels.chunks_exact(channels).zip(picture.data.chunks_exact(4)).flat_map(|(a, b)| (0..3).map(|c| a[c].abs_diff(b[c]) as u64)).sum();
    Some(off as f64 / (picture.width * picture.height * 3) as f64)
}

/// A PNG of the raster (the self-check's starting picture).
fn png_bytes(raster: &cf_core::image::Raster) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, raster.width, raster.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    if let Ok(mut writer) = encoder.write_header() {
        let _ = writer.write_image_data(&raster.data);
    }
    out
}
