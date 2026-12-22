//! Environments (E1–E2, B1, B3): one environment (or Globals) per view, with
//! one value column. Viewing an environment never makes it active; only the
//! title-bar dropdown, ⌘E and **Use this environment** do.

use crate::actions::Action;
use crate::controller::{variable_uses, viewed_env};
use crate::state::{AppState, DeleteTarget, EnvView, NewVariable};
use crate::ui::kit::{
    banner, checkbox, empty_state, icons, icons::Icon, input, link, pill, plural, primary_button, secondary_button,
    toggle, BannerKind,
};
use crate::ui::shell::menu;
use crate::ui::theme::{c, env_dot, font, stroke, tint};
use egui::{pos2, vec2, Align2, Frame, Margin, Rect, RichText, Sense, StrokeKind, TextEdit, Ui};
use funnel_domain::EnvironmentId;

const HEAD_H: f32 = 36.0;
const ROW_H: f32 = 48.0;
const MORE_W: f32 = 40.0;

/// One row of the table: a variable and its value in the viewed scope.
struct Row {
    name: String,
    description: String,
    secret: bool,
    value: String,
    /// Globals value an environment falls back to when it has none.
    fallback: String,
    /// `from Login · 10:02` when Capture wrote the value.
    auto: Option<String>,
}

pub fn show(ui: &mut Ui, state: &mut AppState, out: &mut Vec<Action>) {
    let view = viewed_env(state);
    if state.envs.environments.is_empty() && view != EnvView::Globals {
        no_environments(ui, out);
        return;
    }
    header(ui, state, view, out);
    crate::ui::kit::hline(ui);
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        Frame::new().inner_margin(Margin::symmetric(24, 14)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 14.0;
            to_fill_banner(ui, state, view);
            let rows = rows(state, view);
            if rows.is_empty() && !state.env_view.search.trim().is_empty() {
                no_match(ui, state, out);
            } else {
                table(ui, state, view, &rows, out);
            }
            if state.env_view.new_var.is_some() {
                new_variable_row(ui, state, view, out);
            }
            cards(ui, state, view, &rows, out);
        });
    });
}

/// B1: no environments yet. Globals stays in the sidebar.
fn no_environments(ui: &mut Ui, out: &mut Vec<Action>) {
    ui.add_space(ui.available_height() * 0.3);
    let (new, import) = empty_state(
        ui,
        Icon::Env,
        "No environments yet",
        "An environment keeps different values for each server, like a token for Testing and another for \
         Production. Create one, then add variables.",
        Some("+ New environment"),
        Some("Import .env"),
    );
    if new {
        out.push(Action::NewEnvironment);
    }
    if import {
        out.push(Action::ImportDotEnvNew);
    }
}

fn header(ui: &mut Ui, state: &AppState, view: EnvView, out: &mut Vec<Action>) {
    let env = match view {
        EnvView::Env(id) => state.envs.get(id).cloned(),
        EnvView::Globals => None,
    };
    let is_active = env.as_ref().is_some_and(|e| state.envs.active == Some(e.id));
    Frame::new()
        .inner_margin(Margin {
            left: 24,
            right: 24,
            top: 16,
            bottom: 14,
        })
        .show(ui, |ui| {
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let (slot, _) = ui.allocate_exact_size(vec2(10.0, 22.0), Sense::hover());
                        match &env {
                            Some(e) => {
                                ui.painter().circle_filled(slot.center(), 4.0, env_dot(e, is_active));
                            }
                            None => icons::paint(ui.painter(), Icon::Globe, slot.center(), c::SOFT),
                        }
                        let title = env.as_ref().map_or("Globals", |e| e.name.as_str());
                        // Room is kept for "active" and the buttons on the right of this row.
                        super::common::elided_title(ui, title, 18.0, 340.0);
                        if is_active {
                            ui.label(RichText::new("active").font(font::sans(12.0)).color(c::ACCENT));
                        } else if env.as_ref().is_some_and(|e| e.protected) {
                            ui.label(RichText::new("protected").font(font::sans(12.0)).color(c::ERR));
                        }
                    });
                    match (&env, is_active) {
                        (None, _) => sentence(ui, "Variables for every environment. An environment's own value wins over these."),
                        (Some(_), true) => sentence(ui, "Variables for this environment. Requests use these values right now."),
                        (Some(_), false) => {
                            // E2: say which environment requests still use.
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing.x = 0.0;
                                let active = state.envs.active_env().map(|e| e.name.clone());
                                match active {
                                    Some(name) => {
                                        sentence(ui, "You are viewing this environment. Requests still use ");
                                        ui.label(RichText::new(name).font(font::strong(12.5)).color(c::ACCENT));
                                        sentence(ui, ".");
                                    }
                                    None => sentence(ui, "You are viewing this environment. No environment is active."),
                                }
                            });
                        }
                    }
                    let sharing = if state.workspace.git.is_some() {
                        "Names are shared with every environment and with your team through Git; values and secrets stay on this computer."
                    } else {
                        "Names are shared with every environment and saved in the workspace folder; values and secrets stay on this computer."
                    };
                    ui.label(RichText::new(sharing).font(font::sans(11.5)).color(c::DIM));
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                    if primary_button(ui, "+ Variable").clicked() {
                        out.push(Action::NewVariable);
                    }
                    match (&env, is_active) {
                        (Some(e), false) => {
                            if accent_button(ui, "Use this environment").clicked() {
                                out.push(Action::UseEnv(Some(e.id)));
                            }
                        }
                        // Fills only the environment on screen.
                        (Some(e), true) => {
                            if secondary_button(ui, "Import .env").clicked() {
                                out.push(Action::ImportDotEnv(e.id));
                            }
                        }
                        (None, _) => {}
                    }
                });
            });
        });
}

