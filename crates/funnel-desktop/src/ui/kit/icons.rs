//! 18 px line icons (1.4 stroke) drawn with the painter, as in the mockups.

use crate::ui::theme::stroke;

use egui::{pos2, vec2, Color32, Painter, Pos2, Rect};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Collections,
    Tests,
    History,
    Env,
    Git,
    /// Two columns compared.
    Tools,
    /// Arrows both ways.
    Swap,
    File,
    Settings,
    Upload,
    /// Globals: a globe.
    Globe,
    /// Quick look: an eye.
    Eye,
}

pub fn paint(painter: &Painter, icon: Icon, center: Pos2, color: Color32) {
    let s = stroke(1.4, color);
    let r = Rect::from_center_size(center, vec2(18.0, 18.0));
    let p = |x: f32, y: f32| pos2(r.min.x + x, r.min.y + y);
    match icon {
        Icon::Collections => {
            for y in [3.0, 10.0] {
                painter.rect_stroke(
                    Rect::from_min_size(p(3.0, y), vec2(12.0, 5.0)),
                    1.5,
                    s,
                    egui::StrokeKind::Middle,
                );
            }
        }
        Icon::Tests => {
            painter.circle_stroke(center, 6.5, s);
            painter.line_segment([p(6.2, 9.2), p(8.2, 11.2)], s);
            painter.line_segment([p(8.2, 11.2), p(12.0, 7.0)], s);
        }
        Icon::History => {
            painter.circle_stroke(center, 6.5, s);
            painter.line_segment([center, p(9.0, 5.5)], s);
            painter.line_segment([center, p(11.5, 10.5)], s);
        }
        Icon::Env => {
            painter.text(
                center,
                egui::Align2::CENTER_CENTER,
                "{ }",
                egui::FontId::monospace(11.5),
                color,
            );
        }
        Icon::Git => {
            painter.circle_stroke(p(5.5, 4.5), 1.8, s);
            painter.circle_stroke(p(5.5, 13.5), 1.8, s);
            painter.circle_stroke(p(12.5, 6.5), 1.8, s);
            painter.line_segment([p(5.5, 6.3), p(5.5, 11.7)], s);
            let curve = [p(12.5, 8.3), p(12.5, 10.0), p(9.0, 10.5), p(6.6, 12.0)];
            painter.add(egui::Shape::line(curve.to_vec(), s));
        }
        Icon::Tools => {
            for x in [4.0, 14.0] {
                painter.line_segment([p(x, 3.0), p(x, 15.0)], s);
            }
            for (y, from, to, back) in [(6.0, 6.8, 11.2, -2.0), (12.0, 11.2, 6.8, 2.0)] {
                painter.line_segment([p(from, y), p(to, y)], s);
                painter.line_segment([p(to + back, y - 2.0), p(to, y)], s);
                painter.line_segment([p(to + back, y + 2.0), p(to, y)], s);
            }
        }
        Icon::Swap => {
            for (y, from, to, back) in [(6.5, 3.0, 14.0, -3.0), (11.5, 15.0, 4.0, 3.0)] {
                painter.line_segment([p(from, y), p(to, y)], s);
                painter.line_segment([p(to + back, y - 3.0), p(to, y)], s);
                painter.line_segment([p(to + back, y + 3.0), p(to, y)], s);
            }
        }
        Icon::File => {
            let edge = [
                (4.5, 2.5),
                (10.5, 2.5),
                (13.5, 5.5),
                (13.5, 15.5),
                (4.5, 15.5),
                (4.5, 2.5),
            ];
            painter.add(egui::Shape::line(edge.map(|(x, y)| p(x, y)).to_vec(), s));
            painter.add(egui::Shape::line(vec![p(10.5, 2.5), p(10.5, 5.5), p(13.5, 5.5)], s));
        }
        Icon::Settings => {
            for (y, knob) in [(6.0, 11.0), (12.0, 7.0)] {
                painter.line_segment([p(3.0, y), p(15.0, y)], s);
                painter.circle_filled(p(knob, y), 2.2, color);
                painter.circle_filled(p(knob, y), 1.0, Color32::from_rgb(0x10, 0x11, 0x12));
            }
        }
        Icon::Upload => {
            painter.line_segment([p(9.0, 3.0), p(9.0, 11.5)], s);
            painter.line_segment([p(5.5, 6.5), p(9.0, 3.0)], s);
            painter.line_segment([p(9.0, 3.0), p(12.5, 6.5)], s);
            let tray = [p(3.0, 11.0), p(3.0, 15.0), p(15.0, 15.0), p(15.0, 11.0)];
            painter.add(egui::Shape::line(tray.to_vec(), s));
        }
        Icon::Globe => {
            painter.circle_stroke(center, 6.5, s);
            painter.line_segment([p(2.5, 9.0), p(15.5, 9.0)], s);
            let meridian: Vec<_> = (0..=16)
                .map(|i| {
                    let t = std::f32::consts::PI * (i as f32 / 16.0 - 0.5);
                    pos2(center.x + 3.0 * t.cos(), center.y + 6.5 * t.sin())
                })
                .collect();
            painter.add(egui::Shape::line(meridian.clone(), s));
            let mirrored = meridian.iter().map(|q| pos2(2.0 * center.x - q.x, q.y)).collect();
            painter.add(egui::Shape::line(mirrored, s));
        }
        Icon::Eye => {
            // Two arcs meeting at the corners, and the pupil.
            let arc = |up: f32| -> Vec<Pos2> {
                (0..=16)
                    .map(|i| {
                        let t = i as f32 / 16.0;
                        pos2(r.min.x + 2.0 + 14.0 * t, center.y + up * 9.0 * t * (1.0 - t))
                    })
                    .collect()
            };
            painter.add(egui::Shape::line(arc(-1.0), s));
            painter.add(egui::Shape::line(arc(1.0), s));
            painter.circle_stroke(center, 2.2, s);
        }
    }
}

/// Icon on a rounded tile, as in the empty states and the import drop zone.
pub fn tile(ui: &mut egui::Ui, icon: Icon, size: f32) -> egui::Response {
    use crate::ui::theme::c;
    let (rect, resp) = ui.allocate_exact_size(vec2(size, size), egui::Sense::hover());
    ui.painter()
        .rect(rect, 8, c::PANEL, stroke(1.0, c::LINE), egui::StrokeKind::Inside);
    paint(ui.painter(), icon, rect.center(), c::MUTED);
    resp
}

/// ✓ or ✕ drawn with lines, so they look the same whatever symbol font the OS has.
pub fn mark(painter: &Painter, center: Pos2, ok: bool, color: Color32) {
    let s = stroke(1.6, color);
    if ok {
        painter.line_segment([center + vec2(-4.5, 0.0), center + vec2(-1.5, 3.0)], s);
        painter.line_segment([center + vec2(-1.5, 3.0), center + vec2(4.5, -3.5)], s);
    } else {
        painter.line_segment([center + vec2(-3.5, -3.5), center + vec2(3.5, 3.5)], s);
        painter.line_segment([center + vec2(3.5, -3.5), center + vec2(-3.5, 3.5)], s);
    }
}
