//! Scripted runs only (feature `screenshot`): finds text drawn on top of
//! other text, or running over the edge of a box (a button, a field, a
//! card). With `FUNNEL_OVERLAPS=<file>` every frame is checked and each new
//! finding is added to the file, so an e2e run doubles as a sweep of every
//! screen it visits.
//!
//! A report to read, not a pass/fail check: a highlight behind part of a
//! text, or a bar drawn over a list on purpose, shows up here too.

use egui::{Color32, Rect, Shape};
use std::collections::HashSet;
use std::io::Write;
use std::sync::Mutex;

/// Less than this, in points, is two things touching, not one on the other.
const SLACK: f32 = 3.0;

struct Text {
    rect: Rect,
    text: String,
    /// Rows of one wrapped text sit close on purpose.
    galley: usize,
}

static SEEN: Mutex<Option<HashSet<String>>> = Mutex::new(None);
/// What the frame before this one found.
static LAST: Mutex<Option<HashSet<String>>> = Mutex::new(None);

/// Check what this frame drew; `place` (the section, the dialog) goes in each line.
pub fn check(ctx: &egui::Context, place: &str) {
    let Some(file) = std::env::var_os("FUNNEL_OVERLAPS") else {
        return;
    };
    // Smaller than the window can be made by hand (a script can): not a real screen.
    let screen = ctx.screen_rect();
    if screen.width() < 1024.0 || screen.height() < 640.0 {
        return;
    }
    let mut layers: Vec<egui::LayerId> = ctx.memory(|m| m.layer_ids().collect());
    layers.push(egui::LayerId::background());
    let mut found = Vec::new();
    ctx.graphics(|g| {
        for layer in layers {
            let Some(list) = g.get(layer) else { continue };
            let mut seen = Layer::default();
            for entry in list.all_entries() {
                seen.add(&entry.shape, entry.clip_rect, &mut found);
            }
        }
    });
    // One frame of it is a layout settling (the first frame of a new row),
    // not something anyone sees: only what is there two frames running counts.
    let now: HashSet<String> = found.into_iter().map(|f| format!("{place}\t{f}")).collect();
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let stayed: Vec<String> = last
        .as_ref()
        .map_or(Vec::new(), |l| now.intersection(l).cloned().collect());
    *last = Some(now);
    if stayed.is_empty() {
        return;
    }
    let script = std::env::var("FUNNEL_SCRIPT").unwrap_or_default();
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let seen = seen.get_or_insert_with(HashSet::new);
    let new: Vec<String> = stayed.into_iter().filter(|line| seen.insert(line.clone())).collect();
    if new.is_empty() {
        return;
    }
    if let Ok(mut out) = std::fs::OpenOptions::new().create(true).append(true).open(file) {
        for line in new {
            let _ = writeln!(out, "{line}\t{script}");
        }
    }
}

/// Every row of text this frame drew and where, the page first and what lies
/// over it after: what the `texts` and `clicktext:` script steps read
/// (debug.rs). A row under a dialog is still in the list.
pub fn texts(ctx: &egui::Context) -> Vec<(String, Rect)> {
    let mut layers = vec![egui::LayerId::background()];
    for layer in ctx.memory(|m| m.layer_ids().collect::<Vec<_>>()) {
        if !layers.contains(&layer) {
            layers.push(layer);
        }
    }
    let mut out = Vec::new();
    ctx.graphics(|g| {
        for layer in layers {
            let Some(list) = g.get(layer) else { continue };
            for entry in list.all_entries() {
                rows(&entry.shape, entry.clip_rect, &mut out);
            }
        }
    });
    out
}

fn rows(shape: &Shape, clip: Rect, out: &mut Vec<(String, Rect)>) {
    match shape {
        Shape::Vec(shapes) => shapes.iter().for_each(|s| rows(s, clip, out)),
        Shape::Text(t) if t.opacity_factor > 0.0 => {
            for row in &t.galley.rows {
                let rect = row.visuals.mesh_bounds.translate(t.pos.to_vec2()).intersect(clip);
                let text = row.text();
                if !text.trim().is_empty() && rect.is_positive() {
                    out.push((text.trim().to_string(), rect));
                }
            }
        }
        _ => {}
    }
}

/// What one layer has drawn so far, in paint order.
#[derive(Default)]
struct Layer {
    texts: Vec<Text>,
    boxes: Vec<Rect>,
    galleys: usize,
}

