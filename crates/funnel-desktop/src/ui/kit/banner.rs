use super::buttons::link;
use crate::ui::theme::{c, font, stroke, tint, BORDER_45, FILL_8};
use egui::{Color32, Frame, Label, Margin, RichText, Ui};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BannerKind {
    Ok,
    Error,
    Warning,
}

impl BannerKind {
    pub fn color(self) -> Color32 {
        match self {
            BannerKind::Ok => c::OK,
            BannerKind::Error => c::ERR,
            BannerKind::Warning => c::ACCENT,
        }
    }
}

#[derive(Default)]
pub struct BannerOutcome {
    pub action: bool,
    pub closed: bool,
}

/// Status banner (rule 3):
/// `[LABEL] [sentence] [meta] [action] [×]`, border 45%, fill 8%, radius 4.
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
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                ui.add(Label::new(RichText::new(label).font(font::mono_strong(12.0)).color(color)).selectable(false));
                // Right side first so the sentence wraps in what is left.
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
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
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(
                            Label::new(RichText::new(sentence).font(font::sans(font::BODY)).color(c::TEXT))
                                .wrap()
                                .selectable(true),
                        );
                    });
                });
            });
        });
    out
}
