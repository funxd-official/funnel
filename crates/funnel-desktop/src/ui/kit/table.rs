use super::buttons::small_link;
use super::code::highlight_inline;
use super::controls::checkbox;
use super::layout::one_line;
use super::text::{elided, elided_job};
use crate::ui::theme::{c, font, stroke};
use egui::{pos2, vec2, Align2, Id, Margin, Rect, Sense, StrokeKind, TextEdit, Ui};
use funnel_domain::{kv_from_json, KeyValue};

/// Which optional columns a key–value table shows.
#[derive(Clone, Copy, Default)]
pub struct KvColumns {
    pub description: bool,
    /// Values may hold several lines (form fields), so pasted line breaks stay.
    pub multiline: bool,
}

const ROW_H: f32 = 33.0;
const CHECK_W: f32 = 34.0;

/// Editable key–value table (params, headers, form fields).
/// Read-only rows can be shown first via `fixed` (e.g. auto headers).
/// Returns true when anything changed.
pub fn kv_table(
    ui: &mut Ui,
    id: Id,
    rows: &mut Vec<KeyValue>,
    columns: KvColumns,
    fixed: &[(String, String, String)],
    add_label: &str,
) -> bool {
    let mut changed = false;
    let width = ui.available_width();
    let rest = width - CHECK_W;
    let (key_w, value_w, third_w) = if columns.description || !fixed.is_empty() {
        (rest * 0.32, rest * 0.38, rest * 0.30)
    } else {
        (rest * 0.4, rest * 0.6, 0.0)
    };
    let third_title = if columns.description { "Description" } else { "Source" };
    let show_third = columns.description || !fixed.is_empty();

    let total_rows = 1 + fixed.len() + rows.len() + 1;
    let height = 30.0 + (total_rows - 1) as f32 * ROW_H;
    let (outer, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    ui.painter()
        .rect(outer, 4, c::MAIN, stroke(1.0, c::LINE), StrokeKind::Inside);

    let col_x = [
        outer.min.x,
        outer.min.x + CHECK_W,
        outer.min.x + CHECK_W + key_w,
        outer.min.x + CHECK_W + key_w + value_w,
    ];
    let line = stroke(1.0, c::LINE);

    // Header
    let mut y = outer.min.y;
    let header = Rect::from_min_size(pos2(outer.min.x, y), vec2(width, 30.0));
    ui.painter().rect_filled(header.shrink(1.0), 3, c::PANEL);
    for (x, title) in [(col_x[1], "Key"), (col_x[2], "Value"), (col_x[3], third_title)] {
        if title == third_title && !show_third {
            continue;
        }
        ui.painter().text(
            pos2(x + 10.0, header.center().y),
            Align2::LEFT_CENTER,
            title,
            font::sans(font::SMALL),
            c::DIM,
        );
    }
    y += 30.0;

    let paint_grid = |ui: &Ui, y: f32| {
        ui.painter().hline(outer.x_range(), y, line);
        for x in &col_x[1..if show_third { 4 } else { 3 }] {
            ui.painter().vline(*x, y..=y + ROW_H, line);
        }
    };

    for (k, v, source) in fixed {
        paint_grid(ui, y);
        let mid = y + ROW_H / 2.0;
        let mut on = true;
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_center_size(
            pos2(col_x[0] + CHECK_W / 2.0, mid),
            vec2(14.0, 14.0),
        )));
        checkbox(&mut child, &mut on);
        // Cut to the cell with "…" (the full text on hover), so nothing runs into the next column.
        let key = elided(ui, k, font::mono(font::BODY), c::TEXT, key_w - 20.0);
        let value = elided_job(ui, highlight_inline(v, font::mono(font::BODY), c::TEXT), value_w - 20.0);
        let cell_rect = |x: f32, w: f32| Rect::from_min_size(pos2(x, y), vec2(w, ROW_H));
        for (n, (galley, x, w, full)) in [(key, col_x[1], key_w, k), (value, col_x[2], value_w, v)]
            .into_iter()
            .enumerate()
        {
            if galley.elided {
                ui.interact(cell_rect(x, w), id.with(("fixed", k, n)), Sense::hover())
                    .on_hover_text(full);
            }
            ui.painter()
                .galley(pos2(x + 10.0, mid - galley.size().y / 2.0), galley, c::TEXT);
        }
        let chip_text = elided(ui, source, font::sans(10.5), c::SOFT, third_w - 26.0);
        let chip = Rect::from_min_size(pos2(col_x[3] + 8.0, mid - 9.0), chip_text.size() + vec2(10.0, 4.0));
        ui.painter().rect_filled(chip, 3, c::LINE);
        ui.painter()
            .galley(chip.center() - chip_text.size() / 2.0, chip_text, c::SOFT);
        y += ROW_H;
    }

    let mut remove: Option<usize> = None;
    for (i, row) in rows.iter_mut().enumerate() {
        paint_grid(ui, y);
        let row_rect = Rect::from_min_size(pos2(outer.min.x, y), vec2(width, ROW_H));
        let hovered = ui.rect_contains_pointer(row_rect);
        let mid = y + ROW_H / 2.0;
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_center_size(
            pos2(col_x[0] + CHECK_W / 2.0, mid),
            vec2(14.0, 14.0),
        )));
        changed |= checkbox(&mut child, &mut row.enabled).changed();

        let color = if row.enabled { c::INFO } else { c::DIM };
        changed |= cell(
            ui,
            id.with(("k", i)),
            &mut row.key,
            Rect::from_min_size(pos2(col_x[1], y), vec2(key_w, ROW_H)),
            color,
            "key",
        );
        let value_color = if row.enabled { c::TEXT } else { c::DIM };
        changed |= edit_cell(
            ui,
            id.with(("v", i)),
            &mut row.value,
            Rect::from_min_size(pos2(col_x[2], y), vec2(value_w, ROW_H)),
            value_color,
            "value",
            columns.multiline,
        );
        if columns.description {
            let hint = if row.enabled { "" } else { "off — not sent" };
            let mut desc_rect = Rect::from_min_size(pos2(col_x[3], y), vec2(third_w, ROW_H));
            desc_rect.max.x -= 22.0;
            changed |= desc_cell(ui, id.with(("d", i)), &mut row.description, desc_rect, hint);
        }
        if hovered || ui.ctx().memory(|m| m.has_focus(id.with(("k", i)))) {
            let x_rect = Rect::from_center_size(pos2(outer.max.x - 12.0, mid), vec2(14.0, 14.0));
            let resp = ui.interact(x_rect, id.with(("x", i)), Sense::click());
            ui.painter().text(
                x_rect.center(),
                Align2::CENTER_CENTER,
                "×",
                font::sans(13.0),
                if resp.hovered() { c::ERR } else { c::DIM },
            );
            if resp.clicked() {
                remove = Some(i);
            }
        }
        y += ROW_H;
    }
    if let Some(i) = remove {
        rows.remove(i);
        changed = true;
    }
    // A JSON object pasted into a key (e.g. copied metadata) becomes rows.
    if let Some(i) = rows
        .iter()
        .position(|r| r.value.is_empty() && r.key.trim_start().starts_with('{') && r.key.trim_end().ends_with('}'))
    {
        if let Ok(parsed) = kv_from_json(&rows[i].key, &[]) {
            let fresh: Vec<KeyValue> = parsed
                .into_iter()
                .filter(|p| !rows.iter().any(|r| r.enabled && r.key == p.key && r.value == p.value))
                .collect();
            rows.splice(i..=i, fresh);
            ui.ctx().memory_mut(|m| m.surrender_focus(id.with(("k", i))));
            changed = true;
        }
    }

    // Add row
    ui.painter().hline(outer.x_range(), y, line);
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_size(
        pos2(outer.min.x + 12.0, y + 8.0),
        vec2(200.0, 18.0),
    )));
    if small_link(&mut child, add_label, c::SOFT).clicked() {
        rows.push(KeyValue::new("", ""));
        changed = true;
    }
    changed
}

