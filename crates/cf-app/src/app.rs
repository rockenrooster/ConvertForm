//! The window: a header with the three tabs, the file list, the settings column, and a footer with the batch's
//! progress and the Convert button. Files dropped anywhere go to the tab they belong to.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Color32, Layout, RichText, Vec2};

use cf_core::batch::Shared;
use cf_core::input::{self, Kind};
use cf_core::settings::Settings;
use cf_core::update::{UpdateService, Version};
use cf_core::util::{human_bytes, human_duration};
use cf_core::{PRODUCT_NAME, VERSION, win};

use crate::tab::Tab;
use crate::{list, panels, theme};

enum Dialog {
    None,
    Settings,
    About,
    /// The notes from this version to the one offered (the update bar's What's new).
    WhatsNew,
    CloseWhileRunning,
    Message(String, String),
    /// Confirms choosing the FLAC level (Settings), then goes back to Settings.
    FlacWarning,
}

pub struct App {
    /// Files given to later starts of the program (Send to while it is open), taken on the next frame.
    incoming: Arc<std::sync::Mutex<Vec<std::path::PathBuf>>>,
    settings: Settings,
    saved_settings: Settings,
    tabs: [Tab; 3],
    current: Kind,
    dialog: Dialog,
    toast: Option<(String, Instant)>,
    updater: Arc<UpdateService>,
    update_checked: bool,
    started: Instant,
    /// Install now was pressed: the update downloads, then installs and the window closes (or update_error says why not).
    installing: bool,
    update_download: Option<std::thread::JoinHandle<cf_core::Result<PathBuf>>>,
    update_error: Option<String>,
    /// Later: the update bar hides until the next start (or the next check from Settings).
    update_later: bool,
    /// Which tabs were converting at the last look, to notice a batch's end.
    was_running: [bool; 3],
    close_confirmed: bool,
    taskbar: Option<win::Taskbar>,
    logo: Option<egui::TextureHandle>,
    last_save: Instant,
    /// A development aid (CONVERTFORM_SCREENSHOT=file.png): the window's own picture is saved once it has settled
    /// (CONVERTFORM_SCREENSHOT_FRAMES frames, 40 by default: time for UI Automation to open a section) or when
    /// `file.now` appears, then the window closes.
    screenshot: Option<(PathBuf, u32)>,
    /// Dropped files and folders being read (one walk for every kind), and the tab that was showing.
    scans: Vec<(std::thread::JoinHandle<Vec<cf_core::input::InputFile>>, Kind)>,
}

fn tab_index(kind: Kind) -> usize {
    match kind {
        Kind::Image => 0,
        Kind::Audio => 1,
        Kind::Video => 2,
    }
}

