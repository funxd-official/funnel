//! Code editor and viewer with light syntax colouring:
//! keys in info, strings in success, numbers/literals and `{{vars}}` in accent.

use crate::ui::theme::{c, font};
use egui::text::{LayoutJob, TextFormat};
use egui::{pos2, Align2, Color32, FontId, Galley, Id, ScrollArea, Sense, TextEdit, Ui, Vec2};
use funnel_domain::variables::{segments, Segment};
use std::sync::Arc;

pub const LINE_HEIGHT: f32 = 22.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    Json,
    Xml,
    /// Request scripts.
    Js,
    Sql,
    Plain,
}

impl Lang {
    pub fn guess(text: &str) -> Self {
        match text.trim_start().chars().next() {
            Some('{') | Some('[') => Lang::Json,
            Some('<') => Lang::Xml,
            _ => Lang::Plain,
        }
    }
}

fn fmt(font: &FontId, color: Color32) -> TextFormat {
    TextFormat {
        font_id: font.clone(),
        color,
        line_height: Some(LINE_HEIGHT),
        ..Default::default()
    }
}

/// Text with `{{variables}}` in accent (URL bars, header values).
pub fn highlight_inline(text: &str, font: FontId, base: Color32) -> LayoutJob {
    let mut job = LayoutJob::default();
    push_with_vars(&mut job, text, &font, base);
    job
}

fn push_with_vars(job: &mut LayoutJob, text: &str, font: &FontId, base: Color32) {
    for seg in segments(text) {
        match seg {
            Segment::Text(t) => job.append(t, 0.0, plain(font, base)),
            Segment::Var { raw, .. } => job.append(raw, 0.0, plain(font, c::ACCENT)),
        }
    }
}

fn plain(font: &FontId, color: Color32) -> TextFormat {
    TextFormat {
        font_id: font.clone(),
        color,
        ..Default::default()
    }
}

pub fn highlight(text: &str, lang: Lang, font: &FontId) -> LayoutJob {
    let mut job = LayoutJob::default();
    match lang {
        Lang::Json => json_tokens(&mut job, text, font),
        Lang::Xml => xml_tokens(&mut job, text, font),
        Lang::Js => js_tokens(&mut job, text, font),
        Lang::Sql => sql_tokens(&mut job, text, font),
        Lang::Plain => {
            for seg in segments(text) {
                match seg {
                    Segment::Text(t) => job.append(t, 0.0, fmt(font, c::TEXT)),
                    Segment::Var { raw, .. } => job.append(raw, 0.0, fmt(font, c::ACCENT)),
                }
            }
        }
    }
    job
}

fn json_tokens(job: &mut LayoutJob, text: &str, font: &FontId) {
    let bytes = text.as_bytes();
    let mut i = 0;
    let mut plain_start = 0;
    let flush = |job: &mut LayoutJob, from: usize, to: usize| {
        if to > from {
            job.append(&text[from..to], 0.0, fmt(font, c::TEXT));
        }
    };
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                flush(job, plain_start, i);
                let start = i;
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' && bytes[i] != b'\n' {
                    if bytes[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
                i = (i + 1).min(bytes.len());
                let token = &text[start..i];
                let rest = text[i..].trim_start_matches([' ', '\t']);
                let color = if rest.starts_with(':') { c::INFO } else { c::OK };
                for seg in segments(token) {
                    match seg {
                        Segment::Text(t) => job.append(t, 0.0, fmt(font, color)),
                        Segment::Var { raw, .. } => job.append(raw, 0.0, fmt(font, c::ACCENT)),
                    }
                }
                plain_start = i;
            }
            b'-' | b'0'..=b'9' => {
                flush(job, plain_start, i);
                let start = i;
                i += 1;
                while i < bytes.len() && matches!(bytes[i], b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-') {
                    i += 1;
                }
                job.append(&text[start..i], 0.0, fmt(font, c::ACCENT));
                plain_start = i;
            }
            b't' | b'f' | b'n' => {
                let word = ["true", "false", "null"].into_iter().find(|w| text[i..].starts_with(w));
                match word {
                    Some(w) => {
                        flush(job, plain_start, i);
                        job.append(w, 0.0, fmt(font, c::ACCENT));
                        i += w.len();
                        plain_start = i;
                    }
                    None => i += 1,
                }
            }
            b'{' if text[i..].starts_with("{{") => {
                // A bare {{var}} used as a value, e.g. "qty": {{n}}.
                if let Some(end) = text[i..].find("}}") {
                    flush(job, plain_start, i);
                    job.append(&text[i..i + end + 2], 0.0, fmt(font, c::ACCENT));
                    i += end + 2;
                    plain_start = i;
                } else {
                    i += 1;
                }
            }
            _ => {
                // Advance by a whole UTF-8 char.
                i += text[i..].chars().next().map_or(1, char::len_utf8);
            }
        }
    }
    flush(job, plain_start, bytes.len());
}

