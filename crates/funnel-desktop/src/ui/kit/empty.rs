use super::buttons::{primary_button, small_link};
use super::icons::{self, Icon};
use crate::ui::theme::{c, font};
use egui::{Label, RichText, Ui};

/// Empty state (screen 43): icon tile, title, one-sentence explanation,
/// one primary first step and an optional secondary link.
/// Returns `(primary_clicked, link_clicked)`.
pub fn empty_state(
    ui: &mut Ui,
    icon: Icon,
    title: &str,
    body: &str,
    primary: Option<&str>,
    secondary: Option<&str>,
) -> (bool, bool) {
    let mut clicked = (false, false);
    ui.vertical_centered(|ui| {
        ui.set_max_width(360.0);
        icons::tile(ui, icon, 56.0);
        ui.add_space(10.0);
        ui.add(Label::new(RichText::new(title).font(font::strong(13.5)).color(c::TEXT)).selectable(false));
        ui.add_space(2.0);
        ui.add(
            Label::new(RichText::new(body).font(font::sans(font::BODY)).color(c::MUTED))
                .wrap()
                .selectable(false),
        );
        if let Some(p) = primary {
            ui.add_space(10.0);
            clicked.0 = primary_button(ui, p).clicked();
        }
        if let Some(s) = secondary {
            ui.add_space(4.0);
            clicked.1 = small_link(ui, s, c::ACCENT).clicked();
        }
    });
    clicked
}
