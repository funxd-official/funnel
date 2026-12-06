//! Quick look (E3): the active environment's values and Globals under 👁,
//! from every screen. Values are edited in place; Esc or a click outside
//! closes it.

use crate::actions::Action;
use crate::state::{AppState, EnvView};
use crate::ui::kit::{elided, link};
use crate::ui::theme::{c, env_dot, font, stroke};
use egui::{pos2, vec2, Align2, Frame, Margin, Rect, RichText, Sense, TextEdit, Ui};
use funnel_domain::EnvironmentId;

/// Where the title bar keeps the 👁 button's rect.
pub const ANCHOR: &str = "quick_look_eye";
const WIDTH: f32 = 420.0;
const NAME_W: f32 = 160.0;
const ROW_H: f32 = 32.0;

pub fn show(ctx: &egui::Context, state: &mut AppState, out: &mut Vec<Action>) {
    if !state.env_view.quick_look {
        return;
    }
    let Some(eye) = ctx.data(|d| d.get_temp::<Rect>(egui::Id::new(ANCHOR))) else {
        return;
    };
    let id = egui::Id::new("quick_look");
    // Esc, or a press outside the popover and the button, closes it.
    let last = ctx.memory(|m| m.area_rect(id));
    let outside = ctx.input(|i| {
        i.pointer.any_pressed()
            && i.pointer
                .interact_pos()
                .is_some_and(|p| !eye.contains(p) && !last.is_some_and(|r| r.contains(p)))
    });
    if outside || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        state.env_view.quick_look = false;
        return;
    }
    egui::Area::new(id)
        .order(egui::Order::Foreground)
        .fixed_pos(pos2(eye.right() - WIDTH, eye.bottom() + 6.0))
        .show(ctx, |ui| {
            Frame::new()
                .fill(c::PANEL)
                .stroke(stroke(1.0, c::LINE_STRONG))
                .corner_radius(6)
                .shadow(ctx.style().visuals.popup_shadow)
                .show(ui, |ui| {
                    ui.set_width(WIDTH);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    body(ui, state, out);
                });
        });
}

fn body(ui: &mut Ui, state: &mut AppState, out: &mut Vec<Action>) {
    let active = state.envs.active_env().cloned();
    // Header: ● Testing active · Edit
    Frame::new().inner_margin(Margin::symmetric(14, 10)).show(ui, |ui| {
        ui.set_width(WIDTH - 28.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            match &active {
                Some(e) => {
                    let (slot, _) = ui.allocate_exact_size(vec2(8.0, 18.0), Sense::hover());
                    ui.painter().circle_filled(slot.center(), 3.5, env_dot(e, true));
                    ui.label(RichText::new(&e.name).font(font::strong(13.0)).color(c::TEXT));
                    ui.label(RichText::new("active").font(font::sans(12.0)).color(c::ACCENT));
                }
                None => {
                    ui.label(
                        RichText::new("No environment is active")
                            .font(font::strong(13.0))
                            .color(c::TEXT),
                    );
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if link(ui, "Edit", c::ACCENT).clicked() {
                    let view = active.as_ref().map_or(EnvView::Globals, |e| EnvView::Env(e.id));
                    out.push(Action::ViewEnv(view));
                    out.push(Action::ToggleQuickLook);
                }
            });
        });
    });
    crate::ui::kit::hline(ui);
    Frame::new().inner_margin(Margin::symmetric(14, 6)).show(ui, |ui| {
        ui.set_width(WIDTH - 28.0);
        let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
        for (x, text) in [(0.0, "Name"), (NAME_W, "Value")] {
            ui.painter().text(
                pos2(head.min.x + x, head.center().y),
                Align2::LEFT_CENTER,
                text,
                font::sans(12.0),
                c::MUTED,
            );
        }
        if let Some(e) = &active {
            let names: Vec<String> = state.envs.env_variables().map(|v| v.name.clone()).collect();
            if names.is_empty() {
                ui.label(RichText::new("No variables yet.").font(font::sans(12.0)).color(c::DIM));
            }
            for name in names {
                row(ui, state, Some(e.id), &name);
            }
        }
    });
    crate::ui::kit::hline(ui);
    Frame::new().inner_margin(Margin::symmetric(14, 8)).show(ui, |ui| {
        ui.set_width(WIDTH - 28.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Globals").font(font::strong(13.0)).color(c::TEXT));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new("all environments").font(font::sans(12.0)).color(c::MUTED));
            });
        });
        let globals: Vec<String> = state.envs.global_variables().map(|v| v.name.clone()).collect();
        if globals.is_empty() {
            ui.label(RichText::new("None yet.").font(font::sans(12.0)).color(c::DIM));
        }
        for name in globals {
            row(ui, state, None, &name);
        }
    });
    let empty = active.as_ref().map_or(0, |e| state.envs.to_fill(e.id).len()) + state.envs.globals_to_fill().len();
    if empty > 0 {
        crate::ui::kit::hline(ui);
        Frame::new()
            .fill(crate::ui::theme::tint(c::ACCENT, 10))
            .inner_margin(Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.set_width(WIDTH - 28.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("{empty} to fill"))
                            .font(font::mono_strong(12.0))
                            .color(c::ACCENT),
                    );
                    ui.label(
                        RichText::new("Fill them in right here without leaving the request.")
                            .font(font::sans(12.0))
                            .color(c::MUTED),
                    );
                });
            });
    }
}

