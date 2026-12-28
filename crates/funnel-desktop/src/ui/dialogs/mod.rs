//! Dialogs and overlays. Every one has a × at the top right (rule 7).

mod command;
mod env_files;
mod git_connect;
mod git_flow;
pub mod import;
mod metadata_presets;
pub mod palette;
mod save_variable;
pub mod toasts;
mod workspace;

use crate::actions::Action;
use crate::controller::Controller;
use crate::state::{AppState, Dialog};
use crate::ui::kit::{danger_button, link, muted, secondary_button};
use crate::ui::theme::{c, font, stroke, tint};
use egui::{Frame, Margin, RichText, Ui};

/// Modal shell: panel fill, radius 8, scrim, title + ×. Returns true when
/// the user asked to close (×, Esc or a click outside).
pub fn modal(
    ctx: &egui::Context,
    id: &str,
    width: f32,
    title: &str,
    subtitle: Option<&str>,
    body: impl FnOnce(&mut Ui),
) -> bool {
    let mut close = false;
    let resp = egui::Modal::new(egui::Id::new(id))
        .backdrop_color(egui::Color32::from_black_alpha(140))
        .frame(
            Frame::new()
                .fill(c::PANEL)
                .stroke(stroke(1.0, c::LINE))
                .corner_radius(8)
                .shadow(ctx.style().visuals.window_shadow),
        )
        .show(ctx, |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 0.0;
            Frame::new()
                .inner_margin(Margin {
                    left: 20,
                    right: 16,
                    top: 18,
                    bottom: 14,
                })
                .show(ui, |ui| {
                    ui.set_width(width - 36.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(title).font(font::strong(15.0)).color(c::TEXT));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                            if link(ui, "×", c::MUTED).clicked() {
                                close = true;
                            }
                        });
                    });
                    if let Some(s) = subtitle {
                        ui.add_space(4.0);
                        ui.add(egui::Label::new(RichText::new(s).font(font::sans(12.5)).color(c::MUTED)).wrap());
                    }
                });
            body(ui);
        });
    close || resp.should_close()
}

pub fn footer(ui: &mut Ui, left: impl FnOnce(&mut Ui), right: impl FnOnce(&mut Ui)) {
    crate::ui::kit::hline(ui);
    Frame::new().inner_margin(Margin::symmetric(20, 12)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            left(ui);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), right);
        });
    });
}