impl Layer {
    fn add(&mut self, shape: &Shape, clip: Rect, found: &mut Vec<String>) {
        match shape {
            Shape::Vec(shapes) => shapes.iter().for_each(|s| self.add(s, clip, found)),
            Shape::Rect(r) if r.blur_width == 0.0 => {
                let rect = r.rect.intersect(clip);
                let edged = r.stroke.width > 0.0 && r.stroke.color.a() > 0;
                if rect.width() < 8.0 || rect.height() < 8.0 || (r.fill.a() == 0 && !edged) {
                    return;
                }
                // A see-through band behind part of a line (a changed word, a selection).
                if !edged && r.fill.a() < 255 && rect.height() <= 24.0 {
                    return;
                }
                if r.fill.a() == 255 {
                    self.cover(rect, found);
                }
                self.boxes.push(rect);
            }
            Shape::Text(t) if t.angle == 0.0 && t.opacity_factor > 0.0 => {
                let faint = |c: Color32| c.a() < 40;
                if t.override_text_color.is_some_and(faint) {
                    return;
                }
                self.galleys += 1;
                for row in &t.galley.rows {
                    let text = row.text();
                    let rect = row.visuals.mesh_bounds.translate(t.pos.to_vec2()).intersect(clip);
                    if text.trim().chars().count() < 2 || rect.width() < SLACK || rect.height() < SLACK {
                        continue;
                    }
                    self.text(
                        Text {
                            rect,
                            text: text.trim().chars().take(60).collect(),
                            galley: self.galleys,
                        },
                        found,
                    );
                }
            }
            _ => {}
        }
    }

    fn text(&mut self, new: Text, found: &mut Vec<String>) {
        for old in &self.texts {
            if old.galley != new.galley && on(old.rect, new.rect) {
                found.push(format!(
                    "text on text\t{:?}\t{:?}\t{}",
                    old.text,
                    new.text,
                    at(new.rect)
                ));
            }
        }
        for b in &self.boxes {
            // Inside its box (a button's label), or the box inside it (a highlight): fine.
            let fits = b.expand(2.0).contains_rect(new.rect) || new.rect.expand(2.0).contains_rect(*b);
            if on(*b, new.rect) && !fits {
                found.push(format!(
                    "text over a box's edge\t{:?}\t{}\t{}",
                    new.text,
                    at(*b),
                    at(new.rect)
                ));
            }
        }
        self.texts.push(new);
    }

    /// A filled box hides what was drawn under it: a text it cuts is a
    /// finding of its own, and what is left of that text is what still shows.
    fn cover(&mut self, by: Rect, found: &mut Vec<String>) {
        self.boxes.retain(|b| !by.contains_rect(*b));
        self.texts.retain_mut(|t| {
            if !on(by, t.rect) {
                return true;
            }
            if by.expand(1.0).contains_rect(t.rect) {
                return false;
            }
            found.push(format!("text cut by a box\t{:?}\t{}\t{}", t.text, at(by), at(t.rect)));
            // Keep the part beside the box when it spans the text's height.
            if by.top() <= t.rect.top() && by.bottom() >= t.rect.bottom() {
                if by.left() <= t.rect.left() {
                    t.rect.min.x = by.right();
                } else {
                    t.rect.max.x = by.left();
                }
            }
            t.rect.width() >= SLACK
        });
    }
}

fn on(a: Rect, b: Rect) -> bool {
    let both = a.intersect(b);
    both.width() >= SLACK && both.height() >= SLACK
}

fn at(r: Rect) -> String {
    format!("{:.0},{:.0} {:.0}x{:.0}", r.left(), r.top(), r.width(), r.height())
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, vec2};

    fn row(layer: &mut Layer, text: &str, at: (f32, f32), found: &mut Vec<String>) {
        layer.galleys += 1;
        let rect = Rect::from_min_size(pos2(at.0, at.1), vec2(100.0, 12.0));
        let galley = layer.galleys;
        layer.text(
            Text {
                rect,
                text: text.into(),
                galley,
            },
            found,
        );
    }

    #[test]
    fn a_text_on_another_or_over_a_buttons_edge_is_found_and_a_label_in_its_button_is_not() {
        let (mut layer, mut found) = (Layer::default(), Vec::new());
        layer
            .boxes
            .push(Rect::from_min_size(pos2(300.0, 0.0), vec2(120.0, 30.0)));
        row(&mut layer, "Check now", (310.0, 9.0), &mut found);
        row(&mut layer, "a line under it", (0.0, 40.0), &mut found);
        assert!(found.is_empty(), "{found:?}");
        row(
            &mut layer,
            "is the latest version · checked just now",
            (250.0, 15.0),
            &mut found,
        );
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found[0].starts_with("text on text") && found[1].starts_with("text over a box's edge"));
    }
}
