//! Toasts (screen 32): bottom right, with Undo and a countdown bar.

use crate::actions::Action;
use crate::state::AppState;
use crate::ui::theme::{c, font, shortcut, stroke};
use egui::{vec2, Frame, Margin, Rect, RichText};

pub fn show(ctx: &egui::Context, state: &AppState, out: &mut Vec<Action>) {
    if state.toasts.is_empty() {
        return;
    }
    ctx.request_repaint_after(std::time::Duration::from_millis(200));
    egui::Area::new(egui::Id::new("toasts"))
        .anchor(egui::Align2::RIGHT_BOTTOM, vec2(-16.0, -38.0))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            for toast in state.toasts.iter().rev().take(4) {
                Frame::new()
                    .fill(c::PANEL)
                    .stroke(stroke(1.0, c::LINE_STRONG))
                    .corner_radius(6)
                    .shadow(ctx.style().visuals.popup_shadow)
                    .show(ui, |ui| {
                        ui.set_width(380.0);
                        Frame::new().inner_margin(Margin::symmetric(14, 12)).show(ui, |ui| {
                            ui.set_width(352.0);
                            ui.horizontal_top(|ui| {
                                let dot = if toast.error || toast.undo.is_some() {
                                    c::ERR
                                } else {
                                    c::OK
                                };
                                // Dot centred on the first line of the title.
                                let (slot, _) = ui.allocate_exact_size(vec2(8.0, 18.0), egui::Sense::hover());
                                ui.painter().circle_filled(slot.center(), 3.5, dot);
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&toast.title).font(font::sans(12.5)).color(c::TEXT),
                                        )
                                        .wrap(),
                                    );
                                    if let Some(d) = &toast.detail {
                                        ui.label(RichText::new(d).font(font::sans(11.0)).color(c::DIM));
                                    }
                                });
                                if toast.undo.is_some() {
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        let label = format!("Undo {}", shortcut("Z"));
                                        let g =
                                            ui.painter()
                                                .layout_no_wrap(label.clone(), font::strong(12.0), c::ACCENT);
                                        let (r, resp) =
                                            ui.allocate_exact_size(g.size() + vec2(20.0, 12.0), egui::Sense::click());
                                        ui.painter().rect_stroke(
                                            r,
                                            3,
                                            stroke(1.0, c::ACCENT),
                                            egui::StrokeKind::Inside,
                                        );
                                        ui.painter().galley(r.center() - g.size() / 2.0, g, c::ACCENT);
                                        if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                            out.push(Action::Undo);
                                        }
                                    });
                                }
                            });
                        });
                        if toast.undo.is_some() {
                            let left = 1.0 - toast.created.elapsed().as_secs_f32() / toast.ttl.as_secs_f32();
                            let (bar, _) = ui.allocate_exact_size(vec2(380.0, 2.0), egui::Sense::hover());
                            ui.painter().rect_filled(
                                Rect::from_min_size(bar.min, vec2(bar.width() * left.max(0.0), 2.0)),
                                0,
                                c::ACCENT,
                            );
                            Frame::new().inner_margin(Margin::symmetric(14, 8)).show(ui, |ui| {
                                ui.set_width(352.0);
                                ui.horizontal(|ui| {
                                    let secs = toast.ttl.as_secs_f32() - toast.created.elapsed().as_secs_f32();
                                    ui.label(
                                        RichText::new(format!("Undo available for {} s", secs.ceil().max(0.0)))
                                            .font(font::sans(11.0))
                                            .color(c::DIM),
                                    );
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        ui.label(RichText::new("History is kept").font(font::sans(11.0)).color(c::DIM));
                                    });
                                });
                            });
                        }
                    });
            }
        });
}
