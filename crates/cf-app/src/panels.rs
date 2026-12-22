//! The settings column of each tab: quick presets, the main choices, and everything else under "Advanced", each group
//! in a card with its controls filling one width. Every control writes straight into the settings, which are saved as
//! they change.

use eframe::egui::{self, RichText};

use cf_core::audio::{AudioFormat, AudioOptions, Channels, Normalize};
use cf_core::image::{Filter, ImageOptions, Metadata, OutputFormat, Resize, Subsampling, TiffCompression};
use cf_core::input::Kind;
use cf_core::plan::{Existing, Layout};
use cf_core::settings::{Destination, Settings};
use cf_core::util;
use cf_core::video::{
    self, Accel, AudioCodecChoice, AudioTracks, Container, Crop, Deinterlace, Denoise, FrameRate, Mixdown, Preset, RateControl, Rotate, Sharpen, Subtitles, VideoCodec,
    VideoOptions,
};

use crate::theme;

/// Labels on the left, controls filling the rest of the card.
fn grid(ui: &mut egui::Ui, id: &str, add: impl FnOnce(&mut egui::Ui)) {
    egui::Grid::new(id).num_columns(2).spacing([12.0, 8.0]).min_col_width(104.0).show(ui, add);
}

fn label(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).color(theme::QUIET));
}

fn combo<T: PartialEq + Copy>(ui: &mut egui::Ui, id: &str, value: &mut T, items: &[(T, String)]) -> bool {
    let current = items.iter().find(|(v, _)| v == value).map(|(_, l)| l.clone()).unwrap_or_default();
    let mut changed = false;
    egui::ComboBox::from_id_salt(id).selected_text(current).width(ui.available_width()).truncate().show_ui(ui, |ui| {
        for (v, l) in items {
            changed |= ui.selectable_value(value, *v, l).changed();
        }
    });
    changed
}

/// A slider filling the row, its value in a box of the same width on every row (so the right edges line up).
pub fn slider(ui: &mut egui::Ui, slider: egui::Slider) -> egui::Response {
    const VALUE: f32 = 80.0;
    ui.scope(|ui| {
        let width = ui.available_width();
        let spacing = ui.spacing_mut();
        spacing.slider_width = (width - VALUE - spacing.item_spacing.x).max(60.0);
        spacing.interact_size.x = VALUE;
        spacing.button_padding.x = 6.0;
        ui.add(slider)
    })
    .inner
}

/// A text box filling the row.
fn text_box(ui: &mut egui::Ui, text: &mut String, hint: &str) -> egui::Response {
    ui.add(egui::TextEdit::singleline(text).hint_text(hint).desired_width(ui.available_width()))
}

/// The open/closed arrow of the "Advanced" bar: points right when closed, down when open.
fn chevron(ui: &mut egui::Ui, openness: f32, response: &egui::Response) {
    let color = ui.style().interact(response).fg_stroke.color;
    let turn = egui::emath::Rot2::from_angle(openness * std::f32::consts::FRAC_PI_2);
    let c = response.rect.center();
    let points = [egui::vec2(-2.0, -4.0), egui::vec2(2.0, 0.0), egui::vec2(-2.0, 4.0)].map(|p| c + turn * p).to_vec();
    ui.painter().line(points, egui::Stroke::new(1.8, color));
}

/// The "Advanced" bar of a tab and, when open, its card. Screen readers and UI Automation can open and close it too
/// (egui's header shows whether it is open but ignores their requests).
fn advanced(ui: &mut egui::Ui, id: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.add_space(10.0);
    let header = ui
        .scope(|ui| {
            ui.visuals_mut().collapsing_header_frame = true; // the bar fills the column, with clear hover and pressed states
            egui::CollapsingHeader::new(RichText::new("Advanced").font(theme::semibold(13.5)))
                .id_salt(id)
                .icon(chevron)
                .show_unindented(ui, |ui| {
                    ui.add_space(4.0);
                    theme::card(ui, add);
                })
                .header_response
        })
        .inner;
    let open = ui.input(|i| {
        let asks = |action| i.has_accesskit_action_request(header.id, action);
        if asks(egui::accesskit::Action::Expand) {
            Some(true)
        } else if asks(egui::accesskit::Action::Collapse) {
            Some(false)
        } else {
            None
        }
    });
    if let Some(open) = open {
        let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), header.id, false);
        state.set_open(open);
        state.store(ui.ctx());
        ui.ctx().request_repaint();
    }
}