impl App {
    pub fn new(cc: &eframe::CreationContext) -> App {
        theme::install(&cc.egui_ctx);
        // A dark title bar to match.
        cc.egui_ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(egui::SystemTheme::Dark));
        let settings = Settings::load();
        let _ = settings.save();
        cf_core::video::detect_gpus_in_background();
        let updater = Arc::new(UpdateService::new(Version::parse(VERSION).unwrap_or_default()));
        let ctx = cc.egui_ctx.clone();
        updater.set_status_callback(move || ctx.request_repaint());
        // A development aid (CONVERTFORM_FAKE_UPDATE=9.9.9.9): an update "found", to look at the update bar and What's
        // new. Install now fails safely: there is nothing to download.
        if let Some(version) = std::env::var("CONVERTFORM_FAKE_UPDATE").ok().and_then(|v| Version::parse(&v)) {
            updater.pretend_update(version);
        }
        let icon = include_bytes!("../assets/icon_48.rgba");
        let logo = Some(cc.egui_ctx.load_texture("logo", egui::ColorImage::from_rgba_unmultiplied([48, 48], icon), egui::TextureOptions::LINEAR));
        let current = settings.tab;
        App {
            incoming: Arc::default(),
            saved_settings: settings.clone(),
            settings,
            tabs: [Tab::new(Kind::Image), Tab::new(Kind::Audio), Tab::new(Kind::Video)],
            current,
            dialog: Dialog::None,
            toast: None,
            updater,
            update_checked: false,
            started: Instant::now(),
            installing: false,
            update_download: None,
            update_error: None,
            update_later: false,
            was_running: [false; 3],
            close_confirmed: false,
            taskbar: win::Taskbar::new(),
            logo,
            last_save: Instant::now(),
            screenshot: std::env::var_os("CONVERTFORM_SCREENSHOT").map(|p| (PathBuf::from(p), 0)),
            scans: Vec::new(),
        }
    }

    fn tab(&self) -> &Tab {
        &self.tabs[tab_index(self.current)]
    }

    fn tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[tab_index(self.current)]
    }

    fn any_running(&self) -> bool {
        self.tabs.iter().any(Tab::is_running)
    }

    fn say(&mut self, text: impl Into<String>) {
        self.toast = Some((text.into(), Instant::now()));
    }

    /// Files and folders dropped on the window: read once in the background, then each file goes to the tab of its
    /// kind (videos to the Audio tab when that is the one showing: their sound is wanted).
    fn add_paths(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let handle = std::thread::spawn(move || input::collect(&paths, &|_| true, &cancel));
        self.scans.push((handle, self.current));
    }

    fn poll_scans(&mut self) {
        let mut i = 0;
        while i < self.scans.len() {
            if !self.scans[i].0.is_finished() {
                i += 1;
                continue;
            }
            let (handle, showing) = self.scans.remove(i);
            let Ok(files) = handle.join() else { continue };
            let mut by_tab: [Vec<cf_core::input::InputFile>; 3] = Default::default();
            for file in files {
                let target = if showing == Kind::Audio && file.kind == Kind::Video { Kind::Audio } else { file.kind };
                by_tab[tab_index(target)].push(file);
            }
            let mut said = Vec::new();
            let mut first_with_files = None;
            for kind in Kind::ALL {
                let list = std::mem::take(&mut by_tab[tab_index(kind)]);
                if list.is_empty() {
                    continue;
                }
                let added = self.tabs[tab_index(kind)].add_files(list);
                if added > 0 {
                    said.push(format!("{added} {}", kind.noun(added)));
                    first_with_files.get_or_insert(kind);
                }
            }
            // Nothing for the tab showing: show the tab that got the files.
            if self.tab().files.is_empty()
                && let Some(kind) = first_with_files
            {
                self.current = kind;
            }
            if said.is_empty() {
                self.say("Nothing ConvertForm can convert was found there.");
            } else {
                self.say(format!("Added {}", said.join(", ")));
            }
        }
    }

    fn scanning(&self) -> bool {
        !self.scans.is_empty() || self.tab().is_adding()
    }

    /// Files given on the command line or by "Open with".
    pub fn open_paths(&mut self, paths: Vec<PathBuf>) {
        self.add_paths(paths);
    }

    /// Takes files given to later starts of the program (see win::send_to_running).
    pub fn listen_for_paths(&mut self, instance: &str, ctx: &egui::Context) {
        let (incoming, ctx) = (Arc::clone(&self.incoming), ctx.clone());
        win::listen_for_paths(instance, move |paths| {
            incoming.lock().unwrap_or_else(|e| e.into_inner()).extend(paths);
            ctx.request_repaint();
        });
    }

    fn pick_files(&mut self) {
        let dialog = rfd::FileDialog::new();
        let dialog = match self.current {
            Kind::Image => dialog.add_filter("Images", input::IMAGE_EXTENSIONS),
            // The Audio tab converts the sound of videos too.
            Kind::Audio => {
                let both: Vec<&str> = input::AUDIO_EXTENSIONS.iter().chain(input::VIDEO_EXTENSIONS).copied().collect();
                dialog.add_filter("Audio and video", &both).add_filter("Audio", input::AUDIO_EXTENSIONS)
            }
            Kind::Video => dialog.add_filter("Video", input::VIDEO_EXTENSIONS),
        };
        if let Some(files) = dialog.add_filter("All files", &["*"]).pick_files() {
            self.tabs[tab_index(self.current)].add_paths(files);
        }
    }

    fn pick_folder(&mut self) {
        if let Some(folders) = rfd::FileDialog::new().pick_folders() {
            self.tabs[tab_index(self.current)].add_paths(folders);
        }
    }

    fn start(&mut self, retry: bool) {
        let kind = self.current;
        let only = retry.then(|| self.tab().failed_indices());
        let settings = self.settings.clone();
        let result = self.tabs[tab_index(kind)].start(&settings, only.as_deref());
        if let Err(error) = result {
            self.dialog = Dialog::Message("Cannot start".into(), error.message);
        }
    }

    // ----------------------------------------------------------------------------------------------------- header

    fn header(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.set_height(44.0);
            if let Some(logo) = &self.logo {
                ui.add(egui::Image::new(logo).fit_to_exact_size(Vec2::splat(28.0)));
            }
            ui.label(RichText::new(PRODUCT_NAME).font(theme::semibold(18.0)).color(theme::TEXT));
            ui.add_space(18.0);
            for kind in Kind::ALL {
                let tab = &self.tabs[tab_index(kind)];
                let selected = self.current == kind;
                let accent = theme::accent(kind);
                let count = tab.files.len();
                let mut text = format!("{}", kind.label());
                if count > 0 {
                    text.push_str(&format!("  {count}"));
                }
                let running = tab.is_running();
                let label = RichText::new(text).font(theme::semibold(14.0)).color(if selected { Color32::WHITE } else { theme::QUIET });
                let button = egui::Button::new(label).corner_radius(16).min_size(Vec2::new(96.0, 30.0));
                // A fill of its own would hide the hover and pressed looks: only the open tab has one.
                let button = if selected {
                    button.fill(accent.gamma_multiply(0.22)).stroke(egui::Stroke::new(1.0, accent))
                } else {
                    button.frame_when_inactive(false)
                };
                let response = ui.add(button);
                if running {
                    // A small dot in the tab's color: this tab is converting.
                    let c = response.rect.right_top() + Vec2::new(-8.0, 8.0);
                    ui.painter().circle_filled(c, 3.5, accent);
                }
                if response.clicked() {
                    self.current = kind;
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(egui::Button::new(RichText::new("ⓘ").size(16.0)).min_size(Vec2::splat(30.0))).on_hover_text("About").clicked() {
                    self.dialog = Dialog::About;
                }
                if ui.add(egui::Button::new(RichText::new("⚙").size(16.0)).min_size(Vec2::splat(30.0))).on_hover_text("Settings").clicked() {
                    self.dialog = Dialog::Settings;
                }
            });
        });
    }

    /// The update bar under the header (as WaveForm's): Install now is the one click. ConvertForm closes, the installer
    /// runs without a question (only its progress shows) and opens ConvertForm again. What's new shows the notes from
    /// this version to the new one; Later hides the bar until the next start.
    fn update_banner(&mut self, ui: &mut egui::Ui) {
        let Some(result) = self.updater.last_result().filter(|r| r.can_download) else { return };
        if self.update_later && !self.installing {
            return;
        }
        let version = result.latest_version_text.clone();
        let fill = theme::BG.lerp_to_gamma(theme::GOOD, 0.10);
        let frame = egui::Frame::new().fill(fill).inner_margin(egui::Margin::symmetric(16, 0));
        egui::Panel::top("update-banner").exact_size(50.0).frame(frame).show(ui, |ui| {
            let edge = ui.max_rect();
            ui.painter().hline(edge.x_range(), edge.bottom(), egui::Stroke::new(1.0, theme::GOOD.gamma_multiply(0.45)));
            ui.horizontal_centered(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if !self.installing {
                        if install_button(ui, !self.any_running()).clicked() {
                            self.install_update();
                        }
                        let button = |text: &str| egui::Button::new(text.to_owned()).min_size(Vec2::new(84.0, 32.0));
                        if ui.add(button("Later")).on_hover_text("Hide this until ConvertForm starts again").clicked() {
                            self.update_later = true;
                        }
                        if ui.add(button("What's new")).on_hover_text("What changed from your version to this one").clicked() {
                            self.dialog = Dialog::WhatsNew;
                        }
                    }
                    // What is left, on the left (cut short with … when the window is narrow).
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        let (dot, _) = ui.allocate_exact_size(Vec2::splat(10.0), egui::Sense::hover());
                        ui.painter().circle_filled(dot.center(), 4.5, theme::GOOD);
                        let quiet = |text: String| egui::Label::new(RichText::new(text).size(theme::SMALL).color(theme::QUIET)).truncate();
                        if self.installing {
                            let pct = self.updater.download_progress();
                            ui.label(RichText::new(format!("Downloading {PRODUCT_NAME} {version}")).font(theme::semibold(14.0)).color(theme::TEXT));
                            ui.allocate_ui(Vec2::new(200.0, 8.0), |ui| theme::bar(ui, (pct / 100.0) as f32, theme::GOOD, 8.0));
                            ui.add(quiet(format!("{pct:.0} %  ·  {PRODUCT_NAME} closes, updates itself and opens again")));
                            return;
                        }
                        ui.label(RichText::new(format!("{PRODUCT_NAME} {version} is ready")).font(theme::semibold(14.0)).color(theme::TEXT));
                        match &self.update_error {
                            Some(error) => ui.add(egui::Label::new(RichText::new(error).size(theme::SMALL).color(theme::ERROR)).truncate()),
                            None => ui.add(quiet(format!("Install now: {PRODUCT_NAME} closes, updates itself and opens again."))),
                        };
                    });
                });
            });
        });
    }

    /// Install now: the signed installer downloads in the background; `finish_update` runs it once it is in.
    fn install_update(&mut self) {
        self.installing = true;
        self.update_error = None;
        let updater = Arc::clone(&self.updater);
        self.update_download = Some(std::thread::spawn(move || updater.download_latest()));
    }

    /// Once the download is in: the installer starts (it opens ConvertForm again when it is done) and the window closes.
    /// A batch started meanwhile is never cut short: the update then waits for Install now again.
    fn finish_update(&mut self, ctx: &egui::Context) {
        let Some(download) = self.update_download.take_if(|d| d.is_finished()) else { return };
        let outcome = download.join().unwrap_or_else(|_| Err(cf_core::Error::msg("The download stopped unexpectedly.")));
        let outcome = outcome.and_then(|setup| {
            if self.any_running() {
                return Err(cf_core::Error::msg("Downloaded: press Install now again once the conversions finish."));
            }
            let _ = self.settings.save();
            self.updater.install_downloaded_update(&setup)
        });
        match outcome {
            Ok(()) => {
                cf_core::log::write("update: installer started");
                self.close_confirmed = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Err(e) => {
                cf_core::log::write(&format!("update failed: {}", e.message));
                self.installing = false;
                self.update_error = Some(e.message);
            }
        }
    }

    // ------------------------------------------------------------------------------------------------------- list

    fn empty_state(&mut self, ui: &mut egui::Ui) {
        let accent = theme::accent(self.current);
        let hovering = ui.ctx().input(|i| !i.raw.hovered_files.is_empty());
        let rect = ui.available_rect_before_wrap().shrink(8.0);
        let stroke = egui::Stroke::new(if hovering { 2.0 } else { 1.5 }, if hovering { accent } else { theme::HAIRLINE_HOVER });
        ui.painter().rect_filled(rect, 14, if hovering { accent.gamma_multiply(0.08) } else { theme::BG });
        dashed_rect(ui.painter(), rect, stroke);
        let center = rect.center();
        let (title, what) = match self.current {
            Kind::Image => ("Drop photos and pictures here", "JPEG · PNG · HEIC · WebP · AVIF · JPEG XL · TIFF · GIF · BMP · ICO"),
            Kind::Audio => ("Drop music and audio here", "MP3 · FLAC · WAV · AAC/M4A · Opus · Ogg · WMA · ALAC · AIFF · and video soundtracks"),
            Kind::Video => ("Drop videos here", "MP4 · MKV · MOV · AVI · WebM · TS · WMV · and most others"),
        };
        ui.painter().text(center - Vec2::new(0.0, 36.0), egui::Align2::CENTER_CENTER, title, theme::semibold(22.0), theme::TEXT);
        ui.painter().text(center - Vec2::new(0.0, 8.0), egui::Align2::CENTER_CENTER, what, egui::FontId::proportional(13.0), theme::QUIET);
        ui.painter().text(center + Vec2::new(0.0, 14.0), egui::Align2::CENTER_CENTER, "Folders are searched, sub-folders too.", egui::FontId::proportional(13.0), theme::FAINT);
        let buttons = egui::Rect::from_center_size(center + Vec2::new(0.0, 62.0), Vec2::new(260.0, 34.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(buttons), |ui| {
            ui.horizontal(|ui| {
                if ui.add(egui::Button::new("Add files…").min_size(Vec2::new(120.0, 32.0))).clicked() {
                    self.pick_files();
                }
                if ui.add(egui::Button::new("Add a folder…").min_size(Vec2::new(120.0, 32.0))).clicked() {
                    self.pick_folder();
                }
            });
        });
    }

    fn list_area(&mut self, ui: &mut egui::Ui) {
        let running = self.tab().is_running();
        let adding = self.scanning();
        ui.horizontal(|ui| {
            if ui.button("Add files…").clicked() {
                self.pick_files();
            }
            if ui.button("Add a folder…").clicked() {
                self.pick_folder();
            }
            let tab = self.tab_mut();
            if ui.add_enabled(!running && !tab.selected.is_empty(), egui::Button::new("Remove")).on_hover_text("Remove the selected files from the list (Delete)").clicked() {
                tab.remove_selected();
            }
            if ui.add_enabled(!running, egui::Button::new("Clear")).on_hover_text("Empty the list (the files stay where they are)").clicked() {
                tab.clear();
            }
            ui.separator();
            list::filters(ui, tab);
            if adding {
                ui.spinner();
                ui.label(RichText::new("Reading folders…").color(theme::QUIET));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(human_bytes(tab.total_size())).color(theme::QUIET));
            });
        });
        ui.add_space(4.0);
        let tab = &mut self.tabs[tab_index(self.current)];
        let action = list::show(ui, tab);
        if let Some(path) = action.open {
            win::open(&path);
        }
        if let Some(path) = action.show {
            win::show_in_folder(&path);
        }
        if action.remove_selected {
            tab.remove_selected();
        }
    }

    // ------------------------------------------------------------------------------------------------------ footer

    fn footer(&mut self, ui: &mut egui::Ui) {
        let kind = self.current;
        let accent = theme::accent(kind);
        let tab = &self.tabs[tab_index(kind)];
        let running = tab.is_running();
        let batch: Option<Arc<Shared>> = tab.batch.clone();
        // Stop was clicked, and the running files are being ended.
        let stopping = running && batch.as_ref().is_some_and(|b| b.canceled());
        ui.add_space(6.0);
        if let Some(batch) = &batch {
            let progress = batch.progress() as f32;
            let color = if batch.is_paused() || stopping { theme::CAUTION } else { accent };
            theme::bar(ui, progress, color, 8.0);
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let elapsed = batch.elapsed();
                let seconds = elapsed.as_secs_f64().max(0.001);
                let finished = batch.finished_count();
                let done = batch.done.load(Ordering::Relaxed);
                let failed = batch.failed.load(Ordering::Relaxed);
                let skipped = batch.skipped.load(Ordering::Relaxed);
                let before = batch.input_bytes_done.load(Ordering::Relaxed);
                let after = batch.output_bytes_done.load(Ordering::Relaxed);
                let mb = batch.input_bytes_finished.load(Ordering::Relaxed) as f64 / 1_048_576.0;
                let mut parts = vec![format!("{:.0}%", progress * 100.0), format!("{finished} of {}", batch.total())];
                if failed > 0 {
                    parts.push(format!("{failed} failed"));
                }
                if skipped > 0 {
                    parts.push(format!("{skipped} skipped"));
                }
                parts.push(format!("{:.1} files/s", finished as f64 / seconds));
                parts.push(format!("{:.1} MB/s", mb / seconds));
                if done > 0 && before > 0 {
                    let saved = (1.0 - after as f64 / before as f64) * 100.0;
                    parts.push(format!("{} → {} ({}{:.0}%)", human_bytes(before), human_bytes(after), if saved >= 0.0 { "−" } else { "+" }, saved.abs()));
                }
                parts.push(human_duration(elapsed));
                if running && !stopping && progress > 0.02 && progress < 1.0 {
                    let left = elapsed.as_secs_f64() * (1.0 - progress as f64) / progress as f64;
                    parts.push(format!("about {} left", human_duration(Duration::from_secs_f64(left))));
                }
                if batch.is_paused() {
                    parts.push("paused".into());
                }
                if stopping {
                    ui.label(RichText::new(stopping_text(batch.running.load(Ordering::Relaxed))).font(theme::semibold(14.0)).color(theme::CAUTION));
                } else if batch.canceled() {
                    parts.push("stopped".into());
                }
                ui.label(RichText::new(parts.join("  ·  ")).color(theme::QUIET));
            });
        } else {
            ui.add_space(14.0);
        }
        ui.add_space(4.0);
        let tab = &self.tabs[tab_index(kind)];
        let count = tab.files.len();
        let adding = tab.is_adding();
        let failed = tab.batch.as_ref().map_or(0, |b| b.failed.load(Ordering::Relaxed) + b.canceled_files.load(Ordering::Relaxed));
        let destination = self.settings.destination(kind).clone();
        let mut stop = false;
        let mut toggle_pause = false;
        let mut convert = false;
        let mut retry = false;
        let mut open_folder = false;
        ui.horizontal(|ui| {
            ui.set_min_height(38.0); // the label sits level with the buttons
            let beside = destination.layout == cf_core::plan::Layout::BesideOriginal;
            let where_to = if beside { "next to the originals".to_string() } else { destination.folder.display().to_string() };
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let button = |text: &str| egui::Button::new(text.to_owned()).min_size(Vec2::new(96.0, 38.0));
                if stopping {
                    // In Stop's place on the very next frame, and nothing to click again.
                    let text = RichText::new("Stopping…").font(theme::semibold(14.0)).color(theme::BG);
                    ui.add(egui::Button::new(text).fill(theme::CAUTION).sense(egui::Sense::hover()).min_size(Vec2::new(96.0, 38.0)))
                        .on_hover_text("The files in progress are being ended. Finished files stay.");
                    ui.add(egui::Spinner::new().size(20.0).color(theme::CAUTION));
                } else if running {
                    if ui.add(egui::Button::new(RichText::new("Stop").font(theme::semibold(14.0))).min_size(Vec2::new(96.0, 38.0))).clicked() {
                        stop = true;
                    }
                    let paused = batch.as_ref().is_some_and(|b| b.is_paused());
                    if ui.add(button(if paused { "Resume" } else { "Pause" })).clicked() {
                        toggle_pause = true;
                    }
                } else {
                    let text = if count == 0 { "Convert".to_string() } else { format!("Convert {count} {}", kind.noun(count)) };
                    if theme::primary_button(ui, &text, accent, count > 0 && !adding, Vec2::new(190.0, 38.0)).clicked() {
                        convert = true;
                    }
                    if failed > 0 && ui.add(button(&format!("Retry {failed}"))).clicked() {
                        retry = true;
                    }
                }
                // With the other buttons, where it is wanted once files are converted.
                if !beside && ui.add(button("Open folder")).on_hover_text(destination.folder.display().to_string()).clicked() {
                    open_folder = true;
                }
                // What is left, on the left: where the files go (cut short with … when the window is narrow).
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(format!("Saving to {where_to}")).color(theme::QUIET).size(theme::SMALL)).truncate());
                });
            });
        });
        if open_folder {
            let _ = std::fs::create_dir_all(&destination.folder);
            win::open(&destination.folder);
        }
        if stop {
            self.tabs[tab_index(kind)].cancel();
            ui.ctx().request_repaint();
        }
        if toggle_pause && let Some(batch) = &batch {
            batch.set_paused(!batch.is_paused());
        }
        if convert {
            self.start(false);
        }
        if retry {
            self.start(true);
        }
        ui.add_space(6.0);
    }

    // ----------------------------------------------------------------------------------------------------- dialogs

    fn dialogs(&mut self, ctx: &egui::Context) {
        let mut close = false;
        let mut install = false;
        let mut flac_warning = false;
        let mut flac_answer: Option<bool> = None;
        match &self.dialog {
            Dialog::None => {}
            Dialog::Settings => {
                let s = &mut self.settings;
                let modal = modal(ctx, "modal-settings").show(ctx, |ui| {
                    ui.set_width(460.0);
                    ui.horizontal(|ui| {
                        ui.heading("Settings");
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.add(egui::Button::new(RichText::new("✕").size(13.0)).min_size(Vec2::splat(28.0))).on_hover_text("Close (Esc)").clicked() {
                                close = true;
                            }
                        });
                    });
                    let row_label = |ui: &mut egui::Ui, text: &str| ui.label(RichText::new(text).color(theme::QUIET));
                    theme::section(ui, "Speed");
                    theme::card(ui, |ui| {
                        egui::Grid::new("settings-speed").num_columns(2).spacing([12.0, 8.0]).min_col_width(80.0).show(ui, |ui| {
                            row_label(ui, "Threads");
                            let cpus = cf_core::logical_cpus() as u32;
                            let mut t = s.threads;
                            panels::slider(ui, egui::Slider::new(&mut t, 0..=cpus.max(1) * 2).custom_formatter(move |v, _| if v == 0.0 { format!("All {cpus}") } else { format!("{v:.0}") }))
                                .on_hover_text("Images and audio convert this many files at once. Video decides by itself (Video, Advanced).");
                            s.threads = t;
                            ui.end_row();
                            row_label(ui, "Priority");
                            let priorities = [win::Priority::Low, win::Priority::BelowNormal, win::Priority::Normal].map(|p| (p, p.label()));
                            theme::segmented(ui, &mut s.priority, &priorities);
                            ui.end_row();
                            ui.label("");
                            theme::hint(ui, "Below normal keeps the PC responsive while every core works.");
                            ui.end_row();
                        });
                    });
                    theme::section(ui, "Files and power");
                    theme::card(ui, |ui| {
                        ui.checkbox(&mut s.keep_dates, "Converted files keep the originals' dates");
                        ui.checkbox(&mut s.stay_awake, "Keep the PC awake while converting");
                    });
                    theme::section(ui, "FLAC");
                    theme::card(ui, |ui| {
                        let audio = &mut s.audio.options;
                        let mut custom = audio.flac_custom_level;
                        if ui.checkbox(&mut custom, "Choose the compression level").on_hover_text("Off: level 5, the standard every player handles.").changed() {
                            if custom {
                                flac_warning = true;
                            } else {
                                audio.flac_custom_level = false;
                            }
                        }
                        if audio.flac_custom_level {
                            panels::slider(ui, egui::Slider::new(&mut audio.flac_level, 0..=12).custom_formatter(|v, _| format!("Level {v:.0}")));
                            let (text, color) = if audio.flac_level > cf_core::audio::DEFAULT_FLAC_LEVEL {
                                ("Above 5, some car stereos and other hardware players cannot play the files.", theme::CAUTION)
                            } else {
                                ("The sound is the same at every level; higher levels only make smaller files, more slowly.", theme::QUIET)
                            };
                            ui.add(egui::Label::new(RichText::new(text).color(color).size(theme::SMALL)).wrap());
                        }
                    });
                    theme::section(ui, "Updates and help");
                    theme::card(ui, |ui| {
                        ui.checkbox(&mut s.check_updates, "Check for updates when starting");
                        let checking = self.updater.is_checking();
                        let result = self.updater.last_result();
                        let status = match &result {
                            _ if checking => "Looking for updates…".to_string(),
                            _ if self.installing => "Downloading the update…".to_string(),
                            Some(r) if r.can_download => format!("{PRODUCT_NAME} {} is ready.", r.latest_version_text),
                            Some(r) => r.message.clone(),
                            None => "Not checked yet.".to_string(),
                        };
                        theme::hint(ui, &format!("Version {VERSION}  ·  {status}"));
                        ui.add_space(2.0);
                        ui.horizontal(|ui| {
                            if ui.add_enabled(!checking && !self.installing, egui::Button::new("Check for updates now")).clicked() {
                                let updater = Arc::clone(&self.updater);
                                std::thread::spawn(move || updater.check());
                                self.update_later = false;
                            }
                            // After Later, still one click from here.
                            if let Some(r) = result.as_ref().filter(|r| r.can_download) {
                                let busy = self.installing || self.tabs.iter().any(Tab::is_running);
                                let text = format!("Install {}", r.latest_version_text);
                                if ui.add_enabled(!busy, egui::Button::new(text)).on_hover_text(INSTALL_HOVER).on_disabled_hover_text(INSTALL_WAIT).clicked() {
                                    install = true;
                                    close = true;
                                }
                            }
                            if ui.button("Open the log").clicked() {
                                win::open(&cf_core::data_dir().join("ConvertForm.log"));
                            }
                        });
                    });
                    ui.add_space(12.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(egui::Button::new("Close").min_size(Vec2::new(96.0, 32.0))).clicked() {
                            close = true;
                        }
                    });
                });
                // Esc or a click outside closes it too.
                if modal.should_close() {
                    close = true;
                }
            }
            Dialog::About => {
                modal(ctx, "modal-about").show(ctx, |ui| {
                    ui.set_width(440.0);
                    ui.horizontal(|ui| {
                        if let Some(logo) = &self.logo {
                            ui.add(egui::Image::new(logo).fit_to_exact_size(Vec2::splat(40.0)));
                        }
                        ui.vertical(|ui| {
                            ui.label(RichText::new(format!("{PRODUCT_NAME} {VERSION}")).font(theme::semibold(18.0)));
                            theme::hint(ui, "Images, audio and video converted in batches, every core busy.");
                        });
                    });
                    ui.add_space(8.0);
                    ui.label(format!("FFmpeg {} with x264, x265, SVT-AV1, libvpx, dav1d, Opus, LAME, Vorbis.", cf_native::av::version()));
                    ui.label("libjpeg-turbo, libwebp, libheif, libde265, libavif, libjxl.");
                    ui.label("Free software under the GNU GPL 3.0 or later.");
                    ui.hyperlink_to("Source code and releases on GitHub", "https://github.com/rockenrooster/ConvertForm");
                    ui.add_space(8.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Close").clicked() {
                            close = true;
                        }
                    });
                });
            }
            Dialog::WhatsNew => match self.updater.last_result().filter(|r| r.can_download) {
                None => close = true,
                Some(r) => {
                    // Every version after this one up to the one offered, from the newer release's changelog.
                    let busy = self.any_running() || self.installing;
                    let modal = modal(ctx, "modal-whats-new").show(ctx, |ui| {
                        ui.set_width(560.0);
                        ui.heading(format!("What's new in {PRODUCT_NAME} {}", r.latest_version_text));
                        let since = match r.notes.len() {
                            0 => format!("You have {}.", r.current_version),
                            1 => format!("Since your {}: 1 update.", r.current_version),
                            n => format!("Since your {}: {n} updates, newest first.", r.current_version),
                        };
                        theme::hint(ui, &since);
                        ui.add_space(8.0);
                        if r.notes.is_empty() {
                            ui.label(match &r.notes_error {
                                Some(error) => format!("The notes could not be read just now ({error}). The update itself is signed and ready."),
                                None => "This version came without notes.".to_string(),
                            });
                        }
                        egui::ScrollArea::vertical().max_height((ctx.content_rect().height() - 240.0).clamp(160.0, 480.0)).show(ui, |ui| {
                            for notes in &r.notes {
                                ui.label(RichText::new(notes.version.to_string()).font(theme::semibold(14.0)).color(theme::GOOD));
                                for item in &notes.items {
                                    ui.horizontal_top(|ui| {
                                        ui.label(RichText::new("•").color(theme::QUIET));
                                        ui.add(egui::Label::new(item.as_str()).wrap());
                                    });
                                }
                                ui.add_space(6.0);
                            }
                        });
                        ui.add_space(10.0);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if install_button(ui, !busy).clicked() {
                                install = true;
                            }
                            if ui.add(egui::Button::new("Close").min_size(Vec2::new(96.0, 32.0))).on_hover_text("Esc").clicked() {
                                close = true;
                            }
                        });
                    });
                    // Esc or a click outside closes it too.
                    if modal.should_close() {
                        close = true;
                    }
                }
            },
            Dialog::CloseWhileRunning => {
                modal(ctx, "modal-close").show(ctx, |ui| {
                    ui.set_width(420.0);
                    ui.heading("Stop converting?");
                    ui.label("Files in progress are not saved; finished ones stay.");
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Stop and close").clicked() {
                            for tab in &self.tabs {
                                tab.cancel();
                            }
                            self.close_confirmed = true;
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                            close = true;
                        }
                        if ui.button("Keep converting").clicked() {
                            close = true;
                        }
                    });
                });
            }
            Dialog::FlacWarning => {
                let modal = modal(ctx, "modal-flac").show(ctx, |ui| {
                    ui.set_width(440.0);
                    ui.heading("Choose the FLAC compression level?");
                    ui.add_space(4.0);
                    ui.label("FLAC files are made at level 5, the standard that every player handles.");
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new("Levels above 5 can make files that some car stereos and other hardware players cannot play: they stutter, skip, or refuse the file.")
                            .color(theme::CAUTION),
                    );
                    ui.add_space(4.0);
                    ui.label("The sound is the same at every level: higher levels only make the files a little smaller, and take longer.");
                    ui.add_space(10.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Choose the level").clicked() {
                            flac_answer = Some(true);
                        }
                        if ui.button("Keep level 5").clicked() {
                            flac_answer = Some(false);
                        }
                    });
                });
                if modal.should_close() && flac_answer.is_none() {
                    flac_answer = Some(false);
                }
            }
            Dialog::Message(title, text) => {
                let (title, text) = (title.clone(), text.clone());
                modal(ctx, "modal-message").show(ctx, |ui| {
                    ui.set_width(420.0);
                    ui.heading(title);
                    ui.label(text);
                    ui.add_space(8.0);
                    if ui.button("OK").clicked() {
                        close = true;
                    }
                });
            }
        }
        if close || install {
            self.dialog = Dialog::None;
        }
        if install {
            self.update_later = false; // the bar shows the download
            self.install_update();
        }
        if flac_warning {
            self.dialog = Dialog::FlacWarning;
        }
        if let Some(choose) = flac_answer {
            if choose {
                self.settings.audio.options.flac_custom_level = true;
            }
            self.dialog = Dialog::Settings;
        }
    }

    fn taskbar(&mut self, frame: &eframe::Frame) {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let Some(taskbar) = self.taskbar.as_mut() else { return };
        let Ok(handle) = frame.window_handle() else { return };
        let RawWindowHandle::Win32(w) = handle.as_raw() else { return };
        let hwnd = w.hwnd.get() as windows_sys::Win32::Foundation::HWND;
        let running: Vec<&Arc<Shared>> = self.tabs.iter().filter(|t| t.is_running()).filter_map(|t| t.batch.as_ref()).collect();
        let progress = if running.is_empty() {
            win::Progress::None
        } else {
            let p = running.iter().map(|b| b.progress()).sum::<f64>() / running.len() as f64;
            let k = (p * 1000.0) as u64;
            if running.iter().any(|b| b.is_paused() || b.canceled()) { win::Progress::Paused(k) } else { win::Progress::Normal(k) }
        };
        taskbar.show(hwnd, progress);
    }

    fn save_settings_if_changed(&mut self) {
        if self.settings != self.saved_settings && self.last_save.elapsed() > Duration::from_millis(800) {
            if self.settings.save().is_ok() {
                self.saved_settings = self.settings.clone();
            }
            self.last_save = Instant::now();
        }
    }
}

