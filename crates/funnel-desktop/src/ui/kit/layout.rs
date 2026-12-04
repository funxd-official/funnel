use super::code::highlight_inline;
use crate::ui::theme::{c, font, stroke, CONTROL_H};
use egui::{vec2, Align2, Color32, Margin, Rect, Response, Sense, StrokeKind, TextEdit, Ui};

pub fn hline(ui: &mut Ui) {
    let rect = ui.available_rect_before_wrap();
    let y = ui.cursor().min.y;
    ui.painter().hline(rect.x_range(), y, stroke(1.0, c::LINE));
}

/// Dashed outline used for drop zones and hint boxes.
pub fn dashed_rect(ui: &Ui, rect: Rect, color: Color32) {
    let stroke = stroke(1.0, color);
    let dash = 4.0;
    let gap = 3.0;
    let p = ui.painter();
    for (a, b) in [
        (rect.left_top(), rect.right_top()),
        (rect.right_top(), rect.right_bottom()),
        (rect.right_bottom(), rect.left_bottom()),
        (rect.left_bottom(), rect.left_top()),
    ] {
        p.extend(egui::Shape::dashed_line(&[a, b], stroke, dash, gap));
    }
}

/// Input label above the field (rule 2): 11 px, muted.
pub fn field_label(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(egui::RichText::new(text).font(font::sans(font::SMALL)).color(c::MUTED)).selectable(false));
}

/// egui's single-line field keeps the line breaks of pasted text, which then
/// draw over the rows below; join the lines with a space instead.
pub fn one_line(text: &mut String) {
    if text.contains(['\n', '\r']) {
        *text = text
            .split(['\n', '\r'])
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
    }
}

/// Only an edit is cleaned up: a saved value with line breaks (a Postman
/// description) stays as it is until someone changes it.
fn keep_one_line(resp: Response, text: &mut String) -> Response {
    if resp.changed() {
        one_line(text);
    }
    resp
}

/// Single-line input with the app's padding.
pub fn input(ui: &mut Ui, text: &mut String, width: f32, mono: bool, hint: &str) -> Response {
    let font = if mono {
        font::mono(font::BODY)
    } else {
        font::sans(font::BODY)
    };
    let resp = ui.add(
        TextEdit::singleline(text)
            .font(font)
            .desired_width(width)
            .margin(Margin::symmetric(10, 6))
            .hint_text(egui::RichText::new(hint).color(c::DIM)),
    );
    keep_one_line(resp, text)
}

/// The sidebar's search box (one per section, one shown at a time).
const SEARCH_ID: &str = "sidebar_search";

/// Ask the sidebar search box to take the keyboard on its next frame (⌘P).
pub fn focus_search(ctx: &egui::Context) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(SEARCH_ID).with("focus"), true));
}

/// Sidebar search box with its shortcut (`⌘P` / `Ctrl+P`) shown on the
/// right while it's empty, as in the mock.
pub fn search_input(ui: &mut Ui, text: &mut String, width: f32, hint: &str) -> Response {
    let id = egui::Id::new(SEARCH_ID);
    let keys = crate::ui::theme::shortcut("P");
    // Same box as `input`, so the sidebar headers keep their layout.
    let resp = ui.add(
        TextEdit::singleline(text)
            .id(id)
            .font(font::sans(font::BODY))
            .desired_width(width)
            .margin(Margin::symmetric(10, 6))
            .hint_text(egui::RichText::new(hint).color(c::DIM)),
    );
    let resp = keep_one_line(resp, text);
    if ui.ctx().data_mut(|d| d.remove_temp::<bool>(id.with("focus"))).is_some() {
        resp.request_focus();
    }
    if text.is_empty() && !resp.has_focus() {
        ui.painter().text(
            // The box is drawn a little wider than the response rect.
            resp.rect.right_center() - vec2(2.0, 0.0),
            Align2::RIGHT_CENTER,
            keys,
            font::sans(font::SMALL),
            c::DIM,
        );
    }
    resp
}

/// Single-line mono input that renders `{{variables}}` in accent.
pub fn input_with_vars(ui: &mut Ui, text: &mut String, width: f32, hint: &str, size: f32) -> Response {
    let resp = input_with_vars_keeping_breaks(ui, text, width, hint, size);
    keep_one_line(resp, text)
}

/// [`input_with_vars`] for values that may hold several lines (form fields).
pub fn input_with_vars_keeping_breaks(ui: &mut Ui, text: &mut String, width: f32, hint: &str, size: f32) -> Response {
    let mut layouter = |ui: &Ui, s: &str, _wrap: f32| {
        let job = highlight_inline(s, font::mono(size), c::TEXT);
        ui.fonts(|f| f.layout_job(job))
    };
    let resp = ui.add(
        TextEdit::singleline(text)
            .font(font::mono(size))
            .desired_width(width)
            .margin(Margin::symmetric(10, 6))
            .hint_text(egui::RichText::new(hint).color(c::DIM))
            .layouter(&mut layouter),
    );
    resp
}