/// A position in a video, typed as 1:30 or 90 (seconds); 0 shows as `zero`.
fn time_value<'a>(value: &'a mut f64, zero: &'static str) -> egui::DragValue<'a> {
    egui::DragValue::new(value)
        .range(0.0..=86_400.0)
        .speed(1.0)
        .custom_formatter(move |v, _| if v <= 0.0 { zero.to_string() } else { util::clock(v) })
        .custom_parser(move |text| if text.trim().is_empty() || text.trim().eq_ignore_ascii_case(zero) { Some(0.0) } else { util::parse_time(text) })
}

/// A row of preset pills; returns the one clicked.
fn pills<T: Copy>(ui: &mut egui::Ui, items: &[(T, &str, &str)], accent: egui::Color32) -> Option<T> {
    let mut picked = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
        for (value, text, tip) in items {
            let button = egui::Button::new(RichText::new(*text).size(theme::SMALL)).corner_radius(12).stroke(egui::Stroke::new(1.0, accent.gamma_multiply(0.6)));
            if ui.add(button).on_hover_text(*tip).clicked() {
                picked = Some(*value);
            }
        }
    });
    picked
}

// ------------------------------------------------------------------------------------------------------------ images

#[derive(Clone, Copy)]
enum ImagePreset {
    Web,
    Share,
    Lossless,
    Archive,
    Icons,
}

