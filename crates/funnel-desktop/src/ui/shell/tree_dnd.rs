//! Drag & drop in the collections tree: drag a request or folder, drop it
//! above/below a row to reorder, onto a folder to put it inside, or onto a
//! collection header to move it to that collection's top level.
//!
//! While dragging: a ghost label follows the pointer, an accent line shows
//! where it will land (or the folder lights up), and Esc cancels.

use crate::actions::{Action, DropPlace};
use crate::ui::theme::{badge_color, c, font, stroke, tint};
use egui::{vec2, DragAndDrop, Id, LayerId, Order, Rect, Response, StrokeKind, Ui};
use funnel_domain::{CollectionId, FolderId, NodeKey};
use std::sync::Arc;

/// What is being dragged.
pub struct DragItem {
    pub collection: CollectionId,
    pub key: NodeKey,
    pub badge: String,
    pub label: String,
}

/// What a row accepts.
pub enum DropRow {
    /// A request: before or after it.
    Request(NodeKey),
    /// A folder: before, after, or inside.
    Folder(FolderId),
    /// A collection header: its top level.
    Collection,
}

pub fn dragging(ui: &Ui) -> Option<Arc<DragItem>> {
    DragAndDrop::payload::<DragItem>(ui.ctx())
}

/// Start a drag from `resp` (the row must sense drags).
pub fn source(ui: &Ui, resp: &Response, item: impl FnOnce() -> DragItem) {
    if resp.drag_started() {
        DragAndDrop::set_payload(ui.ctx(), item());
    }
}

/// Dim the row of the item being dragged, so it's clear what moves.
pub fn dim_if_dragged(ui: &Ui, rect: Rect, key: NodeKey) {
    if dragging(ui).is_some_and(|d| d.key == key) {
        ui.painter().rect_filled(rect, 0, c::PANEL.gamma_multiply(0.7));
    }
}

/// Show where a drop on this row would land and, on release, return the move.
pub fn target(ui: &Ui, rect: Rect, indent: f32, collection: CollectionId, row: DropRow) -> Option<Action> {
    let item = dragging(ui)?;
    let pointer = ui.ctx().pointer_hover_pos()?;
    if !rect.contains(pointer) {
        return None;
    }
    let t = (pointer.y - rect.top()) / rect.height();
    let place = match row {
        DropRow::Collection => DropPlace::Into(None),
        _ if k_of(&row) == item.key => return None,
        DropRow::Folder(f) if (0.28..=0.72).contains(&t) => DropPlace::Into(Some(f)),
        _ if t < 0.5 => DropPlace::Before(k_of(&row)),
        _ => DropPlace::After(k_of(&row)),
    };

    let p = ui.painter();
    match place {
        DropPlace::Into(_) => {
            p.rect(
                rect.shrink2(vec2(4.0, 1.0)),
                4,
                tint(c::ACCENT, 26),
                stroke(1.0, c::ACCENT),
                StrokeKind::Inside,
            );
        }
        DropPlace::Before(_) | DropPlace::After(_) => {
            let y = if matches!(place, DropPlace::Before(_)) {
                rect.top()
            } else {
                rect.bottom()
            };
            let x0 = rect.left() + indent + 10.0;
            p.circle_stroke(egui::pos2(x0, y), 3.0, stroke(1.5, c::ACCENT));
            p.hline(x0 + 3.0..=rect.right() - 8.0, y, stroke(2.0, c::ACCENT));
        }
    }

    let released = ui.ctx().input(|i| i.pointer.any_released());
    if !released {
        return None;
    }
    DragAndDrop::clear_payload(ui.ctx());
    Some(Action::MoveNode {
        from: item.collection,
        key: item.key,
        to: collection,
        place,
    })
}

/// The node a request or folder row stands for.
fn k_of(row: &DropRow) -> NodeKey {
    match row {
        DropRow::Request(k) => *k,
        DropRow::Folder(f) => NodeKey::Folder(*f),
        DropRow::Collection => unreachable!("collection rows have no node"),
    }
}

/// Ghost label at the pointer, the grabbing cursor, Esc to cancel, and
/// scrolling when the pointer nears the top or bottom of the list.
pub fn overlay(ui: &mut Ui, list: Rect) {
    let Some(item) = dragging(ui) else {
        return;
    };
    let ctx = ui.ctx().clone();
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        DragAndDrop::clear_payload(&ctx);
        return;
    }
    ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
    let Some(pos) = ctx.pointer_hover_pos() else {
        return;
    };
    let edge = 28.0;
    let step = if pos.y < list.top() + edge {
        6.0
    } else if pos.y > list.bottom() - edge {
        -6.0
    } else {
        0.0
    };
    if step != 0.0 && list.x_range().contains(pos.x) {
        ui.scroll_with_delta(vec2(0.0, step));
        ctx.request_repaint();
    }

    let painter = ctx.layer_painter(LayerId::new(Order::Tooltip, Id::new("tree_drag_ghost")));
    let badge = painter.layout_no_wrap(
        item.badge.clone(),
        font::mono_strong(font::CAPTION),
        badge_color(&item.badge),
    );
    let label = painter.layout_no_wrap(item.label.clone(), font::sans(font::BODY), c::TEXT);
    let size = vec2(badge.size().x + label.size().x + 30.0, 26.0);
    let rect = Rect::from_min_size(pos + vec2(14.0, 6.0), size);
    painter.rect(rect, 4, c::PANEL, stroke(1.0, c::LINE_STRONG), StrokeKind::Inside);
    let y = rect.center().y;
    let bw = badge.size().x;
    painter.galley(egui::pos2(rect.left() + 10.0, y - badge.size().y / 2.0), badge, c::TEXT);
    painter.galley(
        egui::pos2(rect.left() + 18.0 + bw, y - label.size().y / 2.0),
        label,
        c::TEXT,
    );
}
