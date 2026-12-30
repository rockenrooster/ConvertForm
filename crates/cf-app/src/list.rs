//! The file list: a virtualised table (only the rows on screen are drawn, so 40,000 files scroll as smoothly as 40),
//! sortable by clicking a column header, with each file's status, output size and any message.

use eframe::egui::{self, Align, Color32, Layout, RichText, Sense};
use egui_extras::{Column as TableColumn, TableBuilder};

use cf_core::batch::Status;
use cf_core::input::Kind;
use cf_core::util::human_bytes;

use crate::tab::{Column, Filter, Tab};
use crate::theme;

/// What the user asked for from the list this frame.
#[derive(Default)]
pub struct ListAction {
    pub open: Option<std::path::PathBuf>,
    pub show: Option<std::path::PathBuf>,
    pub remove_selected: bool,
    /// Remove this row (right-clicked outside the selection).
    pub remove_row: Option<usize>,
}

fn status_cell(ui: &mut egui::Ui, tab: &Tab, index: usize, accent: Color32) {
    let Some(batch) = tab.batch.as_ref().filter(|b| index < b.total()) else {
        ui.label(RichText::new("·").color(theme::FAINT));
        return;
    };
    let message = batch.message(index);
    let response = match batch.status(index) {
        Status::Pending if batch.canceled() => ui.label(RichText::new("Not started").color(theme::FAINT)),
        Status::Running if batch.canceled() => ui.label(RichText::new("Stopping…").color(theme::CAUTION)),
        Status::Pending => ui.label(RichText::new("Waiting").color(theme::FAINT)),
        Status::Running => {
            let fraction = batch.fraction(index);
            let response = ui
                .horizontal_centered(|ui| {
                    ui.set_width(ui.available_width().min(150.0));
                    let bar_width = (ui.available_width() - 44.0).max(30.0);
                    ui.allocate_ui(egui::vec2(bar_width, 6.0), |ui| theme::bar(ui, fraction, accent, 6.0));
                    ui.label(RichText::new(format!("{:.0}%", fraction * 100.0)).color(accent).size(theme::SMALL));
                })
                .response;
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(120));
            response
        }
        Status::Done => {
            let input = tab.files.get(index).map_or(0, |f| f.size);
            let output = batch.output_size(index);
            let change = if input > 0 { (output as f64 / input as f64 - 1.0) * 100.0 } else { 0.0 };
            let (sign, color) = if change <= 0.0 { ("", theme::GOOD) } else { ("+", theme::CAUTION) };
            let mark = if message.is_some() { "✓ ⓘ" } else { "✓" };
            ui.label(RichText::new(format!("{mark} {}  {sign}{change:.0}%", human_bytes(output))).color(color))
        }
        Status::Skipped => ui.label(RichText::new("Skipped").color(theme::QUIET)),
        Status::Failed => ui.label(RichText::new("✕ Failed").color(theme::ERROR)),
        Status::Canceled => ui.label(RichText::new("Canceled").color(theme::QUIET)),
    };
    if let Some(message) = message {
        response.on_hover_text(message);
    }
}

