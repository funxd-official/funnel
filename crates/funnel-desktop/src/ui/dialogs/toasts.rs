//! Toasts (screen 32): bottom right, with Undo and a countdown bar.
//!
//! Every row has an explicit size: the toast area has no height limit of
//! its own, and a layout that fills "available" height would stretch the
//! toast up past the top of the window.

use crate::actions::Action;
use crate::state::{AppState, Toast, Undo};
use crate::ui::theme::{c, font, shortcut, stroke};
use egui::{pos2, vec2, Align2, Frame, Margin, Rect, RichText, Sense, StrokeKind, Ui};

const WIDTH: f32 = 380.0;
const PAD: f32 = 14.0;

pub fn show(ctx: &egui::Context, state: &AppState, out: &mut Vec<Action>) {
    if state.toasts.is_empty() {
        return;
    }
    ctx.request_repaint_after(std::time::Duration::from_millis(200));
    egui::Area::new(egui::Id::new("toasts"))
        .anchor(Align2::RIGHT_BOTTOM, vec2(-16.0, -38.0))
        .order(egui::Order::Foreground)
        .constrain(true)
        .show(ctx, |ui| {
            ui.set_max_width(WIDTH);
            ui.spacing_mut().item_spacing.y = 8.0;
            for toast in state.toasts.iter().rev().take(4) {
                Frame::new()
                    .fill(c::PANEL)
                    .stroke(stroke(1.0, c::LINE_STRONG))
                    .corner_radius(6)
                    .shadow(ctx.style().visuals.popup_shadow)
                    .show(ui, |ui| {
                        ui.set_width(WIDTH);
                        ui.spacing_mut().item_spacing.y = 0.0;
                        body(ui, toast, out);
                        if toast.undo.is_some() {
                            countdown(ui, toast);
                        }
                    });
            }
        });
}

/// Dot, title (+ detail) and, for deletes and moves, the Undo button (or
/// another action, such as "Create pull request ↗").
fn body(ui: &mut Ui, toast: &Toast, out: &mut Vec<Action>) {
    let undo = match (&toast.undo, &toast.action) {
        (Some(_), _) => Some((
            ui.painter()
                .layout_no_wrap(format!("Undo {}", shortcut("Z")), font::strong(12.0), c::ACCENT),
            Action::Undo,
            c::ACCENT,
        )),
        (None, Some((label, action))) => Some((
            ui.painter().layout_no_wrap(label.clone(), font::sans(12.0), c::TEXT),
            action.clone(),
            c::LINE_STRONG,
        )),
        _ => None,
    };
    let undo_w = undo.as_ref().map_or(0.0, |(g, _, _)| g.size().x + 20.0 + 10.0);
    Frame::new()
        .inner_margin(Margin::symmetric(PAD as i8, 12))
        .show(ui, |ui| {
            ui.set_width(WIDTH - PAD * 2.0);
            ui.horizontal_top(|ui| {
                // Red for errors and deletes; a move (also undoable) isn't destructive.
                let destructive = toast
                    .undo
                    .as_ref()
                    .is_some_and(|u| !matches!(u, Undo::Collections(_) | Undo::Files(_)));
                let dot = if toast.error || destructive { c::ERR } else { c::OK };
                // Dot centred on the first line of the title.
                let (slot, _) = ui.allocate_exact_size(vec2(8.0, 18.0), Sense::hover());
                ui.painter().circle_filled(slot.center(), 3.5, dot);
                let text_w = WIDTH - PAD * 2.0 - 8.0 - ui.spacing().item_spacing.x - undo_w;
                ui.allocate_ui_with_layout(vec2(text_w, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.set_width(text_w);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.add(egui::Label::new(RichText::new(&toast.title).font(font::sans(12.5)).color(c::TEXT)).wrap());
                    if let Some(d) = &toast.detail {
                        ui.add(egui::Label::new(RichText::new(d).font(font::sans(11.0)).color(c::DIM)).wrap());
                    }
                });
                if let Some((g, action, border)) = undo {
                    let (r, resp) = ui.allocate_exact_size(g.size() + vec2(20.0, 12.0), Sense::click());
                    let fill = if resp.hovered() { c::INPUT } else { c::PANEL };
                    ui.painter().rect(r, 3, fill, stroke(1.0, border), StrokeKind::Inside);
                    ui.painter().galley(r.center() - g.size() / 2.0, g, c::ACCENT);
                    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        out.push(action);
                    }
                }
            });
        });
}

/// Progress bar and "Undo available for N s", drawn at a fixed height.
fn countdown(ui: &mut Ui, toast: &Toast) {
    let elapsed = toast.created.elapsed().as_secs_f32();
    let total = toast.ttl.as_secs_f32();
    let (bar, _) = ui.allocate_exact_size(vec2(WIDTH, 2.0), Sense::hover());
    let left = (1.0 - elapsed / total).max(0.0);
    ui.painter().rect_filled(
        Rect::from_min_size(bar.min, vec2(bar.width() * left, 2.0)),
        0,
        c::ACCENT,
    );
    let (row, _) = ui.allocate_exact_size(vec2(WIDTH, 30.0), Sense::hover());
    let y = row.center().y;
    ui.painter().text(
        pos2(row.left() + PAD, y),
        Align2::LEFT_CENTER,
        format!("Undo available for {} s", (total - elapsed).ceil().max(0.0)),
        font::sans(11.0),
        c::DIM,
    );
    ui.painter().text(
        pos2(row.right() - PAD, y),
        Align2::RIGHT_CENTER,
        "History is kept",
        font::sans(11.0),
        c::DIM,
    );
}
