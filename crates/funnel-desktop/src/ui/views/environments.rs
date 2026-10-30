//! Environments (screen 12): variable matrix, missing values, protection.

use crate::actions::Action;
use crate::controller::variable_users;
use crate::state::{AppState, DeleteTarget};
use crate::ui::kit::{banner, empty_state, icons::Icon, pill, primary_button, secondary_button, toggle, BannerKind};
use crate::ui::shell::menu;
use crate::ui::theme::{c, font, shortcut, stroke, tint};
use egui::{pos2, vec2, Align2, Frame, Margin, Rect, RichText, Sense, StrokeKind, TextEdit, Ui};

const ROW_H: f32 = 47.0;
const NAME_W: f32 = 180.0;

pub fn show(ui: &mut Ui, state: &mut AppState, out: &mut Vec<Action>) {
    if state.envs.environments.is_empty() {
        ui.add_space(ui.available_height() * 0.3);
        let (primary, link) = empty_state(
            ui,
            Icon::Env,
            "No environments yet",
            &format!(
                "Save hosts and tokens once, like Local, Staging and Production, then switch with {}.",
                shortcut("E")
            ),
            Some("+ New environment"),
            None,
        );
        if primary {
            out.push(Action::NewEnvironment);
        }
        let _ = link;
        return;
    }

    Frame::new()
        .inner_margin(Margin {
            left: 24,
            right: 24,
            top: 16,
            bottom: 14,
        })
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    ui.label(RichText::new("Variables").font(font::strong(16.0)).color(c::TEXT));
                    ui.label(
                        RichText::new("Compare values across all environments. The active one is highlighted.")
                            .font(font::sans(12.5))
                            .color(c::MUTED),
                    );
                    let sharing = if state.workspace.git.is_some() {
                        "Names and descriptions are shared with your team through Git; values and secrets stay on this computer."
                    } else {
                        "Names are saved in the workspace folder; values and secrets stay on this computer."
                    };
                    ui.label(RichText::new(sharing).font(font::sans(11.5)).color(c::DIM));
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if primary_button(ui, "+ Variable").clicked() {
                        out.push(Action::NewVariable);
                    }
                    if secondary_button(ui, "Import .env").clicked() {
                        if let Some(id) = state.envs.active {
                            out.push(Action::ImportDotEnv(id));
                        }
                    }
                });
            });
        });
    crate::ui::kit::hline(ui);

    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        Frame::new().inner_margin(Margin::symmetric(24, 14)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 14.0;
            // One banner at a time: what blocks sending here comes first.
            if !unfilled_banner(ui, state) {
                missing_banner(ui, state);
            }
            matrix(ui, state, out);
            cards(ui, state);
        });
    });
}

/// Variables with no value at all in the active environment (typically
/// just arrived from the team's template). Returns true when shown.
fn unfilled_banner(ui: &mut Ui, state: &mut AppState) -> bool {
    let Some(env) = state.envs.active_env().cloned() else {
        return false;
    };
    let names: Vec<String> = state.envs.unfilled().iter().map(|s| s.to_string()).collect();
    if names.is_empty() || state.env_view.unfilled_closed {
        return false;
    }
    let shown: Vec<&str> = names.iter().take(4).map(String::as_str).collect();
    let more = names.len().saturating_sub(shown.len());
    let list = if more > 0 {
        format!("{} and {more} more", shown.join(", "))
    } else {
        shown.join(", ")
    };
    let o = banner(
        ui,
        BannerKind::Warning,
        "To fill",
        &format!(
            "{} no value on this computer yet: {list}. Add one for {}, then requests can use {}.",
            if names.len() == 1 {
                "1 variable has".to_string()
            } else {
                format!("{} variables have", names.len())
            },
            env.name,
            if names.len() == 1 { "it" } else { "them" },
        ),
        None,
        Some("Fill in now"),
        true,
    );
    if o.action {
        state.env_view.focus_variable = Some(format!("{}@{}", names[0], env.id));
    }
    if o.closed {
        state.env_view.unfilled_closed = true;
    }
    true
}

