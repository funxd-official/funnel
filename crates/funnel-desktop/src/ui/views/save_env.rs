//! The request's "Capture" tab: `variable ← body path / header` rules
//! applied after every successful response (e.g. a login's token).

use crate::actions::Action;
use crate::ui::kit::{caption, checkbox, muted, small_link, table_cell};
use crate::ui::theme::{c, font, stroke};
use egui::{pos2, vec2, Align2, Id, Rect, Sense, StrokeKind, Ui};
use funnel_domain::env_save::{valid_variable, EnvSave, SaveFrom};
use funnel_domain::EnvironmentSet;

const ROW_H: f32 = 33.0;
const CHECK_W: f32 = 34.0;
const FROM_W: f32 = 78.0;
const ARROW_W: f32 = 26.0;

/// Returns true when a rule changed.
pub fn editor(ui: &mut Ui, rules: &mut Vec<EnvSave>, envs: &EnvironmentSet, out: &mut Vec<Action>) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        caption(ui, "Capture values from the response");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            muted(ui, "After a 2xx response");
        });
    });
    let id = Id::new("captures");
    let width = ui.available_width();
    let rest = width - CHECK_W - FROM_W - ARROW_W - 22.0;
    let (var_w, path_w) = (rest * 0.38, rest * 0.62);
    let height = 30.0 + (rules.len() + 1) as f32 * ROW_H;
    let (outer, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    ui.painter()
        .rect(outer, 4, c::MAIN, stroke(1.0, c::LINE), StrokeKind::Inside);
    let x_var = outer.min.x + CHECK_W;
    let x_arrow = x_var + var_w;
    let x_from = x_arrow + ARROW_W;
    let x_path = x_from + FROM_W;
    let line = stroke(1.0, c::LINE);

    let header = Rect::from_min_size(outer.min, vec2(width, 30.0));
    ui.painter().rect_filled(header.shrink(1.0), 3, c::PANEL);
    for (x, title) in [(x_var, "Variable"), (x_from, "From"), (x_path, "Path or header name")] {
        ui.painter().text(
            pos2(x + 10.0, header.center().y),
            Align2::LEFT_CENTER,
            title,
            font::sans(font::SMALL),
            c::DIM,
        );
    }
    let mut y = outer.min.y + 30.0;
    let mut remove = None;
    for (i, rule) in rules.iter_mut().enumerate() {
        ui.painter().hline(outer.x_range(), y, line);
        for x in [x_var, x_from, x_path] {
            ui.painter().vline(x, y..=y + ROW_H, line);
        }
        let mid = y + ROW_H / 2.0;
        let row = Rect::from_min_size(pos2(outer.min.x, y), vec2(width, ROW_H));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_center_size(
            pos2(outer.min.x + CHECK_W / 2.0, mid),
            vec2(14.0, 14.0),
        )));
        changed |= checkbox(&mut child, &mut rule.enabled).changed();
        let bad = !rule.variable.trim().is_empty() && !valid_variable(&rule.variable);
        let color = match (rule.enabled, bad) {
            (_, true) => c::ERR,
            (true, _) => c::ACCENT,
            (false, _) => c::DIM,
        };
        changed |= table_cell(
            ui,
            id.with(("v", i)),
            &mut rule.variable,
            Rect::from_min_size(pos2(x_var, y), vec2(var_w, ROW_H)),
            color,
            "token",
        );
        ui.painter().text(
            pos2(x_arrow + ARROW_W / 2.0, mid),
            Align2::CENTER_CENTER,
            "←",
            font::sans(13.0),
            c::DIM,
        );
        // Body ⇄ Header: one click switches.
        let chip_rect = Rect::from_center_size(pos2(x_from + FROM_W / 2.0, mid), vec2(FROM_W - 16.0, 20.0));
        let chip = ui
            .interact(chip_rect, id.with(("f", i)), Sense::click())
            .on_hover_text("Switch between a body path and a header")
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        ui.painter()
            .rect_filled(chip_rect, 3, if chip.hovered() { c::LINE_STRONG } else { c::LINE });
        ui.painter().text(
            chip_rect.center(),
            Align2::CENTER_CENTER,
            rule.from.label(),
            font::sans(11.0),
            c::SOFT,
        );
        if chip.clicked() {
            rule.from = match rule.from {
                SaveFrom::Body => SaveFrom::Header,
                SaveFrom::Header => SaveFrom::Body,
            };
            changed = true;
        }
        let hint = match rule.from {
            SaveFrom::Body => "data.access_token",
            SaveFrom::Header => "X-Session-Token",
        };
        let text_color = if rule.enabled { c::TEXT } else { c::DIM };
        changed |= table_cell(
            ui,
            id.with(("p", i)),
            &mut rule.path,
            Rect::from_min_size(pos2(x_path, y), vec2(path_w, ROW_H)),
            text_color,
            hint,
        );
        if ui.rect_contains_pointer(row) {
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
        rules.remove(i);
        changed = true;
    }
    ui.painter().hline(outer.x_range(), y, line);
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_size(
        pos2(outer.min.x + 12.0, y + 8.0),
        vec2(200.0, 18.0),
    )));
    if small_link(&mut child, "+ Add", c::SOFT).clicked() {
        rules.push(EnvSave::new("", ""));
        changed = true;
    }

    ui.add_space(10.0);
    match envs.active_env() {
        Some(env) => muted(
            ui,
            format!(
                "Values go to the active environment ({}). A failed response keeps the old value.",
                env.name
            ),
        ),
        None => {
            let r = muted(ui, "No environment is active: choose one to save values into.");
            if small_link(ui, "Open Env", c::ACCENT).clicked() {
                out.push(Action::Section(crate::state::Section::Env));
            }
            r
        }
    };
    muted(
        ui,
        "Only these rules are shared through Git; the values stay on this computer. Variables marked secret go to the keychain.",
    );
    muted(
        ui,
        "Tip: right-click a line of a JSON response and choose \"Capture to variable…\".",
    );
    changed
}