/// Scripts in the app's colours: strings green, numbers and literals amber,
/// keywords purple, `funnel` / `console` cyan, comments dim.
fn js_tokens(job: &mut LayoutJob, text: &str, font: &FontId) {
    const KEYWORDS: [&str; 22] = [
        "const", "let", "var", "if", "else", "return", "function", "throw", "new", "for", "while", "do", "try",
        "catch", "finally", "of", "in", "typeof", "async", "await", "break", "continue",
    ];
    const LITERALS: [&str; 4] = ["true", "false", "null", "undefined"];
    let mut rest = text;
    while let Some(ch) = rest.chars().next() {
        let (len, color) = if rest.starts_with("//") {
            (rest.find('\n').unwrap_or(rest.len()), c::DIM)
        } else if let Some(body) = rest.strip_prefix("/*") {
            (body.find("*/").map_or(rest.len(), |e| e + 4), c::DIM)
        } else if matches!(ch, '"' | '\'' | '`') {
            let mut end = rest.len();
            let mut escaped = false;
            for (i, c2) in rest.char_indices().skip(1) {
                if escaped {
                    escaped = false;
                } else if c2 == '\\' {
                    escaped = true;
                } else if c2 == ch || (c2 == '\n' && ch != '`') {
                    end = i + c2.len_utf8();
                    break;
                }
            }
            (end, c::OK)
        } else if ch.is_ascii_digit() {
            (
                rest.find(|c2: char| !(c2.is_ascii_alphanumeric() || c2 == '.'))
                    .unwrap_or(rest.len()),
                c::ACCENT,
            )
        } else if ch.is_alphabetic() || ch == '_' || ch == '$' {
            let end = rest
                .find(|c2: char| !(c2.is_alphanumeric() || c2 == '_' || c2 == '$'))
                .unwrap_or(rest.len());
            let word = &rest[..end];
            let color = if KEYWORDS.contains(&word) {
                c::RPC
            } else if LITERALS.contains(&word) {
                c::ACCENT
            } else if word == "funnel" || word == "console" {
                c::INFO
            } else {
                c::TEXT
            };
            (end, color)
        } else {
            (ch.len_utf8(), c::TEXT)
        };
        job.append(&rest[..len], 0.0, fmt(font, color));
        rest = &rest[len..];
    }
}