pub fn show(ctx: &egui::Context, state: &mut AppState, controller: &mut Controller, out: &mut Vec<Action>) {
    let mut close = false;
    match &mut state.dialog {
        None => {}
        Some(Dialog::SwitchWorkspace(d)) => {
            close = workspace::show(ctx, d, out);
        }
        Some(Dialog::GitConnect(d)) => {
            close = git_connect::show(ctx, d, &state.git, out);
        }
        Some(Dialog::SignIn(d)) => {
            close = git_flow::sign_in(ctx, d, out);
            if close {
                out.push(Action::CloseDialog);
                close = false;
            }
        }
        Some(Dialog::AccountConfirm { key, remove }) => {
            let account = state.git.accounts.iter().find(|a| a.key() == *key);
            close = git_flow::account_confirm(ctx, account, *remove, out);
        }
        Some(Dialog::GitDiscard(key)) => {
            close = git_flow::discard(ctx, &state.git, key, out);
        }
        Some(Dialog::PushSignIn) => {
            close = git_flow::push_sign_in(ctx, &state.git, out);
        }
        Some(Dialog::GitNewBranch(d)) => {
            close = git_flow::new_branch(ctx, d, &state.git, out);
        }
        Some(Dialog::GitSwitch(d)) => {
            close = git_flow::switch(ctx, d, &state.git, out);
        }
        Some(Dialog::SwitchRepo(path)) => {
            let path = path.clone();
            close = git_flow::switch_repo(ctx, &path, &state.git, out);
        }
        Some(Dialog::CloseExample(tab)) => {
            let tab = *tab;
            let name = state
                .tabs
                .iter()
                .find(|t| t.id == tab)
                .map(|t| t.draft.name.clone())
                .unwrap_or_default();
            close = modal(
                ctx,
                "close_example",
                420.0,
                &format!("Save changes to \"{name}\"?"),
                Some("The example has edits that aren't saved yet."),
                |ui| {
                    let (mut cancel, mut save) = (false, None);
                    footer(
                        ui,
                        |ui| cancel = secondary_button(ui, "Cancel").clicked(),
                        |ui| {
                            if crate::ui::kit::primary_button(ui, "Save").clicked() {
                                save = Some(true);
                            }
                            if secondary_button(ui, "Discard").clicked() {
                                save = Some(false);
                            }
                        },
                    );
                    if cancel {
                        out.push(Action::CloseDialog);
                    }
                    if let Some(save) = save {
                        out.push(Action::CloseExampleTab { tab, save });
                    }
                },
            );
        }
        Some(Dialog::Disconnect) => {
            let name = state
                .workspace
                .path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "this folder".into());
            close = git_flow::disconnect(ctx, &state.git, &name, out);
        }
        Some(Dialog::FillEnv(_)) => {
            let users: std::collections::HashMap<String, usize> = state
                .envs
                .variables
                .iter()
                .map(|v| (v.name.clone(), crate::controller::variable_users(state, &v.name).len()))
                .collect();
            if let Some(Dialog::FillEnv(d)) = &mut state.dialog {
                let count = |name: &str| users.get(name).copied().unwrap_or(0);
                close = git_flow::fill_env(ctx, d, &state.envs, &count, out);
            }
        }
        Some(Dialog::Import(_)) => {
            close = import::show(ctx, state, controller, out);
        }
        Some(Dialog::Delete(d)) => {
            let (title, body, impact, not_affected, confirm) = (
                d.title.clone(),
                d.body.clone(),
                d.impact.clone(),
                d.not_affected.clone(),
                d.confirm.clone(),
            );
            close = modal(ctx, "delete", 460.0, &title, Some(&body), |ui| {
                Frame::new()
                    .inner_margin(Margin {
                        left: 20,
                        right: 20,
                        top: 0,
                        bottom: 14,
                    })
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 8.0;
                        if !impact.is_empty() {
                            Frame::new()
                                .fill(tint(c::ACCENT, 14))
                                .stroke(stroke(1.0, tint(c::ACCENT, 90)))
                                .corner_radius(4)
                                .inner_margin(Margin::same(12))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    for line in &impact {
                                        ui.label(RichText::new(line).font(font::sans(12.0)).color(c::TEXT));
                                    }
                                });
                        }
                        muted(ui, &not_affected);
                    });
                footer(
                    ui,
                    |_| {},
                    |ui| {
                        if danger_button(ui, &confirm).clicked() {
                            out.push(Action::ConfirmDelete);
                        }
                        if secondary_button(ui, "Cancel").clicked() {
                            out.push(Action::CloseDialog);
                        }
                    },
                );
            });
        }
        Some(Dialog::ConfirmProduction { tab, method, env }) => {
            let (tab, method, env) = (*tab, method.clone(), env.clone());
            close = modal(
                ctx,
                "prod",
                440.0,
                &format!("Send {method} to {env}?"),
                Some(&format!(
                    "{env} is protected. This request changes data on the real server."
                )),
                |ui| {
                    ui.add_space(6.0);
                    footer(
                        ui,
                        |_| {},
                        |ui| {
                            if danger_button(ui, "Send anyway").clicked() {
                                out.push(Action::ConfirmedSend(tab));
                            }
                            if secondary_button(ui, "Cancel").clicked() {
                                out.push(Action::CloseDialog);
                            }
                        },
                    );
                },
            );
        }
        Some(Dialog::ApproveScripts { scripts, .. }) => {
            let subtitle = "This request brings Go code that wasn't written on this computer, for example from Git. \
                            It runs with your rights: it can read your files and use the network. Read it before you allow it.";
            close = modal(
                ctx,
                "approve_scripts",
                620.0,
                "Run this request's scripts?",
                Some(subtitle),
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
                            ui.spacing_mut().item_spacing.y = 8.0;
                            for (stage, code) in scripts.iter() {
                                let lines = crate::ui::kit::plural(code.lines().count(), "line");
                                crate::ui::kit::caption(ui, &format!("{} script · {lines}", stage.label()));
                                Frame::new()
                                    .fill(c::MAIN)
                                    .stroke(stroke(1.0, c::LINE))
                                    .corner_radius(4)
                                    .inner_margin(Margin::same(10))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.set_height((code.lines().count() as f32 * 22.0).clamp(22.0, 220.0));
                                        crate::ui::kit::code_view(
                                            ui,
                                            ("approve", stage),
                                            code,
                                            crate::ui::kit::Lang::Go,
                                        );
                                    });
                            }
                        });
                    footer(
                        ui,
                        |_| {},
                        |ui| {
                            if danger_button(ui, "Allow and send").clicked() {
                                out.push(Action::ApproveScripts);
                            }
                            if secondary_button(ui, "Cancel").clicked() {
                                out.push(Action::CloseDialog);
                            }
                        },
                    );
                },
            );
        }
        Some(Dialog::Rename(r)) => {
            let mut submit = false;
            close = modal(ctx, "rename", 400.0, "Rename", None, |ui| {
                Frame::new()
                    .inner_margin(Margin {
                        left: 20,
                        right: 20,
                        top: 0,
                        bottom: 14,
                    })
                    .show(ui, |ui| {
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut r.name)
                                .font(font::sans(13.0))
                                .desired_width(ui.available_width())
                                .margin(Margin::symmetric(10, 7)),
                        );
                        if !resp.has_focus() && !resp.lost_focus() {
                            resp.request_focus();
                        }
                        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            submit = true;
                        }
                    });
                footer(
                    ui,
                    |_| {},
                    |ui| {
                        let ready = !r.name.trim().is_empty();
                        if crate::ui::kit::primary_button_enabled(ui, "Rename", ready).clicked() && ready {
                            submit = true;
                        }
                        if secondary_button(ui, "Cancel").clicked() {
                            out.push(Action::CloseDialog);
                        }
                    },
                );
            });
            if submit {
                out.push(Action::ConfirmRename);
            }
        }
        Some(Dialog::ExportEnv(d)) => {
            close = env_files::export(ctx, d, &state.envs, out);
        }
        Some(Dialog::Unlock(d)) => {
            close = env_files::unlock(ctx, d, out);
        }
        Some(Dialog::SaveVariable(d)) => {
            close = save_variable::show(ctx, d, &state.tabs, &state.envs, out);
        }
        Some(Dialog::Command(d)) => {
            close = command::show(ctx, d, out);
        }
        Some(Dialog::MetadataPresets(d)) => {
            close = metadata_presets::show(ctx, d, out);
        }
        Some(Dialog::Palette(_)) => {
            close = palette::show(ctx, state, out);
        }
        Some(Dialog::Shortcuts) => {
            close = modal(ctx, "shortcuts", 420.0, "Keyboard shortcuts", None, |ui| {
                Frame::new()
                    .inner_margin(Margin {
                        left: 20,
                        right: 20,
                        top: 0,
                        bottom: 18,
                    })
                    .show(ui, |ui| {
                        egui::Grid::new("sc")
                            .num_columns(2)
                            .spacing([32.0, 9.0])
                            .show(ui, |ui| {
                                for (keys, label) in crate::ui::views::settings::shortcut_rows() {
                                    ui.label(RichText::new(keys).font(font::mono(12.0)).color(c::ACCENT));
                                    ui.label(RichText::new(label).font(font::sans(12.5)).color(c::TEXT));
                                    ui.end_row();
                                }
                            });
                    });
            });
        }
    }
    if close {
        state.dialog = None;
    }
}
