//! Confirm switching the workspace folder: says what's there, and offers to
//! bring the current collections and tests along.

use super::{footer, modal};
use crate::actions::Action;
use crate::state::SwitchWorkspaceDialog;
use crate::ui::kit::{checkbox, muted, plural, primary_button, secondary_button};
use crate::ui::theme::{c, font, stroke, tint};
use egui::{Frame, Margin, RichText};

/// Returns true when the dialog should close.
pub fn show(ctx: &egui::Context, d: &mut SwitchWorkspaceDialog, out: &mut Vec<Action>) -> bool {
    let (collections, tests) = d.existing;
    let found = if (collections, tests) == (0, 0) {
        "The folder is empty.".to_string()
    } else {
        format!(
            "Funnel found {} and {} there.",
            plural(collections, "collection"),
            plural(tests, "test")
        )
    };
    modal(ctx, "switch_ws", 520.0, "Switch workspace?", Some(&found), |ui| {
        Frame::new()
            .inner_margin(Margin {
                left: 20,
                right: 20,
                top: 4,
                bottom: 14,
            })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 10.0;
                Frame::new()
                    .fill(c::CHROME)
                    .stroke(stroke(1.0, c::LINE))
                    .corner_radius(4)
                    .inner_margin(Margin::symmetric(12, 10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(
                            egui::Label::new(
                                RichText::new(d.path.display().to_string())
                                    .font(font::mono(12.0))
                                    .color(c::TEXT),
                            )
                            .wrap(),
                        );
                        match &d.git_branch {
                            Some(b) => {
                                ui.label(
                                    RichText::new(format!("Git repository · branch {b}"))
                                        .font(font::sans(11.5))
                                        .color(c::OK),
                                );
                            }
                            None => {
                                muted(ui, "Not a Git repository (you can still use it).");
                            }
                        }
                    });
                let (cur_c, cur_t) = d.current;
                if (cur_c, cur_t) != (0, 0) {
                    ui.horizontal(|ui| {
                        checkbox(ui, &mut d.copy);
                        ui.label(
                            RichText::new(format!(
                                "Copy my {} and {} into it",
                                plural(cur_c, "collection"),
                                plural(cur_t, "test")
                            ))
                            .font(font::sans(12.5))
                            .color(c::TEXT),
                        );
                    });
                    if d.copy && (collections, tests) != (0, 0) {
                        Frame::new()
                            .fill(tint(c::ACCENT, 14))
                            .stroke(stroke(1.0, tint(c::ACCENT, 90)))
                            .corner_radius(4)
                            .inner_margin(Margin::same(10))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                muted(
                                    ui,
                                    "Copied items sit next to what's already there; nothing is overwritten.",
                                );
                            });
                    }
                }
                muted(
                    ui,
                    "Environments, secrets, history and test reports stay on this computer. \
                     The current folder is left as it is.",
                );
            });
        footer(
            ui,
            |_| {},
            |ui| {
                if primary_button(ui, "Switch workspace").clicked() {
                    out.push(Action::ConfirmSwitchWorkspace);
                }
                if secondary_button(ui, "Cancel").clicked() {
                    out.push(Action::CloseDialog);
                }
            },
        );
    })
}
