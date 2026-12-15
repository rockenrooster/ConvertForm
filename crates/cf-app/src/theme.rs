//! Every colour, size and radius in one place, and the egui style built from them. Dark, quiet surfaces; one accent
//! per tab (teal images, blue audio, violet video, as in the icon); hover and pressed states meant to be seen.

use eframe::egui::{self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Shadow, Stroke, TextStyle, Vec2, style::WidgetVisuals};

use cf_core::input::Kind;

pub const BG: Color32 = Color32::from_rgb(0x0A, 0x0E, 0x16);
pub const PANEL: Color32 = Color32::from_rgb(0x10, 0x16, 0x22);
/// A group of settings, a step up from the panel.
pub const CARD: Color32 = Color32::from_rgb(0x15, 0x1C, 0x2B);
pub const RAISED: Color32 = Color32::from_rgb(0x1B, 0x24, 0x37);
pub const ROW_ALT: Color32 = Color32::from_rgb(0x13, 0x1A, 0x28);
pub const HOVER: Color32 = Color32::from_rgb(0x27, 0x34, 0x52);
pub const PRESSED: Color32 = Color32::from_rgb(0x34, 0x45, 0x6E);
pub const HAIRLINE: Color32 = Color32::from_rgb(0x23, 0x2D, 0x44);
pub const HAIRLINE_HOVER: Color32 = Color32::from_rgb(0x6A, 0x7B, 0xA6);
pub const TEXT: Color32 = Color32::from_rgb(0xE7, 0xEB, 0xF4);
pub const QUIET: Color32 = Color32::from_rgb(0x8C, 0x96, 0xAD);
pub const FAINT: Color32 = Color32::from_rgb(0x5C, 0x66, 0x7E);
pub const GOOD: Color32 = Color32::from_rgb(0x3D, 0xD6, 0x8C);
pub const CAUTION: Color32 = Color32::from_rgb(0xF5, 0xB8, 0x4A);
pub const ERROR: Color32 = Color32::from_rgb(0xF2, 0x64, 0x7A);

pub const TEAL: Color32 = Color32::from_rgb(0x2D, 0xD4, 0xBF);
pub const BLUE: Color32 = Color32::from_rgb(0x5C, 0x7C, 0xFF);
pub const VIOLET: Color32 = Color32::from_rgb(0xA8, 0x6C, 0xFF);

pub const R_PANEL: u8 = 10;
pub const R_CONTROL: u8 = 6;
pub const BODY: f32 = 14.0;
pub const SMALL: f32 = 12.0;
pub const HEADING: f32 = 18.0;

pub fn accent(kind: Kind) -> Color32 {
    match kind {
        Kind::Image => TEAL,
        Kind::Audio => BLUE,
        Kind::Video => VIOLET,
    }
}

pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}

/// Segoe UI Variable (Windows 11), else Segoe UI (Windows 10), else egui's own font.
fn system_font(names: &[&str]) -> Option<Vec<u8>> {
    let dir = std::env::var_os("WINDIR").map(std::path::PathBuf::from).unwrap_or_else(|| "C:\\Windows".into()).join("Fonts");
    names.iter().find_map(|name| std::fs::read(dir.join(name)).ok())
}

pub fn install(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let mut semibold_family = Vec::new();
    if let Some(bytes) = system_font(&["seguisb.ttf", "SegUIVar.ttf"]) {
        fonts.font_data.insert("semibold".into(), FontData::from_owned(bytes).into());
        semibold_family.push("semibold".to_string());
    }
    if let Some(bytes) = system_font(&["SegUIVar.ttf", "segoeui.ttf"]) {
        fonts.font_data.insert("body".into(), FontData::from_owned(bytes).into());
        fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "body".into());
    }
    // Symbols the UI uses (arrows, checks) from Segoe UI Symbol when present.
    if let Some(bytes) = system_font(&["seguisym.ttf"]) {
        fonts.font_data.insert("symbols".into(), FontData::from_owned(bytes).into());
        fonts.families.entry(FontFamily::Proportional).or_default().push("symbols".into());
    }
    semibold_family.extend(fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default());
    fonts.families.insert(FontFamily::Name("semibold".into()), semibold_family);
    ctx.set_fonts(fonts);

    ctx.all_styles_mut(|style| {
        style.text_styles = [
            (TextStyle::Heading, semibold(HEADING)),
            (TextStyle::Body, FontId::proportional(BODY)),
            (TextStyle::Button, FontId::proportional(BODY)),
            (TextStyle::Small, FontId::proportional(SMALL)),
            (TextStyle::Monospace, FontId::monospace(13.0)),
        ]
        .into();
        style.spacing.item_spacing = Vec2::new(8.0, 7.0);
        style.spacing.button_padding = Vec2::new(12.0, 5.0);
        style.spacing.interact_size = Vec2::new(36.0, 28.0);
        style.spacing.slider_width = 170.0;
        style.spacing.combo_width = 190.0;
        style.spacing.window_margin = Margin::same(16);
        style.spacing.scroll.floating = true;
        style.animation_time = 0.1;

        let v = &mut style.visuals;
        *v = egui::Visuals::dark();
        v.panel_fill = PANEL;
        v.window_fill = RAISED;
        v.window_stroke = Stroke::new(1.0, HAIRLINE);
        v.window_corner_radius = CornerRadius::same(R_PANEL);
        v.window_shadow = Shadow { offset: [0, 8], blur: 28, spread: 0, color: Color32::from_black_alpha(140) };
        v.popup_shadow = Shadow { offset: [0, 4], blur: 14, spread: 0, color: Color32::from_black_alpha(110) };
        v.menu_corner_radius = CornerRadius::same(R_CONTROL);
        v.extreme_bg_color = BG;
        v.faint_bg_color = ROW_ALT;
        v.hyperlink_color = BLUE;
        v.warn_fg_color = CAUTION;
        v.error_fg_color = ERROR;
        v.selection.bg_fill = BLUE.gamma_multiply(0.45);
        v.selection.stroke = Stroke::new(1.0, BLUE);
        v.text_cursor.stroke = Stroke::new(2.0, TEAL);
        v.slider_trailing_fill = true;

        let control = |fill: Color32, stroke: Color32, text: Color32| WidgetVisuals {
            bg_fill: fill,
            weak_bg_fill: fill,
            bg_stroke: Stroke::new(1.0, stroke),
            corner_radius: CornerRadius::same(R_CONTROL),
            fg_stroke: Stroke::new(1.5, text),
            expansion: 0.0,
        };
        v.widgets.noninteractive = control(PANEL, HAIRLINE, TEXT);
        v.widgets.inactive = control(RAISED, HAIRLINE, TEXT);
        v.widgets.hovered = control(HOVER, HAIRLINE_HOVER, Color32::WHITE);
        v.widgets.active = control(PRESSED, BLUE, Color32::WHITE);
        v.widgets.open = control(PRESSED, BLUE, Color32::WHITE);
    });
}