/// SQL: keywords purple, strings green, numbers amber, comments dim.
fn sql_tokens(job: &mut LayoutJob, text: &str, font: &FontId) {
    const KEYWORDS: [&str; 62] = [
        "ALL",
        "ALTER",
        "AND",
        "AS",
        "ASC",
        "BETWEEN",
        "BY",
        "CASE",
        "CREATE",
        "CROSS",
        "DELETE",
        "DESC",
        "DISTINCT",
        "DROP",
        "ELSE",
        "END",
        "EXCEPT",
        "EXISTS",
        "FALSE",
        "FETCH",
        "FROM",
        "FULL",
        "GROUP",
        "HAVING",
        "IN",
        "INDEX",
        "INNER",
        "INSERT",
        "INTERSECT",
        "INTO",
        "IS",
        "JOIN",
        "LEFT",
        "LIKE",
        "LIMIT",
        "NATURAL",
        "NOT",
        "NULL",
        "OFFSET",
        "ON",
        "OR",
        "ORDER",
        "OUTER",
        "OVER",
        "PARTITION",
        "PRIMARY",
        "RETURNING",
        "RIGHT",
        "ROWS",
        "SELECT",
        "SET",
        "TABLE",
        "THEN",
        "TOP",
        "TRUE",
        "UNION",
        "UPDATE",
        "USING",
        "VALUES",
        "WHEN",
        "WHERE",
        "WITH",
    ];
    let mut rest = text;
    while let Some(ch) = rest.chars().next() {
        let (len, color) = if rest.starts_with("--") {
            (rest.find('\n').unwrap_or(rest.len()), c::DIM)
        } else if let Some(body) = rest.strip_prefix("/*") {
            (body.find("*/").map_or(rest.len(), |e| e + 4), c::DIM)
        } else if ch == '\'' {
            (rest[1..].find('\'').map_or(rest.len(), |e| e + 2), c::OK)
        } else if ch.is_ascii_digit() {
            (
                rest.find(|c2: char| !(c2.is_ascii_digit() || c2 == '.'))
                    .unwrap_or(rest.len()),
                c::ACCENT,
            )
        } else if ch.is_alphabetic() || ch == '_' {
            let end = rest
                .find(|c2: char| !(c2.is_alphanumeric() || c2 == '_'))
                .unwrap_or(rest.len());
            let keyword = KEYWORDS.iter().any(|k| k.eq_ignore_ascii_case(&rest[..end]));
            (end, if keyword { c::RPC } else { c::TEXT })
        } else {
            (ch.len_utf8(), c::TEXT)
        };
        job.append(&rest[..len], 0.0, fmt(font, color));
        rest = &rest[len..];
    }
}

fn xml_tokens(job: &mut LayoutJob, text: &str, font: &FontId) {
    let mut rest = text;
    while let Some(start) = rest.find('<') {
        if start > 0 {
            push_vars_fmt(job, &rest[..start], font, c::TEXT);
        }
        let end = rest[start..].find('>').map_or(rest.len(), |e| start + e + 1);
        job.append(&rest[start..end], 0.0, fmt(font, c::INFO));
        rest = &rest[end..];
    }
    push_vars_fmt(job, rest, font, c::TEXT);
}

fn push_vars_fmt(job: &mut LayoutJob, text: &str, font: &FontId, base: Color32) {
    for seg in segments(text) {
        match seg {
            Segment::Text(t) => job.append(t, 0.0, fmt(font, base)),
            Segment::Var { raw, .. } => job.append(raw, 0.0, fmt(font, c::ACCENT)),
        }
    }
}

/// Gutter-less editor that wraps long lines, for short messages (WebSocket composer).
pub fn message_editor(ui: &mut Ui, id_salt: impl std::hash::Hash, text: &mut String, lang: Lang, height: f32) -> bool {
    wrapped_editor(ui, id_salt, text, lang, height, Place::default())
        .response
        .changed()
}

/// Places in an editor's text, as char indices.
#[derive(Clone, Copy, Default)]
pub struct Place {
    /// Take the keyboard with the cursor here.
    pub go_to: Option<usize>,
    /// Mark the character that is wrong.
    pub wrong: Option<usize>,
    /// Scroll `wrong` into view, unless the editor has the keyboard: the
    /// view never jumps while someone types.
    pub reveal: bool,
}

impl Place {
    fn before(self, ui: &Ui, id: Id) {
        if let Some(at) = self.go_to {
            let mut state = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
            let cursor = egui::text::CCursor::new(at);
            state.cursor.set_char_range(Some(egui::text::CCursorRange::one(cursor)));
            state.store(ui.ctx(), id);
            ui.memory_mut(|m| m.request_focus(id));
        }
    }