fn sentence(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).font(font::sans(12.5)).color(c::MUTED));
}

/// An outlined accent button (Use this environment).
fn accent_button(ui: &mut Ui, label: &str) -> egui::Response {
    let g = ui
        .painter()
        .layout_no_wrap(label.to_string(), font::strong(12.5), c::ACCENT);
    let (r, resp) = ui.allocate_exact_size(vec2(g.size().x + 24.0, 30.0), Sense::click());
    let fill = if resp.hovered() { tint(c::ACCENT, 26) } else { c::MAIN };
    ui.painter()
        .rect(r, 4, fill, stroke(1.0, c::ACCENT), StrokeKind::Inside);
    ui.painter().galley(r.center() - g.size() / 2.0, g, c::ACCENT);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Names with no value in the view, in table order.
fn empty_names(state: &AppState, view: EnvView) -> Vec<String> {
    match view {
        EnvView::Env(id) => state.envs.to_fill(id).into_iter().map(String::from).collect(),
        EnvView::Globals => state.envs.globals_to_fill().into_iter().map(String::from).collect(),
    }
}

/// "1 variable has no value in Testing yet: PasswordBrifast." Hidden at 0;
/// × hides it until the count changes.
fn to_fill_banner(ui: &mut Ui, state: &mut AppState, view: EnvView) {
    let names = empty_names(state, view);
    let n = names.len();
    if n == 0 || state.env_view.banner_closed == Some((view, n)) {
        return;
    }
    let shown: Vec<&str> = names.iter().take(4).map(String::as_str).collect();
    let more = n.saturating_sub(shown.len());
    let list = if more > 0 {
        format!("{} and {more} more", shown.join(", "))
    } else {
        shown.join(", ")
    };
    let text = match view {
        EnvView::Env(id) => {
            let env = state.envs.get(id).map(|e| e.name.clone()).unwrap_or_default();
            let what = if n == 1 {
                "1 variable has".to_string()
            } else {
                format!("{n} variables have")
            };
            format!("{what} no value in {env} yet: {list}.")
        }
        EnvView::Globals => {
            let what = if n == 1 {
                "1 global has".to_string()
            } else {
                format!("{n} globals have")
            };
            format!("{what} no value yet: {list}.")
        }
    };
    let o = banner(
        ui,
        BannerKind::Warning,
        "To fill",
        &text,
        None,
        Some("Fill in now"),
        true,
    );
    if o.action {
        state.env_view.focus_variable = Some(format!("value:{}", names[0]));
    }
    if o.closed {
        state.env_view.banner_closed = Some((view, n));
    }
}

fn rows(state: &AppState, view: EnvView) -> Vec<Row> {
    let query = state.env_view.search.trim().to_lowercase();
    let vars: Vec<&funnel_domain::Variable> = match view {
        EnvView::Env(_) => state.envs.env_variables().collect(),
        EnvView::Globals => state.envs.global_variables().collect(),
    };
    vars.into_iter()
        .filter(|v| query.is_empty() || v.name.to_lowercase().contains(&query))
        .map(|v| {
            let (value, fallback, auto) = match view {
                EnvView::Env(id) => (
                    v.value_in(id).to_string(),
                    v.global.clone(),
                    v.auto.get(&id).map(|a| {
                        format!(
                            "from {} · {}",
                            a.from,
                            a.at.with_timezone(&chrono::Local).format("%H:%M")
                        )
                    }),
                ),
                EnvView::Globals => (v.global.clone(), String::new(), None),
            };
            Row {
                name: v.name.clone(),
                description: v.description.clone(),
                secret: v.secret,
                value,
                fallback,
                auto,
            }
        })
        .collect()
}

/// Search with no result: say so, and offer the name as a new variable.
fn no_match(ui: &mut Ui, state: &mut AppState, out: &mut Vec<Action>) {
    let q = state.env_view.search.trim().to_string();
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!("No variable named \u{201c}{q}\u{201d}"))
                .font(font::sans(13.0))
                .color(c::MUTED),
        );
        if secondary_button(ui, "+ Variable").clicked() {
            state.env_view.new_var = Some(NewVariable {
                name: q.clone(),
                ..Default::default()
            });
            out.push(Action::NewVariable);
        }
    });
}

