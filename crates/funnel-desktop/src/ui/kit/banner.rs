use super::buttons::link;
use crate::ui::theme::{c, font, stroke, tint, BORDER_45, FILL_8};
use egui::{Color32, Frame, Label, Margin, RichText, Ui};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BannerKind {
    Ok,
    Error,
    Warning,
    /// Something Funnel did by itself; nothing to decide.
    Info,
}

impl BannerKind {
    pub fn color(self) -> Color32 {
        match self {
            BannerKind::Ok => c::OK,
            BannerKind::Error => c::ERR,
            BannerKind::Warning => c::ACCENT,
            BannerKind::Info => c::RPC,
        }
    }
}

#[derive(Default)]
pub struct BannerOutcome {
    pub action: bool,
    pub closed: bool,
}

/// Below this the sentence moves to its own line under the label.
const MIN_SENTENCE: f32 = 220.0;

/// Status banner (rule 3):
/// `[LABEL] [sentence] [meta] [action] [×]`, border 45%, fill 8%, radius 4.
/// In a narrow pane the sentence wraps on its own line, full width.
pub fn banner(
    ui: &mut Ui,
    kind: BannerKind,
    label: &str,
    sentence: &str,
    meta: Option<&str>,
    action: Option<&str>,
    closable: bool,
) -> BannerOutcome {
    let color = kind.color();
    let mut out = BannerOutcome::default();
    Frame::new()
        .fill(tint(color, FILL_8))
        .stroke(stroke(1.0, tint(color, BORDER_45)))
        .corner_radius(4)
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let painter = ui.painter();
            let width = |text: &str, f: egui::FontId| painter.layout_no_wrap(text.to_string(), f, color).size().x;
            // What sits beside the sentence on the first line.
            let mut beside = width(label, font::mono_strong(12.0)) + 12.0;
            let right = [
                closable.then(|| width("×", font::sans(font::BODY))),
                action.map(|a| width(a, font::sans(font::BODY))),
                meta.map(|m| width(m, font::mono(11.5))),
            ];
            for w in right.into_iter().flatten() {
                beside += w + 14.0;
            }
            let mut room = ui.available_width() - beside - 12.0;
            // Not even the label fits beside them (`401 Unauthorized` in a
            // small window): the meta goes under the sentence.
            let crowded = meta.filter(|_| room < 0.0);
            let meta = meta.filter(|_| crowded.is_none());
            if let Some(m) = crowded {
                room += width(m, font::mono(11.5)) + 14.0;
            }
            // A reason the server made up can be any length.
            let label_w = width(label, font::mono_strong(12.0)) + room.min(0.0);
            // Inline when it fits on one line, or has room to wrap readably.
            let inline = room >= MIN_SENTENCE.min(width(sentence, font::sans(font::BODY)));
            let text = |ui: &mut Ui| {
                ui.add(
                    Label::new(RichText::new(sentence).font(font::sans(font::BODY)).color(c::TEXT))
                        .wrap()
                        .selectable(true),
                );
            };
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Min), |ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                let label = super::elided(ui, label, font::mono_strong(12.0), color, label_w.ceil());
                ui.add(Label::new(label).selectable(false));
                if inline {
                    ui.allocate_ui_with_layout(
                        egui::vec2(room, 0.0),
                        egui::Layout::top_down(egui::Align::LEFT),
                        |ui| {
                            ui.set_width(room);
                            text(ui);
                        },
                    );
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.x = 14.0;
                    if closable && link(ui, "×", c::MUTED).clicked() {
                        out.closed = true;
                    }
                    if let Some(a) = action {
                        if link(ui, a, c::ACCENT).clicked() {
                            out.action = true;
                        }
                    }
                    if let Some(m) = meta {
                        ui.add(Label::new(RichText::new(m).font(font::mono(11.5)).color(c::MUTED)).selectable(false));
                    }
                });
            });
            if !inline {
                ui.add_space(4.0);
                text(ui);
            }
            if let Some(m) = crowded {
                ui.add_space(2.0);
                ui.label(RichText::new(m).font(font::mono(11.5)).color(c::MUTED));
            }
        });
    out
}
