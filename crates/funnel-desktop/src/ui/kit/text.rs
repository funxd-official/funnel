use crate::ui::theme::{badge_color, c, font, tint};
use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{Color32, FontId, Galley, Label, Response, RichText, Sense, Ui, Vec2};
use std::sync::Arc;

/// Caption: 10 px, 600, uppercase, +0.08em, dim.
pub fn caption(ui: &mut Ui, text: &str) -> Response {
    let mut job = LayoutJob::default();
    job.append(
        &text.to_uppercase(),
        0.0,
        TextFormat {
            font_id: font::strong(font::CAPTION),
            color: c::DIM,
            extra_letter_spacing: 0.8,
            ..Default::default()
        },
    );
    ui.add(Label::new(job).selectable(false))
}

pub fn muted(ui: &mut Ui, text: impl Into<String>) -> Response {
    ui.add(Label::new(RichText::new(text).font(font::sans(font::SMALL + 0.5)).color(c::MUTED)).selectable(false))
}

pub fn mono(ui: &mut Ui, text: impl Into<String>, color: Color32) -> Response {
    ui.add(Label::new(RichText::new(text).font(font::mono(font::BODY)).color(color)).selectable(false))
}

/// Protocol badge as coloured mono text (tree rows, tabs, history).
pub fn badge(ui: &mut Ui, text: &str) -> Response {
    ui.add(
        Label::new(
            RichText::new(text)
                .font(font::mono_strong(font::CAPTION))
                .color(badge_color(text)),
        )
        .selectable(false),
    )
}

/// Badge on a tinted chip, e.g. the welcome cards and "auto" markers.
pub fn pill(ui: &mut Ui, text: &str, color: Color32, mono: bool) -> Response {
    let font = if mono {
        font::mono_strong(font::CAPTION)
    } else {
        font::sans(font::CAPTION + 0.5)
    };
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font, color);
    let size = galley.size() + Vec2::new(10.0, 4.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect_filled(rect, 3, tint(color, 34));
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, color);
    resp
}

/// `1 request`, `3 requests`.
pub fn plural(n: usize, word: &str) -> String {
    if n == 1 {
        format!("{n} {word}")
    } else {
        format!("{n} {word}s")
    }
}

/// One line of text, cut with "…" when wider than `max_width`
/// (check `galley.elided` to add a tooltip with the full text).
pub fn elided(ui: &Ui, text: &str, font: FontId, color: Color32, max_width: f32) -> Arc<Galley> {
    elided_job(
        ui,
        LayoutJob::simple_singleline(text.to_owned(), font, color),
        max_width,
    )
}

pub fn elided_job(ui: &Ui, mut job: LayoutJob, max_width: f32) -> Arc<Galley> {
    job.wrap = TextWrapping {
        max_width: max_width.max(12.0),
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    ui.fonts(|f| f.layout_job(job))
}

/// "just now", "2 min ago", "1 h ago", "yesterday", "12 Oct".
pub fn ago(when: chrono::DateTime<chrono::Utc>) -> String {
    let secs = (chrono::Utc::now() - when).num_seconds().max(0);
    match secs {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", secs / 60),
        3600..=86_399 => format!("{} h ago", secs / 3600),
        86_400..=172_799 => "yesterday".into(),
        _ => when.with_timezone(&chrono::Local).format("%-d %b").to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::plural;

    /// A saved PDF's toast said "1 pages". Every report has two pages or
    /// more today, so no e2e case reaches the one-page wording.
    #[test]
    fn one_of_something_has_no_s() {
        assert_eq!(plural(1, "page"), "1 page");
        assert_eq!(plural(2, "page"), "2 pages");
        assert_eq!(plural(0, "request"), "0 requests");
    }
}
