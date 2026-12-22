//! egui widgets for screens 06.8–06.12. Colors and sizes follow
//! "Funnel Handoff" (ui/theme.rs). Written against egui 0.31.

use std::path::PathBuf;

use egui::{RichText, Sense, Ui};

use crate::model::{Example, LiveResponse, ResponseSnapshot};

mod c {
    use egui::Color32 as C;
    pub const PANEL: C = C::from_rgb(0x18, 0x19, 0x1b);
    pub const INPUT: C = C::from_rgb(0x23, 0x24, 0x27);
    pub const SELECTED: C = C::from_rgb(0x2a, 0x2c, 0x30);
    pub const LINE: C = C::from_rgb(0x2e, 0x30, 0x34);
    pub const LINE_STRONG: C = C::from_rgb(0x3a, 0x3c, 0x40);
    pub const BORDER_HOT: C = C::from_rgb(0x5d, 0x60, 0x66);
    pub const TEXT: C = C::from_rgb(0xd6, 0xd7, 0xd9);
    pub const MUTED: C = C::from_rgb(0x8a, 0x8d, 0x92);
    pub const ACCENT: C = C::from_rgb(0xe4, 0xac, 0x59);
    pub const INFO: C = C::from_rgb(0x5f, 0xc8, 0xd8);
    pub const OK: C = C::from_rgb(0x7c, 0xcd, 0x8e);
    pub const ERR: C = C::from_rgb(0xf0, 0x7f, 0x77);
}

/// What the user picked in the Save Response menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveAction {
    SaveAsExample,
    SaveToFile,
}

/// 06.8 / 06.10 — "Save Response ▾" in the response panel header: height
/// 22, padding 3/10, border `line.strong`, radius 3, text 11.5. The menu is
/// 240 wide; each item has a title (12.5) and a description (11, muted).
/// Disabled until there is a response. "Save as example" is disabled for
/// binary REST bodies, with a tooltip saying why.
pub fn save_response_menu(ui: &mut Ui, live: Option<&LiveResponse>, request_name: &str) -> Option<SaveAction> {
    let mut picked = None;
    let enabled = live.is_some();
    let popup = ui.make_persistent_id("save_response_menu");
    let open = ui.memory(|m| m.is_popup_open(popup));

    let font = egui::FontId::proportional(11.5);
    let label = ui
        .painter()
        .layout_no_wrap("Save Response".into(), font.clone(), c::TEXT);
    let size = egui::vec2(10.0 + label.size().x + 6.0 + 8.0 + 10.0, 22.0);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    let hot = enabled && (open || resp.hovered());
    if hot {
        ui.painter().rect_filled(rect, 3.0, c::SELECTED);
    }
    ui.painter().rect_stroke(
        rect,
        3.0,
        egui::Stroke::new(1.0_f32, if hot { c::BORDER_HOT } else { c::LINE_STRONG }),
        egui::StrokeKind::Inside,
    );
    let text_color = if enabled { c::TEXT } else { c::MUTED };
    let y = rect.center().y - label.size().y / 2.0;
    let arrow_x = rect.min.x + 10.0 + label.size().x + 6.0;
    ui.painter().galley(egui::pos2(rect.min.x + 10.0, y), label, text_color);
    ui.painter().text(
        egui::pos2(arrow_x, rect.center().y),
        egui::Align2::LEFT_CENTER,
        "▾",
        font,
        c::MUTED,
    );
    let resp = if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp.on_hover_text("Send the request first")
    };
    if resp.clicked() {
        ui.memory_mut(|m| m.toggle_popup(popup));
    }

    let live = live?;
    let can_example = live.can_save_as_example();
    let file_desc = match &live.snapshot {
        ResponseSnapshot::Grpc { .. } => "Message as .json".to_string(),
        ResponseSnapshot::Rest { .. } => format!("Body as .{}", crate::export::extension(live)),
    };
    egui::popup::popup_below_widget(ui, popup, &resp, egui::PopupCloseBehavior::CloseOnClick, |ui| {
        ui.set_width(240.0);
        ui.spacing_mut().item_spacing.y = 0.0;
        let example = menu_item(
            ui,
            "Save as example",
            &format!("Keeps request + response under {request_name}"),
            can_example,
        );
        if !can_example {
            example.on_hover_text("Binary response. Use Save response to file.");
        } else if example.clicked() {
            picked = Some(SaveAction::SaveAsExample);
        }
        if menu_item(ui, "Save response to file", &file_desc, true).clicked() {
            picked = Some(SaveAction::SaveToFile);
        }
    });
    if picked.is_some() {
        ui.memory_mut(|m| m.close_popup());
    }
    picked
}