/// `name | value`: click the value (or `add value`) to edit it in place.
/// Secrets stay `••••` until edited.
fn row(ui: &mut Ui, state: &mut AppState, env: Option<EnvironmentId>, name: &str) {
    let Some(var) = state.envs.variables.iter().find(|v| v.name == name) else {
        return;
    };
    let value = match env {
        Some(e) => var.value_in(e).to_string(),
        None => var.global.clone(),
    };
    let fallback = if env.is_some() {
        var.global.clone()
    } else {
        String::new()
    };
    let secret = var.secret;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::hover());
    ui.painter().hline(rect.x_range(), rect.min.y, stroke(1.0, c::LINE));
    let label = elided(ui, name, font::mono(12.5), c::ACCENT, NAME_W - 10.0);
    if label.elided {
        ui.interact(
            rect.with_max_x(rect.min.x + NAME_W),
            ui.id().with(("ql-name", name)),
            Sense::hover(),
        )
        .on_hover_text(name);
    }
    ui.painter().galley(
        pos2(rect.min.x, rect.center().y - label.size().y / 2.0),
        label,
        c::ACCENT,
    );
    let cell = Rect::from_min_max(
        pos2(rect.min.x + NAME_W, rect.min.y + 4.0),
        pos2(rect.max.x, rect.max.y - 4.0),
    );
    let id = ui.id().with(("ql", name, env));
    // Opened by a click last frame: drawn now, then focused (see the value
    // cells on the Environments page: no focus on a box that isn't drawn).
    let open_id = id.with("open");
    let opening = ui.data_mut(|d| d.remove_temp::<bool>(open_id)).is_some();
    if opening || ui.memory(|m| m.has_focus(id)) {
        let mut text = value.clone();
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(cell));
        let r = child.add(
            TextEdit::singleline(&mut text)
                .id(id)
                .password(secret)
                .font(font::mono(12.5))
                .margin(Margin::symmetric(6, 3))
                .desired_width(cell.width()),
        );
        if opening {
            r.request_focus();
        }
        if r.changed() {
            state.envs.type_value(env, name, &text);
            state.mark_envs_dirty();
        }
        return;
    }
    let resp = ui
        .interact(cell, id.with("show"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::Text);
    let p = ui.painter();
    let y = cell.center().y;
    if value.is_empty() && fallback.is_empty() {
        p.text(
            pos2(cell.min.x, y),
            Align2::LEFT_CENTER,
            "add value",
            font::mono(12.5),
            c::ACCENT,
        );
    } else if secret {
        p.text(
            pos2(cell.min.x, y),
            Align2::LEFT_CENTER,
            "••••••••",
            font::mono(12.5),
            c::TEXT,
        );
    } else if value.is_empty() {
        let g = elided(
            ui,
            &format!("{fallback}  · Globals"),
            font::mono(12.5),
            c::DIM,
            cell.width(),
        );
        p.galley(pos2(cell.min.x, y - g.size().y / 2.0), g, c::DIM);
    } else {
        let g = elided(ui, &value, font::mono(12.5), c::TEXT, cell.width());
        ui.painter().galley(pos2(cell.min.x, y - g.size().y / 2.0), g, c::TEXT);
    }
    if resp.clicked() {
        ui.data_mut(|d| d.insert_temp(open_id, true));
        ui.ctx().request_repaint();
    }
}
