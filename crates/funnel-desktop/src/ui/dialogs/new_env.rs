//! The New environment dialog (B2): name, colour, protection and "use right
//! away", with a live preview of the title-bar chip.

use super::{footer, modal};
use crate::actions::Action;
use crate::state::{AppState, Dialog, NewEnvironmentDialog};
use crate::ui::kit::{input, primary_button_enabled, secondary_button, toggle};
use crate::ui::theme::{c, env_color, font, stroke, tint, BORDER_45, FILL_8};
use egui::{vec2, Frame, Margin, RichText, Sense, StrokeKind, Ui};
use funnel_domain::environment::ENV_COLORS;

/// Returns true when the dialog should close.
pub fn show(ctx: &egui::Context, state: &mut AppState, out: &mut Vec<Action>) -> bool {
    // Checked live, so the message shows while typing a taken name.
    let problem = match &state.dialog {
        Some(Dialog::NewEnvironment(d)) => (!d.name.trim().is_empty())
            .then(|| crate::controller::environment_name_problem(state, &d.name))
            .flatten(),
        _ => None,
    };
    let Some(Dialog::NewEnvironment(d)) = &mut state.dialog else {
        return true;
    };
    let ready = !d.name.trim().is_empty() && problem.is_none();
    let mut submit = false;
    let close = modal(
        ctx,
        "new_environment",
        480.0,
        "New environment",
        Some("A set of values for one server, like Dev, UAT or Production. Existing variables come along, empty."),
        |ui| {
            Frame::new()
                .inner_margin(Margin {
                    left: 20,
                    right: 20,
                    top: 10,
                    bottom: 16,
                })
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 6.0;
                    preview(ui, d);
                    ui.add_space(10.0);

                    label(ui, "Name");
                    let r = input(
                        ui,
                        &mut d.name,
                        ui.available_width(),
                        false,
                        "e.g. Dev, UAT, Production",
                    );
                    if !r.has_focus() && !r.lost_focus() && d.name.is_empty() {
                        r.request_focus();
                    }
                    if r.changed() {
                        d.error = None;
                    }
                    submit |= r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if let Some(e) = d.error.as_ref().or(problem.as_ref()) {
                        ui.label(RichText::new(e).font(font::sans(12.0)).color(c::ERR));
                    } else if looks_like_production(&d.name) && !d.protected {
                        // A nudge, never switched on for them.
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            note(ui, "Production? Turning on protection below asks before changing data.");
                        });
                    }

                    ui.add_space(10.0);
                    label(ui, "Color");
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        for name in ENV_COLORS {
                            swatch(ui, &mut d.color, name);
                        }
                    });

                    ui.add_space(12.0);
                    option_card(
                        ui,
                        &mut d.protected,
                        "Protected",
                        "Ask before sending POST, PUT or DELETE. The chip turns red.",
                        c::ERR,
                    );
                    option_card(
                        ui,
                        &mut d.use_now,
                        "Use it right away",
                        "Requests switch to it as soon as it's created.",
                        c::ACCENT,
                    );
                });
            footer(
                ui,
                |ui| {
                    ui.label(RichText::new("↵ to create").font(font::sans(11.5)).color(c::DIM));
                },
                |ui| {
                    if primary_button_enabled(ui, "Create environment", ready).clicked() && ready {
                        submit = true;
                    }
                    if secondary_button(ui, "Cancel").clicked() {
                        out.push(Action::CloseDialog);
                    }
                },
            );
        },
    );
    if submit && ready {
        out.push(Action::CreateEnvironment);
    }
    close
}