impl App {
    fn screenshot_step(&mut self, ctx: &egui::Context) {
        let Some((path, frames)) = self.screenshot.as_mut() else { return };
        *frames += 1;
        // Wait for files being added and the window to settle, then ask for one picture; close once it is saved.
        // A script can also ask for the picture at the moment it wants (mid-batch, say) by creating `<file>.now`.
        let at = std::env::var("CONVERTFORM_SCREENSHOT_FRAMES").ok().and_then(|v| v.parse().ok()).unwrap_or(40u32).max(2);
        if *frames < at && path.with_extension("now").exists() {
            *frames = at;
        }
        let busy = self.tabs.iter().any(Tab::is_adding) || !self.scans.is_empty();
        if *frames == at && busy {
            *frames = at - 1;
        }
        if *frames == at {
            let path = path.clone();
            let done = ctx.clone();
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |image: Arc<egui::ColorImage>| {
                let [w, h] = image.resolution();
                let rgba: Vec<u8> = image.pixels().iter().flat_map(|c| c.to_array()).collect();
                if let Ok(file) = std::fs::File::create(&path) {
                    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), w as u32, h as u32);
                    encoder.set_color(png::ColorType::Rgba);
                    encoder.set_depth(png::BitDepth::Eight);
                    if let Ok(mut writer) = encoder.write_header() {
                        let _ = writer.write_image_data(&rgba);
                    }
                }
                done.send_viewport_cmd(egui::ViewportCommand::Close);
                done.request_repaint();
            })));
        }
        ctx.request_repaint_after(Duration::from_millis(30));
    }
}

