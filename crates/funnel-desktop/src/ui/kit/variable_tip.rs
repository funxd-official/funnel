//! `{{variables}}` in text fields, as in Postman: the pointer on one opens a
//! card with its value, to read or to change, and one that was just written is
//! added to the environments.
//!
//! The fields only note what is under the pointer and what was typed
//! ([`track_variables`]); the rest happens once at the end of the frame, where
//! the environments are at hand ([`variables_frame`]).

use crate::ui::theme::{c, font};
use egui::{pos2, vec2, Frame, Galley, Id, Key, Margin, Pos2, Rect, Response, RichText, TextEdit, Ui};
use funnel_domain::variables::{mask_value, segments, Segment};
use funnel_domain::{EnvironmentSet, VariableSource};
use std::collections::BTreeSet;

/// How long the pointer rests on a variable before its card shows.
const DELAY: f32 = 0.2;
/// A longer value is cut where it can only be read.
const MAX_CHARS: usize = 300;

#[derive(Clone)]
struct Hovered {
    name: String,
    rect: Rect,
    field: Id,
}

/// The variables written in the field that has the keyboard.
#[derive(Clone, Default)]
struct Written {
    field: Option<Id>,
    /// In the text on the last frame.
    last: BTreeSet<String>,
    /// Appeared while typing; added once the field is left, so a name that is
    /// still being corrected isn't.
    new: BTreeSet<String>,
    /// From fields already left, when the keyboard went straight to another.
    left: BTreeSet<String>,
}

fn key() -> Id {
    Id::new("hovered-variable")
}

/// The variable at `pos` (relative to the galley) and where it is drawn.
fn variable_at(text: &str, galley: &Galley, pos: Pos2) -> Option<(String, Rect)> {
    // The character under the pointer, counted over all rows.
    let mut start = 0;
    let (row, column) = galley.rows.iter().find_map(|row| {
        if row.rect.y_range().contains(pos.y) {
            // Glyphs sit on whole pixels, with gaps: one reaches to the next.
            let end = |i: usize| {
                let next = row.glyphs.get(i + 1).map(|g| g.pos.x);
                next.unwrap_or(row.glyphs[i].logical_rect().max.x)
            };
            let column = (0..row.glyphs.len()).find(|&i| (row.glyphs[i].pos.x..end(i)).contains(&pos.x))?;
            return Some((row, column));
        }
        start += row.char_count_including_newline();
        None
    })?;
    let at = start + column;
    let mut from = 0;
    for segment in segments(text) {
        let (Segment::Text(raw) | Segment::Var { raw, .. }) = segment;
        let to = from + raw.chars().count();
        if (from..to).contains(&at) {
            let Segment::Var { name, .. } = segment else {
                return None;
            };
            // Only this row's part of a variable that wraps.
            let first = &row.glyphs[from.saturating_sub(start)];
            let last = &row.glyphs[(to - start).min(row.glyphs.len()) - 1];
            let rect = Rect::from_min_max(
                pos2(first.logical_rect().min.x, row.rect.min.y),
                pos2(last.logical_rect().max.x, row.rect.max.y),
            );
            return Some((name.to_string(), rect));
        }
        from = to;
    }
    None
}

fn written_key() -> Id {
    Id::new("written-variables")
}

fn note_written(ui: &Ui, resp: &Response, text: &str) {
    if !ui.memory(|m| m.has_focus(resp.id)) {
        return;
    }
    let names: BTreeSet<String> = segments(text)
        .into_iter()
        .filter_map(|s| match s {
            Segment::Var { name, .. } => Some(name.to_string()),
            Segment::Text(_) => None,
        })
        .collect();
    let mut w = ui.data(|d| d.get_temp::<Written>(written_key())).unwrap_or_default();
    // Text that changed without typing (another tab in the same field) isn't new.
    if w.field == Some(resp.id) && resp.changed() {
        w.new.retain(|n| names.contains(n));
        w.new.extend(names.difference(&w.last).cloned());
    }
    if w.field != Some(resp.id) {
        let new = std::mem::take(&mut w.new);
        w.left.extend(new);
    }
    w.field = Some(resp.id);
    w.last = names;
    ui.data_mut(|d| d.insert_temp(written_key(), w));
}