pub fn images(ui: &mut egui::Ui, o: &mut ImageOptions) -> bool {
    let before = o.clone();
    let accent = theme::accent(Kind::Image);
    theme::section(ui, "Quick choices");
    let presets = [
        (ImagePreset::Web, "Web · WebP 4K", "WebP quality 85, at most 3840x2160 (Resizer3's Optimized Settings)"),
        (ImagePreset::Share, "Share · JPEG 2048", "JPEG quality 85, longest side 2048 px: email and messaging"),
        (ImagePreset::Lossless, "Lossless · PNG", "PNG: every pixel kept"),
        (ImagePreset::Archive, "Archive · JPEG XL", "JPEG XL quality 90; JPEGs re-packed without loss"),
        (ImagePreset::Icons, "Icons · ICO", "Windows icons, 16 to 256 pixels"),
    ];
    if let Some(preset) = theme::card(ui, |ui| pills(ui, &presets, accent)) {
        match preset {
            ImagePreset::Web => {
                o.format = OutputFormat::Webp;
                o.quality = 85;
                o.resize = Resize::Fit;
                o.max_width = 3840;
                o.max_height = 2160;
            }
            ImagePreset::Share => {
                o.format = OutputFormat::Jpeg;
                o.quality = 85;
                o.resize = Resize::LongEdge;
                o.edge = 2048;
            }
            ImagePreset::Lossless => {
                o.format = OutputFormat::Png;
                o.resize = Resize::Keep;
            }
            ImagePreset::Archive => {
                o.format = OutputFormat::Jxl;
                o.quality = 90;
                o.jxl_lossless_jpeg = true;
                o.resize = Resize::Keep;
            }
            ImagePreset::Icons => {
                o.format = OutputFormat::Ico;
                o.ico_all_sizes = true;
            }
        }
    }
    theme::section(ui, "Output");
    theme::card(ui, |ui| grid(ui, "image-main", |ui| {
        label(ui, "Format");
        let items: Vec<(OutputFormat, String)> = OutputFormat::ALL.iter().map(|f| (*f, f.label().to_string())).collect();
        combo(ui, "image-format", &mut o.format, &items);
        ui.end_row();
        ui.label("");
        theme::hint(ui, o.format.hint());
        ui.end_row();
        if o.format.has_quality() {
            label(ui, "Quality");
            slider(ui, egui::Slider::new(&mut o.quality, 1..=100));
            ui.end_row();
            if o.format == OutputFormat::Webp && o.quality >= 100 {
                ui.label("");
                theme::hint(ui, "100 is lossless WebP.");
                ui.end_row();
            }
            if o.format == OutputFormat::Jxl && o.quality >= 100 {
                ui.label("");
                theme::hint(ui, "100 is lossless JPEG XL.");
                ui.end_row();
            }
        }
        match o.format {
            OutputFormat::Webp => {
                label(ui, "Effort");
                slider(ui, egui::Slider::new(&mut o.webp_effort, 0..=6)).on_hover_text("Higher: smaller files, slower.");
                ui.end_row();
                ui.label("");
                theme::hint(ui, "2: nearly 3 times as fast as 4, files 4% larger. 6: 3% smaller, a quarter slower.");
                ui.end_row();
            }
            OutputFormat::Png => {
                label(ui, "Compression");
                slider(ui, egui::Slider::new(&mut o.png_compression, 0..=9)).on_hover_text("Only size and speed change, never the pixels.");
                ui.end_row();
            }
            OutputFormat::Jxl => {
                label(ui, "Effort");
                slider(ui, egui::Slider::new(&mut o.jxl_effort, 1..=9)).on_hover_text("Higher: smaller files, slower.");
                ui.end_row();
            }
            _ => {}
        }
        label(ui, "Size");
        let items: Vec<(Resize, String)> = Resize::ALL.iter().map(|r| (*r, r.label().to_string())).collect();
        combo(ui, "image-resize", &mut o.resize, &items);
        ui.end_row();
        match o.resize {
            Resize::Keep => {}
            Resize::Percent => {
                ui.label("");
                slider(ui, egui::Slider::new(&mut o.percent, 1.0..=400.0).suffix(" %").max_decimals(0));
                ui.end_row();
            }
            Resize::Fit => {
                ui.label("");
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(&mut o.max_width).range(1..=65_535).suffix(" px"));
                    ui.label("×");
                    ui.add(egui::DragValue::new(&mut o.max_height).range(1..=65_535).suffix(" px"));
                });
                ui.end_row();
                ui.label("");
                let mut size = (o.max_width, o.max_height);
                if theme::segmented(ui, &mut size, &[((3840, 2160), "4K"), ((2560, 1440), "1440p"), ((1920, 1080), "1080p"), ((1280, 720), "720p")]) {
                    (o.max_width, o.max_height) = size;
                }
                ui.end_row();
            }
            Resize::LongEdge | Resize::Width | Resize::Height => {
                ui.label("");
                ui.add(egui::DragValue::new(&mut o.edge).range(1..=65_535).suffix(" px"));
                ui.end_row();
            }
        }
        if !matches!(o.resize, Resize::Keep | Resize::Percent) {
            ui.label("");
            ui.checkbox(&mut o.upscale, "Enlarge smaller pictures too");
            ui.end_row();
        }
    }));

    advanced(ui, "image-advanced", |ui| {
        grid(ui, "image-advanced-grid", |ui| {
            match o.format {
                OutputFormat::Jpeg => {
                    label(ui, "Chroma");
                    let items: Vec<(Subsampling, String)> = Subsampling::ALL.iter().map(|s| (*s, s.label().to_string())).collect();
                    combo(ui, "jpeg-sub", &mut o.jpeg_subsampling, &items);
                    ui.end_row();
                    ui.label("");
                    ui.checkbox(&mut o.jpeg_progressive, "Progressive (loads blurry-to-sharp)");
                    ui.end_row();
                    ui.label("");
                    ui.checkbox(&mut o.jpeg_optimize, "Optimize coding (a few % smaller)");
                    ui.end_row();
                }
                OutputFormat::Webp => {
                    ui.label("");
                    ui.checkbox(&mut o.webp_lossless, "Lossless");
                    ui.end_row();
                    ui.label("");
                    ui.checkbox(&mut o.webp_sharp_yuv, "Sharp color edges (slower)");
                    ui.end_row();
                }
                OutputFormat::Jxl => {
                    ui.label("");
                    ui.checkbox(&mut o.jxl_lossless_jpeg, "Re-pack JPEGs losslessly when the size is kept");
                    ui.end_row();
                }
                OutputFormat::Tiff => {
                    label(ui, "Compression");
                    let items: Vec<(TiffCompression, String)> = TiffCompression::ALL.iter().map(|c| (*c, c.label().to_string())).collect();
                    combo(ui, "tiff-comp", &mut o.tiff_compression, &items);
                    ui.end_row();
                }
                OutputFormat::Ico => {
                    ui.label("");
                    ui.checkbox(&mut o.ico_all_sizes, "Every size (16 to 256 px)");
                    ui.end_row();
                }
                _ => {}
            }
            label(ui, "Resampling");
            let items: Vec<(Filter, String)> = Filter::ALL.iter().map(|f| (*f, f.label().to_string())).collect();
            combo(ui, "image-filter", &mut o.filter, &items);
            ui.end_row();
            label(ui, "Metadata");
            let items: Vec<(Metadata, String)> = Metadata::ALL.iter().map(|m| (*m, m.label().to_string())).collect();
            combo(ui, "image-meta", &mut o.metadata, &items);
            ui.end_row();
            if o.metadata == Metadata::KeepAll {
                ui.label("");
                ui.checkbox(&mut o.strip_gps, "Remove location (GPS)");
                ui.end_row();
            }
            if matches!(o.format, OutputFormat::Jpeg | OutputFormat::Bmp) {
                label(ui, "Background");
                ui.horizontal(|ui| {
                    ui.color_edit_button_srgb(&mut o.background);
                    theme::hint(ui, "for transparent areas");
                });
                ui.end_row();
            }
        });
    });
    *o != before
}