/// One menu row: title, and a muted description under it.
fn menu_item(ui: &mut Ui, title: &str, desc: &str, enabled: bool) -> egui::Response {
    let width = ui.available_width().max(240.0);
    let title_g = ui
        .painter()
        .layout(title.into(), egui::FontId::proportional(12.5), c::TEXT, width - 24.0);
    let desc_g = ui
        .painter()
        .layout(desc.into(), egui::FontId::proportional(11.0), c::MUTED, width - 24.0);
    let height = 8.0 + title_g.size().y + 2.0 + desc_g.size().y + 8.0;
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, height), sense);
    if enabled && resp.hovered() {
        ui.painter().rect_filled(rect, 0.0, c::SELECTED);
    }
    let alpha = if enabled { 1.0 } else { 0.45 };
    let title_y = rect.min.y + 8.0;
    ui.painter().galley(
        egui::pos2(rect.min.x + 12.0, title_y),
        title_g.clone(),
        c::TEXT.gamma_multiply(alpha),
    );
    ui.painter().galley(
        egui::pos2(rect.min.x + 12.0, title_y + title_g.size().y + 2.0),
        desc_g,
        c::MUTED.gamma_multiply(alpha),
    );
    if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    }
}

/// 06.12 — native save dialog. Returns None when the user cancels.
pub fn pick_save_path(live: &LiveResponse) -> Option<PathBuf> {
    rfd::FileDialog::new()
        .set_file_name(crate::export::suggested_file_name(live))
        .save_file()
}

/// 06.9 / 06.11 — one "e.g." row under a request in the sidebar.
/// `indent` = the request row's indent + 16.
pub fn example_row(ui: &mut Ui, name: &str, selected: bool, indent: f32) -> egui::Response {
    let height = 24.0;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), height), Sense::click());
    let painter = ui.painter_at(rect);
    if selected {
        painter.rect_filled(rect, 0.0, c::SELECTED);
        painter.rect_filled(
            egui::Rect::from_min_size(rect.min, egui::vec2(2.0, height)),
            0.0,
            c::ACCENT,
        );
    } else if resp.hovered() {
        painter.rect_filled(rect, 0.0, c::INPUT);
    }
    let y = rect.center().y;
    let x = rect.min.x + indent;
    painter.text(
        egui::pos2(x, y),
        egui::Align2::LEFT_CENTER,
        "e.g.",
        egui::FontId::monospace(10.0),
        c::MUTED,
    );
    painter.text(
        egui::pos2(x + 30.0, y),
        egui::Align2::LEFT_CENTER,
        name,
        egui::FontId::proportional(12.0),
        if selected { c::TEXT } else { c::MUTED },
    );
    resp
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum RespTab {
    Body,
    Headers,
    Trailers,
}

/// 06.9 / 06.11 — right side of the example tab: the response as it was
/// saved, to read, select and copy.
pub struct ExampleView {
    pub example: Example,
    tab: RespTab,
}

impl ExampleView {
    pub fn new(example: Example) -> Self {
        Self {
            example,
            tab: RespTab::Body,
        }
    }

    /// True when "Delete example" was clicked.
    pub fn show(&mut self, ui: &mut Ui) -> bool {
        let mut delete = false;

        // Header: tabs left, status right (36 high).
        ui.horizontal(|ui| {
            ui.set_min_height(36.0);
            let is_grpc = matches!(self.example.response, ResponseSnapshot::Grpc { .. });
            ui.spacing_mut().item_spacing.x = 18.0;
            let first = if is_grpc { "Example response" } else { "Body" };
            tab(ui, &mut self.tab, RespTab::Body, first);
            let n_headers = match &self.example.response {
                ResponseSnapshot::Rest { headers, .. } => headers.len(),
                ResponseSnapshot::Grpc { metadata, .. } => metadata.len(),
            };
            let headers = if is_grpc { "Metadata" } else { "Headers" };
            tab(ui, &mut self.tab, RespTab::Headers, &format!("{headers} {n_headers}"));
            if let ResponseSnapshot::Grpc { trailers, .. } = &self.example.response {
                let n = trailers.len();
                tab(ui, &mut self.tab, RespTab::Trailers, &format!("Trailers {n}"));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // As tall as the other small controls in the header (22).
                ui.spacing_mut().interact_size.y = 22.0;
                ui.spacing_mut().button_padding = egui::vec2(8.0, 2.0);
                let resp = &self.example.response;
                let color = if resp.is_success() { c::OK } else { c::ERR };
                ui.label(RichText::new(resp.status_label()).monospace().color(color));
                ui.label(RichText::new("Status").size(11.0).color(c::MUTED));
            });
        });
        ui.separator();