/// Call after drawing a text field: notes the variable the pointer is on and
/// the ones being written.
pub fn track_variables(ui: &Ui, resp: &Response, galley: &Galley, galley_pos: Pos2) {
    note_written(ui, resp, galley.text());
    if !resp.contains_pointer() || ui.input(|i| i.pointer.any_down()) || ui.ctx().is_context_menu_open() {
        return;
    }
    let Some(pointer) = ui.input(|i| i.pointer.hover_pos()) else {
        return;
    };
    let offset = galley_pos.to_vec2();
    let Some((name, rect)) = variable_at(galley.text(), galley, pointer - offset) else {
        return;
    };
    let hovered = Hovered {
        name,
        rect: rect.translate(offset).intersect(ui.clip_rect()),
        field: resp.id,
    };
    ui.data_mut(|d| d.insert_temp(key(), hovered));
}

/// What the tooltip says for `name`: the value, and where it comes from.
fn describe(envs: &EnvironmentSet, name: &str) -> (Option<String>, String) {
    let env = envs.active_env().map(|e| e.name.as_str());
    let Some(found) = envs.lookup(name) else {
        return (None, "Not in any environment".into());
    };
    let from = match (found.source, env) {
        (VariableSource::Environment, Some(env)) => env.to_string(),
        (VariableSource::Generated(what), _) => return (None, format!("New value on every send · {what}")),
        (VariableSource::Empty, Some(env)) => return (None, format!("No value in {env}")),
        (VariableSource::Empty, None) => return (None, "No environment is active".into()),
        (VariableSource::Global | VariableSource::Environment, _) => "Every environment".into(),
    };
    if found.secret {
        return (Some(mask_value(found.value)), format!("{from} · secret"));
    }
    let mut value: String = found.value.chars().take(MAX_CHARS).collect();
    if value.len() < found.value.len() {
        value.push('…');
    }
    (Some(value), from)
}

/// What [`variables_frame`] did to the environments.
#[derive(Default)]
pub struct VariablesOutcome {
    /// Names of variables that were just written and didn't exist.
    pub added: Vec<String>,
    /// A value was changed in the card.
    pub edited: bool,
}

/// At the end of a frame: add the variables written in a field that was left,
/// and draw the card of the one under the pointer.
pub fn variables_frame(ctx: &egui::Context, envs: &mut EnvironmentSet) -> VariablesOutcome {
    let mut out = VariablesOutcome::default();
    if let Some(mut w) = ctx.data(|d| d.get_temp::<Written>(written_key())) {
        let mut names = std::mem::take(&mut w.left);
        if ctx.memory(|m| m.focused()) == w.field {
            ctx.data_mut(|d| d.insert_temp(written_key(), w));
        } else {
            names.extend(w.new);
            ctx.data_mut(|d| d.remove::<Written>(written_key()));
        }
        // Without any environment there is nowhere to put a value.
        if !envs.environments.is_empty() {
            out.added = envs.add_written(names);
        }
    }
    out.edited = card(ctx, envs);
    out
}