fn table(ui: &mut Ui, state: &mut AppState, view: EnvView, rows: &[Row], out: &mut Vec<Action>) {
    let width = ui.available_width();
    let name_w = (width * 0.3).clamp(200.0, 300.0);
    let height = HEAD_H + rows.len().max(1) as f32 * ROW_H;
    let (outer, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let p = ui.painter().clone();
    p.rect(outer, 4, c::MAIN, stroke(1.0, c::LINE), StrokeKind::Inside);
    let vx = outer.min.x + name_w;
    // The empty-table note spans both columns, so the divider stops at the header.
    let divider_end = if rows.is_empty() {
        outer.min.y + HEAD_H
    } else {
        outer.max.y
    };
    p.vline(vx, outer.min.y..=divider_end, stroke(1.0, c::LINE));

    // Header: Name · ● Value · Testing (an accent line when it's the active one).
    let env = match view {
        EnvView::Env(id) => state.envs.get(id).cloned(),
        EnvView::Globals => None,
    };
    let is_active = env.as_ref().is_some_and(|e| state.envs.active == Some(e.id));
    let head = Rect::from_min_size(outer.min, vec2(width, HEAD_H));
    p.text(
        pos2(outer.min.x + 14.0, head.center().y),
        Align2::LEFT_CENTER,
        "Name",
        font::sans(12.0),
        c::MUTED,
    );
    let line = if is_active { c::ACCENT } else { c::LINE_STRONG };
    p.hline(vx..=outer.max.x - 1.0, outer.min.y + 1.0, stroke(2.0, line));
    let dot = env.as_ref().map_or(c::SOFT, |e| env_dot(e, is_active));
    p.circle_filled(pos2(vx + 16.0, head.center().y), 3.0, dot);
    let g = p.layout_no_wrap("Value".into(), font::strong(12.0), c::TEXT);
    let gw = g.size().x;
    p.galley(pos2(vx + 26.0, head.center().y - g.size().y / 2.0), g, c::TEXT);
    let scope = env.as_ref().map_or("all environments".to_string(), |e| e.name.clone());
    // The environment's name stays inside the table, however long it is.
    let scope_x = vx + 32.0 + gw;
    let scope = crate::ui::kit::elided(
        ui,
        &format!("· {scope}"),
        font::sans(12.0),
        c::MUTED,
        outer.max.x - 14.0 - scope_x,
    );
    p.galley(pos2(scope_x, head.center().y - scope.size().y / 2.0), scope, c::MUTED);
    p.hline(outer.x_range(), head.max.y, stroke(1.0, c::LINE));

    if rows.is_empty() {
        p.text(
            pos2(outer.min.x + 14.0, head.max.y + ROW_H / 2.0),
            Align2::LEFT_CENTER,
            "No variables yet. + Variable adds one to every environment.",
            font::sans(12.5),
            c::DIM,
        );
        return;
    }
    let env_id = env.as_ref().map(|e| e.id);
    let focus = state.env_view.focus_variable.clone();
    for (i, row) in rows.iter().enumerate() {
        let y = head.max.y + i as f32 * ROW_H;
        let rect = Rect::from_min_size(pos2(outer.min.x, y), vec2(width, ROW_H));
        if i > 0 {
            p.hline(outer.x_range(), y, stroke(1.0, c::LINE));
        }
        let selected = state.env_view.selected.as_deref() == Some(row.name.as_str());
        if row.value.is_empty() && row.fallback.is_empty() {
            // An empty value reads amber across its cell.
            p.rect_filled(
                Rect::from_min_max(pos2(vx + 1.0, y + 1.0), pos2(outer.max.x - 1.0, y + ROW_H)),
                0,
                tint(c::ACCENT, 8),
            );
        }
        if selected {
            p.rect_filled(
                Rect::from_min_size(rect.min + vec2(1.0, 1.0), vec2(2.0, ROW_H - 1.0)),
                0,
                c::ACCENT,
            );
        }
        name_cell(ui, state, row, Rect::from_min_max(rect.min, pos2(vx, rect.max.y)));
        value_cell(
            ui,
            state,
            env_id,
            row,
            Rect::from_min_max(pos2(vx, y), pos2(outer.max.x - MORE_W, y + ROW_H)),
            focus.as_deref() == Some(format!("value:{}", row.name).as_str()),
        );
        row_menu(ui, row, rect, i, out);
    }
    if focus.as_deref().is_some_and(|f| f.starts_with("value:")) {
        state.env_view.focus_variable = None;
    }
}

/// Name (mono, accent) with `secret` / `auto` badges; description below.
/// A click selects the row for the Used in card.
fn name_cell(ui: &mut Ui, state: &mut AppState, row: &Row, cell: Rect) {
    let resp = ui.interact(cell, ui.id().with(("vrow", &row.name)), Sense::click());
    if resp.clicked() {
        state.env_view.selected = Some(row.name.clone());
    }
    // A long name is cut inside its own column (the badges keep their room).
    let badges = usize::from(row.secret) + usize::from(row.auto.is_some());
    let room = cell.width() - 28.0 - badges as f32 * 62.0;
    let g = crate::ui::kit::elided(ui, &row.name, font::mono(13.0), c::ACCENT, room);
    if g.elided {
        resp.on_hover_text(&row.name);
    }
    let p = ui.painter();
    let mut x = cell.min.x + 14.0 + g.size().x + 8.0;
    p.galley(pos2(cell.min.x + 14.0, cell.min.y + 8.0), g, c::ACCENT);
    for (badge, color) in [
        (row.secret.then_some("secret"), c::RPC),
        (row.auto.as_ref().map(|_| "auto"), c::INFO),
    ] {
        let Some(text) = badge else { continue };
        let bg = p.layout_no_wrap(text.into(), font::mono_strong(11.0), color);
        let r = Rect::from_min_size(pos2(x, cell.min.y + 9.0), bg.size() + vec2(10.0, 4.0));
        p.rect_filled(r, 3, tint(color, 34));
        let size = bg.size();
        p.galley(r.center() - size / 2.0, bg, color);
        x = r.max.x + 6.0;
    }
    let desc_rect = Rect::from_min_size(
        pos2(cell.min.x + 6.0, cell.min.y + 26.0),
        vec2(cell.width() - 12.0, 18.0),
    );
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(desc_rect));
    let mut description = row.description.clone();
    let r = child.add(
        TextEdit::singleline(&mut description)
            .id(ui.id().with(("vdesc", &row.name)))
            .frame(false)
            .font(font::sans(12.0))
            .text_color(c::MUTED)
            .margin(Margin::symmetric(8, 0))
            .hint_text(RichText::new("Description").color(c::DIM))
            .desired_width(desc_rect.width()),
    );
    if r.changed() {
        if let Some(v) = state.envs.variables.iter_mut().find(|v| v.name == row.name) {
            v.description = description;
            state.mark_envs_dirty();
        }
    }
}

