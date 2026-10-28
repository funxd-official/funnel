//! The Funnel mark, "F-corong" (brand 2a): an F whose arms widen at the top
//! and narrow like a funnel, with the amber result dropping out underneath.
//! Also the 2b lockup, where the mark is the F of "Funnel".
//!
//! The shape is defined once here, in units of the stem width, and used to
//! paint the UI and to rasterise the app icons (`rasterize`).

use crate::ui::theme::{c, font};
use egui::{pos2, vec2, Color32, Painter, Pos2, Rect, Shape, Ui};

/// Size of the mark in stem widths.
pub const W: f32 = 4.46;
pub const H: f32 = 4.35;

/// Convex parts of the mark, in stem widths from the top-left corner.
const TOP_BAR: [[f32; 2]; 4] = [[0.0, 0.0], [4.46, 0.0], [3.85, 1.0], [0.0, 1.0]];
const MIDDLE_BAR: [[f32; 2]; 4] = [[1.0, 1.69], [3.17, 1.69], [2.62, 2.63], [1.0, 2.63]];
const STEM: [[f32; 2]; 4] = [[0.0, 0.0], [1.0, 0.0], [1.0, 3.19], [0.0, 3.19]];
const DROP: [[f32; 2]; 4] = [[0.0, 3.5], [1.0, 3.5], [1.0, 4.35], [0.0, 4.35]];

/// Mark colours: the letter and the amber drop.
#[derive(Clone, Copy)]
pub struct Colors {
    pub letter: Color32,
    pub drop: Color32,
}

/// On the dark UI.
pub const ON_DARK: Colors = Colors {
    letter: c::TEXT,
    drop: Color32::from_rgb(0xdb, 0xae, 0x66),
};