/// One editable cell of a table, monospace with `{{variables}}` highlighted.
pub fn cell(ui: &mut Ui, id: Id, text: &mut String, rect: Rect, color: egui::Color32, hint: &str) -> bool {
    edit_cell(ui, id, text, rect, color, hint, false)
}

fn edit_cell(
    ui: &mut Ui,
    id: Id,
    text: &mut String,
    rect: Rect,
    color: egui::Color32,
    hint: &str,
    keep_breaks: bool,
) -> bool {
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(vec2(2.0, 4.0))));
    let mut layouter = |ui: &Ui, s: &str, _w: f32| {
        // A kept line break shows as one ↵, so the row stays one line and the cursor still lines up.
        let job = highlight_inline(&s.replace(['\n', '\r'], "↵"), font::mono(font::BODY), color);
        ui.fonts(|f| f.layout_job(job))
    };
    child
        .add(
            TextEdit::singleline(text)
                .id(id)
                .frame(false)
                .margin(Margin::symmetric(8, 5))
                .desired_width(rect.width() - 4.0)
                .font(font::mono(font::BODY))
                .hint_text(egui::RichText::new(hint).color(c::DIM))
                .layouter(&mut layouter),
        )
        .changed()
        && {
            if !keep_breaks {
                one_line(text);
            }
            true
        }
}

