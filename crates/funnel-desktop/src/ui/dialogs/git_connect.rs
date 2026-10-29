//! Connect a Git repository (screen 21): the folder, an optional remote,
//! and what Funnel will do with them — before it does it.

use super::{footer, modal};
use crate::actions::Action;
use crate::state::GitConnectDialog;
use crate::ui::kit::{field_label, input, muted, primary_button_enabled, secondary_button};
use crate::ui::theme::{c, font, stroke, tint, CONTROL_H};
use egui::{vec2, Frame, Margin, RichText};

/// Returns true when the dialog should close.
pub fn show(ctx: &egui::Context, d: &mut GitConnectDialog, busy: bool, out: &mut Vec<Action>) -> bool {
    let url = d.url.trim().to_string();
    let clone = d.repo_branch.is_none() && d.folder_is_empty && !url.is_empty();
    let init = d.repo_branch.is_none() && !clone;
    modal(
        ctx,
        "git_connect",
        560.0,
        "Connect a Git repository",
        Some("Your collections are saved as plain files. Git lets your team pull, review and push them."),
        |ui| {
            crate::ui::kit::hline(ui);
            Frame::new()
                .inner_margin(Margin {
                    left: 20,
                    right: 20,
                    top: 14,
                    bottom: 16,
                })
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 6.0;

                    field_label(ui, "1 · Folder");
                    ui.horizontal(|ui| {
                        let choose_w = 86.0;
                        let w = ui.available_width() - choose_w - ui.spacing().item_spacing.x;
                        let (rect, _) = ui.allocate_exact_size(vec2(w, CONTROL_H), egui::Sense::hover());
                        ui.painter()
                            .rect(rect, 3, c::INPUT, stroke(1.0, c::LINE), egui::StrokeKind::Inside);
                        let path = d.folder.display().to_string();
                        let g = crate::ui::kit::elided(ui, &path, font::mono(12.0), c::TEXT, w - 20.0);
                        let resp = ui.interact(rect, ui.id().with("folder"), egui::Sense::hover());
                        if g.elided {
                            resp.on_hover_text(&path);
                        }
                        ui.painter()
                            .galley(rect.left_center() + vec2(10.0, -g.size().y / 2.0), g, c::TEXT);
                        if secondary_button(ui, "Choose…").clicked() {
                            out.push(Action::GitChooseConnectFolder);
                        }
                    });
                    let (text, color) = match &d.repo_branch {
                        Some(b) => (format!("✓ Already a Git repository · branch {b}"), c::OK),
                        None if clone => (
                            "No collections here yet — Funnel will get the repository into this folder.".into(),
                            c::MUTED,
                        ),
                        None => ("Not a Git repository yet — Funnel will run git init.".into(), c::MUTED),
                    };
                    ui.label(RichText::new(text).font(font::sans(11.5)).color(color));

                    ui.add_space(8.0);
                    field_label(ui, "2 · Remote (optional)");
                    ui.horizontal(|ui| {
                        let branch_w = if init { 130.0 } else { 0.0 };
                        let w = ui.available_width() - branch_w - if init { ui.spacing().item_spacing.x } else { 0.0 };
                        input(
                            ui,
                            &mut d.url,
                            w,
                            true,
                            "git@github.com:team/api.git  or  https://github.com/team/api.git",
                        );
                        if init {
                            input(ui, &mut d.branch, branch_w, true, "main").on_hover_text("Name of the first branch");
                        }
                    });
                    let help = match (&d.current_url, url.is_empty()) {
                        (Some(cur), true) => format!("Remote now: {cur}. Leave it as it is, or paste a new URL."),
                        (Some(cur), false) if *cur != url => format!("Replaces the current remote ({cur})."),
                        (_, true) => "Paste the URL from GitHub, GitLab or Bitbucket, or leave it empty to start on \
                                      this computer and add one later."
                            .into(),
                        _ => "Push and pull go to this repository.".into(),
                    };
                    ui.add(egui::Label::new(RichText::new(help).font(font::sans(11.5)).color(c::DIM)).wrap());

                    ui.add_space(8.0);
                    Frame::new()
                        .fill(tint(c::OK, 18))
                        .stroke(stroke(1.0, tint(c::OK, 90)))
                        .corner_radius(4)
                        .inner_margin(Margin::symmetric(12, 10))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing.x = 0.0;
                                ui.label(
                                    RichText::new("✓ Secrets stay local. ")
                                        .font(font::sans(12.0))
                                        .color(c::OK),
                                );
                                ui.label(
                                    RichText::new(format!(
                                        "Environment values and secrets are kept on this computer (secrets in \
                                         {}). Only collections, tests and environment names go to Git.",
                                        crate::platform::secret_store_short()
                                    ))
                                    .font(font::sans(12.0))
                                    .color(c::SOFT),
                                );
                            });
                        });
                });
            footer(
                ui,
                |ui| {
                    muted(
                        ui,
                        "Sign-in uses this computer's Git setup (SSH key or credential manager).",
                    );
                },
                |ui| {
                    let label = match () {
                        _ if busy => "Connecting…",
                        _ if clone => "Clone",
                        _ if init => "Connect",
                        _ if !url.is_empty() && d.current_url.as_deref() != Some(url.as_str()) => "Save remote",
                        _ => "Done",
                    };
                    if primary_button_enabled(ui, label, !busy).clicked() {
                        out.push(Action::ConfirmGitConnect);
                    }
                    if secondary_button(ui, "Cancel").clicked() {
                        out.push(Action::CloseDialog);
                    }
                },
            );
        },
    )
}
