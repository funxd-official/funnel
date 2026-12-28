//! `</> cURL` next to a request's address: the request as a command to paste
//! in a terminal, as Postman's code snippet.

use super::{footer, modal};
use crate::actions::Action;
use crate::state::CommandDialog;
use crate::ui::kit::{code_view, primary_button, secondary_button, Lang};
use crate::ui::theme::{c, font, stroke};
use egui::{vec2, Frame, Margin, RichText};

/// Returns true when the dialog should close.
pub fn show(ctx: &egui::Context, d: &CommandDialog, out: &mut Vec<Action>) -> bool {
    let title = format!("Request as {}", d.tool);
    modal(ctx, "command", 720.0, &title, None, |ui| {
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
                Frame::new()
                    .fill(c::MAIN)
                    .stroke(stroke(1.0, c::LINE))
                    .corner_radius(4)
                    .inner_margin(Margin::symmetric(12, 10))
                    .show(ui, |ui| {
                        let size = vec2(ui.available_width(), 320.0);
                        ui.allocate_ui(size, |ui| {
                            ui.set_min_size(size);
                            code_view(ui, "command", &d.command, Lang::Plain);
                        });
                    });
                for note in &d.notes {
                    ui.label(RichText::new(note).font(font::sans(font::SMALL)).color(c::MUTED));
                }
            });
        footer(
            ui,
            |_| {},
            |ui| {
                let copy = primary_button(ui, "Copy");
                #[cfg(feature = "screenshot")]
                crate::debug::mark(ui.ctx(), "copy-command", copy.rect);
                if copy.clicked() {
                    out.push(Action::Copy(d.command.clone()));
                    out.push(Action::CloseDialog);
                }
                if secondary_button(ui, "Close").clicked() {
                    out.push(Action::CloseDialog);
                }
            },
        );
    })
}