/// The value: click to edit inline; empty reads `add value` in amber; a
/// secret shows •••• with Show; a long one is cut with … (full in the tooltip).
fn value_cell(ui: &mut Ui, state: &mut AppState, env: Option<EnvironmentId>, row: &Row, cell: Rect, focus: bool) {
    let id = ui.id().with(("vcell", &row.name, env));
    // A click opens the box on the next frame and focuses it once it's drawn:
    // focus on a box not drawn yet points accessibility (AccessKit: Narrator,
    // VoiceOver) at nothing, and egui 0.31 panics on that.
    let open_id = id.with("open");
    let opening = ui.data_mut(|d| d.remove_temp::<bool>(open_id)).is_some();
    let editing = focus || opening || ui.memory(|m| m.has_focus(id));
    let shown = state.env_view.shown.contains(&row.name);
    let line_y = if row.auto.is_some() {
        cell.min.y + 16.0
    } else {
        cell.center().y
    };
    let show_w = if row.secret && !row.value.is_empty() { 48.0 } else { 0.0 };
    let text_rect = Rect::from_min_max(
        pos2(cell.min.x + 6.0, line_y - 12.0),
        pos2(cell.max.x - 8.0 - show_w, line_y + 12.0),
    );
    if editing {
        let mut value = row.value.clone();
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(text_rect));
        let r = child.add(
            TextEdit::singleline(&mut value)
                .id(id)
                .password(row.secret && !shown)
                .font(font::mono(13.0))
                .margin(Margin::symmetric(8, 4))
                .desired_width(text_rect.width())
                .hint_text(RichText::new(hint(env, row, state)).color(c::DIM)),
        );
        if focus || opening {
            r.request_focus();
        }
        if r.changed() {
            state.envs.type_value(env, &row.name, &value);
            state.mark_envs_dirty();
        }
    } else {
        let resp = ui
            .interact(text_rect, id.with("show"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::Text);
        let p = ui.painter();
        let x = text_rect.min.x + 8.0;
        if row.value.is_empty() {
            let (text, color) = if row.fallback.is_empty() {
                ("add value".to_string(), c::ACCENT)
            } else {
                let fb = if row.secret {
                    "••••••••".to_string()
                } else {
                    row.fallback.clone()
                };
                (format!("{fb}  · from Globals"), c::DIM)
            };
            let g = crate::ui::kit::elided(ui, &text, font::mono(13.0), color, text_rect.width() - 16.0);
            p.galley(pos2(x, line_y - g.size().y / 2.0), g, color);
        } else if row.secret && !shown {
            p.text(
                pos2(x, line_y),
                Align2::LEFT_CENTER,
                "••••••••",
                font::mono(13.0),
                c::TEXT,
            );
        } else {
            let g = crate::ui::kit::elided(ui, &row.value, font::mono(13.0), c::TEXT, text_rect.width() - 16.0);
            let elided = g.elided;
            ui.painter().galley(pos2(x, line_y - g.size().y / 2.0), g, c::TEXT);
            if elided {
                resp.clone().on_hover_text(&row.value);
            }
        }
        if resp.clicked() {
            ui.data_mut(|d| d.insert_temp(open_id, true));
            ui.ctx().request_repaint();
            state.env_view.selected = Some(row.name.clone());
        }
    }
    if show_w > 0.0 {
        let r = Rect::from_min_size(pos2(cell.max.x - 8.0 - show_w, line_y - 10.0), vec2(show_w, 20.0));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r));
        if link(&mut child, if shown { "Hide" } else { "Show" }, c::ACCENT).clicked() {
            if shown {
                state.env_view.shown.remove(&row.name);
            } else {
                state.env_view.shown.insert(row.name.clone());
            }
        }
    }
    if let Some(auto) = &row.auto {
        let g = crate::ui::kit::elided(ui, auto, font::sans(11.5), c::MUTED, cell.width() - 28.0);
        ui.painter().galley(
            pos2(cell.min.x + 14.0, cell.max.y - 12.0 - g.size().y / 2.0),
            g,
            c::MUTED,
        );
    }
}