fn missing_banner(ui: &mut Ui, state: &mut AppState) {
    if state.env_view.banner_closed {
        return;
    }
    let Some(m) = state.envs.missing_values().into_iter().next() else {
        return;
    };
    let env = state
        .envs
        .get(m.environment)
        .map(|e| e.name.clone())
        .unwrap_or_default();
    let o = banner(
        ui,
        BannerKind::Error,
        "Missing",
        &format!(
            "{} has no value in {env}. Requests that use it will fail there.",
            m.variable
        ),
        None,
        Some("Fill in now"),
        true,
    );
    if o.action {
        state.env_view.focus_variable = Some(format!("{}@{}", m.variable, m.environment));
    }
    if o.closed {
        state.env_view.banner_closed = true;
    }
}

fn matrix(ui: &mut Ui, state: &mut AppState, out: &mut Vec<Action>) {
    let query = state.env_view.search.trim().to_lowercase();
    let envs = state.envs.environments.clone();
    let active = state.envs.active;
    let width = ui.available_width();
    let col_w = ((width - NAME_W) / envs.len().max(1) as f32).max(140.0);
    let rows: Vec<usize> = (0..state.envs.variables.len())
        .filter(|&i| query.is_empty() || state.envs.variables[i].name.to_lowercase().contains(&query))
        .collect();
    let height = 34.0 + rows.len() as f32 * ROW_H;
    let (outer, _) = ui.allocate_exact_size(vec2(width, height.max(34.0)), Sense::hover());
    let p = ui.painter().clone();
    p.rect(outer, 4, c::MAIN, stroke(1.0, c::LINE), StrokeKind::Inside);

    let col_x = |i: usize| outer.min.x + NAME_W + i as f32 * col_w;
    // Active column highlight.
    if let Some(ai) = envs.iter().position(|e| Some(e.id) == active) {
        let r = Rect::from_min_max(pos2(col_x(ai), outer.min.y), pos2(col_x(ai) + col_w, outer.max.y));
        p.rect_filled(r, 0, tint(c::ACCENT, 10));
        p.hline(r.x_range(), outer.min.y + 1.0, stroke(2.0, c::ACCENT));
    }
    // Header.
    p.text(
        pos2(outer.min.x + 12.0, outer.min.y + 17.0),
        Align2::LEFT_CENTER,
        "Name",
        font::sans(11.5),
        c::DIM,
    );
    for (i, e) in envs.iter().enumerate() {
        let is_active = Some(e.id) == active;
        let dot = if e.protected {
            c::ERR
        } else if is_active {
            c::ACCENT
        } else {
            c::MUTED
        };
        let x = col_x(i);
        p.vline(x, outer.y_range(), stroke(1.0, c::LINE));
        p.circle_filled(pos2(x + 14.0, outer.min.y + 17.0), 3.0, dot);
        let name = p.layout_no_wrap(
            e.name.clone(),
            font::sans(12.0),
            if is_active { c::TEXT } else { c::SOFT },
        );
        let nw = name.size().x;
        p.galley(pos2(x + 24.0, outer.min.y + 17.0 - name.size().y / 2.0), name, c::TEXT);
        let tag = if is_active {
            Some(("active", c::ACCENT))
        } else if e.protected {
            Some(("protected", c::DIM))
        } else {
            None
        };
        if let Some((t, col)) = tag {
            p.text(
                pos2(x + 30.0 + nw, outer.min.y + 17.0),
                Align2::LEFT_CENTER,
                t,
                font::sans(10.0),
                col,
            );
        }
        let header_rect = Rect::from_min_size(pos2(x, outer.min.y), vec2(col_w, 34.0));
        let resp = ui.interact(header_rect, ui.id().with(("envh", i)), Sense::click());
        if resp.clicked() {
            out.push(Action::SetActiveEnv(Some(e.id)));
        }
        // Same menu as the environment in the sidebar.
        let id = e.id;
        resp.on_hover_text("Click to make active · right-click for more")
            .context_menu(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                if menu::item(ui, "Set active", "", state.envs.active != Some(id)) {
                    out.push(Action::SetActiveEnv(Some(id)));
                }
                if menu::item(ui, "Rename", "", true) {
                    out.push(Action::AskRename(crate::state::RenameTarget::Environment(id)));
                }
                if menu::item(ui, "Import .env file…", "", true) {
                    out.push(Action::ImportDotEnv(id));
                }
                menu::sep(ui);
                if menu::danger_item(ui, "Delete environment…", "") {
                    out.push(Action::AskDelete(DeleteTarget::Environment(id)));
                }
            });
    }
    p.hline(outer.x_range(), outer.min.y + 34.0, stroke(1.0, c::LINE));

    let focus = state.env_view.focus_variable.take();
    for (row_idx, &vi) in rows.iter().enumerate() {
        let y = outer.min.y + 34.0 + row_idx as f32 * ROW_H;
        if row_idx > 0 {
            p.hline(outer.x_range(), y, stroke(1.0, c::LINE));
        }
        let row_rect = Rect::from_min_size(pos2(outer.min.x, y), vec2(width, ROW_H));
        let var = &mut state.envs.variables[vi];
        let mut changed = false;

        // Name + description.
        let name_rect = Rect::from_min_size(pos2(outer.min.x + 4.0, y + 3.0), vec2(NAME_W - 8.0, 22.0));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(name_rect));
        let name_id = ui.id().with(("vname", vi));
        let r = child.add(
            TextEdit::singleline(&mut var.name)
                .id(name_id)
                .frame(false)
                .font(font::mono(12.5))
                .text_color(c::ACCENT)
                .margin(Margin::symmetric(8, 2))
                .desired_width(if var.secret { NAME_W - 70.0 } else { NAME_W - 12.0 }),
        );
        changed |= r.changed();
        if focus.as_deref() == Some(var.name.as_str()) {
            r.request_focus();
        }
        if var.secret {
            let mut c2 = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_size(
                pos2(outer.min.x + NAME_W - 60.0, y + 6.0),
                vec2(56.0, 16.0),
            )));
            pill(&mut c2, "secret", c::MUTED, false);
        }
        let desc_rect = Rect::from_min_size(pos2(outer.min.x + 4.0, y + 24.0), vec2(NAME_W - 8.0, 20.0));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(desc_rect));
        changed |= child
            .add(
                TextEdit::singleline(&mut var.description)
                    .frame(false)
                    .font(font::sans(11.0))
                    .text_color(c::DIM)
                    .margin(Margin::symmetric(8, 1))
                    .hint_text(RichText::new("Description").color(c::DIM))
                    .desired_width(NAME_W - 12.0),
            )
            .changed();

        // Values.
        for (i, e) in envs.iter().enumerate() {
            let x = col_x(i);
            let cell = Rect::from_min_size(pos2(x + 4.0, y + 8.0), vec2(col_w - 34.0, ROW_H - 16.0));
            let mut value = var.values.get(&e.id).cloned().unwrap_or_default();
            let empty = value.is_empty();
            let others_filled = var.values.values().any(|v| !v.is_empty());
            let cell_id = ui.id().with(("cell", vi, i));
            let focused = ui.memory(|m| m.has_focus(cell_id));
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(cell));
            let hint = if !empty || !var.global.is_empty() {
                RichText::new("").color(c::DIM)
            } else if others_filled {
                RichText::new("missing").color(c::ERR)
            } else {
                // Nothing set anywhere yet (e.g. a name from the team): invite, don't alarm.
                RichText::new("add value").color(if Some(e.id) == active { c::ACCENT } else { c::DIM })
            };
            let resp = child.add(
                TextEdit::singleline(&mut value)
                    .id(cell_id)
                    .frame(focused)
                    .password(var.secret && !focused)
                    .font(font::mono(12.5))
                    .margin(Margin::symmetric(8, 5))
                    .hint_text(hint)
                    .desired_width(cell.width()),
            );
            if focus.as_deref() == Some(format!("{}@{}", var.name, e.id).as_str()) {
                resp.request_focus();
            }
            if resp.changed() {
                var.values.insert(e.id, value);
                changed = true;
            }
        }

        // Row menu: `⋯` while the row is hovered or its menu is open, so
        // the menu stays while the pointer moves from the row into it.
        let popup = ui.id().with(("var_menu", vi));
        let open = ui.memory(|m| m.is_popup_open(popup));
        if open || ui.rect_contains_pointer(row_rect) {
            let more = Rect::from_center_size(pos2(outer.max.x - 16.0, y + ROW_H / 2.0), vec2(22.0, 20.0));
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
            let (name, secret) = (var.name.clone(), var.secret);
            egui::popup_below_widget(ui, popup, &resp, egui::PopupCloseBehavior::CloseOnClick, |ui| {
                ui.set_min_width(236.0);
                ui.spacing_mut().item_spacing.y = 0.0;
                if menu::item(
                    ui,
                    if secret { "Mark as not secret" } else { "Mark as secret" },
                    "",
                    true,
                ) {
                    var.secret = !secret;
                    changed = true;
                }
                if menu::danger_item(ui, "Delete variable…", "") {
                    out.push(Action::AskDelete(DeleteTarget::Variable(name.clone())));
                }
            });
        }
        if changed {
            state.dirty.envs = true;
            state.dirty.touch();
        }
    }
}