fn stopping_text(running: usize) -> String {
    match running {
        0 => "Stopping…".into(),
        1 => "Stopping… 1 file to end".into(),
        n => format!("Stopping… {n} files to end"),
    }
}

const INSTALL_HOVER: &str = "Downloads the signed update, closes ConvertForm, installs it and opens it again. Your settings stay.";
const INSTALL_WAIT: &str = "After the conversions: let them finish or stop them first.";

/// Install now, in the update bar and What's new: green, like every "go" in the app.
fn install_button(ui: &mut egui::Ui, enabled: bool) -> egui::Response {
    theme::primary_button(ui, "Install now", theme::GOOD, enabled, Vec2::new(124.0, 32.0)).on_hover_text(INSTALL_HOVER).on_disabled_hover_text(INSTALL_WAIT)
}

/// A dialog in a window's frame: its margin, rounding and shadow (egui's default popup frame left almost no margin).
fn modal(ctx: &egui::Context, id: &'static str) -> egui::Modal {
    egui::Modal::new(egui::Id::unique(id)).frame(egui::Frame::window(&ctx.global_style()))
}

fn dashed_rect(painter: &egui::Painter, rect: egui::Rect, stroke: egui::Stroke) {
    let r = rect.shrink(1.0);
    let corners = [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()];
    for pair in corners.windows(2) {
        painter.extend(egui::Shape::dashed_line(&[pair[0], pair[1]], stroke, 10.0, 7.0));
    }
}