fn hint(env: Option<EnvironmentId>, row: &Row, state: &AppState) -> String {
    match env.and_then(|id| state.envs.get(id)) {
        Some(_) if !row.fallback.is_empty() => "empty: Globals' value is used".into(),
        Some(e) => format!("Value for {}", e.name),
        None => "Value for every environment".into(),
    }
}

/// `⋯` at the end of a hovered row: secret on/off, delete.
fn row_menu(ui: &mut Ui, row: &Row, rect: Rect, i: usize, out: &mut Vec<Action>) {
    let popup = ui.id().with(("var_menu", i));
    let open = ui.memory(|m| m.is_popup_open(popup));
    let more = Rect::from_center_size(pos2(rect.max.x - MORE_W / 2.0, rect.center().y), vec2(22.0, 20.0));
    let resp = ui
        .interact(more, popup.with("btn"), Sense::click())
        .on_hover_text("More actions")
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.hovered() || open {
        ui.painter().rect_filled(more, 3, c::LINE);
    }
    ui.painter()
        .text(more.center(), Align2::CENTER_CENTER, "⋯", font::sans(13.0), c::SOFT);
    if resp.clicked() {
        ui.memory_mut(|m| m.toggle_popup(popup));
    }
    let name = row.name.clone();
    egui::popup_below_widget(ui, popup, &resp, egui::PopupCloseBehavior::CloseOnClick, |ui| {
        ui.set_min_width(220.0);
        ui.spacing_mut().item_spacing.y = 0.0;
        let label = if row.secret {
            "Mark as not secret"
        } else {
            "Mark as secret"
        };
        if menu::item(ui, label, "", true) {
            out.push(Action::ToggleSecret(name.clone()));
        }
        if menu::danger_item(ui, "Delete variable…", "") {
            out.push(Action::AskDelete(DeleteTarget::Variable(name.clone())));
        }
    });
}

