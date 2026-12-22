//! Right-click › Capture to variable… on a line of a JSON response: name the
//! variable, optionally keep it updated on every send.

use super::{footer, modal};
use crate::actions::Action;
use crate::state::{RunState, SaveVariableDialog, Tab};
use crate::ui::kit::{checkbox, input, muted, primary_button_enabled, secondary_button};
use crate::ui::theme::{c, font};
use egui::{Frame, Margin, RichText};
use funnel_domain::env_save::{valid_variable, value_of, SaveFrom};
use funnel_domain::EnvironmentSet;

/// Returns true when the dialog should close.
pub fn show(
    ctx: &egui::Context,
    d: &mut SaveVariableDialog,
    tabs: &[Tab],
    envs: &EnvironmentSet,
    out: &mut Vec<Action>,
) -> bool {
    let value = tabs.iter().find(|t| t.id == d.tab).and_then(|t| match &t.view.run {
        RunState::Done(r) => value_of(SaveFrom::Body, &d.path, r),
        _ => None,
    });
    let env = envs.active_env().map(|e| e.name.clone());
    let subtitle = match &env {
        Some(name) => format!("Into the active environment, {name}."),
        None => "No environment is active: choose one in Env first.".into(),
    };
    let mut submit = false;
    let close = modal(
        ctx,
        "save_variable",
        460.0,
        "Capture to variable",
        Some(&subtitle),
        |ui| {
            Frame::new()
                .inner_margin(Margin {
                    left: 20,
                    right: 20,
                    top: 0,
                    bottom: 14,
                })
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 6.0;
                    ui.label(RichText::new("Variable").font(font::sans(12.0)).color(c::SOFT));
                    let resp = input(ui, &mut d.name, ui.available_width(), true, "token");
                    if !resp.has_focus() && !resp.lost_focus() && d.name.is_empty() {
                        resp.request_focus();
                    }
                    if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        submit = true;
                    }
                    if !d.name.trim().is_empty() && !valid_variable(&d.name) {
                        ui.label(
                            RichText::new("Use letters, digits, _ , - or . only.")
                                .font(font::sans(font::SMALL))
                                .color(c::ERR),
                        );
                    }
                    ui.add_space(4.0);
                    ui.label(RichText::new("From").font(font::sans(12.0)).color(c::SOFT));
                    let preview = match &value {
                        Some(v) => {
                            let short: String = v.chars().take(48).collect();
                            let more = if v.chars().count() > 48 { "…" } else { "" };
                            format!("body {}  =  {short}{more}", d.path)
                        }
                        None => format!("body {}  (not in the current response)", d.path),
                    };
                    ui.add(egui::Label::new(RichText::new(preview).font(font::mono(12.0)).color(c::MUTED)).truncate());
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        checkbox(ui, &mut d.every_send);
                        ui.label(
                            RichText::new("Update it on every send")
                                .font(font::sans(13.0))
                                .color(c::TEXT),
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.add_space(22.0);
                        muted(ui, "Adds a rule to this request's Capture tab.");
                    });
                });
            footer(
                ui,
                |_| {},
                |ui| {
                    let ready = valid_variable(&d.name) && value.is_some() && env.is_some();
                    if primary_button_enabled(ui, "Save", ready).clicked() && ready {
                        submit = true;
                    }
                    if secondary_button(ui, "Cancel").clicked() {
                        out.push(Action::CloseDialog);
                    }
                },
            );
        },
    );
    if submit && valid_variable(&d.name) && value.is_some() && env.is_some() {
        out.push(Action::ConfirmSaveVariable);
    }
    close
}
