//! Export an environment (format, secrets, an optional password, a preview
//! of the file) and unlock a file whose values have a password.

use super::{footer, modal};
use crate::actions::Action;
use crate::state::{ExportEnvDialog, UnlockDialog};
use crate::ui::kit::{checkbox, muted, primary_button_enabled, secondary_button, segmented};
use crate::ui::theme::{c, font, stroke, tint};
use egui::{Frame, Margin, RichText, Ui};
use funnel_domain::environment::ExportFormat;
use funnel_domain::EnvironmentSet;

const PAD: i8 = 20;

fn body(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    Frame::new()
        .inner_margin(Margin {
            left: PAD,
            right: PAD,
            top: 0,
            bottom: 14,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            add(ui);
        });
}

fn password_field(ui: &mut Ui, text: &mut String, width: f32, hint: &str) -> egui::Response {
    ui.add(
        egui::TextEdit::singleline(text)
            .password(true)
            .font(font::mono(font::BODY))
            .desired_width(width)
            .margin(Margin::symmetric(10, 6))
            .hint_text(RichText::new(hint).color(c::DIM)),
    )
}

/// Returns true when the dialog should close.
pub fn export(ctx: &egui::Context, d: &mut ExportEnvDialog, envs: &EnvironmentSet, out: &mut Vec<Action>) -> bool {
    let name = envs.get(d.env).map(|e| e.name.clone()).unwrap_or_default();
    let values = envs.export_values(d.env, true);
    let secrets: Vec<&str> = values.iter().filter(|v| v.2).map(|v| v.0.as_str()).collect();
    let mut submit = false;
    let close = modal(ctx, "export_env", 520.0, &format!("Export \"{name}\""), None, |ui| {
        body(ui, |ui| {
            // Format
            ui.horizontal(|ui| {
                ui.add_sized(
                    [96.0, 28.0],
                    egui::Label::new(RichText::new("Format").font(font::sans(13.0)).color(c::SOFT)),
                );
                segmented(
                    ui,
                    &mut d.format,
                    &[(ExportFormat::DotEnv, ".env"), (ExportFormat::Postman, "Postman")],
                );
            });
            ui.horizontal(|ui| {
                ui.add_space(104.0);
                muted(
                    ui,
                    match d.format {
                        ExportFormat::DotEnv => "For scripts, Docker and other tools.",
                        ExportFormat::Postman => "Opens in Postman (Import › Environment).",
                    },
                );
            });
            ui.add_space(6.0);

            // Secrets
            if !secrets.is_empty() {
                ui.horizontal(|ui| {
                    checkbox(ui, &mut d.with_secrets);
                    ui.label(
                        RichText::new("Include secret values")
                            .font(font::sans(13.0))
                            .color(c::TEXT),
                    );
                });
                let list = secrets.join(", ");
                let (text, color) = if d.with_secrets {
                    (
                        format!(
                            "⚠ The file will contain {}: {list}. Share it carefully.",
                            crate::ui::kit::plural(secrets.len(), "secret")
                        ),
                        c::ACCENT,
                    )
                } else {
                    (
                        format!("Left empty in the file: {list}. Whoever imports it fills them in."),
                        c::DIM,
                    )
                };
                ui.horizontal(|ui| {
                    ui.add_space(22.0);
                    ui.add(egui::Label::new(RichText::new(text).font(font::sans(font::SMALL)).color(color)).wrap());
                });
                ui.add_space(6.0);
            }

            // Password
            let postman = d.format == ExportFormat::Postman;
            ui.horizontal(|ui| {
                ui.add_enabled_ui(!postman, |ui| {
                    checkbox(ui, &mut d.protect);
                });
                let color = if postman { c::DIM } else { c::TEXT };
                ui.label(
                    RichText::new("Protect with a password")
                        .font(font::sans(13.0))
                        .color(color),
                );
            });
            if postman {
                ui.horizontal(|ui| {
                    ui.add_space(22.0);
                    muted(
                        ui,
                        "Postman can’t open protected values. Choose .env to use a password.",
                    );
                });
            } else if d.protect {
                ui.horizontal(|ui| {
                    ui.add_space(22.0);
                    let w = (ui.available_width() - 8.0) / 2.0;
                    password_field(ui, &mut d.password, w, "Password");
                    if password_field(ui, &mut d.repeat, w, "Repeat password").lost_focus()
                        && ui.input(|i| i.key_pressed(egui::Key::Enter))
                    {
                        submit = true;
                    }
                });
                ui.horizontal(|ui| {
                    ui.add_space(22.0);
                    match d.problem() {
                        Some(p) if !d.password.is_empty() => {
                            ui.label(RichText::new(p).font(font::sans(font::SMALL)).color(c::ERR));
                        }
                        _ => {
                            muted(
                                ui,
                                "You’ll need it to import the file. It can’t be recovered if forgotten.",
                            );
                        }
                    }
                });
            }
            ui.add_space(8.0);

            // Preview
            ui.label(RichText::new("Preview").font(font::sans(11.0)).color(c::DIM));
            Frame::new()
                .fill(c::CHROME)
                .stroke(stroke(1.0, c::LINE))
                .corner_radius(4)
                .inner_margin(Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    for line in preview(d, envs) {
                        ui.label(RichText::new(line).font(font::mono(11.5)).color(c::SOFT));
                    }
                });
        });
        footer(
            ui,
            |ui| {
                muted(ui, crate::ui::kit::plural(values.len(), "variable"));
            },
            |ui| {
                let ready = d.problem().is_none();
                if primary_button_enabled(ui, "Export…", ready).clicked() && ready {
                    submit = true;
                }
                if secondary_button(ui, "Cancel").clicked() {
                    out.push(Action::CloseDialog);
                }
            },
        );
    });
    if submit && d.problem().is_none() {
        out.push(Action::ConfirmExportEnv);
    }
    close
}