// ------------------------------------------------------------------------------------------------------------- audio

#[derive(Clone, Copy)]
enum AudioPreset {
    Mp3V0,
    Mp3_320,
    Aac,
    Opus,
    Flac,
    Podcast,
}

pub fn audio(ui: &mut egui::Ui, o: &mut AudioOptions) -> bool {
    let before = o.clone();
    let accent = theme::accent(Kind::Audio);
    theme::section(ui, "Quick choices");
    let presets = [
        (AudioPreset::Mp3V0, "MP3 V0", "MP3 variable bitrate, best quality (about 245 kbps)"),
        (AudioPreset::Mp3_320, "MP3 320", "MP3 constant 320 kbps"),
        (AudioPreset::Aac, "AAC 256", "AAC 256 kbps in .m4a, for Apple devices"),
        (AudioPreset::Opus, "Opus 160", "Opus 160 kbps: the most efficient"),
        (AudioPreset::Flac, "FLAC", "Lossless"),
        (AudioPreset::Podcast, "Podcast", "MP3 128 kbps mono, loudness -16 LUFS"),
    ];
    if let Some(preset) = theme::card(ui, |ui| pills(ui, &presets, accent)) {
        let keep = (o.keep_tags, o.keep_cover, o.smart_copy, o.soxr);
        *o = AudioOptions::default();
        (o.keep_tags, o.keep_cover, o.smart_copy, o.soxr) = keep;
        match preset {
            AudioPreset::Mp3V0 => {}
            AudioPreset::Mp3_320 => {
                o.mp3_vbr = false;
                o.bitrate = 320;
            }
            AudioPreset::Aac => {
                o.format = AudioFormat::Aac;
                o.bitrate = 256;
            }
            AudioPreset::Opus => {
                o.format = AudioFormat::Opus;
                o.bitrate = 160;
            }
            AudioPreset::Flac => o.format = AudioFormat::Flac,
            AudioPreset::Podcast => {
                o.mp3_vbr = false;
                o.bitrate = 128;
                o.channels = Channels::Mono;
                o.normalize = Normalize::Podcast;
            }
        }
    }
    theme::section(ui, "Output");
    theme::card(ui, |ui| grid(ui, "audio-main", |ui| {
        label(ui, "Format");
        let items: Vec<(AudioFormat, String)> = AudioFormat::ALL.iter().map(|f| (*f, f.label().to_string())).collect();
        combo(ui, "audio-format", &mut o.format, &items);
        ui.end_row();
        ui.label("");
        theme::hint(ui, o.format.hint());
        ui.end_row();
        match o.format {
            AudioFormat::Mp3 => {
                label(ui, "Mode");
                theme::segmented(ui, &mut o.mp3_vbr, &[(true, "Variable (VBR)"), (false, "Constant (CBR)")]);
                ui.end_row();
                if o.mp3_vbr {
                    label(ui, "Quality");
                    let mut v = o.mp3_quality as i32;
                    if slider(ui, egui::Slider::new(&mut v, 0..=9).custom_formatter(|v, _| format!("V{v}"))).on_hover_text("V0: best (about 245 kbps). V2: about 190. V4: about 165.").changed() {
                        o.mp3_quality = v as u8;
                    }
                    ui.end_row();
                } else {
                    bitrate_row(ui, &mut o.bitrate, &[96, 128, 160, 192, 224, 256, 320]);
                }
            }
            AudioFormat::Aac => bitrate_row(ui, &mut o.bitrate, &[96, 128, 160, 192, 256, 320]),
            AudioFormat::Opus => bitrate_row(ui, &mut o.bitrate, &[64, 96, 128, 160, 192, 256]),
            AudioFormat::Wma => bitrate_row(ui, &mut o.bitrate, &[96, 128, 160, 192, 256, 320]),
            AudioFormat::Vorbis => {
                label(ui, "Quality");
                slider(ui, egui::Slider::new(&mut o.vorbis_quality, -1..=10)).on_hover_text("6 is about 192 kbps.");
                ui.end_row();
            }
            AudioFormat::Flac if o.flac_custom_level => {
                // The level is chosen in Settings; shown here only as a reminder.
                label(ui, "Compression");
                let level = o.flac_level_used();
                let color = if level > cf_core::audio::DEFAULT_FLAC_LEVEL { theme::CAUTION } else { theme::QUIET };
                ui.label(RichText::new(format!("Level {level} (Settings)")).color(color).size(theme::SMALL));
                ui.end_row();
            }
            _ => {}
        }
        if o.format.has_bit_depth() {
            label(ui, "Bit depth");
            let mut items = vec![(0u32, "Same as source".to_string()), (16, "16-bit".into()), (24, "24-bit".into())];
            if matches!(o.format, AudioFormat::Wav) {
                items.push((32, "32-bit float".into()));
            }
            combo(ui, "audio-bits", &mut o.bit_depth, &items);
            ui.end_row();
        }
        label(ui, "Sample rate");
        let rates: Vec<(u32, String)> = [0u32, 22_050, 32_000, 44_100, 48_000, 88_200, 96_000, 192_000]
            .iter()
            .map(|&r| (r, if r == 0 { "Same as source".to_string() } else { format!("{:.1} kHz", r as f64 / 1000.0) }))
            .collect();
        combo(ui, "audio-rate", &mut o.sample_rate, &rates);
        ui.end_row();
        label(ui, "Channels");
        let items: Vec<(Channels, String)> = Channels::ALL.iter().map(|c| (*c, c.label().to_string())).collect();
        combo(ui, "audio-channels", &mut o.channels, &items);
        ui.end_row();
        label(ui, "Loudness");
        let items: Vec<(Normalize, String)> = Normalize::ALL.iter().map(|n| (*n, n.label().to_string())).collect();
        combo(ui, "audio-normalize", &mut o.normalize, &items);
        ui.end_row();
    }));
    advanced(ui, "audio-advanced", |ui| {
        ui.checkbox(&mut o.keep_tags, "Keep tags (title, artist, album...)");
        ui.checkbox(&mut o.keep_cover, "Keep cover art");
        ui.checkbox(&mut o.smart_copy, "Copy files already in this format (no re-encoding)");
        ui.checkbox(&mut o.soxr, "High-quality resampling (SoX)");
    });
    *o != before
}