/// B3: the new row under the table. Name gets the focus, Secret is ticked
/// by hand, Enter saves.
fn new_variable_row(ui: &mut Ui, state: &mut AppState, view: EnvView, out: &mut Vec<Action>) {
    let env_name = match view {
        EnvView::Env(id) => state.envs.get(id).map(|e| e.name.clone()),
        EnvView::Globals => None,
    };
    let focus_name = state.env_view.focus_variable.as_deref() == Some("new:name");
    if focus_name {
        state.env_view.focus_variable = None;
    }
    let Some(d) = &mut state.env_view.new_var else {
        return;
    };
    let mut enter = false;
    Frame::new()
        .fill(c::PANEL)
        .stroke(stroke(1.0, c::LINE))
        .corner_radius(4)
        .inner_margin(Margin::symmetric(12, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let top = ui.max_rect().min.y - 12.0;
            ui.painter().hline(ui.max_rect().x_range(), top, stroke(2.0, c::ACCENT));
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.horizontal(|ui| {
                let r = input(ui, &mut d.name, 240.0, true, "Name");
                if focus_name {
                    r.request_focus();
                }
                if r.changed() {
                    d.error = None;
                }
                enter |= r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let hint = match &env_name {
                    Some(e) => format!("Value for {e}"),
                    None => "Value for every environment".into(),
                };
                let w = ui.available_width() - 4.0;
                let r = input(ui, &mut d.value, w, true, &hint);
                enter |= r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            });
            if let Some(e) = &d.error {
                ui.label(RichText::new(e).font(font::sans(12.0)).color(c::ERR));
            }
            ui.horizontal(|ui| {
                checkbox(ui, &mut d.secret);
                ui.label(RichText::new("Secret").font(font::strong(12.5)).color(c::TEXT));
                ui.label(
                    RichText::new(format!(
                        "hide the value and keep it in {}",
                        crate::platform::secret_store_short()
                    ))
                    .font(font::sans(12.0))
                    .color(c::MUTED),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if primary_button(ui, "Save ↵").clicked() {
                        enter = true;
                    }
                    if secondary_button(ui, "Cancel").clicked() {
                        out.push(Action::CancelNewVariable);
                    }
                });
            });
        });
    if enter {
        out.push(Action::SaveNewVariable);
    }
    let name = d.name.trim();
    let token = if name.is_empty() {
        "name".to_string()
    } else {
        name.to_string()
    };
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let text = match view {
            EnvView::Env(_) => "The name applies to every environment. The others get an empty value and show as ",
            EnvView::Globals => {
                "One value for every environment; an environment's own value wins. Use it in requests as "
            }
        };
        ui.label(RichText::new(text).font(font::sans(12.0)).color(c::MUTED));
        if matches!(view, EnvView::Env(_)) {
            ui.label(RichText::new("to fill").font(font::sans(12.0)).color(c::ACCENT));
            ui.label(
                RichText::new(". Use it in requests as ")
                    .font(font::sans(12.0))
                    .color(c::MUTED),
            );
        }
        ui.label(
            RichText::new(format!("{{{{{token}}}}}"))
                .font(font::mono(12.0))
                .color(c::ACCENT),
        );
        ui.label(RichText::new(".").font(font::sans(12.0)).color(c::MUTED));
    });
}

