//! The New environment dialog (B2): name with quick chips, an optional server
//! address saved as `{{host}}`, colour, protection and "use right away".

use super::{footer, modal};
use crate::actions::Action;
use crate::state::{AppState, Dialog};
use crate::ui::kit::{checkbox, input, primary_button, secondary_button};
use crate::ui::theme::{c, env_color, font, stroke};
use egui::{vec2, Frame, Margin, RichText, Sense};
use funnel_domain::environment::ENV_COLORS;

/// Returns true when the dialog should close.
pub fn show(ctx: &egui::Context, state: &mut AppState, out: &mut Vec<Action>) -> bool {
    // Checked live, so the message shows while typing a taken name.
    let problem = match &state.dialog {
        Some(Dialog::NewEnvironment(d)) if !d.name.trim().is_empty() => {
            crate::controller::environment_name_problem(state, &d.name)
        }
        _ => None,
    };
    let Some(Dialog::NewEnvironment(d)) = &mut state.dialog else {
        return true;
    };
    let mut submit = false;
    let close = modal(
        ctx,
        "new_environment",
        500.0,
        "New environment",
        Some("Existing variables come along, with empty values."),
        |ui| {
            Frame::new()
                .inner_margin(Margin {
                    left: 20,
                    right: 20,
                    top: 6,
                    bottom: 14,
                })
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 6.0;
                    label(ui, "Name", None);
                    let r = input(ui, &mut d.name, ui.available_width(), false, "Testing");
                    if !r.has_focus() && !r.lost_focus() && d.name.is_empty() {
                        r.request_focus();
                    }
                    if r.changed() {
                        d.error = None;
                    }
                    submit |= r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        for chip in ["Dev", "UAT", "Prod", "SIT"] {
                            if ui.selectable_label(d.name == chip, chip).clicked() {
                                d.name = chip.into();
                                d.error = None;
                            }
                        }
                    });
                    if let Some(e) = d.error.as_ref().or(problem.as_ref()) {
                        ui.label(RichText::new(e).font(font::sans(12.0)).color(c::ERR));
                    }
                    ui.add_space(8.0);
                    label(ui, "Server address", Some("(optional)"));
                    let r = input(ui, &mut d.host, ui.available_width(), true, "briva-uat:50051");
                    submit |= r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        note(ui, "Saved as the variable ");
                        ui.label(RichText::new("{{host}}").font(font::mono(12.0)).color(c::ACCENT));
                        note(ui, ". You can change it later.");
                    });
                    ui.add_space(8.0);
                    label(ui, "Color", None);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        for name in ENV_COLORS {
                            let (r, resp) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
                            let resp = resp.on_hover_text(name).on_hover_cursor(egui::CursorIcon::PointingHand);
                            ui.painter().circle_filled(r.center(), 10.0, env_color(name));
                            if d.color == name {
                                ui.painter().circle_stroke(r.center(), 12.0, stroke(2.0, c::TEXT));
                            }
                            if resp.clicked() {
                                d.color = name.into();
                            }
                        }
                    });
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        checkbox(ui, &mut d.protected);
                        ui.label(RichText::new("Protected").font(font::strong(12.5)).color(c::TEXT));
                    });
                    ui.horizontal(|ui| {
                        ui.add_space(22.0);
                        note(ui, "Ask before POST, PUT or DELETE. For Prod.");
                    });
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        checkbox(ui, &mut d.use_now);
                        ui.label(
                            RichText::new("Use this environment right away")
                                .font(font::sans(12.5))
                                .color(c::TEXT),
                        );
                    });
                });
            footer(
                ui,
                |_| {},
                |ui| {
                    if primary_button(ui, "Create environment").clicked() {
                        submit = true;
                    }
                    if secondary_button(ui, "Cancel").clicked() {
                        out.push(Action::CloseDialog);
                    }
                },
            );
        },
    );
    if submit {
        out.push(Action::CreateEnvironment);
    }
    close
}

fn label(ui: &mut egui::Ui, text: &str, extra: Option<&str>) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.label(RichText::new(text).font(font::strong(12.5)).color(c::TEXT));
        if let Some(e) = extra {
            ui.label(RichText::new(e).font(font::sans(12.0)).color(c::MUTED));
        }
    });
}

fn note(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).font(font::sans(12.0)).color(c::MUTED));
}