/// The first lines of the file, secrets masked, locked values shown as
/// `ENC[…]` (nothing is encrypted until Export).
fn preview(d: &ExportEnvDialog, envs: &EnvironmentSet) -> Vec<String> {
    const LINES: usize = 7;
    let values = envs.export_values(d.env, d.with_secrets);
    let shown = |value: &str, secret: bool| {
        if value.is_empty() {
            String::new()
        } else if d.locks() {
            "ENC[v1:…]".to_string()
        } else if secret {
            "••••••••".to_string()
        } else if value.chars().count() > 48 {
            format!("{}…", value.chars().take(48).collect::<String>())
        } else {
            value.to_string()
        }
    };
    let mut lines: Vec<String> = match d.format {
        ExportFormat::DotEnv => values.iter().map(|(k, v, s)| format!("{k}={}", shown(v, *s))).collect(),
        ExportFormat::Postman => values
            .iter()
            .map(|(k, v, s)| {
                let kind = if *s { "secret" } else { "default" };
                format!(
                    "{{ \"key\": \"{k}\", \"value\": \"{}\", \"type\": \"{kind}\" }}",
                    shown(v, *s)
                )
            })
            .collect(),
    };
    if lines.is_empty() {
        return vec!["(no variables yet)".into()];
    }
    if lines.len() > LINES {
        let more = lines.len() - LINES;
        lines.truncate(LINES);
        lines.push(format!("… {more} more"));
    }
    lines
}

/// Returns true when the dialog should close.
pub fn unlock(ctx: &egui::Context, d: &mut UnlockDialog, out: &mut Vec<Action>) -> bool {
    let mut submit = false;
    let close = modal(
        ctx,
        "unlock",
        440.0,
        "This file is protected",
        Some(&format!("Enter the password used when {} was exported.", d.file)),
        |ui| {
            body(ui, |ui| {
                let resp = password_field(ui, &mut d.password, ui.available_width(), "Password");
                if !resp.has_focus() && !resp.lost_focus() {
                    resp.request_focus();
                }
                if resp.changed() {
                    d.error = None;
                }
                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    submit = true;
                }
                if let Some(e) = &d.error {
                    Frame::new()
                        .fill(tint(c::ERR, 18))
                        .corner_radius(4)
                        .inner_margin(Margin::symmetric(10, 6))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(RichText::new(e).font(font::sans(12.0)).color(c::ERR));
                        });
                }
            });
            footer(
                ui,
                |_| {},
                |ui| {
                    let ready = !d.password.is_empty();
                    if primary_button_enabled(ui, "Unlock", ready).clicked() && ready {
                        submit = true;
                    }
                    if secondary_button(ui, "Cancel").clicked() {
                        out.push(Action::CloseDialog);
                    }
                },
            );
        },
    );
    if submit && !d.password.is_empty() {
        out.push(Action::UnlockFile);
    }
    close
}
