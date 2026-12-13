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
    for encoder in ["libx264", "libx265", "libsvtav1", "libvpx-vp9", "aac", "libopus", "libmp3lame", "libvorbis", "flac", "alac", "pcm_s24le", "wmav2", "ac3"] {
        check(cf_native::av::has_encoder(encoder), &format!("encoder {encoder}"));
    }
    for muxer in ["mp4", "matroska", "webm", "mov", "mp3", "ipod", "ogg", "opus", "flac", "wav", "aiff", "asf"] {
        check(cf_native::av::has_muxer(muxer), &format!("muxer {muxer}"));
    }
    // Every image encoder, and back through the decoders.
    let pixels: Vec<u8> = (0..64 * 48).flat_map(|i| [(i % 256) as u8, (i * 3 % 256) as u8, 128, 255]).collect();
    let raster = cf_core::image::Raster::new(64, 48, 4, pixels).unwrap_or_else(|_| unreachable!());
    let png = png_bytes(&raster);
    for format in cf_core::image::OutputFormat::ALL {
        let options = cf_core::image::ImageOptions { format, ..Default::default() };
        let result = cf_core::image::convert(&png, "png", &options, 2).and_then(|converted| {
            let back = cf_core::image::ImageOptions { format: cf_core::image::OutputFormat::Png, ..Default::default() };
            cf_core::image::convert(&converted.bytes, format.extension(), &back, 2)
        });
        let ok = match result {
            Ok(c) => format == cf_core::image::OutputFormat::Ico || (c.width, c.height) == (64, 48),
            Err(_) => false,
        };
        check(ok, &format!("image round trip through {}", format.label()));
    }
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