/// Used in (for the selected row, else the first) and Protection.
fn cards(ui: &mut Ui, state: &mut AppState, view: EnvView, rows: &[Row], out: &mut Vec<Action>) {
    let width = ui.available_width();
    let half = (width - 16.0) / 2.0;
    let name = state
        .env_view
        .selected
        .clone()
        .filter(|n| rows.iter().any(|r| &r.name == n))
        .or_else(|| rows.first().map(|r| r.name.clone()));
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 16.0;
        Frame::new()
            .stroke(stroke(1.0, c::LINE))
            .corner_radius(4)
            .inner_margin(Margin::same(14))
            .show(ui, |ui| {
                ui.set_width(half - 30.0);
                ui.set_min_height(70.0);
                ui.vertical(|ui| match &name {
                    Some(name) => used_in(ui, state, name, out),
                    None => {
                        ui.label(
                            RichText::new("Add a variable, then write {{name}} in a request.")
                                .font(font::sans(12.0))
                                .color(c::MUTED),
                        );
                    }
                });
            });
        if let EnvView::Env(id) = view {
            protection(ui, state, id, half);
        }
    });
}

/// `TokenAuth used in 5 requests`: the number opens the list.
fn used_in(ui: &mut Ui, state: &AppState, name: &str, out: &mut Vec<Action>) {
    let uses = variable_uses(state, name);
    let popup = ui.id().with(("used_in", name));
    ui.horizontal(|ui| {
        let short: String = name.chars().take(20).collect();
        pill(ui, &if short == name { short } else { short + "…" }, c::ACCENT, true);
        ui.label(RichText::new("used in").font(font::sans(12.5)).color(c::MUTED));
        let count = plural(uses.len(), "request");
        if uses.is_empty() {
            ui.label(RichText::new(count).font(font::sans(12.5)).color(c::MUTED));
            return;
        }
        let resp = link(ui, &count, c::ACCENT).on_hover_text("Show the requests");
        if resp.clicked() {
            ui.memory_mut(|m| m.toggle_popup(popup));
        }
        egui::popup_below_widget(ui, popup, &resp, egui::PopupCloseBehavior::CloseOnClick, |ui| {
            ui.set_min_width(240.0);
            ui.spacing_mut().item_spacing.y = 0.0;
            for (collection, request, label) in &uses {
                if menu::item(ui, label, "", true) {
                    out.push(Action::OpenRequest {
                        collection: *collection,
                        request: *request,
                        preview: false,
                    });
                }
            }
        });
    });
}

fn protection(ui: &mut Ui, state: &mut AppState, id: EnvironmentId, half: f32) {
    let Some(env) = state.envs.environments.iter_mut().find(|e| e.id == id) else {
        return;
    };
    let color = if env.protected { c::ERR } else { c::LINE };
    let mut changed = false;
    Frame::new()
        .stroke(stroke(1.0, tint(color, 160)))
        .corner_radius(4)
        .inner_margin(Margin::same(14))
        .show(ui, |ui| {
            ui.set_width(half - 30.0);
            ui.set_min_height(70.0);
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("●").font(font::sans(9.0)).color(if env.protected { c::ERR } else { c::DIM }));
                    super::common::elided_title(ui, &format!("{} protection", env.name), 12.5, 45.0);
                    ui.add_space((ui.available_width() - 30.0).max(0.0));
                    let r = toggle(ui, &mut env.protected);
                    let on = env.protected;
                    r.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, on, "Protection"));
                    changed = r.changed();
                });
                ui.add(
                    egui::Label::new(
                        RichText::new(
                            "Ask before sending POST, PUT or DELETE. The chip in the top bar turns red while it is active.",
                        )
                        .font(font::sans(12.0))
                        .color(c::MUTED),
                    )
                    .wrap(),
                );
            });
        });
    if changed {
        state.mark_envs_dirty();
    }
}