/// A small letter-spaced capital label for sections.
pub fn section(ui: &mut egui::Ui, text: &str) {
    let mut job = egui::text::LayoutJob::default();
    job.append(&text.to_uppercase(), 0.0, egui::TextFormat { font_id: semibold(11.0), color: QUIET, extra_letter_spacing: 1.4, ..Default::default() });
    ui.add_space(10.0);
    ui.label(job);
    ui.add_space(1.0);
}

/// A rounded card holding one group of settings, as wide as the column.
pub fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0, HAIRLINE))
        .corner_radius(CornerRadius::same(R_PANEL))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// Choices side by side in one rounded control, the chosen one filled. `value` changes when another is clicked.
pub fn segmented<T: PartialEq + Copy>(ui: &mut egui::Ui, value: &mut T, items: &[(T, &str)]) -> bool {
    let mut changed = false;
    egui::Frame::new().fill(BG).stroke(Stroke::new(1.0, HAIRLINE)).corner_radius(CornerRadius::same(R_CONTROL)).inner_margin(Margin::same(2)).show(ui, |ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        let gaps = 2.0 * (items.len() as f32 - 1.0);
        let each = ((ui.available_width() - gaps) / items.len() as f32).floor().max(40.0);
        ui.horizontal(|ui| {
            for (item, text) in items {
                let on = *value == *item;
                let label = egui::RichText::new(*text).color(if on { Color32::WHITE } else { QUIET });
                if ui.add_sized([each, 24.0], egui::Button::selectable(on, label)).clicked() && !on {
                    *value = *item;
                    changed = true;
                }
            }
        });
    });
    changed
}

/// Quiet explanatory text.
pub fn hint(ui: &mut egui::Ui, text: &str) {
    // Wrapped even in a grid row (where text would otherwise widen the settings column past its edge).
    ui.add(egui::Label::new(egui::RichText::new(text).size(SMALL).color(QUIET)).wrap());
}

/// A call-to-action button in `color` (a tab's accent; green for Install now), with clear hover and pressed states.
pub fn primary_button(ui: &mut egui::Ui, text: &str, color: Color32, enabled: bool, size: Vec2) -> egui::Response {
    let fill = if enabled { color } else { color.gamma_multiply(0.35) };
    let text_color = if enabled { Color32::from_rgb(0x08, 0x0C, 0x14) } else { FAINT };
    let button = egui::Button::new(egui::RichText::new(text).font(semibold(15.0)).color(text_color))
        .fill(fill)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(8))
        .min_size(size);
    let response = ui.add_enabled(enabled, button);
    if enabled && (response.hovered() || response.is_pointer_button_down_on()) {
        // Lighter on hover, darker while pressed: seen at a glance.
        let tint = if response.is_pointer_button_down_on() { Color32::from_black_alpha(70) } else { Color32::from_white_alpha(46) };
        ui.painter().rect_filled(response.rect, CornerRadius::same(8), tint);
        ui.painter().rect_stroke(response.rect, CornerRadius::same(8), Stroke::new(1.5, Color32::WHITE), egui::StrokeKind::Inside);
    }
    response
}

/// A thin progress bar in `color`.
pub fn bar(ui: &mut egui::Ui, fraction: f32, color: Color32, height: f32) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    let radius = CornerRadius::same((height / 2.0) as u8);
    painter.rect_filled(rect, radius, RAISED);
    let mut filled = rect;
    filled.set_width(rect.width() * fraction.clamp(0.0, 1.0));
    if filled.width() > 0.5 {
        painter.rect_filled(filled, radius, color);
    }
    response
}