fn desc_cell(ui: &mut Ui, id: Id, text: &mut String, rect: Rect, hint: &str) -> bool {
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(vec2(2.0, 4.0))));
    child
        .add(
            TextEdit::singleline(text)
                .id(id)
                .frame(false)
                .margin(Margin::symmetric(8, 5))
                .desired_width(rect.width() - 4.0)
                .font(font::sans(font::SMALL + 0.5))
                .text_color(c::MUTED)
                .hint_text(egui::RichText::new(hint).color(c::DIM)),
        )
        .changed()
        && {
            one_line(text);
            true
        }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One frame of a table, with `events` sent to the value cell of row 0.
    fn frame(rows: &mut Vec<KeyValue>, columns: KvColumns, events: Vec<egui::Event>) -> bool {
        let ctx = egui::Context::default();
        crate::ui::theme::install(&ctx);
        let id = Id::new("t");
        if !events.is_empty() {
            ctx.memory_mut(|m| m.request_focus(id.with(("v", 0))));
        }
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 400.0))),
            events,
            ..Default::default()
        };
        let mut changed = false;
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                changed = kv_table(ui, id, rows, columns, &[], "+ Add");
            });
        });
        changed
    }

    /// Where each text was drawn, by its text, for a table with one auto header.
    fn texts_with_fixed(value: &str) -> Vec<(String, Rect, bool)> {
        let ctx = egui::Context::default();
        crate::ui::theme::install(&ctx);
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(700.0, 300.0))),
            ..Default::default()
        };
        let fixed = [(
            "Content-Type".to_string(),
            value.to_string(),
            "auto · from Body".to_string(),
        )];
        let out = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                kv_table(ui, Id::new("t"), &mut Vec::new(), KvColumns::default(), &fixed, "+ Add");
            });
        });
        fn walk(shape: &egui::Shape, found: &mut Vec<(String, Rect, bool)>) {
            match shape {
                egui::Shape::Text(t) => {
                    found.push((t.galley.text().to_string(), t.visual_bounding_rect(), t.galley.elided))
                }
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, found)),
                _ => {}
            }
        }
        let mut found = Vec::new();
        out.shapes.iter().for_each(|c| walk(&c.shape, &mut found));
        found
    }

    #[test]
    fn a_long_auto_header_stays_in_its_column() {
        let long = format!("multipart/form-data; boundary={}", "x".repeat(200));
        let texts = texts_with_fixed(&long);
        let at = |prefix: &str| {
            texts
                .iter()
                .find(|(t, _, _)| t.starts_with(prefix))
                .map(|(_, r, cut)| (*r, *cut))
                .unwrap_or_else(|| panic!("no text {prefix:?} in {texts:?}"))
        };
        let (source, _) = at("Source");
        let (value, cut) = at("multipart");
        let (chip, _) = at("auto · from Body");
        // The Source title sits 10 px into its column.
        let column = source.min.x - 10.0;
        assert!(cut, "a long value is cut with …");
        assert!(
            value.max.x <= column,
            "value ends at {} past the column at {column}",
            value.max.x
        );
        assert!(chip.min.x >= column, "{chip:?}");
    }

    fn row(value: &str, description: &str) -> Vec<KeyValue> {
        vec![KeyValue {
            description: description.into(),
            ..KeyValue::new("k", value)
        }]
    }

    #[test]
    fn saved_line_breaks_stay_until_edited() {
        let mut rows = row("v\nw", "line 1\nline 2");
        let columns = KvColumns {
            description: true,
            ..Default::default()
        };
        assert!(!frame(&mut rows, columns, vec![]));
        assert_eq!(
            (rows[0].value.as_str(), rows[0].description.as_str()),
            ("v\nw", "line 1\nline 2")
        );
    }

    #[test]
    fn pasted_line_breaks_join_except_in_form_values() {
        let paste = || vec![egui::Event::Paste("a\r\nb\n".into())];
        let mut rows = row("", "");
        assert!(frame(&mut rows, KvColumns::default(), paste()));
        assert_eq!(rows[0].value, "a b");

        let mut rows = row("", "");
        let form = KvColumns {
            multiline: true,
            ..Default::default()
        };
        assert!(frame(&mut rows, form, paste()));
        assert_eq!(rows[0].value, "a\r\nb\n");
    }
}
