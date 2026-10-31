use crate::actions::Action;
use crate::state::AppState;
use crate::ui::kit::elided_job;
use crate::ui::shell::menu;
use crate::ui::theme::{badge_color, c, font, stroke};
use egui::{pos2, vec2, Align2, FontId, Rect, Sense, Ui};

pub const HEIGHT: f32 = 34.0;

/// Open requests (rule: History, Git and Settings are never tabs).
pub fn show(ui: &mut Ui, state: &AppState, out: &mut Vec<Action>) {
    let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), HEIGHT), Sense::hover());
    ui.painter().rect_filled(bar, 0, c::CHROME);
    ui.painter().hline(bar.x_range(), bar.max.y - 0.5, stroke(1.0, c::LINE));

    let actions_w = 84.0;
    let tabs_rect = Rect::from_min_max(bar.min, pos2(bar.max.x - actions_w, bar.max.y));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(tabs_rect));
    egui::ScrollArea::horizontal()
        .id_salt("tab_scroll")
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .show(&mut child, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                for (i, tab) in state.tabs.iter().enumerate() {
                    tab_button(
                        ui,
                        state,
                        i,
                        out,
                        tab.draft.badge(),
                        &tab.draft.name,
                        tab.is_dirty(),
                        tab.preview,
                    );
                }
                let (r, resp) = ui.allocate_exact_size(vec2(36.0, HEIGHT), Sense::click());
                ui.painter().text(
                    r.center(),
                    Align2::CENTER_CENTER,
                    "+",
                    font::sans(15.0),
                    if resp.hovered() { c::TEXT } else { c::MUTED },
                );
                if resp.on_hover_text("New request").clicked() {
                    out.push(Action::NewHttp);
                }
            });
        });

    // ⋯ menu: Close others / Close saved / Close all.
    let more = Rect::from_min_max(pos2(bar.max.x - 40.0, bar.min.y), pos2(bar.max.x, bar.max.y - 1.0));
    ui.painter().vline(more.min.x, more.y_range(), stroke(1.0, c::LINE));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(more));
    child.menu_button(egui::RichText::new("⋯").color(c::MUTED), |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let active = state.active;
        if menu::item(ui, "Close others", "", active.is_some()) {
            if let Some(i) = active {
                out.push(Action::CloseOtherTabs(i));
            }
        }
        if menu::item(ui, "Close saved", "", true) {
            out.push(Action::CloseSavedTabs);
        }
        if menu::item(ui, "Close all", "", true) {
            out.push(Action::CloseAllTabs);
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn tab_button(
    ui: &mut Ui,
    state: &AppState,
    i: usize,
    out: &mut Vec<Action>,
    badge: &str,
    name: &str,
    dirty: bool,
    preview: bool,
) {
    let active = state.active == Some(i);
    let name_font = FontId::proportional(font::BODY);
    let mut name_job =
        egui::text::LayoutJob::simple_singleline(name.to_string(), name_font, if active { c::TEXT } else { c::MUTED });
    if preview {
        name_job.sections[0].format.italics = true;
    }
    let badge_galley =
        ui.painter()
            .layout_no_wrap(badge.to_string(), font::mono_strong(font::CAPTION), badge_color(badge));
    // Unsaved: room for the ● between the name and ×, so it never touches the name.
    let dot_room = if dirty { 12.0 } else { 0.0 };
    let fixed = 14.0 + badge_galley.size().x + 8.0 + 34.0 + dot_room;
    let name_galley = elided_job(ui, name_job, 230.0 - fixed);
    let width = (fixed + name_galley.size().x).clamp(120.0, 230.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(width, HEIGHT), Sense::click());
    let resp = if name_galley.elided {
        resp.on_hover_text(name)
    } else {
        resp
    };
    let hovered = resp.hovered();

    if active {
        ui.painter().rect_filled(rect.shrink2(vec2(0.0, 0.0)), 0, c::MAIN);
        ui.painter().rect_filled(
            Rect::from_min_size(rect.min, vec2(rect.width(), 2.0)),
            0,
            badge_color(badge),
        );
    }
    ui.painter()
        .vline(rect.max.x - 0.5, rect.y_range(), stroke(1.0, c::LINE));

    let y = rect.center().y;
    let mut x = rect.min.x + 14.0;
    let bw = badge_galley.size().x;
    ui.painter()
        .galley(pos2(x, y - badge_galley.size().y / 2.0), badge_galley, c::TEXT);
    x += bw + 8.0;
    let max_name = rect.max.x - 30.0 - dot_room - x;
    let clip = Rect::from_min_max(pos2(x, rect.min.y), pos2(x + max_name, rect.max.y));
    ui.painter()
        .with_clip_rect(clip)
        .galley(pos2(x, y - name_galley.size().y / 2.0), name_galley, c::TEXT);

    let close = Rect::from_center_size(pos2(rect.max.x - 16.0, y), vec2(16.0, 16.0));
    let close_resp = ui.interact(close, resp.id.with("close"), Sense::click());
    if active || hovered || close_resp.hovered() {
        ui.painter().text(
            close.center(),
            Align2::CENTER_CENTER,
            "×",
            font::sans(13.0),
            if close_resp.hovered() { c::TEXT } else { c::MUTED },
        );
        if close_resp.clicked() {
            out.push(Action::CloseTab(i));
            return;
        }
    } else if dirty {
        ui.painter().circle_filled(close.center(), 3.0, c::ACCENT);
    }
    if dirty && (active || hovered) {
        // 5 px clear of ×, 7 px clear of the name.
        ui.painter()
            .circle_filled(pos2(close.min.x - 8.0, y), 3.0, c::ACCENT);
    }

    if resp.middle_clicked() {
        out.push(Action::CloseTab(i));
    } else if resp.clicked() {
        out.push(Action::ActivateTab(i));
    }
    resp.context_menu(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        if menu::item(ui, "Close", "", true) {
            out.push(Action::CloseTab(i));
        }
        if menu::item(ui, "Close others", "", true) {
            out.push(Action::CloseOtherTabs(i));
        }
        if menu::item(ui, "Close all", "", true) {
            out.push(Action::CloseAllTabs);
        }
    });
}