fn card(ctx: &egui::Context, envs: &mut EnvironmentSet) -> bool {
    let (open_key, edit_id) = (key().with("open"), key().with("edit"));
    let noted = ctx.data(|d| d.get_temp::<Hovered>(key()));
    ctx.data_mut(|d| d.remove::<Hovered>(key()));
    // The card and where it was drawn on the last frame.
    let open = ctx.data(|d| d.get_temp::<(Hovered, Rect)>(open_key));
    let editing = open.is_some() && ctx.memory(|m| m.has_focus(edit_id));
    let same = |a: &Hovered, b: &Hovered| a.field == b.field && a.name == b.name;

    let next = match (open, noted) {
        (Some(open), _) if editing => Some(open),
        (Some((open, area)), Some(on)) if same(&open, &on) => Some((on, area)),
        (open, Some(on)) => {
            let still = ctx.input(|i| i.pointer.time_since_last_movement());
            if still >= DELAY {
                Some((on, Rect::NOTHING))
            } else {
                ctx.request_repaint_after(std::time::Duration::from_secs_f32(DELAY - still));
                open.filter(|(_, area)| pointer_in(ctx, *area))
            }
        }
        // On the card itself, or on the way to it.
        (Some(open), None) if pointer_in(ctx, open.1) => Some(open),
        _ => None,
    };
    let Some((on, area)) = next else {
        ctx.data_mut(|d| d.remove::<(Hovered, Rect)>(open_key));
        return false;
    };

    let (value, note) = describe(envs, &on.name);
    let found = envs.lookup(&on.name);
    let generated = matches!(found.map(|f| f.source), Some(VariableSource::Generated(_)));
    let secret = found.is_some_and(|f| f.secret);
    let env = envs.active.filter(|id| envs.get(*id).is_some() && !generated);
    let mut edited = None;
    let mut done = false;
    // Below the variable, or above it when there is no room.
    let below = on.rect.max.y + area.height().max(60.0) + 8.0 < ctx.screen_rect().max.y;
    let (pivot, at) = if below {
        (egui::Align2::LEFT_TOP, on.rect.left_bottom() + vec2(0.0, 3.0))
    } else {
        (egui::Align2::LEFT_BOTTOM, on.rect.left_top() - vec2(0.0, 3.0))
    };
    let shown = egui::Area::new(key().with("card"))
        .order(egui::Order::Tooltip)
        .pivot(pivot)
        .fixed_pos(at)
        .constrain(true)
        .show(ctx, |ui| {
            Frame::popup(ui.style())
                .inner_margin(Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
                    ui.set_max_width(360.0);
                    if let Some(env) = env {
                        let own = envs.variables.iter().rfind(|v| v.name == on.name);
                        let mut text = own.map(|v| v.value_in(env).to_string()).unwrap_or_default();
                        // A value for every environment stays visible behind an empty field.
                        let hint = value.clone().filter(|_| text.is_empty());
                        let resp = ui.add(
                            TextEdit::singleline(&mut text)
                                .id(edit_id)
                                .password(secret && !editing)
                                .font(font::mono(font::BODY))
                                .desired_width(280.0)
                                .margin(Margin::symmetric(8, 5))
                                .hint_text(RichText::new(hint.unwrap_or("Enter value".into())).color(c::DIM)),
                        );
                        if resp.changed() {
                            edited = Some((env, text));
                        }
                        done =
                            resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter) || i.key_pressed(Key::Escape));
                        #[cfg(feature = "screenshot")]
                        crate::debug::mark(ui.ctx(), "variable-value", resp.rect);
                    } else if let Some(value) = &value {
                        ui.add(
                            egui::Label::new(RichText::new(value).font(font::mono(font::BODY)).color(c::TEXT)).wrap(),
                        );
                    }
                    ui.label(RichText::new(&note).font(font::sans(font::SMALL)).color(c::MUTED));
                });
        });
    // The gap between the text and the card belongs to both.
    let area = shown.response.rect.union(on.rect).expand(4.0);
    #[cfg(feature = "screenshot")]
    ctx.data_mut(|d| {
        d.insert_temp(
            Id::new("variable_tip"),
            format!("{} | {note}", value.unwrap_or_default()),
        )
    });
    ctx.data_mut(|d| {
        if done {
            d.remove::<(Hovered, Rect)>(open_key);
        } else {
            d.insert_temp(open_key, (on.clone(), area));
        }
    });
    let Some((env, text)) = edited else {
        return false;
    };
    envs.set_value(env, &on.name, &text);
    true
}

fn pointer_in(ctx: &egui::Context, area: Rect) -> bool {
    ctx.input(|i| i.pointer.hover_pos()).is_some_and(|p| area.contains(p))
}

#[cfg(test)]
mod tests {
    use super::*;
    use funnel_domain::{Environment, Variable};

    #[test]
    fn finds_the_variable_under_the_pointer() {
        let ctx = egui::Context::default();
        crate::ui::theme::install(&ctx);
        let _ = ctx.run(Default::default(), |_| {});
        let text = "é{{a}}\n/x/{{host}}/y";
        let galley = ctx.fonts(|f| f.layout_no_wrap(text.into(), font::mono(13.0), c::TEXT));
        let w = galley.rows[0].glyphs[1].pos.x;
        let at = |row: usize, column: f32| {
            let y = galley.rows[row].rect.center().y;
            variable_at(text, &galley, pos2(w * column, y))
        };
        assert_eq!(at(0, 0.5), None);
        assert_eq!(at(0, 1.5).unwrap().0, "a");
        assert_eq!(at(1, 2.5), None);
        let (name, rect) = at(1, 3.1).unwrap();
        assert_eq!(name, "host");
        assert!((rect.width() - 8.0 * w).abs() < 1.0);
        assert_eq!(at(1, 10.9).unwrap().0, "host");
        for step in 0..160 {
            let column = 3.0 + step as f32 * 0.05;
            assert!(at(1, column).is_some(), "a gap at {column}");
        }
        assert_eq!(at(1, 11.5), None);
        // Right of the text.
        assert_eq!(at(1, 40.0), None);
    }