fn bitrate_row(ui: &mut egui::Ui, bitrate: &mut u32, choices: &[u32]) {
    label(ui, "Bitrate");
    ui.horizontal(|ui| {
        ui.add(egui::DragValue::new(bitrate).range(32..=512).suffix(" kbps"));
        egui::ComboBox::from_id_salt("bitrate-pick").selected_text("").width(24.0).show_ui(ui, |ui| {
            for &c in choices {
                ui.selectable_value(bitrate, c, format!("{c} kbps"));
            }
        });
    });
    ui.end_row();
}

// ------------------------------------------------------------------------------------------------------------- video

/// A newly picked codec starts at its usual quality, on an encoder that has it, in a container that holds it.
fn codec_picked(o: &mut VideoOptions) {
    if o.accel.encoder(o.codec).is_none() {
        o.accel = Accel::Cpu;
    }
    o.quality = o.codec.quality_range(o.accel).2;
    if !o.container.allows_video(o.codec) {
        o.container = Container::Mp4;
    }
}

/// A newly picked container gets a codec it holds.
fn container_picked(o: &mut VideoOptions) {
    if !o.container.allows_video(o.codec) {
        o.codec = if o.container == Container::Webm { VideoCodec::Av1 } else { VideoCodec::H265 };
        codec_picked(o);
    }
}