fn cards(ui: &mut Ui, state: &mut AppState) {
    let width = ui.available_width();
    let half = (width - 16.0) / 2.0;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 16.0;
        // Usage of the first (or focused) variable.
        Frame::new().stroke(stroke(1.0, c::LINE)).corner_radius(6).inner_margin(Margin::same(14)).show(ui, |ui| {
            ui.set_width(half - 30.0);
            ui.set_min_height(70.0);
            ui.vertical(|ui| match state.envs.variables.first().map(|v| v.name.clone()) {
                Some(name) => {
                    let users = variable_users(state, &name);
                    ui.horizontal(|ui| {
                        pill(ui, &name, c::ACCENT, true);
                        ui.label(RichText::new(format!("used in {}", crate::ui::kit::plural(users.len(), "request"))).font(font::sans(12.0)).color(c::MUTED));
                    });
                    ui.horizontal_wrapped(|ui| {
                        for u in users.iter().take(8) {
                            pill(ui, u, c::SOFT, false);
                        }
                    });
                }
                None => {
                    ui.label(RichText::new("Add a variable, then write {{name}} in a request.").font(font::sans(12.0)).color(c::MUTED));
                }
            });
        });
        // Production protection for the protected (or active) environment.
        let target = state
            .envs
            .environments
            .iter()
            .position(|e| e.protected)
            .or_else(|| state.envs.environments.iter().position(|e| Some(e.id) == state.envs.active));
        if let Some(idx) = target {
            let env = &mut state.envs.environments[idx];
            let color = if env.protected { c::ERR } else { c::LINE };
            let mut changed = false;
            Frame::new().stroke(stroke(1.0, tint(color, 160))).corner_radius(6).inner_margin(Margin::same(14)).show(ui, |ui| {
                ui.set_width(half - 30.0);
                ui.set_min_height(70.0);
                ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("●").font(font::sans(9.0)).color(if env.protected { c::ERR } else { c::DIM }));
                    ui.label(RichText::new(format!("{} protection", env.name)).font(font::strong(12.5)).color(c::TEXT));
                    ui.add_space((ui.available_width() - 30.0).max(0.0));
                    changed = toggle(ui, &mut env.protected).changed();
                });
                ui.add(
                    egui::Label::new(
                        RichText::new("Ask before sending POST, PUT or DELETE. The chip in the top bar turns red while it is active.")
                            .font(font::sans(11.5))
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
    });
}
