use crate::ui::theme::{c, font, stroke};
use egui::{pos2, vec2, Align2, Color32, CursorIcon, Rect, Response, Sense, StrokeKind, Ui};

/// Segmented control: options side by side, the active one on `line`.
pub fn segmented<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, &str)]) -> bool {
    segmented_sized(ui, value, options, font::BODY)
}

pub fn segmented_sized<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, &str)], size: f32) -> bool {
    let font = font::sans(size);
    let galleys: Vec<_> = options
        .iter()
        .map(|(_, l)| ui.painter().layout_no_wrap(l.to_string(), font.clone(), c::TEXT))
        .collect();
    let pad = 11.0;
    let height = 28.0;
    let width: f32 = galleys.iter().map(|g| g.size().x + pad * 2.0).sum::<f32>() + 6.0;
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    ui.painter()
        .rect(rect, 4, c::CHROME, stroke(1.0, c::LINE), StrokeKind::Inside);
    let mut x = rect.min.x + 3.0;
    let mut changed = false;
    for ((opt, _label), galley) in options.iter().zip(galleys) {
        let w = galley.size().x + pad * 2.0;
        let seg = Rect::from_min_size(pos2(x, rect.min.y + 3.0), vec2(w, height - 6.0));
        #[cfg(feature = "screenshot")]
        crate::debug::mark(ui.ctx(), &format!("seg-{_label}"), seg);
        let resp = ui
            .interact(seg, ui.id().with(("seg", x as i32, rect.min.y as i32)), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        let active = *value == *opt;
        if active {
            ui.painter().rect_filled(seg, 3, c::LINE);
        } else if resp.hovered() {
            ui.painter().rect_filled(seg, 3, c::INPUT);
        }
        let color = if active { c::TEXT } else { c::MUTED };
        ui.painter().galley(seg.center() - galley.size() / 2.0, galley, color);
        if resp.clicked() && !active {
            *value = *opt;
            changed = true;
        }
        x += w;
    }
    changed
}

/// Pill toggle: accent when on.
pub fn toggle(ui: &mut Ui, on: &mut bool) -> Response {
    let (rect, mut resp) = ui.allocate_exact_size(vec2(30.0, 16.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = ui.ctx().animate_bool(resp.id, *on);
    let bg = lerp_color(c::LINE_STRONG, c::ACCENT, t);
    ui.painter().rect_filled(rect, 8, bg);
    let x = egui::lerp(rect.left() + 8.0..=rect.right() - 8.0, t);
    ui.painter()
        .circle_filled(pos2(x, rect.center().y), 5.5, if *on { c::MAIN } else { c::SOFT });
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Checkbox: accent square with a dark check.
pub fn checkbox(ui: &mut Ui, checked: &mut bool) -> Response {
    let (rect, mut resp) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::click());
    if resp.clicked() {
        *checked = !*checked;
        resp.mark_changed();
    }
    if *checked {
        ui.painter().rect_filled(rect, 3, c::ACCENT);
        let s = stroke(1.8, c::MAIN);
        let p = |x: f32, y: f32| pos2(rect.min.x + x * rect.width(), rect.min.y + y * rect.height());
        ui.painter().line_segment([p(0.22, 0.52), p(0.42, 0.72)], s);
        ui.painter().line_segment([p(0.42, 0.72), p(0.78, 0.30)], s);
    } else {
        let border = if resp.hovered() { c::MUTED } else { c::LINE_STRONG };
        ui.painter()
            .rect(rect, 3, Color32::TRANSPARENT, stroke(1.0, border), StrokeKind::Inside);
    }
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

pub struct TabItem<'a, T> {
    pub value: T,
    pub label: &'a str,
    pub count: Option<usize>,
    pub check: bool,
    /// A red `!` (a script that failed), or a red count (failed tests).
    pub alert: bool,
}

impl<'a, T> TabItem<'a, T> {
    pub fn new(value: T, label: &'a str) -> Self {
        Self {
            value,
            label,
            count: None,
            check: false,
            alert: false,
        }
    }

    pub fn alert(mut self, yes: bool) -> Self {
        self.alert = yes;
        self
    }

    pub fn count(mut self, n: usize) -> Self {
        self.count = (n > 0).then_some(n);
        self
    }

    pub fn check(mut self, yes: bool) -> Self {
        self.check = yes;
        self
    }
}

/// Underlined tab strip used in panel headers (36 px tall).
pub fn tab_strip<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, items: &[TabItem<'_, T>]) -> bool {
    let mut changed = false;
    // A narrow pane tightens the gaps (down to 6 px) before a tab gets cut off.
    let widths: f32 = items
        .iter()
        .map(|i| {
            let label = ui.fonts(|f| {
                f.layout_no_wrap(i.label.to_string(), font::sans(13.0), c::TEXT)
                    .size()
                    .x
            });
            let count = i.count.map_or(0.0, |n| {
                ui.fonts(|f| f.layout_no_wrap(n.to_string(), font::sans(10.0), c::SOFT).size().x) + 12.0
            });
            let marks = if i.check { 14.0 } else { 0.0 } + if i.alert && i.count.is_none() { 18.0 } else { 0.0 };
            label + count + marks
        })
        .sum();
    let gaps = items.len().saturating_sub(1).max(1) as f32;
    let gap = ((ui.available_width() - widths) / gaps).clamp(6.0, 18.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        for item in items {
            let active = *value == item.value;
            let color = if active { c::TEXT } else { c::MUTED };
            let label = ui
                .painter()
                .layout_no_wrap(item.label.to_string(), font::sans(13.0), color);
            let count = item
                .count
                .map(|n| ui.painter().layout_no_wrap(n.to_string(), font::sans(10.0), c::SOFT));
            let bang = item.alert && item.count.is_none();
            let extra = count.as_ref().map_or(0.0, |g| g.size().x + 12.0)
                + if item.check { 14.0 } else { 0.0 }
                + if bang { 18.0 } else { 0.0 };
            let (rect, resp) = ui.allocate_exact_size(vec2(label.size().x + extra, 36.0), Sense::click());
            let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
            let y = rect.center().y - label.size().y / 2.0;
            let mut x = rect.min.x;
            let label_w = label.size().x;
            ui.painter()
                .galley(pos2(x, y), label, if resp.hovered() { c::TEXT } else { color });
            x += label_w + 5.0;
            if let Some(g) = count {
                let chip = Rect::from_min_size(pos2(x, rect.center().y - 7.0), vec2(g.size().x + 8.0, 14.0));
                ui.painter()
                    .rect_filled(chip, 7, if item.alert { c::ERR } else { c::LINE });
                ui.painter().galley(
                    chip.center() - g.size() / 2.0,
                    g,
                    if item.alert { c::MAIN } else { c::SOFT },
                );
                x = chip.max.x + 4.0;
            }
            if item.check {
                super::icons::mark(ui.painter(), pos2(x + 4.0, rect.center().y), true, c::OK);
            }
            if bang {
                let dot = Rect::from_center_size(pos2(x + 6.0, rect.center().y), vec2(14.0, 14.0));
                ui.painter().rect_filled(dot, 7, c::ERR);
                ui.painter()
                    .text(dot.center(), Align2::CENTER_CENTER, "!", font::strong(10.0), c::MAIN);
            }
            if active {
                let bar = Rect::from_min_max(pos2(rect.min.x, rect.max.y - 2.0), pos2(rect.max.x, rect.max.y));
                ui.painter().rect_filled(bar, 0, c::ACCENT);
            }
            if resp.clicked() && !active {
                *value = item.value;
                changed = true;
            }
        }
    });
    changed
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t) as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

/// Small caret for `ComboBox::icon`, matching the `▾` used in the custom dropdowns.
pub fn caret(ui: &Ui, rect: Rect, _visuals: &egui::style::WidgetVisuals, open: bool, _: egui::AboveOrBelow) {
    let c0 = rect.center();
    let (w, h) = (3.0, 2.0);
    let points = if open {
        vec![pos2(c0.x - w, c0.y + h), pos2(c0.x + w, c0.y + h), pos2(c0.x, c0.y - h)]
    } else {
        vec![pos2(c0.x - w, c0.y - h), pos2(c0.x + w, c0.y - h), pos2(c0.x, c0.y + h)]
    };
    ui.painter()
        .add(egui::Shape::convex_polygon(points, c::MUTED, egui::Stroke::NONE));
}