pub fn video(ui: &mut egui::Ui, preset: &mut Preset, o: &mut VideoOptions) -> bool {
    let before = (o.clone(), *preset);
    theme::section(ui, "Preset");
    theme::card(ui, |ui| {
        let items: Vec<(Preset, String)> = Preset::ALL.iter().map(|p| (*p, p.label().to_string())).collect();
        if combo(ui, "video-preset", preset, &items) {
            // A preset says how to encode. What is about these files (the range, a turn) or this PC stays.
            *o = VideoOptions {
                start: o.start,
                end: o.end,
                rotate: o.rotate,
                flip: o.flip,
                grayscale: o.grayscale,
                parallel: o.parallel,
                gpu_decode: o.gpu_decode,
                extra_args: std::mem::take(&mut o.extra_args),
                ..preset.options()
            };
        }
        theme::hint(ui, preset.hint());
    });
    theme::section(ui, "Video");
    theme::card(ui, |ui| grid(ui, "video-main", |ui| {
        label(ui, "Codec");
        let items: Vec<(VideoCodec, String)> = VideoCodec::ALL.iter().map(|c| (*c, c.label().to_string())).collect();
        if combo(ui, "video-codec", &mut o.codec, &items) {
            codec_picked(o);
        }
        ui.end_row();
        if o.codec != VideoCodec::Copy {
            label(ui, "Encoder");
            let mut items: Vec<(Accel, String)> = vec![(Accel::Cpu, Accel::Cpu.label().to_string())];
            if video::gpu_detection_done() {
                for gpu in video::available_gpus() {
                    if gpu.encoder(o.codec).is_some() {
                        items.push((*gpu, gpu.label().to_string()));
                    }
                }
            }
            if combo(ui, "video-accel", &mut o.accel, &items) {
                o.quality = o.codec.quality_range(o.accel).2;
            }
            ui.end_row();
            if !video::gpu_detection_done() {
                ui.label("");
                theme::hint(ui, "Looking for graphics-card encoders…");
                ui.end_row();
            }
            label(ui, "Rate");
            theme::segmented(ui, &mut o.rate_control, &[(RateControl::Quality, "Quality"), (RateControl::Bitrate, "Bitrate"), (RateControl::Size, "File size")]);
            ui.end_row();
            if o.rate_control == RateControl::Quality {
                let (min, max, usual) = o.codec.quality_range(o.accel);
                label(ui, "Quality");
                slider(ui, egui::Slider::new(&mut o.quality, min..=max).step_by(1.0).max_decimals(0))
                    .on_hover_text(format!("Lower is better and larger. The usual value is {usual:.0}."));
                ui.end_row();
                ui.label("");
                theme::hint(ui, "Lower number: higher quality, larger file.");
                ui.end_row();
            } else if o.rate_control == RateControl::Size {
                label(ui, "At most");
                ui.add(egui::DragValue::new(&mut o.target_mb).range(0.5..=100_000.0).speed(0.5).custom_formatter(|v, _| format!("{}", (v * 10.0).round() / 10.0)).suffix(" MB"))
                    .on_hover_text("The size of each file: 10 MB for a Discord message, say.");
                ui.end_row();
                ui.label("");
                theme::hint(ui, "Each file. The picture is made smaller when the size needs it.");
                ui.end_row();
            } else {
                label(ui, "Bitrate");
                ui.add(egui::DragValue::new(&mut o.bitrate_kbps).range(100..=200_000).suffix(" kbps"));
                ui.end_row();
                if o.accel == Accel::Cpu && o.codec != VideoCodec::Av1 {
                    ui.label("");
                    ui.checkbox(&mut o.two_pass, "Two passes (exact average, slower)");
                    ui.end_row();
                }
            }
            label(ui, "Speed");
            let mut speed = o.speed as i32;
            if slider(ui, egui::Slider::new(&mut speed, 0..=6).custom_formatter(|v, _| video::SPEED_LABELS[v as usize].to_string())).changed() {
                o.speed = speed as u8;
            }
            ui.end_row();
            if o.codec.can_be_ten_bit() {
                ui.label("");
                ui.checkbox(&mut o.ten_bit, "10-bit (no banding; keeps HDR)");
                ui.end_row();
            }
            label(ui, "Resolution");
            let sizes: Vec<((u32, u32), String)> = vec![
                ((0, 0), "Same as source".into()),
                ((3840, 2160), "At most 4K".into()),
                ((2560, 1440), "At most 1440p".into()),
                ((1920, 1080), "At most 1080p".into()),
                ((1280, 720), "At most 720p".into()),
                ((854, 480), "At most 480p".into()),
            ];
            let mut size = (o.max_width, o.max_height);
            if combo(ui, "video-size", &mut size, &sizes) {
                (o.max_width, o.max_height) = size;
            }
            ui.end_row();
            label(ui, "Frame rate");
            let rates: Vec<(FrameRate, String)> = vec![
                (FrameRate::Keep, "Same as source".into()),
                (FrameRate::Limit(60), "At most 60".into()),
                (FrameRate::Limit(50), "At most 50".into()),
                (FrameRate::Limit(30), "At most 30".into()),
                (FrameRate::Limit(25), "At most 25".into()),
                (FrameRate::Limit(24), "At most 24".into()),
            ];
            combo(ui, "video-fps", &mut o.frame_rate, &rates);
            ui.end_row();
        }
        label(ui, "Container");
        let items: Vec<(Container, String)> = Container::ALL.iter().map(|c| (*c, c.label().to_string())).collect();
        if combo(ui, "video-container", &mut o.container, &items) {
            container_picked(o);
        }
        ui.end_row();
    }));
    theme::section(ui, "Audio and subtitles");
    theme::card(ui, |ui| grid(ui, "video-audio", |ui| {
        label(ui, "Tracks");
        let items: Vec<(AudioTracks, String)> = AudioTracks::ALL.iter().map(|t| (*t, t.label().to_string())).collect();
        combo(ui, "video-tracks", &mut o.audio_tracks, &items);
        ui.end_row();
        if o.audio_tracks != AudioTracks::None {
            label(ui, "Audio");
            let items: Vec<(AudioCodecChoice, String)> = AudioCodecChoice::ALL.iter().map(|c| (*c, c.label().to_string())).collect();
            combo(ui, "video-audio-codec", &mut o.audio_codec, &items);
            ui.end_row();
            if !matches!(o.audio_codec, AudioCodecChoice::Copy | AudioCodecChoice::Flac) {
                label(ui, "Bitrate");
                ui.add(egui::DragValue::new(&mut o.audio_bitrate).range(32..=512).suffix(" kbps per stereo"));
                ui.end_row();
                label(ui, "Mix");
                combo(ui, "video-mix", &mut o.mixdown, &[(Mixdown::Keep, "Same channels".into()), (Mixdown::Stereo, "Stereo".into()), (Mixdown::Mono, "Mono".into())]);
                ui.end_row();
            }
        }
        label(ui, "Subtitles");
        combo(ui, "video-subs", &mut o.subtitles, &[(Subtitles::Copy, "Keep".into()), (Subtitles::None, "Remove".into())]);
        ui.end_row();
    }));
    advanced(ui, "video-advanced", |ui| {
        grid(ui, "video-advanced-grid", |ui| {
            if o.codec != VideoCodec::Copy {
                label(ui, "Deinterlace");
                let items: Vec<(Deinterlace, String)> = Deinterlace::ALL.iter().map(|d| (*d, d.label().to_string())).collect();
                combo(ui, "video-deint", &mut o.deinterlace, &items);
                ui.end_row();
                label(ui, "Denoise");
                let items: Vec<(Denoise, String)> = Denoise::ALL.iter().map(|d| (*d, d.label().to_string())).collect();
                combo(ui, "video-denoise", &mut o.denoise, &items);
                ui.end_row();
                label(ui, "Black bars");
                combo(ui, "video-crop", &mut o.crop, &[(Crop::Off, "Keep".into()), (Crop::Auto, "Remove (auto-crop)".into())]);
                ui.end_row();
                label(ui, "Rotate");
                let items: Vec<(Rotate, String)> = Rotate::ALL.iter().map(|r| (*r, r.label().to_string())).collect();
                combo(ui, "video-rotate", &mut o.rotate, &items);
                ui.end_row();
                ui.label("");
                ui.checkbox(&mut o.flip, "Mirror (flip left to right)");
                ui.end_row();
                label(ui, "Sharpen");
                let items: Vec<(Sharpen, String)> = Sharpen::ALL.iter().map(|s| (*s, s.label().to_string())).collect();
                combo(ui, "video-sharpen", &mut o.sharpen, &items);
                ui.end_row();
                ui.label("");
                ui.checkbox(&mut o.grayscale, "Black and white");
                ui.end_row();
                if o.accel == Accel::Cpu {
                    ui.label("");
                    ui.checkbox(&mut o.gpu_decode, "Decode on the graphics card")
                        .on_hover_text("For a slow CPU. Usually slower: the pictures come back from the graphics card for the filters.");
                    ui.end_row();
                }
            }
            label(ui, "Range");
            ui.horizontal(|ui| {
                ui.add(time_value(&mut o.start, "start")).on_hover_text("Where each file starts: 1:30, or 90 (seconds).");
                ui.label("to");
                ui.add(time_value(&mut o.end, "end")).on_hover_text("Where each file ends: 2:45, or 165 (seconds); 0 for its end.");
            });
            ui.end_row();
            if o.start > 0.0 || o.end > 0.0 {
                ui.label("");
                theme::hint(ui, "Every file in the list is cut to this range.");
                ui.end_row();
            }
            ui.label("");
            ui.checkbox(&mut o.chapters, "Keep chapters");
            ui.end_row();
            ui.label("");
            ui.checkbox(&mut o.metadata, "Keep metadata (title, dates)");
            ui.end_row();
            label(ui, "At once");
            let mut parallel = o.parallel as i32;
            if slider(ui, egui::Slider::new(&mut parallel, 0..=8).custom_formatter(|v, _| if v == 0.0 { "Auto".into() } else { format!("{v:.0} encodes") }))
                .on_hover_text("Encodes running together. Auto fits them to the CPU's cores and the video size.")
                .changed()
            {
                o.parallel = parallel as u32;
            }
            ui.end_row();
            if o.accel == Accel::Cpu && matches!(o.codec, VideoCodec::H264 | VideoCodec::H265 | VideoCodec::Av1) {
                label(ui, "Encoder options");
                let hint = match o.codec {
                    VideoCodec::H264 => "x264, e.g. aq-mode=3",
                    VideoCodec::H265 => "x265, e.g. rect=0:rskip=2",
                    _ => "SVT-AV1, e.g. enable-qm=1",
                };
                text_box(ui, &mut o.encoder_params, hint).on_hover_text("The encoder's own key=value settings, separated by colons, added to ConvertForm's.");
                ui.end_row();
            }
            label(ui, "ffmpeg options");
            text_box(ui, &mut o.extra_args, "e.g. -tune film");
            ui.end_row();
        });
    });
    (o.clone(), *preset) != before
}