/// The chip as it will look in the title bar: name, colour, red when protected.
fn preview(ui: &mut Ui, d: &NewEnvironmentDialog) {
    let name = d.name.trim();
    let (label, label_color) = if name.is_empty() {
        ("Your environment", c::DIM)
    } else {
        (name, c::TEXT)
    };
    let color = if d.protected { c::ERR } else { env_color(&d.color) };
    Frame::new()
        .fill(c::MAIN)
        .stroke(stroke(1.0, c::LINE))
        .corner_radius(6)
        .inner_margin(Margin::symmetric(14, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new("Environment").font(font::sans(12.0)).color(c::DIM));
                // Room for "protected · active" on the right.
                let room = ui.available_width() - 40.0 - 130.0;
                let g = crate::ui::kit::elided(ui, label, font::strong(12.5), label_color, room);
                let (rect, _) = ui.allocate_exact_size(vec2(g.size().x + 40.0, 26.0), Sense::hover());
                ui.painter().rect(
                    rect,
                    4,
                    tint(color, FILL_8),
                    stroke(1.0, tint(color, BORDER_45)),
                    StrokeKind::Inside,
                );
                ui.painter()
                    .circle_filled(rect.left_center() + vec2(14.0, 0.0), 3.5, color);
                let size = g.size();
                ui.painter()
                    .galley(rect.left_center() + vec2(26.0, -size.y / 2.0), g, label_color);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let what = match (d.protected, d.use_now) {
                        (true, true) => "protected · active",
                        (true, false) => "protected",
                        (false, true) => "active",
                        (false, false) => "",
                    };
                    ui.label(RichText::new(what).font(font::sans(11.5)).color(c::MUTED));
                });
            });
        });
}

/// A colour with its name, so the choice isn't colour alone.
fn swatch(ui: &mut Ui, chosen: &mut String, name: &str) {
    let selected = chosen == name;
    let title = format!("{}{}", name[..1].to_uppercase(), &name[1..]);
    let g = ui
        .painter()
        .layout_no_wrap(title, font::sans(12.0), if selected { c::TEXT } else { c::SOFT });
    let (rect, resp) = ui.allocate_exact_size(vec2(g.size().x + 38.0, 30.0), Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let color = env_color(name);
    let (fill, border) = if selected {
        (tint(color, 26), stroke(1.5, color))
    } else if resp.hovered() {
        (c::INPUT, stroke(1.0, c::LINE_STRONG))
    } else {
        (c::PANEL, stroke(1.0, c::LINE))
    };
    ui.painter().rect(rect, 15, fill, border, StrokeKind::Inside);
    ui.painter()
        .circle_filled(rect.left_center() + vec2(15.0, 0.0), 6.0, color);
    let size = g.size();
    ui.painter()
        .galley(rect.left_center() + vec2(27.0, -size.y / 2.0), g, c::TEXT);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, selected, name));
    if resp.clicked() {
        *chosen = name.into();
    }
}

/// A whole-row switch: title, a line on what it does, and the toggle; the
/// row takes its colour while on.
fn option_card(ui: &mut Ui, on: &mut bool, title: &str, detail: &str, accent: egui::Color32) {
    let (fill, border) = if *on {
        (tint(accent, 14), stroke(1.0, tint(accent, 110)))
    } else {
        (c::PANEL, stroke(1.0, c::LINE))
    };
    let resp = Frame::new()
        .fill(fill)
        .stroke(border)
        .corner_radius(6)
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(RichText::new(title).font(font::strong(12.5)).color(c::TEXT));
                    note(ui, detail);
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    toggle(ui, on);
                });
            });
        })
        .response;
    // The whole card switches it, not only the small toggle.
    let row = ui.interact(resp.rect, ui.id().with(("option", title)), Sense::click());
    if row.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
        *on = !*on;
    }
    ui.add_space(4.0);
}

/// Whole words only: "Production EU" and "prod-id" yes, "Products API" no.
fn looks_like_production(name: &str) -> bool {
    name.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .any(|w| matches!(w, "prod" | "production" | "prd" | "live"))
}

fn label(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).font(font::strong(12.5)).color(c::TEXT));
}

fn note(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).font(font::sans(12.0)).color(c::MUTED));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn production_names_get_the_protection_nudge() {
        assert!(looks_like_production("Production"));
        assert!(looks_like_production("prod-id"));
        assert!(looks_like_production(" Live "));
        assert!(!looks_like_production("UAT"));
        assert!(!looks_like_production("Products API"));
        assert!(!looks_like_production("Reproduce bug"));
        assert!(!looks_like_production("Productivity"));
    }
}