    fn after(self, ui: &Ui, out: &egui::text_edit::TextEditOutput) {
        let rect_at = |at: usize| {
            let at = egui::text::CCursor::new(at);
            let start = out.galley.pos_from_ccursor(at);
            let end = out.galley.pos_from_ccursor(at + 1);
            let width = if end.min.x > start.min.x {
                end.min.x - start.min.x
            } else {
                7.0
            };
            egui::Rect::from_min_size(out.galley_pos + start.min.to_vec2(), Vec2::new(width, start.height()))
        };
        if let Some(at) = self.go_to {
            ui.scroll_to_rect(rect_at(at).expand(30.0), None);
        }
        if let Some(at) = self.wrong {
            let rect = rect_at(at);
            if self.reveal && !out.response.has_focus() {
                ui.scroll_to_rect(rect.expand(30.0), None);
            }
            let line = egui::Rect::from_x_y_ranges(ui.clip_rect().x_range(), rect.y_range());
            ui.painter().rect_filled(line, 0, crate::ui::theme::tint(c::ERR, 30));
            ui.painter().rect_filled(rect, 2, crate::ui::theme::tint(c::ERR, 120));
        }
    }
}

pub fn wrapped_editor(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash,
    text: &mut String,
    lang: Lang,
    height: f32,
    place: Place,
) -> egui::text_edit::TextEditOutput {
    let font = font::mono(font::BODY);
    ScrollArea::vertical()
        .id_salt(Id::new(("msg", &id_salt)))
        .auto_shrink([false, false])
        .max_height(height)
        .show(ui, |ui| {
            let mut layouter = |ui: &Ui, s: &str, wrap: f32| {
                let mut job = highlight(s, lang, &font);
                job.wrap.max_width = wrap;
                // Base64 has no spaces to break at.
                job.wrap.break_anywhere = lang == Lang::Plain && !s.contains(' ');
                ui.fonts(|f| f.layout_job(job))
            };
            let id = ui.make_persistent_id(Id::new(("msg-edit", &id_salt)));
            place.before(ui, id);
            let out = TextEdit::multiline(text)
                .id(id)
                .code_editor()
                .font(font.clone())
                .frame(false)
                .margin(egui::Margin::symmetric(10, 8))
                .desired_width(f32::INFINITY)
                .min_size(Vec2::new(0.0, height))
                .layouter(&mut layouter)
                .show(ui);
            place.after(ui, &out);
            out
        })
        .inner
}

/// Editable code with a line-number gutter. Returns true when edited.
pub fn code_editor(ui: &mut Ui, id_salt: impl std::hash::Hash, text: &mut String, lang: Lang, min_height: f32) -> bool {
    numbered_editor(ui, id_salt, text, lang, min_height, Place::default())
        .response
        .changed()
}

/// [`code_editor`] that can go to a place in the text.
pub fn numbered_editor(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash,
    text: &mut String,
    lang: Lang,
    min_height: f32,
    place: Place,
) -> egui::text_edit::TextEditOutput {
    let font = font::mono(font::BODY);
    let gutter = 34.0;
    ScrollArea::both()
        .id_salt(Id::new(("code", &id_salt)))
        .auto_shrink([false, false])
        .max_height(ui.available_height().max(min_height))
        .show(ui, |ui| {
            ui.horizontal_top(|ui| {
                ui.add_space(gutter);
                let mut layouter = |ui: &Ui, s: &str, _wrap: f32| {
                    let job = highlight(s, lang, &font);
                    ui.fonts(|f| f.layout_job(job))
                };
                let id = ui.make_persistent_id(Id::new(("code-edit", &id_salt)));
                place.before(ui, id);
                let out = TextEdit::multiline(text)
                    .id(id)
                    .code_editor()
                    .font(font.clone())
                    .frame(false)
                    .margin(egui::Margin::symmetric(4, 0))
                    .desired_width(f32::INFINITY)
                    .desired_rows(4)
                    .min_size(Vec2::new(0.0, min_height))
                    .layouter(&mut layouter)
                    .show(ui);
                place.after(ui, &out);
                let mut line = 1;
                // An empty text has a row too short for its number.
                let mut new_line = !text.is_empty();
                for row in &out.galley.rows {
                    if new_line {
                        let y = out.galley_pos.y + row.rect.center().y;
                        ui.painter().text(
                            pos2(out.galley_pos.x - 10.0, y),
                            Align2::RIGHT_CENTER,
                            line.to_string(),
                            font::mono(11.5),
                            c::DIM,
                        );
                        line += 1;
                    }
                    new_line = row.ends_with_newline;
                }
                out
            })
            .inner
        })
        .inner
}