/// Width of [`unit_input`], so a column of them lines up.
pub const UNIT_INPUT_W: f32 = 120.0;

/// Number field with its unit inside the box (`30  s`), as in the Settings mockup.
pub fn unit_input(ui: &mut Ui, text: &mut String, unit: &str, hint: &str) -> Response {
    let (rect, _) = ui.allocate_exact_size(vec2(UNIT_INPUT_W, CONTROL_H), Sense::hover());
    let unit_w = if unit.is_empty() {
        0.0
    } else {
        ui.painter()
            .layout_no_wrap(unit.to_owned(), font::mono(font::BODY), c::MUTED)
            .size()
            .x
            + 10.0
    };
    let edit = Rect::from_min_max(rect.min, rect.max - vec2(unit_w, 0.0));
    // Reserve the background slot first so it paints under the text.
    let bg = ui.painter().add(egui::Shape::Noop);
    // While focused, the box keeps what was typed, even when it doesn't parse
    // yet (empty, "3" on the way to "30"); callers rebuild `text` every frame.
    let draft_id = ui.next_auto_id().with("unit_input_draft");
    let mut draft: String = ui.data(|d| d.get_temp(draft_id)).unwrap_or_else(|| text.clone());
    let resp = ui.put(
        edit,
        TextEdit::singleline(&mut draft)
            .frame(false)
            .font(font::mono(font::BODY))
            .desired_width(edit.width() - 20.0)
            .margin(Margin::symmetric(10, 6))
            .hint_text(egui::RichText::new(hint).color(c::DIM)),
    );
    // `put` only advanced past the text box; the unit is part of the field too.
    ui.advance_cursor_after_rect(rect);
    if resp.changed() {
        text.clone_from(&draft);
    }
    if resp.gained_focus() {
        // Clicking in selects the number, so typing replaces it.
        if let Some(mut state) = TextEdit::load_state(ui.ctx(), resp.id) {
            let all = egui::text::CCursorRange::two(
                egui::text::CCursor::new(0),
                egui::text::CCursor::new(draft.chars().count()),
            );
            state.cursor.set_char_range(Some(all));
            state.store(ui.ctx(), resp.id);
        }
    }
    let focused = resp.has_focus(); // not inside `data_mut`: both lock the context
    ui.data_mut(|d| {
        if focused {
            d.insert_temp(draft_id, draft);
        } else {
            d.remove::<String>(draft_id);
        }
    });
    let border = if resp.has_focus() {
        c::ACCENT
    } else if resp.hovered() {
        c::LINE_STRONG
    } else {
        c::INPUT
    };
    ui.painter().set(
        bg,
        egui::epaint::RectShape::new(rect, 3, c::INPUT, stroke(1.0, border), StrokeKind::Inside),
    );
    if !unit.is_empty() {
        ui.painter().text(
            rect.right_center() - vec2(10.0, 0.0),
            Align2::RIGHT_CENTER,
            unit,
            font::mono(font::BODY),
            c::MUTED,
        );
    }
    resp
}

/// A settings row: title + description on the left, control on the right,
/// line underneath.
pub fn setting_row(ui: &mut Ui, title: &str, desc: &str, control: impl FnOnce(&mut Ui)) {
    // Control first, so the text wraps in what is left instead of running under it.
    let width = ui.available_width();
    ui.allocate_ui_with_layout(
        egui::vec2(width, 44.0),
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            ui.set_min_size(egui::vec2(width, 44.0));
            control(ui);
            ui.add_space(12.0);
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.add_space(6.0);
                ui.add(egui::Label::new(egui::RichText::new(title).font(font::sans(13.0)).color(c::TEXT)).wrap());
                ui.add(egui::Label::new(egui::RichText::new(desc).font(font::sans(font::SMALL)).color(c::DIM)).wrap());
                ui.add_space(6.0);
            });
        },
    );
    let r = ui.min_rect();
    ui.painter()
        .hline(r.x_range(), ui.cursor().min.y + 2.0, stroke(1.0, c::LINE));
    ui.add_space(6.0);
}

#[cfg(test)]
mod tests {
    use super::one_line;

    #[test]
    fn pasted_line_breaks_become_spaces() {
        let mut s = "Bearer abc\r\n".to_string();
        one_line(&mut s);
        assert_eq!(s, "Bearer abc");
        let mut s = "{\n  \"a\": \"1\"\n}".to_string();
        one_line(&mut s);
        assert_eq!(s, "{   \"a\": \"1\" }");
    }
}
