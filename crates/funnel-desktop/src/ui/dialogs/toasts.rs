//! Toasts (screen 32): bottom right, with Undo and a countdown bar.
//!
//! Every row has an explicit size: the toast area has no height limit of
//! its own, and a layout that fills "available" height would stretch the
//! toast up past the top of the window.

use crate::actions::Action;
use crate::state::{AppState, Toast, Undo};
use crate::ui::theme::{c, font, shortcut, stroke};
use egui::{pos2, vec2, Align2, Frame, Margin, Rect, Sense, StrokeKind, Ui};

const WIDTH: f32 = 380.0;
const PAD: f32 = 14.0;
/// From the window's right edge, and from its bottom (above the status bar).
const MARGIN: f32 = 16.0;
const ABOVE_STATUS: f32 = 38.0;
/// Rows of a title or a detail at most; the rest shows on hover.
const ROWS: usize = 4;

/// A bar of buttons or fields at the bottom of a view (Save as…, the file
/// name): the toasts sit above it instead of on it. The view that draws the
/// bar says so each frame.
pub fn keep_clear(ctx: &egui::Context, bar: Rect) {
    let screen = ctx.screen_rect();
    // Only a bar the toasts' column reaches, and never up past the middle.
    if bar.right() <= screen.right() - MARGIN - WIDTH || bar.top() < screen.center().y {
        return;
    }
    ctx.data_mut(|d| {
        let floor = d.get_temp_mut_or(floor_id(), f32::INFINITY);
        *floor = floor.min(bar.top());
    });
}

fn floor_id() -> egui::Id {
    egui::Id::new("toasts_floor")
}

/// Where the toasts ended this frame (for the scripted checks).
pub fn bottom_id() -> egui::Id {
    egui::Id::new("toasts_bottom")
}