impl eframe::App for App {
    /// Everything that is not drawing; eframe calls it also while the window is minimized.
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        // Dropped files.
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect());
        if !dropped.is_empty() {
            self.add_paths(dropped);
        }
        // Files sent from another start (Send to while open).
        let sent: Vec<PathBuf> = std::mem::take(&mut *self.incoming.lock().unwrap_or_else(|e| e.into_inner()));
        if !sent.is_empty() {
            self.add_paths(sent);
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        for tab in &mut self.tabs {
            let added = tab.poll();
            if added > 0 {
                let kind = tab.kind;
                self.toast = Some((format!("Added {added} {}", kind.noun(added)), Instant::now()));
            }
        }
        self.poll_scans();
        self.settings.tab = self.current;

        // One update check a start, after the window is up (never in a development instance).
        if !self.update_checked && self.started.elapsed() > Duration::from_secs(3) {
            self.update_checked = true;
            if self.settings.check_updates && cf_core::dev_instance().is_none() {
                let updater = Arc::clone(&self.updater);
                std::thread::spawn(move || updater.check());
            }
        }

        // Closing during a batch asks first.
        if ctx.input(|i| i.viewport().close_requested()) && self.any_running() && !self.close_confirmed {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.dialog = Dialog::CloseWhileRunning;
        }
        // A batch that ends while another window is in front: the taskbar button flashes.
        let running: [bool; 3] = std::array::from_fn(|i| self.tabs[i].is_running());
        if self.was_running.iter().zip(&running).any(|(was, is)| *was && !is) && !ctx.input(|i| i.viewport().focused.unwrap_or(true)) {
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational));
        }
        self.was_running = running;
        self.finish_update(ctx);
        self.taskbar(frame);
        self.save_settings_if_changed();
        self.screenshot_step(ctx);
        if self.any_running() || self.tabs.iter().any(Tab::is_adding) || !self.scans.is_empty() || self.updater.is_downloading() || self.installing {
            ctx.request_repaint_after(Duration::from_millis(150));
        } else if !video_gpus_known() || self.settings != self.saved_settings {
            // Settings changed right after a save would otherwise wait for the next mouse move to be saved.
            ctx.request_repaint_after(Duration::from_millis(500));
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // Delete removes the selected rows; Ctrl+A selects every row.
        if ctx.input(|i| i.key_pressed(egui::Key::Delete)) && matches!(self.dialog, Dialog::None) && !ctx.egui_wants_keyboard_input() {
            self.tab_mut().remove_selected();
        }
        if ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::A)) && !ctx.egui_wants_keyboard_input() {
            let tab = self.tab_mut();
            tab.selected = tab.visible().into_iter().collect();
        }

        egui::Panel::top("header").frame(egui::Frame::new().fill(theme::BG).inner_margin(egui::Margin::symmetric(14, 4))).show(ui, |ui| self.header(ui));
        self.update_banner(ui);
        egui::Panel::bottom("footer").frame(egui::Frame::new().fill(theme::BG).inner_margin(egui::Margin::symmetric(16, 4))).show(ui, |ui| self.footer(ui));
        // "settings-column", not "settings": hints that did not wrap (0.1.0.2 and before) pushed the remembered width to
        // the maximum, so the new id starts everyone at the default once.
        egui::Panel::right("settings-column")
            .resizable(true)
            .default_size(380.0)
            .size_range(320.0..=560.0)
            .frame(egui::Frame::new().fill(theme::PANEL).inner_margin(egui::Margin::symmetric(16, 10)))
            .show(ui, |ui| {
                egui::ScrollArea::vertical().id_salt("settings-scroll").auto_shrink([false, false]).show(ui, |ui| {
                    let running = self.tab().is_running();
                    ui.add_enabled_ui(!running, |ui| {
                        panels::column(ui, self.current, &mut self.settings);
                    });
                    if running {
                        theme::hint(ui, "Settings apply to the next batch.");
                    }
                });
            });
        egui::CentralPanel::no_frame().frame(egui::Frame::new().fill(theme::BG).inner_margin(egui::Margin::symmetric(14, 8))).show(ui, |ui| {
            if self.tab().files.is_empty() && !self.scanning() {
                self.empty_state(ui);
            } else {
                self.list_area(ui);
            }
        });

        // A toast for a few seconds.
        if let Some((text, at)) = &self.toast {
            if at.elapsed() < Duration::from_secs(3) {
                egui::Area::new(egui::Id::unique("toast")).anchor(egui::Align2::CENTER_BOTTOM, Vec2::new(0.0, -96.0)).show(&ctx, |ui| {
                    egui::Frame::new().fill(theme::RAISED).stroke(egui::Stroke::new(1.0, theme::HAIRLINE_HOVER)).corner_radius(18).inner_margin(egui::Margin::symmetric(16, 8)).show(ui, |ui| {
                        ui.label(RichText::new(text).color(theme::TEXT));
                    });
                });
                ctx.request_repaint_after(Duration::from_millis(250));
            } else {
                self.toast = None;
            }
        }
        // Files being dragged over the window.
        if ctx.input(|i| !i.raw.hovered_files.is_empty()) && !self.tab().files.is_empty() {
            let rect = ctx.content_rect();
            let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("drop")));
            painter.rect_filled(rect, 0, Color32::from_black_alpha(140));
            painter.text(rect.center(), egui::Align2::CENTER_CENTER, "Drop to add", theme::semibold(26.0), Color32::WHITE);
        }
        self.dialogs(&ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        for tab in &self.tabs {
            tab.cancel();
        }
        let _ = self.settings.save();
    }
}

fn video_gpus_known() -> bool {
    cf_core::video::gpu_detection_done()
}