pub fn show(ui: &mut egui::Ui, tab: &mut Tab) -> ListAction {
    let mut action = ListAction::default();
    let accent = theme::accent(tab.kind);
    let rows = tab.visible();
    let video = tab.kind == Kind::Video;
    let row_height = 26.0;
    let mut sort_click: Option<Column> = None;
    let mut clicked: Option<(usize, egui::Modifiers)> = None;
    let mut wanted: Vec<usize> = Vec::new();

    let header = |ui: &mut egui::Ui, title: &str, column: Column, sort: Option<(Column, bool)>, click: &mut Option<Column>| {
        let arrow = match sort {
            Some((c, true)) if c == column => " ▲",
            Some((c, false)) if c == column => " ▼",
            _ => "",
        };
        let response = ui.add(egui::Label::new(RichText::new(format!("{title}{arrow}")).font(theme::semibold(12.0)).color(theme::QUIET)).sense(Sense::click()));
        if response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if response.clicked() {
            *click = Some(column);
        }
    };

    // Status (progress bars, messages) gets its width first, then Size and the video facts; Name and Folder share the
    // rest. (Sharing the width first pushed Status past the edge on the Video tab at the default window size.)
    let available = ui.available_width();
    let (size, status, gaps) = (78.0, 170.0, 30.0);
    let info = if video { (available - size - status - gaps - 260.0).clamp(80.0, 230.0) } else { 0.0 };
    let shared = (available - size - info - status - gaps).max(160.0);
    let mut builder = TableBuilder::new(ui)
        .striped(true)
        .resizable(true)
        .sense(Sense::click())
        .cell_layout(Layout::left_to_right(Align::Center))
        .column(TableColumn::initial(shared * 0.6).at_least(120.0).clip(true))
        .column(TableColumn::initial(shared * 0.4).at_least(60.0).clip(true))
        .column(TableColumn::initial(size).at_least(60.0));
    if video {
        builder = builder.column(TableColumn::initial(info).at_least(80.0).clip(true));
    }
    // Not resizable, so it keeps filling the width left when the window is resized.
    builder = builder.column(TableColumn::remainder().at_least(120.0).clip(true).resizable(false));
    let sort = tab.sort;
    let running = tab.is_running();
    let selected_rows = tab.selected.clone();
    builder
        .header(24.0, |mut row| {
            row.col(|ui| header(ui, "Name", Column::Name, sort, &mut sort_click));
            row.col(|ui| header(ui, "Folder", Column::Folder, sort, &mut sort_click));
            row.col(|ui| header(ui, "Size", Column::Size, sort, &mut sort_click));
            if video {
                row.col(|ui| {
                    ui.label(RichText::new("Video").font(theme::semibold(12.0)).color(theme::QUIET));
                });
            }
            row.col(|ui| header(ui, "Status", Column::Status, sort, &mut sort_click));
        })
        .body(|body| {
            body.rows(row_height, rows.len(), |mut row| {
                let index = rows[row.index()];
                let Some(file) = tab.files.get(index) else { return };
                row.set_selected(selected_rows.contains(&index));
                let name = file.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let folder = file.relative.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
                row.col(|ui| {
                    ui.label(RichText::new(&name).color(theme::TEXT)).on_hover_text(file.path.display().to_string());
                });
                row.col(|ui| {
                    ui.label(RichText::new(&folder).color(theme::QUIET));
                });
                row.col(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(human_bytes(file.size)).color(theme::QUIET));
                    });
                });
                if video {
                    row.col(|ui| match tab.facts.get(&file.path) {
                        Some(facts) => {
                            ui.label(RichText::new(facts).color(theme::QUIET).size(theme::SMALL));
                        }
                        None => {
                            wanted.push(index);
                            ui.label(RichText::new("…").color(theme::FAINT));
                        }
                    });
                }
                row.col(|ui| status_cell(ui, tab, index, accent));
                let response = row.response();
                if response.clicked() {
                    clicked = Some((index, response.ctx.input(|i| i.modifiers)));
                }
                if response.double_clicked() {
                    // The output when it exists, else the original.
                    let output = tab.batch.as_ref().filter(|b| index < b.total() && b.status(index) == Status::Done).map(|b| b.jobs[index].output.clone());
                    action.open = Some(output.unwrap_or_else(|| file.path.clone()));
                }
                response.context_menu(|ui| {
                    if ui.button("Open").clicked() {
                        action.open = Some(file.path.clone());
                        ui.close();
                    }
                    if ui.button("Show in folder").clicked() {
                        action.show = Some(file.path.clone());
                        ui.close();
                    }
                    if let Some(output) = tab.batch.as_ref().filter(|b| index < b.total() && b.status(index) == Status::Done).map(|b| b.jobs[index].output.clone()) {
                        if ui.button("Open the converted file").clicked() {
                            action.open = Some(output.clone());
                            ui.close();
                        }
                        if ui.button("Show the converted file").clicked() {
                            action.show = Some(output);
                            ui.close();
                        }
                    }
                    ui.separator();
                    if ui.add_enabled(!running, egui::Button::new("Remove from the list")).clicked() {
                        if selected_rows.contains(&index) {
                            action.remove_selected = true;
                        } else {
                            action.remove_row = Some(index);
                        }
                        ui.close();
                    }
                });
            });
        });

    if let Some(column) = sort_click {
        tab.sort = match tab.sort {
            Some((c, ascending)) if c == column => Some((c, !ascending)),
            _ => Some((column, true)),
        };
        tab.resort();
    }
    if let Some((index, modifiers)) = clicked {
        if modifiers.shift {
            let anchor = tab.anchor.unwrap_or(index);
            let (a, b) = (rows.iter().position(|&r| r == anchor).unwrap_or(0), rows.iter().position(|&r| r == index).unwrap_or(0));
            if !modifiers.ctrl {
                tab.selected.clear();
            }
            for &r in &rows[a.min(b)..=a.max(b)] {
                tab.selected.insert(r);
            }
        } else if modifiers.ctrl {
            if !tab.selected.remove(&index) {
                tab.selected.insert(index);
            }
            tab.anchor = Some(index);
        } else {
            tab.selected.clear();
            tab.selected.insert(index);
            tab.anchor = Some(index);
        }
    }
    if !wanted.is_empty() {
        tab.want_facts(wanted.into_iter());
    }
    if let Some(index) = action.remove_row.take() {
        tab.selected.clear();
        tab.selected.insert(index);
        action.remove_selected = true;
    }
    action
}

/// The chips above the list: All, Failed (n), Notes (n).
pub fn filters(ui: &mut egui::Ui, tab: &mut Tab) {
    let (failed, notes) = tab
        .batch
        .as_ref()
        .map(|b| (b.failed.load(std::sync::atomic::Ordering::Relaxed), b.message_count()))
        .unwrap_or((0, 0));
    let chip = |ui: &mut egui::Ui, selected: bool, text: String, color: Color32| {
        let text = RichText::new(text).size(theme::SMALL).color(if selected { Color32::WHITE } else { color });
        ui.add(egui::Button::new(text).selected(selected).corner_radius(12).min_size(egui::vec2(0.0, 22.0)))
    };
    if chip(ui, tab.filter == Filter::All, format!("All {}", tab.files.len()), theme::QUIET).clicked() {
        tab.filter = Filter::All;
    }
    if failed > 0 && chip(ui, tab.filter == Filter::Failed, format!("Failed {failed}"), theme::ERROR).clicked() {
        tab.filter = Filter::Failed;
    }
    if notes > 0 && chip(ui, tab.filter == Filter::Notes, format!("Messages {notes}"), theme::CAUTION).clicked() {
        tab.filter = Filter::Notes;
    }
    if tab.filter == Filter::Failed && failed == 0 || tab.filter == Filter::Notes && notes == 0 {
        tab.filter = Filter::All;
    }
}