/// The char index of line `line`'s first non-blank character (1-based
/// lines), or the end of the text when it has fewer lines.
pub fn line_start(text: &str, line: usize) -> usize {
    let mut at = 0;
    for (i, l) in text.split('\n').enumerate() {
        if i + 1 == line {
            return at + l.chars().take_while(|c| c.is_whitespace()).count();
        }
        at += l.chars().count() + 1;
    }
    text.chars().count()
}

/// Read-only viewer for responses and history; renders only visible lines.
/// Above this many lines the view stops wrapping and virtualises rows
/// instead (one fixed-height row per line, horizontal scroll).
const WRAP_LIMIT: usize = 4000;

/// Up to this size text can be selected with the mouse. Selecting needs the
/// whole text laid out and painted as one, too slow for very large bodies.
const SELECT_LIMIT: usize = 256 * 1024;

pub fn code_view(ui: &mut Ui, id_salt: impl std::hash::Hash, text: &str, lang: Lang) {
    code_view_menu(ui, id_salt, text, lang, None);
}

/// What a right-clicked line of [`code_view_menu`] shows, given its index.
pub type LineMenu<'a> = dyn FnMut(&mut Ui, usize) + 'a;

/// [`code_view`] whose lines open `menu` on a right-click, with the line's
/// index (0-based).
pub fn code_view_menu(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash,
    text: &str,
    lang: Lang,
    mut menu: Option<&mut LineMenu<'_>>,
) {
    if text.len() <= SELECT_LIMIT && text.split('\n').count() <= WRAP_LIMIT {
        selectable_view(ui, Id::new(("view", id_salt)), text, lang, menu);
        return;
    }
    let sense = if menu.is_some() { Sense::click() } else { Sense::hover() };
    let font = font::mono(font::BODY);
    let lines: Vec<&str> = text.split('\n').collect();
    if lines.len() <= WRAP_LIMIT {
        // Long lines wrap so nothing hides past the right edge.
        ScrollArea::vertical()
            .id_salt(Id::new(("view", id_salt)))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let width = ui.available_width();
                for (index, line) in lines.iter().enumerate() {
                    let mut job = highlight(line, lang, &font);
                    job.wrap.max_width = width;
                    let galley = ui.fonts(|f| f.layout_job(job));
                    let height = galley.size().y.max(LINE_HEIGHT);
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, height), sense);
                    line_menu(ui, &resp, rect, index, &mut menu);
                    let y = rect.min.y + (LINE_HEIGHT - galley.rows.first().map_or(LINE_HEIGHT, |r| r.height())) / 2.0;
                    ui.painter()
                        .galley(egui::pos2(rect.min.x, y.max(rect.min.y)), galley, c::TEXT);
                }
            });
        return;
    }
    ScrollArea::both()
        .id_salt(Id::new(("view", id_salt)))
        .auto_shrink([false, false])
        .show_rows(ui, LINE_HEIGHT, lines.len(), |ui, range| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let first = range.start;
            for (offset, line) in lines[range].iter().enumerate() {
                let galley = ui.fonts(|f| f.layout_job(highlight(line, lang, &font)));
                let width = galley.size().x.max(ui.available_width());
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, LINE_HEIGHT), sense);
                line_menu(ui, &resp, rect, first + offset, &mut menu);
                let y = rect.center().y - galley.size().y / 2.0;
                ui.painter().galley(egui::pos2(rect.min.x, y), galley, c::TEXT);
            }
        });
}

/// A right-clicked line stays marked while its menu is open.
fn line_menu(ui: &Ui, resp: &egui::Response, rect: egui::Rect, index: usize, menu: &mut Option<&mut LineMenu<'_>>) {
    let Some(menu) = menu.as_mut() else {
        return;
    };
    let inner = resp.context_menu(|ui| menu(ui, index));
    if inner.is_some() {
        ui.painter().rect_filled(rect, 0, c::INPUT);
    }
}

