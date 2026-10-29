//! The window frame Funnel draws itself where it has no native one
//! (Windows, decorations off — WINDOWS.md §2): caption buttons, resize
//! edges and the 1 px outline. macOS keeps its native frame and never
//! calls this.

use crate::ui::theme::{c, stroke};
use egui::{vec2, Color32, CursorIcon, Id, LayerId, Order, Pos2, Rect, ResizeDirection, Sense, Ui, ViewportCommand};

/// Caption buttons are 46 × 40, as in Windows 11.
pub const CAPTION_W: f32 = 46.0;
/// Invisible grab area along each edge.
const EDGE: f32 = 5.0;

const GLYPH: Color32 = c::SOFT; // #a9abaf
const HOVER: Color32 = c::INPUT; // #232427
const PRESSED: Color32 = c::LINE; // #2e3034
const CLOSE_HOVER: Color32 = Color32::from_rgb(0xc4, 0x2b, 0x1c);
const CLOSE_PRESSED: Color32 = Color32::from_rgb(0xb2, 0x2a, 0x1c);

#[derive(Clone, Copy)]
enum Caption {
    Minimize,
    Maximize,
    Close,
}

pub fn is_maximized(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.viewport().maximized.unwrap_or(false))
}

/// — ☐ ✕ at the right end of the title bar (right-to-left layout).
pub fn caption_buttons(ui: &mut Ui) {
    let ctx = ui.ctx().clone();
    let maximized = is_maximized(&ctx);
    ui.spacing_mut().item_spacing.x = 0.0;
    if caption_button(ui, Caption::Close, maximized)
        .on_hover_text("Close")
        .clicked()
    {
        ctx.send_viewport_cmd(ViewportCommand::Close);
    }
    let tip = if maximized { "Restore down" } else { "Maximize" };
    if caption_button(ui, Caption::Maximize, maximized)
        .on_hover_text(tip)
        .clicked()
    {
        ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
    }
    if caption_button(ui, Caption::Minimize, maximized)
        .on_hover_text("Minimize")
        .clicked()
    {
        ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
    }
}

fn caption_button(ui: &mut Ui, kind: Caption, maximized: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(CAPTION_W, 40.0), Sense::click());
    let close = matches!(kind, Caption::Close);
    let bg = match (resp.is_pointer_button_down_on(), resp.hovered(), close) {
        (true, _, true) => CLOSE_PRESSED,
        (_, true, true) => CLOSE_HOVER,
        (true, _, false) => PRESSED,
        (_, true, false) => HOVER,
        _ => Color32::TRANSPARENT,
    };
    let fg = if close && resp.hovered() { Color32::WHITE } else { GLYPH };
    let p = ui.painter();
    p.rect_filled(rect, 0, bg);
    // Glyph lines on whole physical pixels, so they stay crisp at 125–175 %.
    let ppp = ui.ctx().pixels_per_point();
    let snap = |pos: Pos2| Pos2::new((pos.x * ppp).round() / ppp, (pos.y * ppp).round() / ppp);
    let c = snap(rect.center()) + vec2(0.5, 0.5) / ppp;
    let s = stroke(1.0, fg);
    let h = 5.0;
    match kind {
        Caption::Minimize => {
            p.line_segment([c + vec2(-h, 0.0), c + vec2(h, 0.0)], s);
        }
        Caption::Maximize if !maximized => {
            p.rect_stroke(
                Rect::from_center_size(c, vec2(9.0, 9.0)),
                0,
                s,
                egui::StrokeKind::Middle,
            );
        }
        Caption::Maximize => {
            // Restore: two offset squares.
            p.rect_stroke(
                Rect::from_center_size(c + vec2(-1.0, 1.0), vec2(7.0, 7.0)),
                0,
                s,
                egui::StrokeKind::Middle,
            );
            p.line_segment([c + vec2(-2.5, -3.5), c + vec2(4.5, -3.5)], s);
            p.line_segment([c + vec2(4.5, -3.5), c + vec2(4.5, 3.5)], s);
        }
        Caption::Close => {
            p.line_segment([c + vec2(-h, -h), c + vec2(h, h)], s);
            p.line_segment([c + vec2(h, -h), c + vec2(-h, h)], s);
        }
    }
    resp
}

/// Edges and corners that resize the window, plus the 1 px outline
/// (left out when maximized). Drawn above everything else.
pub fn frame(ctx: &egui::Context) {
    if is_maximized(ctx) {
        return;
    }
    let screen = ctx.screen_rect();
    ctx.layer_painter(LayerId::new(Order::Foreground, Id::new("window_outline")))
        .rect_stroke(screen, 0, stroke(1.0, c::LINE), egui::StrokeKind::Inside);

    let (l, r, t, b) = (screen.left(), screen.right(), screen.top(), screen.bottom());
    let corner = EDGE * 2.0;
    let zones = [
        (
            Rect::from_min_max(Pos2::new(l, t), Pos2::new(l + corner, t + corner)),
            ResizeDirection::NorthWest,
            CursorIcon::ResizeNorthWest,
        ),
        (
            Rect::from_min_max(Pos2::new(r - corner, t), Pos2::new(r, t + corner)),
            ResizeDirection::NorthEast,
            CursorIcon::ResizeNorthEast,
        ),
        (
            Rect::from_min_max(Pos2::new(l, b - corner), Pos2::new(l + corner, b)),
            ResizeDirection::SouthWest,
            CursorIcon::ResizeSouthWest,
        ),
        (
            Rect::from_min_max(Pos2::new(r - corner, b - corner), Pos2::new(r, b)),
            ResizeDirection::SouthEast,
            CursorIcon::ResizeSouthEast,
        ),
        (
            Rect::from_min_max(Pos2::new(l + corner, t), Pos2::new(r - corner, t + EDGE)),
            ResizeDirection::North,
            CursorIcon::ResizeNorth,
        ),
        (
            Rect::from_min_max(Pos2::new(l + corner, b - EDGE), Pos2::new(r - corner, b)),
            ResizeDirection::South,
            CursorIcon::ResizeSouth,
        ),
        (
            Rect::from_min_max(Pos2::new(l, t + corner), Pos2::new(l + EDGE, b - corner)),
            ResizeDirection::West,
            CursorIcon::ResizeWest,
        ),
        (
            Rect::from_min_max(Pos2::new(r - EDGE, t + corner), Pos2::new(r, b - corner)),
            ResizeDirection::East,
            CursorIcon::ResizeEast,
        ),
    ];
    for (i, (rect, dir, cursor)) in zones.into_iter().enumerate() {
        egui::Area::new(Id::new(("resize_edge", i)))
            .order(Order::Foreground)
            .fixed_pos(rect.min)
            .interactable(true)
            .show(ctx, |ui| {
                let resp = ui.allocate_response(rect.size(), Sense::drag());
                if resp.hovered() || resp.dragged() {
                    ctx.set_cursor_icon(cursor);
                }
                // On press, not after a drag threshold: the OS takes over from here.
                if resp.hovered() && ctx.input(|i| i.pointer.primary_pressed()) {
                    ctx.send_viewport_cmd(ViewportCommand::BeginResize(dir));
                }
            });
    }
}
