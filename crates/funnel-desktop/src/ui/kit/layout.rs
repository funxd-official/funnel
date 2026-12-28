use super::code::highlight_inline;
use super::icons::{paint, Icon};
use super::insert::insert_menu;
use super::variable_tip::track_variables;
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

/// Single-line input with the app's padding.
pub fn input(ui: &mut Ui, text: &mut String, width: f32, mono: bool, hint: &str) -> Response {
    let font = if mono {
        font::mono(font::BODY)
    } else {
        font::sans(font::BODY)
    };
    ui.add(
        TextEdit::singleline(text)
            .font(font)
            .desired_width(width)
            .margin(Margin::symmetric(10, 6))
            .hint_text(egui::RichText::new(hint).color(c::DIM)),
    )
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

/// A password with an eye button that shows or hides it. A `{{variable}}`
/// is a name, not the secret: it always shows, in accent.
pub fn password_input(ui: &mut Ui, text: &mut String, width: f32, shown: &mut bool) -> Response {
    let variable = text.contains("{{");
    let masked = !*shown && !variable;
    let mut layouter = |ui: &Ui, s: &str, _wrap: f32| {
        let job = highlight_inline(s, font::mono(font::BODY), c::TEXT);
        ui.fonts(|f| f.layout_job(job))
    };
    let mut edit = TextEdit::singleline(text)
        .password(masked)
        .font(font::mono(font::BODY))
        .desired_width(width)
        .margin(Margin {
            left: 10,
            right: if variable { 10 } else { 36 },
            top: 6,
            bottom: 6,
        });
    if !masked {
        edit = edit.layouter(&mut layouter);
    }
    let out = edit.show(ui);
    let mut resp = out.response;
    if variable {
        track_variables(ui, &resp, &out.galley, out.galley_pos);
        insert_menu(&mut resp, text);
        return resp;
    }
    // The response covers the text; the eye sits in the margin next to it.
    let eye = Rect::from_min_max(
        egui::pos2(resp.rect.max.x + 4.0, resp.rect.min.y - 6.0),
        resp.rect.max + vec2(34.0, 6.0),
    );
    let tip = if *shown { "Hide password" } else { "Show password" };
    let button = ui
        .interact(eye, resp.id.with("eye"), Sense::click())
        .on_hover_text(tip)
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let icon = if *shown { Icon::EyeOff } else { Icon::Eye };
    let color = if button.hovered() { c::TEXT } else { c::MUTED };
    paint(ui.painter(), icon, eye.center(), color);
    #[cfg(feature = "screenshot")]
    crate::debug::mark(ui.ctx(), "password-eye", eye);
    if button.clicked() {
        *shown = !*shown;
    }
    resp
}

/// Single-line mono input that renders `{{variables}}` in accent.
pub fn input_with_vars(ui: &mut Ui, text: &mut String, width: f32, hint: &str, size: f32) -> Response {
    let mut layouter = |ui: &Ui, s: &str, _wrap: f32| {
        let job = highlight_inline(s, font::mono(size), c::TEXT);
        ui.fonts(|f| f.layout_job(job))
    };
    let out = TextEdit::singleline(text)
        .font(font::mono(size))
        .desired_width(width)
        .margin(Margin::symmetric(10, 6))
        .hint_text(egui::RichText::new(hint).color(c::DIM))
        .layouter(&mut layouter)
        .show(ui);
    let mut resp = out.response;
    track_variables(ui, &resp, &out.galley, out.galley_pos);
    insert_menu(&mut resp, text);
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
    // Clicking in selects the number, so typing replaces it. That waits for the
    // release: while the button is down egui moves the selection with the
    // pointer. A pointer that moves is selecting a part, and is left alone.
    let select_id = draft_id.with("select");
    let (down, moved) = ui.input(|i| {
        let p = &i.pointer;
        let path = p.press_origin().zip(p.latest_pos());
        (p.any_down(), path.is_some_and(|(from, to)| from.distance(to) > 6.0))
    });
    let entering = resp.gained_focus() || ui.data(|d| d.get_temp(select_id)).unwrap_or(false);
    if entering && !down {
        if let Some(mut state) = TextEdit::load_state(ui.ctx(), resp.id) {
            let all = egui::text::CCursorRange::two(
                egui::text::CCursor::new(0),
                egui::text::CCursor::new(draft.chars().count()),
            );
            state.cursor.set_char_range(Some(all));
            state.store(ui.ctx(), resp.id);
        }
    }
    // `resp.has_focus()` is false while another window is in front; the draft
    // must outlive that. (Not inside `data_mut`: both lock the context.)
    let focused = ui.memory(|m| m.has_focus(resp.id));
    ui.data_mut(|d| {
        d.insert_temp(select_id, entering && down && !moved);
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
    ui.horizontal(|ui| {
        ui.set_min_height(44.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.add_space(6.0);
            ui.label(egui::RichText::new(title).font(font::sans(13.0)).color(c::TEXT));
            ui.label(egui::RichText::new(desc).font(font::sans(font::SMALL)).color(c::DIM));
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), control);
    });
    let r = ui.min_rect();
    ui.painter()
        .hline(r.x_range(), ui.cursor().min.y + 2.0, stroke(1.0, c::LINE));
    ui.add_space(6.0);
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, Event, Key, Modifiers, PointerButton, Pos2};

    /// A number field as Settings uses it: only a number that parses is kept.
    struct Field {
        ctx: egui::Context,
        value: u32,
        window_focused: bool,
    }

    impl Field {
        fn new(value: u32) -> Self {
            let ctx = egui::Context::default();
            crate::ui::theme::install(&ctx);
            let mut field = Self {
                ctx,
                value,
                window_focused: true,
            };
            field.frame(vec![]);
            field
        }

        fn frame(&mut self, events: Vec<Event>) {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 200.0))),
                focused: self.window_focused,
                events,
                ..Default::default()
            };
            let value = &mut self.value;
            let _ = self.ctx.run(input, |ctx| {
                egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
                    let mut text = value.to_string();
                    if unit_input(ui, &mut text, "s", "").changed() {
                        if let Ok(v) = text.parse() {
                            *value = v;
                        }
                    }
                });
            });
        }

        fn button(&mut self, pos: Pos2, pressed: bool) {
            self.frame(vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ]);
        }

        /// A person's click: the button stays down for a few frames.
        fn click(&mut self, pos: Pos2) {
            self.button(pos, true);
            self.frame(vec![]);
            self.frame(vec![]);
            self.button(pos, false);
            self.frame(vec![]);
        }

        fn backspace(&mut self) {
            self.frame(vec![Event::Key {
                key: Key::Backspace,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }]);
            self.frame(vec![]);
        }

        fn type_text(&mut self, text: &str) {
            for c in text.chars() {
                self.frame(vec![Event::Text(c.to_string())]);
            }
        }
    }

    #[test]
    fn a_click_selects_the_number_wherever_it_lands() {
        // Before the first digit, between the digits, after the last one.
        for x in [3.0, 18.0, 60.0] {
            let mut field = Field::new(20);
            field.click(pos2(x, 15.0));
            field.type_text("35");
            assert_eq!(field.value, 35, "clicked at {x}");
        }
    }

    #[test]
    fn an_emptied_field_stays_empty_while_another_window_is_in_front() {
        let mut field = Field::new(20);
        field.click(pos2(60.0, 15.0));
        field.backspace();
        field.window_focused = false;
        field.frame(vec![]);
        field.window_focused = true;
        field.frame(vec![]);
        field.type_text("30");
        assert_eq!(field.value, 30);
    }

    #[test]
    fn dragging_still_selects_a_part() {
        let mut field = Field::new(20);
        field.button(pos2(60.0, 15.0), true);
        field.frame(vec![Event::PointerMoved(pos2(18.0, 15.0))]);
        field.button(pos2(18.0, 15.0), false);
        field.type_text("5");
        assert_eq!(field.value, 25);
    }
}