// ------------------------------------------------------------------------------------------------------------ output

pub fn destination(ui: &mut egui::Ui, kind: Kind, d: &mut Destination) -> bool {
    let before = d.clone();
    theme::section(ui, "Save to");
    theme::card(ui, |ui| {
        if d.layout != Layout::BesideOriginal {
            ui.horizontal(|ui| {
                let mut text = d.folder.to_string_lossy().into_owned();
                let browse = 84.0 + ui.spacing().item_spacing.x;
                let edit = ui.add(egui::TextEdit::singleline(&mut text).desired_width((ui.available_width() - browse).max(120.0)));
                if edit.changed() {
                    d.folder = text.into();
                }
                if ui.add(egui::Button::new("Browse…").min_size(egui::vec2(84.0, 0.0))).clicked()
                    && let Some(folder) = rfd::FileDialog::new().set_directory(&d.folder).pick_folder()
                {
                    d.folder = folder;
                }
            });
            if !cf_core::plan::is_full_folder_path(&d.folder) {
                ui.label(RichText::new("Use a full folder path, such as C:\\Converted.").color(theme::CAUTION).size(theme::SMALL));
            }
            ui.add_space(4.0);
        }
        grid(ui, &format!("dest-{kind:?}"), |ui| {
            label(ui, "Folders");
            let items: Vec<(Layout, String)> = Layout::ALL.iter().map(|l| (*l, l.label().to_string())).collect();
            combo(ui, &format!("layout-{kind:?}"), &mut d.layout, &items);
            ui.end_row();
            label(ui, "If it exists");
            let items: Vec<(Existing, String)> = Existing::ALL.iter().map(|e| (*e, e.label().to_string())).collect();
            combo(ui, &format!("existing-{kind:?}"), &mut d.existing, &items);
            ui.end_row();
            label(ui, "Name ends");
            text_box(ui, &mut d.name_suffix, "nothing added");
            ui.end_row();
            if let Some(c) = cf_core::plan::bad_name_char(&d.name_suffix) {
                ui.label("");
                ui.label(RichText::new(format!("A file name cannot contain {c}")).color(theme::CAUTION).size(theme::SMALL));
                ui.end_row();
            }
        });
        ui.checkbox(&mut d.only_smaller, "Keep the original if the result is larger")
            .on_hover_text("The original is copied to the output folder instead (nothing is written beside the originals). A video that grows past its original is stopped early. Not where you cut, resize or remove something.");
    });
    *d != before
}

