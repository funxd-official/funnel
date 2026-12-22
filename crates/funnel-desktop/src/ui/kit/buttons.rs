use super::text::elided;
use crate::ui::theme::{c, font, stroke, tint, CONTROL_H};
use egui::{Color32, CursorIcon, Response, Sense, Stroke, StrokeKind, Ui, Vec2};

struct ButtonLook {
    fill: Color32,
    fill_hover: Color32,
    stroke: Stroke,
    text: Color32,
    strong: bool,
}

fn paint_button(ui: &mut Ui, label: &str, look: ButtonLook, enabled: bool) -> Response {
    paint_button_width(ui, label, look, enabled, None)
}

fn paint_button_width(ui: &mut Ui, label: &str, look: ButtonLook, enabled: bool, width: Option<f32>) -> Response {
    let font = if look.strong {
        font::strong(font::BODY)
    } else {
        font::sans(font::BODY)
    };
    let alpha = if enabled { 255 } else { 110 };
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, tint(look.text, alpha));
    let size = Vec2::new(width.unwrap_or(galley.size().x + 24.0), CONTROL_H);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    if ui.is_rect_visible(rect) {
        let hovered = enabled && resp.hovered();
        let fill = if hovered { look.fill_hover } else { look.fill };
        ui.painter().rect(
            rect,
            3,
            tint(fill, fill.a().min(alpha)),
            look.stroke,
            StrokeKind::Inside,
        );
        let pos = (rect.center() - galley.size() / 2.0).round();
        ui.painter().galley(pos, galley, look.text);
    }
    if enabled {
        resp.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        resp
    }
}

/// The one accent button per area (rule 1).
pub fn primary_button(ui: &mut Ui, label: &str) -> Response {
    primary_button_enabled(ui, label, true)
}

pub fn primary_button_enabled(ui: &mut Ui, label: &str, enabled: bool) -> Response {
    paint_button(
        ui,
        label,
        ButtonLook {
            fill: c::ACCENT,
            fill_hover: c::ACCENT_HOVER,
            stroke: Stroke::NONE,
            text: c::MAIN,
            strong: true,
        },
        enabled,
    )
}

/// A button of a set width, e.g. two side by side filling a row.
/// `primary` picks the accent look (rule 1: one per area).
pub fn sized_button(ui: &mut Ui, label: &str, width: f32, primary: bool, enabled: bool) -> Response {
    let look = if primary {
        ButtonLook {
            fill: c::ACCENT,
            fill_hover: c::ACCENT_HOVER,
            stroke: Stroke::NONE,
            text: c::MAIN,
            strong: true,
        }
    } else {
        ButtonLook {
            fill: Color32::TRANSPARENT,
            fill_hover: c::INPUT,
            stroke: stroke(1.0, c::LINE_STRONG),
            text: c::TEXT,
            strong: false,
        }
    };
    paint_button_width(ui, label, look, enabled, Some(width))
}

pub fn secondary_button(ui: &mut Ui, label: &str) -> Response {
    paint_button(
        ui,
        label,
        ButtonLook {
            fill: Color32::TRANSPARENT,
            fill_hover: c::INPUT,
            stroke: stroke(1.0, c::LINE_STRONG),
            text: c::TEXT,
            strong: false,
        },
        true,
    )
}

pub fn danger_button(ui: &mut Ui, label: &str) -> Response {
    paint_button(
        ui,
        label,
        ButtonLook {
            fill: c::ERR,
            fill_hover: Color32::from_rgb(0xff, 0x95, 0x8d),
            stroke: Stroke::NONE,
            text: c::MAIN,
            strong: true,
        },
        true,
    )
}

/// Outlined red button for stopping something live (Disconnect).
pub fn danger_outline_button(ui: &mut Ui, label: &str) -> Response {
    paint_button(
        ui,
        label,
        ButtonLook {
            fill: Color32::TRANSPARENT,
            fill_hover: tint(c::ERR, 20),
            stroke: stroke(1.0, tint(c::ERR, 115)),
            text: c::ERR,
            strong: false,
        },
        true,
    )
}

/// Text-only action in a colour (accent by default), e.g. "Auto-fix".
pub fn link(ui: &mut Ui, label: &str, color: Color32) -> Response {
    text_action(ui, label, color, font::sans(font::BODY), f32::INFINITY)
}

pub fn small_link(ui: &mut Ui, label: &str, color: Color32) -> Response {
    text_action(ui, label, color, font::sans(font::SMALL + 0.5), f32::INFINITY)
}

/// A link with a name somebody typed: cut at `max_width`, whole on hover.
pub fn link_within(ui: &mut Ui, label: &str, color: Color32, font: egui::FontId, max_width: f32) -> Response {
    text_action(ui, label, color, font, max_width)
}

fn text_action(ui: &mut Ui, label: &str, color: Color32, font: egui::FontId, max_width: f32) -> Response {
    let probe = elided(ui, label, font.clone(), color, max_width);
    let (rect, resp) = ui.allocate_exact_size(probe.size(), Sense::click());
    let color = if resp.hovered() {
        if color == c::ACCENT {
            c::ACCENT_HOVER
        } else {
            c::TEXT
        }
    } else {
        color
    };
    let galley = elided(ui, label, font, color, max_width);
    let cut = galley.elided;
    ui.painter().galley(rect.min, galley, color);
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    if cut {
        resp.on_hover_text(label)
    } else {
        resp
    }
}