/// The chars between the selection's two ends.
fn selected_text(state: &egui::text_edit::TextEditState, text: &str) -> Option<String> {
    let range = state.cursor.char_range()?;
    let (a, b) = (range.primary.index, range.secondary.index);
    (a != b).then(|| text.chars().skip(a.min(b)).take(a.abs_diff(b)).collect())
}

/// Read-only text that wraps and can be selected and copied (⌘C, ⌘A).
fn selectable_view(ui: &mut Ui, id: Id, text: &str, lang: Lang, mut menu: Option<&mut LineMenu<'_>>) {
    let font = font::mono(font::BODY);
    let edit = id.with("text");
    let laid_out = id.with("galley");
    ScrollArea::vertical()
        .id_salt(id)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // Colouring is kept: the layouter is asked every frame.
            let mut layouter = |ui: &Ui, s: &str, wrap: f32| {
                let key = (egui::util::hash(s), wrap.to_bits());
                let kept = ui.data(|d| d.get_temp::<((u64, u32), Arc<Galley>)>(laid_out));
                match kept {
                    Some((k, galley)) if k == key => galley,
                    _ => {
                        let mut job = highlight(s, lang, &font);
                        job.wrap.max_width = wrap;
                        let galley = ui.fonts(|f| f.layout_job(job));
                        ui.data_mut(|d| d.insert_temp(laid_out, (key, galley.clone())));
                        galley
                    }
                }
            };
            let before = TextEdit::load_state(ui.ctx(), edit);
            // A `&str` is a text buffer that can be selected but not changed.
            let mut shown = text;
            let out = TextEdit::multiline(&mut shown)
                .id(edit)
                .font(font.clone())
                .frame(false)
                .margin(egui::Margin::ZERO)
                .desired_width(f32::INFINITY)
                .desired_rows(1)
                .layouter(&mut layouter)
                .show(ui);
            let right_press = out.response.hovered() && ui.input(|i| i.pointer.secondary_pressed());
            if right_press {
                // A press moves the cursor: keep the selection for the menu.
                if let Some(state) = before.filter(|b| selected_text(b, text).is_some()) {
                    state.store(ui.ctx(), edit);
                }
                if let Some(pos) = out.response.hover_pos() {
                    let line = out.galley.cursor_from_pos(pos - out.galley_pos).pcursor.paragraph;
                    ui.data_mut(|d| d.insert_temp(edit.with("line"), line));
                }
            }
            #[cfg(feature = "screenshot")]
            {
                let selected = TextEdit::load_state(ui.ctx(), edit).and_then(|s| selected_text(&s, text));
                ui.data_mut(|d| d.insert_temp(Id::new("view_selected"), selected.unwrap_or_default()));
            }
            let Some(menu) = menu.as_mut() else {
                return;
            };
            out.response.context_menu(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let selection = TextEdit::load_state(ui.ctx(), edit).and_then(|s| selected_text(&s, text));
                if let Some(selection) = selection {
                    if crate::ui::shell::menu::item(ui, "Copy selection", "", true) {
                        ui.ctx().copy_text(selection);
                    }
                    crate::ui::shell::menu::sep(ui);
                }
                let line = ui.data(|d| d.get_temp::<usize>(edit.with("line"))).unwrap_or(0);
                menu(ui, line);
            });
        });
}

#[cfg(test)]
mod tests {
    use super::line_start;

    #[test]
    fn line_start_finds_the_first_character_of_a_line() {
        let text = "{\n  ProductCode: \"é\",\n\t\"b\": 1\n}";
        assert_eq!(line_start(text, 1), 0);
        // After the indent of line 2.
        assert_eq!(text.chars().nth(line_start(text, 2)), Some('P'));
        // Counted in chars, past the "é" of line 2.
        assert_eq!(text.chars().nth(line_start(text, 3)), Some('"'));
        // A line past the end points at the end.
        assert_eq!(line_start(text, 9), text.chars().count());
    }
}