pub fn show(ctx: &egui::Context, state: &AppState, out: &mut Vec<Action>) {
    // Taken every frame: a bar that is gone no longer holds the toasts up.
    let floor = ctx.data_mut(|d| d.remove_temp::<f32>(floor_id()));
    if state.toasts.is_empty() {
        return;
    }
    let screen = ctx.screen_rect();
    let bottom = (screen.bottom() - ABOVE_STATUS).min(floor.map_or(f32::INFINITY, |y| y - 8.0));
    ctx.data_mut(|d| d.insert_temp(bottom_id(), bottom));
    ctx.request_repaint_after(std::time::Duration::from_millis(200));
    egui::Area::new(egui::Id::new("toasts"))
        .anchor(Align2::RIGHT_BOTTOM, vec2(-MARGIN, bottom - screen.bottom()))
        .order(egui::Order::Foreground)
        .constrain(true)
        .show(ctx, |ui| {
            ui.set_max_width(WIDTH);
            ui.spacing_mut().item_spacing.y = 8.0;
            for (i, toast) in state.toasts.iter().enumerate().rev().take(4) {
                // Two toasts can share a title ("Report saved"): their buttons
                // get ids from their place, not their text.
                ui.push_id(("toast", i), |ui| {
                    Frame::new()
                        .fill(c::PANEL)
                        .stroke(stroke(1.0, c::LINE_STRONG))
                        .corner_radius(6)
                        .shadow(ctx.style().visuals.popup_shadow)
                        .show(ui, |ui| {
                            ui.set_width(WIDTH);
                            ui.spacing_mut().item_spacing.y = 0.0;
                            body(ui, toast, out);
                            if !toast.links.is_empty() {
                                links(ui, toast, out);
                            }
                            if toast.undo.is_some() {
                                countdown(ui, toast);
                            }
                        });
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
            Action::UndoToast(toast.created),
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
    // Room for the × in the top right corner, on every toast.
    let close_w = 20.0 + 8.0;
    Frame::new()
        .inner_margin(Margin::symmetric(PAD as i8, 12))
        .show(ui, |ui| {
            ui.set_width(WIDTH - PAD * 2.0);
            ui.horizontal_top(|ui| {
                // Red for errors and deletes; a move (also undoable) isn't destructive.
                let destructive = toast
                    .undo
                    .as_ref()
                    .is_some_and(|u| !matches!(u, Undo::Moved { .. } | Undo::Files(_)));
                let dot = if toast.error || destructive { c::ERR } else { c::OK };
                // Dot centred on the first line of the title.
                let (slot, _) = ui.allocate_exact_size(vec2(8.0, 18.0), Sense::hover());
                ui.painter().circle_filled(slot.center(), 3.5, dot);
                let text_w = WIDTH - PAD * 2.0 - 8.0 - ui.spacing().item_spacing.x - undo_w - close_w;
                ui.allocate_ui_with_layout(vec2(text_w, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.set_width(text_w);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    capped(ui, &toast.title, font::sans(12.5), c::TEXT);
                    if let Some(d) = &toast.detail {
                        capped(ui, d, font::sans(11.0), c::DIM);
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
                // × in the top right closes it.
                ui.add_space(8.0);
                let (close, resp) = ui.allocate_exact_size(vec2(20.0, 18.0), Sense::click());
                ui.painter().text(
                    close.center(),
                    Align2::CENTER_CENTER,
                    "×",
                    font::sans(14.0),
                    if resp.hovered() { c::TEXT } else { c::DIM },
                );
                if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    out.push(Action::DismissToast(toast.created));
                }
            });
        });
}

/// Text wrapped to `ROWS` at most, so no toast grows into a wall of text
/// (a long path, a long error); what was cut shows on hover.
fn capped(ui: &mut Ui, text: &str, font: egui::FontId, color: egui::Color32) {
    let mut job = egui::text::LayoutJob::simple(text.to_owned(), font, color, ui.available_width());
    job.wrap.max_rows = ROWS;
    let galley = ui.fonts(|f| f.layout_job(job));
    let cut = galley.elided;
    let shown = ui.label(galley);
    if cut {
        shown.on_hover_text(text);
    }
}

/// "Open · Show in Finder" under the text (the first one stands out), and a
/// × in the corner to close the toast.
fn links(ui: &mut Ui, toast: &Toast, out: &mut Vec<Action>) {
    // With a note the row is its own part of the toast, under a line.
    let pad = if toast.note.is_some() { 10.0 } else { 0.0 };
    let (row, _) = ui.allocate_exact_size(vec2(WIDTH, 40.0 + pad), Sense::hover());
    let top = row.top() + pad;
    let galleys: Vec<_> = (toast.links.iter().enumerate())
        .map(|(i, (label, _))| {
            let (font, color) = if i == 0 {
                (font::strong(12.0), c::MAIN)
            } else {
                (font::sans(12.0), c::TEXT)
            };
            ui.painter().layout_no_wrap(label.clone(), font, color)
        })
        .collect();
    let mut x = row.left() + PAD + 8.0 + 8.0;
    if let Some(note) = &toast.note {
        ui.painter()
            .hline(row.x_range(), row.top(), stroke(1.0, c::LINE_STRONG));
        let y = top + 15.0;
        let heart = ui.painter().text(
            pos2(row.left() + PAD, y),
            Align2::LEFT_CENTER,
            "♥",
            font::sans(12.0),
            c::ACCENT,
        );
        ui.painter().text(
            pos2(heart.right() + 8.0, y),
            Align2::LEFT_CENTER,
            note,
            font::sans(12.0),
            c::SOFT,
        );
        // The buttons end at the right edge.
        let buttons: f32 = galleys.iter().map(|g| g.size().x + 24.0 + 8.0).sum();
        x = row.right() - PAD + 8.0 - buttons;
    }
    for (i, ((_, action), g)) in toast.links.iter().zip(galleys).enumerate() {
        let primary = i == 0;
        let r = Rect::from_min_size(pos2(x, top + 2.0), g.size() + vec2(24.0, 12.0));
        let resp = ui.interact(r, ui.id().with(("toast_link", toast.title.as_str(), i)), Sense::click());
        let fill = match (primary, resp.hovered()) {
            (true, true) => c::ACCENT_HOVER,
            (true, false) => c::ACCENT,
            (false, true) => c::INPUT,
            (false, false) => c::PANEL,
        };
        let border = if primary { fill } else { c::LINE_STRONG };
        ui.painter().rect(r, 4, fill, stroke(1.0, border), StrokeKind::Inside);
        ui.painter().galley(r.center() - g.size() / 2.0, g, c::TEXT);
        if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            out.push(action.clone());
        }
        x = r.right() + 8.0;
    }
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
    // Said of a deleted request or folder: clearing History is the one that doesn't keep it.
    if !matches!(toast.undo, Some(Undo::History(_))) {
        ui.painter().text(
            pos2(row.right() - PAD, y),
            Align2::RIGHT_CENTER,
            "History is kept",
            font::sans(11.0),
            c::DIM,
        );
    }
}