/// The whole settings column for a tab.
pub fn column(ui: &mut egui::Ui, kind: Kind, settings: &mut Settings) -> bool {
    let mut changed = match kind {
        Kind::Image => images(ui, &mut settings.images.options),
        Kind::Audio => audio(ui, &mut settings.audio.options),
        Kind::Video => {
            let tab = &mut settings.video;
            video(ui, &mut tab.preset, &mut tab.options)
        }
    };
    changed |= destination(ui, kind, settings.destination_mut(kind));
    ui.add_space(8.0);
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codec_and_container_fit_each_other() {
        let mut o = VideoOptions { codec: VideoCodec::H265, container: Container::Mp4, accel: Accel::Intel, quality: 18.0, ..Default::default() };
        // WebM does not hold H.265, and Intel's encoder does not make AV1.
        o.container = Container::Webm;
        container_picked(&mut o);
        assert_eq!((o.codec, o.container, o.accel, o.quality), (VideoCodec::Av1, Container::Webm, Accel::Cpu, 32.0));
        // MKV holds everything: nothing else moves.
        o.container = Container::Mkv;
        container_picked(&mut o);
        assert_eq!((o.codec, o.quality), (VideoCodec::Av1, 32.0));
        o.container = Container::Mov;
        container_picked(&mut o);
        assert_eq!((o.codec, o.container), (VideoCodec::H265, Container::Mov));
        o.codec = VideoCodec::Vp9;
        codec_picked(&mut o);
        assert_eq!((o.codec, o.container), (VideoCodec::Vp9, Container::Mp4));
    }
}