        // Banner: makes clear this is not the live request.
        egui::Frame::new()
            .fill(c::PANEL)
            .stroke(egui::Stroke::new(1.0_f32, c::LINE))
            .corner_radius(4)
            .inner_margin(egui::Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new("e.g.").monospace().size(10.0).color(c::MUTED));
                    let note = "This is an example, kept as it was saved. It does not change the request.";
                    ui.label(RichText::new(note).color(c::MUTED));
                });
            });
        ui.add_space(8.0);

        // The content takes what is left above the footer and scrolls in it,
        // so the footer never covers the last lines.
        const FOOTER_H: f32 = 36.0;
        let height = (ui.available_height() - FOOTER_H).max(80.0);
        egui::ScrollArea::vertical()
            .id_salt(("example_content", self.tab))
            .max_height(height)
            .min_scrolled_height(height)
            .auto_shrink([false, false])
            .show(ui, |ui| match self.tab {
                RespTab::Body => {
                    let text = match &self.example.response {
                        ResponseSnapshot::Rest { body, .. } => body,
                        ResponseSnapshot::Grpc { message, .. } => message,
                    };
                    // A `&str` buffer can be selected and copied, not changed.
                    let mut shown: &str = text.as_str();
                    ui.add(
                        egui::TextEdit::multiline(&mut shown)
                            .code_editor()
                            .desired_width(f32::INFINITY)
                            .min_size(egui::vec2(0.0, height)),
                    );
                }
                RespTab::Headers => {
                    let pairs = match &self.example.response {
                        ResponseSnapshot::Rest { headers, .. } => headers,
                        ResponseSnapshot::Grpc { metadata, .. } => metadata,
                    };
                    pairs_view(ui, "example_headers", pairs);
                }
                RespTab::Trailers => {
                    if let ResponseSnapshot::Grpc { trailers, .. } = &self.example.response {
                        pairs_view(ui, "example_trailers", trailers);
                    }
                }
            });

        // Footer, under the content.
        ui.separator();
        {
            ui.horizontal(|ui| {
                // Copy acts on the body only.
                if self.tab == RespTab::Body && link(ui, "Copy").clicked() {
                    let text = match &self.example.response {
                        ResponseSnapshot::Rest { body, .. } => body.clone(),
                        ResponseSnapshot::Grpc { message, .. } => message.clone(),
                    };
                    ui.ctx().copy_text(text);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if link(ui, "Delete example").clicked() {
                        delete = true;
                    }
                });
            });
        }

        delete
    }
}

/// A header tab: text 12.5, muted until picked, then an accent line under it.
fn tab(ui: &mut Ui, current: &mut RespTab, value: RespTab, label: &str) {
    let on = *current == value;
    let galley = ui.painter().layout_no_wrap(
        label.into(),
        egui::FontId::proportional(12.5),
        if on { c::TEXT } else { c::MUTED },
    );
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(galley.size().x, 36.0), Sense::click());
    ui.painter().galley(
        egui::pos2(rect.min.x, rect.center().y - galley.size().y / 2.0),
        galley,
        c::TEXT,
    );
    if on {
        ui.painter().rect_filled(
            egui::Rect::from_min_max(egui::pos2(rect.min.x, rect.max.y - 2.0), rect.max),
            0.0,
            c::ACCENT,
        );
    }
    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
        *current = value;
    }
}

/// Small text action in the footer (11.5, muted, brighter on hover).
fn link(ui: &mut Ui, text: &str) -> egui::Response {
    let galley = ui
        .painter()
        .layout_no_wrap(text.into(), egui::FontId::proportional(11.5), c::MUTED);
    let (rect, resp) = ui.allocate_exact_size(galley.size(), Sense::click());
    let color = if resp.hovered() { c::TEXT } else { c::MUTED };
    ui.painter().galley(rect.min, galley, color);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Headers / metadata / trailers as rows: key (35%), value (the rest).
/// Fixed widths: in an egui Grid an "infinite" column shrinks to nothing.
fn pairs_view(ui: &mut Ui, id: &str, pairs: &[(String, String)]) {
    const GAP: f32 = 8.0;
    // A TextEdit adds its margin (4 a side) to the width it is given.
    const MARGIN: f32 = 8.0;
    let width = ui.available_width();
    let key_w = (width * 0.35).clamp(120.0, 320.0);
    let value_w = (width - key_w - GAP).max(80.0);
    for (i, (k, v)) in pairs.iter().enumerate() {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            // A `&str` buffer can be selected and copied, not changed.
            let (mut key, mut value): (&str, &str) = (k, v);
            ui.add(
                egui::TextEdit::singleline(&mut key)
                    .id_salt((id, "key", i))
                    .font(egui::TextStyle::Monospace)
                    .text_color(c::INFO)
                    .desired_width(key_w - MARGIN),
            );
            ui.add(
                egui::TextEdit::singleline(&mut value)
                    .id_salt((id, "value", i))
                    .font(egui::TextStyle::Monospace)
                    .desired_width(value_w - MARGIN),
            );
        });
        ui.add_space(4.0);
    }
}