fn parts(colors: Colors) -> [(&'static [[f32; 2]; 4], Color32); 4] {
    [
        (&TOP_BAR, colors.letter),
        (&MIDDLE_BAR, colors.letter),
        (&STEM, colors.letter),
        (&DROP, colors.drop),
    ]
}

/// Paint the mark at `origin` (top-left), `height` points tall.
pub fn paint_mark(painter: &Painter, origin: Pos2, height: f32, colors: Colors) {
    let unit = height / H;
    for (poly, color) in parts(colors) {
        let points = poly.iter().map(|[x, y]| origin + vec2(x * unit, y * unit)).collect();
        painter.add(Shape::convex_polygon(points, color, egui::Stroke::NONE));
    }
}

/// Width of the mark when drawn `height` tall.
pub fn mark_width(height: f32) -> f32 {
    height / H * W
}

/// Lockup 2b: the mark stands in for the F of "Funnel". `size` is the font
/// size of "unnel"; the mark spans from the ascender to the baseline.
pub fn lockup(ui: &mut Ui, size: f32) {
    let text = ui.painter().layout_no_wrap("unnel".into(), font::strong(size), c::TEXT);
    let mark_h = size * 0.74;
    let mark_w = mark_width(mark_h);
    let gap = size * 0.26;
    let (rect, _) = ui.allocate_exact_size(vec2(mark_w + gap + text.size().x, text.size().y), egui::Sense::hover());
    // Baseline sits at about 80% of the row height for Plex Sans.
    let baseline = rect.top() + text.size().y * 0.80;
    paint_mark(ui.painter(), pos2(rect.left(), baseline - mark_h), mark_h, ON_DARK);
    ui.painter()
        .galley(pos2(rect.left() + mark_w + gap, rect.top()), text, c::TEXT);
}

/// RGBA pixels of the app icon (dark rounded tile with a hairline border),
/// `size` × `size`, 4× supersampled. `inset` leaves transparent margin
/// around the tile (macOS icons use ~10%).
pub fn rasterize(size: u32, inset: f32) -> Vec<u8> {
    let s = size as f32;
    let tile_rect = Rect::from_min_max(pos2(s * inset, s * inset), pos2(s * (1.0 - inset), s * (1.0 - inset)));
    let radius = tile_rect.width() * 0.225;
    let (fill, border, colors) = (c::MAIN, Some(c::LINE), ON_DARK);
    // The mark fills ~56% of the tile height, centred.
    let mark_h = tile_rect.height() * 0.56;
    let unit = mark_h / H;
    let origin = tile_rect.center() - vec2(W * unit, H * unit) / 2.0;
    let polys: Vec<(Vec<Pos2>, Color32)> = parts(colors)
        .iter()
        .map(|(poly, color)| {
            (
                poly.iter().map(|[x, y]| origin + vec2(x * unit, y * unit)).collect(),
                *color,
            )
        })
        .collect();
    let border_w = (s / 256.0).max(1.0);

    let mut out = vec![0u8; (size * size * 4) as usize];
    const SS: u32 = 4;
    for py in 0..size {
        for px in 0..size {
            let mut acc = [0f32; 4];
            for sy in 0..SS {
                for sx in 0..SS {
                    let p = pos2(
                        px as f32 + (sx as f32 + 0.5) / SS as f32,
                        py as f32 + (sy as f32 + 0.5) / SS as f32,
                    );
                    let color = sample(p, tile_rect, radius, fill, border.map(|b| (b, border_w)), &polys);
                    for (a, v) in acc.iter_mut().zip(color) {
                        *a += v;
                    }
                }
            }
            let n = (SS * SS) as f32;
            let i = ((py * size + px) * 4) as usize;
            // Average premultiplied, then un-premultiply for plain RGBA.
            let alpha = acc[3] / n;
            for k in 0..3 {
                out[i + k] = if alpha > 0.0 {
                    (acc[k] / n / alpha).round().clamp(0.0, 255.0) as u8
                } else {
                    0
                };
            }
            out[i + 3] = (alpha * 255.0).round() as u8;
        }
    }
    out
}

/// Premultiplied colour (rgb 0–255 × alpha, alpha 0–1) at one sample point.
fn sample(
    p: Pos2,
    tile: Rect,
    radius: f32,
    fill: Color32,
    border: Option<(Color32, f32)>,
    polys: &[(Vec<Pos2>, Color32)],
) -> [f32; 4] {
    let d = rounded_rect_distance(p, tile, radius);
    if d > 0.0 {
        return [0.0; 4];
    }
    let mut color = fill;
    if let Some((b, w)) = border {
        if d > -w {
            color = b;
        }
    }
    for (poly, c) in polys {
        if inside_convex(p, poly) {
            color = *c;
        }
    }
    [color.r() as f32, color.g() as f32, color.b() as f32, 1.0]
}

/// Signed distance to a rounded rectangle (negative inside).
fn rounded_rect_distance(p: Pos2, r: Rect, radius: f32) -> f32 {
    let half = r.size() / 2.0 - vec2(radius, radius);
    let q = (p - r.center()).abs() - half;
    let outside = vec2(q.x.max(0.0), q.y.max(0.0)).length();
    outside + q.x.max(q.y).min(0.0) - radius
}

fn inside_convex(p: Pos2, poly: &[Pos2]) -> bool {
    let n = poly.len();
    (0..n).all(|i| {
        let (a, b) = (poly[i], poly[(i + 1) % n]);
        (b - a).x * (p - a).y - (b - a).y * (p - a).x >= 0.0
    })
}

/// The window icon (title bar, Dock, taskbar) at 256 px.
pub fn window_icon() -> egui::IconData {
    let size = 256;
    egui::IconData {
        rgba: rasterize(size, 0.0),
        width: size,
        height: size,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_has_the_mark_on_a_rounded_tile() {
        let px = rasterize(64, 0.0);
        let at = |x: usize, y: usize| &px[(y * 64 + x) * 4..(y * 64 + x) * 4 + 4];
        assert_eq!(at(0, 0)[3], 0, "rounded corner is transparent");
        assert_eq!(
            at(32, 0),
            [c::LINE.r(), c::LINE.g(), c::LINE.b(), 255],
            "hairline border"
        );
        assert_eq!(at(32, 3), [c::MAIN.r(), c::MAIN.g(), c::MAIN.b(), 255], "dark tile");
        // Somewhere in the stem the letter colour shows, and the drop is amber.
        let letter = (0..64).any(|y| at(17, y)[..3] == [c::TEXT.r(), c::TEXT.g(), c::TEXT.b()]);
        let drop = (0..64).any(|y| at(17, y)[..3] == [0xdb, 0xae, 0x66]);
        assert!(letter && drop);
    }
}