    #[test]
    fn says_the_value_and_where_it_is_from() {
        let env = Environment::new("qa");
        let mut host = Variable::new("host");
        host.values.insert(env.id, "api.qa.test".into());
        let mut token = Variable::new("token");
        token.secret = true;
        token.global = "abcdefghij1234".into();
        let mut envs = EnvironmentSet {
            active: Some(env.id),
            environments: vec![env],
            variables: vec![host, token, Variable::new("empty")],
        };
        assert_eq!(describe(&envs, "host"), (Some("api.qa.test".into()), "qa".into()));
        assert_eq!(
            describe(&envs, "token"),
            (Some("••••••1234".into()), "Every environment · secret".into())
        );
        assert_eq!(describe(&envs, "empty"), (None, "No value in qa".into()));
        assert_eq!(describe(&envs, "nope"), (None, "Not in any environment".into()));
        assert_eq!(describe(&envs, "$guid").1, "New value on every send · UUID v4");
        envs.active = None;
        assert_eq!(describe(&envs, "host"), (None, "No environment is active".into()));
    }

    /// Two fields and the end of a frame, as the app draws them.
    struct Screen {
        ctx: egui::Context,
        url: String,
        other: String,
        envs: EnvironmentSet,
        time: f64,
    }

    impl Screen {
        fn frame(&mut self, events: Vec<egui::Event>) -> VariablesOutcome {
            self.time += 0.1;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(600.0, 300.0))),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let mut out = VariablesOutcome::default();
            let ctx = self.ctx.clone();
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
                    crate::ui::kit::input_with_vars(ui, &mut self.url, 400.0, "", 13.0);
                    ui.add_space(150.0);
                    crate::ui::kit::input_with_vars(ui, &mut self.other, 400.0, "", 13.0);
                });
                out = variables_frame(ctx, &mut self.envs);
            });
            out
        }

        fn click(&mut self, pos: Pos2) -> Vec<String> {
            let mut added = Vec::new();
            for pressed in [true, false] {
                let button = egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                };
                added.extend(self.frame(vec![egui::Event::PointerMoved(pos), button]).added);
            }
            added.extend(self.frame(vec![]).added);
            added
        }

        fn type_text(&mut self, text: &str) -> Vec<String> {
            text.chars()
                .flat_map(|ch| self.frame(vec![egui::Event::Text(ch.to_string())]).added)
                .collect()
        }
    }

    fn screen(url: &str) -> Screen {
        let ctx = egui::Context::default();
        crate::ui::theme::install(&ctx);
        let mut envs = EnvironmentSet::default();
        envs.add_environment("qa");
        let mut screen = Screen {
            ctx,
            url: url.into(),
            other: String::new(),
            envs,
            time: 0.0,
        };
        screen.frame(vec![]);
        screen
    }

    #[test]
    fn a_written_variable_is_added_when_the_field_is_left() {
        let mut s = screen("{{old}}/");
        s.click(pos2(390.0, 12.0));
        assert!(s.type_text("{{example}}/{{exa").is_empty());
        // Only what was typed; `{{old}}` was there before, `{{exa` isn't closed.
        assert_eq!(s.click(pos2(390.0, 190.0)), ["example"]);
        assert!(s.envs.lookup("old").is_none());
    }

    #[test]
    fn the_card_sets_the_value_of_the_variable_under_the_pointer() {
        let mut s = screen("{{example}}");
        let on = pos2(40.0, 12.0);
        for _ in 0..5 {
            s.frame(vec![egui::Event::PointerMoved(on)]);
            s.frame(vec![]);
            s.frame(vec![]);
            s.frame(vec![]);
        }
        // Down into the card, which stays open for it.
        s.frame(vec![egui::Event::PointerMoved(pos2(40.0, 30.0))]);
        s.click(pos2(60.0, 48.0));
        s.type_text("v-42");
        assert_eq!(s.envs.lookup("example").unwrap().value, "v-42");
        assert_eq!(s.url, "{{example}}");
        // The pointer moves off while typing: it stays until the field is left.
        s.frame(vec![egui::Event::PointerMoved(pos2(500.0, 280.0))]);
        s.type_text("3");
        assert_eq!(s.envs.lookup("example").unwrap().value, "v-423");
        s.click(pos2(500.0, 280.0));
        s.frame(vec![]);
        s.type_text("4");
        assert_eq!(s.envs.lookup("example").unwrap().value, "v-423");
    }
}
