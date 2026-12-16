use crate::actions::Action;
use crate::state::{AppState, RenameTarget};
use crate::ui::kit::elided_job;
use crate::ui::shell::menu;
use crate::ui::theme::{badge_color, c, font, stroke};
use egui::{pos2, vec2, Align2, FontId, Rect, Sense, Ui};

pub const HEIGHT: f32 = 34.0;
/// How long the other tabs take to slide out of the way (and a dropped tab to land).
const SLIDE: f32 = 0.15;

/// The tab being dragged and where on it the pointer took it.
#[derive(Clone, Copy)]
struct Grab {
    from: usize,
    dx: f32,
}

/// Where a tab is drawn: its slot moved by `shift`, or lifted at `left`
/// (following the pointer, above the others).
#[derive(Clone, Copy)]
enum Place {
    Slot(f32),
    Lifted(f32),
}

/// Open requests (rule: History, Git and Settings are never tabs).
pub fn show(ui: &mut Ui, state: &AppState, out: &mut Vec<Action>) {
    let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), HEIGHT), Sense::hover());
    ui.painter().rect_filled(bar, 0, c::CHROME);
    ui.painter().hline(bar.x_range(), bar.max.y - 0.5, stroke(1.0, c::LINE));

    let actions_w = 84.0;
    let tabs_rect = Rect::from_min_max(bar.min, pos2(bar.max.x - actions_w, bar.max.y));
    // The visible strip: whether a tab is in sight (and the e2e runs' check of it).
    ui.ctx()
        .data_mut(|d| d.insert_temp(egui::Id::new("tab_strip"), tabs_rect));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(tabs_rect));
    egui::ScrollArea::horizontal()
        .id_salt("tab_scroll")
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .show(&mut child, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                // Drag a tab left or right, as in a browser: it follows the
                // pointer above the others, which slide aside to make room.
                let grab_id = egui::Id::new("tab_grab");
                let origin = ui.cursor().min.x;
                let slots: Vec<Rect> = ui
                    .ctx()
                    .data(|d| d.get_temp(egui::Id::new("tab_rects")))
                    .unwrap_or_default();
                let grab: Option<Grab> = ui.ctx().data(|d| d.get_temp(grab_id));
                let pointer = ui.ctx().pointer_latest_pos();
                let lift = match (grab, pointer) {
                    (Some(g), Some(p)) if g.from < slots.len() && slots.len() == state.tabs.len() => {
                        Some(lifted(&slots, g, p.x))
                    }
                    _ => None,
                };
                let (mut rects, mut dragging, mut dropped) = (Vec::new(), false, None);
                for (i, tab) in state.tabs.iter().enumerate() {
                    let place = match lift {
                        Some((from, left, _, _)) if i == from => Place::Lifted(left),
                        Some((from, _, w, to)) if from < i && i <= to => Place::Slot(-w),
                        Some((from, _, w, to)) if to <= i && i < from => Place::Slot(w),
                        _ => Place::Slot(0.0),
                    };
                    let resp = tab_button(
                        ui,
                        state,
                        i,
                        out,
                        (tab.id.0, origin, place),
                        tab.badge(),
                        &tab.draft.name,
                        tab.is_dirty(),
                        tab.preview,
                    );
                    // A tab that just became active (from the sidebar, the ⋯ list,
                    // a new request) scrolls into sight, and so does one that
                    // grew: renamed to a longer name, its end and its close
                    // button were left past the edge of the strip. The same
                    // when the strip changed size (the sidebar was dragged wider).
                    if state.active == Some(i) {
                        let seen = egui::Id::new("tab_seen_active");
                        let width = |r: Rect| r.width().round() as i32;
                        let now = (tab.id.0, width(resp.rect), width(tabs_rect));
                        if ui.ctx().data(|d| d.get_temp::<(u64, i32, i32)>(seen)) != Some(now) {
                            ui.ctx().data_mut(|d| d.insert_temp(seen, now));
                            resp.scroll_to_me(None);
                        }
                    }
                    if resp.drag_started() {
                        // Where the press was, not where the drag was noticed.
                        if let Some(p) = ui.input(|i| i.pointer.press_origin()).or(pointer) {
                            let g = Grab {
                                from: i,
                                dx: p.x - resp.rect.left(),
                            };
                            ui.ctx().data_mut(|d| d.insert_temp(grab_id, g));
                        }
                    }
                    dragging |= resp.dragged();
                    if resp.drag_stopped() {
                        dropped = Some(i);
                    }
                    rects.push(resp.rect);
                }
                // Where each tab's slot is: the next frame's drag, and the scripted drag in the e2e runs.
                ui.ctx()
                    .data_mut(|d| d.insert_temp(egui::Id::new("tab_rects"), rects.clone()));
                if let Some(from) = dropped {
                    if let Some((_, _, _, to)) = lift.filter(|l| l.0 == from) {
                        if to != from {
                            out.push(Action::MoveTab { from, to });
                        }
                    }
                }
                if dragging {
                    if let Some(p) = pointer {
                        drag_edges(ui, p);
                    }
                } else {
                    ui.ctx().data_mut(|d| d.remove::<Grab>(grab_id));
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
        // Every open tab, also the ones scrolled out of sight.
        if !state.tabs.is_empty() {
            ui.separator();
            for (i, tab) in state.tabs.iter().enumerate() {
                let mark = if state.active == Some(i) { "✓" } else { "" };
                if menu::item(ui, &format!("{}  {}", tab.badge(), tab.draft.name), mark, true) {
                    out.push(Action::ActivateTab(i));
                }
            }
        }
    });
}

/// Double-click or the menu's Rename…: the same Rename dialog as the
/// sidebar's, and a preview tab is kept.
fn rename(state: &AppState, i: usize, out: &mut Vec<Action>) {
    let Some(tab) = state.tabs.get(i) else {
        return;
    };
    out.push(Action::ActivateTab(i));
    let target = match &tab.example {
        Some(e) => RenameTarget::Example {
            request: e.request,
            id: e.view.example.id.clone(),
        },
        None => {
            if tab.preview {
                out.push(Action::OpenRequest {
                    collection: tab.collection,
                    request: tab.request_id,
                    preview: false,
                });
            }
            RenameTarget::Request {
                collection: tab.collection,
                id: tab.request_id,
            }
        }
    };
    out.push(Action::AskRename(target));
}

/// The lifted tab: its index, left edge (the pointer, kept inside the
/// strip), width, and the index it would land at.
fn lifted(slots: &[Rect], g: Grab, pointer_x: f32) -> (usize, f32, f32, usize) {
    let w = slots[g.from].width();
    let (min, max) = (slots[0].left(), slots[slots.len() - 1].right() - w);
    // Drawn inside the strip, but where it lands follows the pointer, so a
    // wide tab still gets past a narrow last one.
    let free = pointer_x - g.dx;
    (
        g.from,
        free.clamp(min, max.max(min)),
        w,
        drop_index(slots, g.from, free + w / 2.0),
    )
}

/// While dragging: the grabbing hand, and scrolling near the strip's edges
/// so far tabs can be reached.
fn drag_edges(ui: &mut Ui, p: egui::Pos2) {
    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    let clip = ui.clip_rect();
    if p.x < clip.left() + 30.0 {
        ui.scroll_with_delta(vec2(8.0, 0.0));
    } else if p.x > clip.right() - 30.0 {
        ui.scroll_with_delta(vec2(-8.0, 0.0));
    }
}

/// Where a dragged tab lands: its index in the list without it, from the
/// pointer's x (past the middle of a tab means after it).
fn drop_index(rects: &[Rect], from: usize, x: f32) -> usize {
    rects
        .iter()
        .enumerate()
        .filter(|(j, r)| *j != from && r.center().x < x)
        .count()
}

#[allow(clippy::too_many_arguments)]
fn tab_button(
    ui: &mut Ui,
    state: &AppState,
    i: usize,
    out: &mut Vec<Action>,
    (key, origin, place): (u64, f32, Place),
    badge: &str,
    name: &str,
    dirty: bool,
    preview: bool,
) -> egui::Response {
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
    let (rect, resp) = ui.allocate_exact_size(vec2(width, HEIGHT), Sense::click_and_drag());
    let resp = if name_galley.elided {
        resp.on_hover_text(name)
    } else {
        resp
    };
    let hovered = resp.hovered();
    let slot = rect;

    // Drawn where it is going: slid aside, or lifted under the pointer.
    // Kept relative to the strip's start, so scrolling doesn't animate.
    let (target, lifted) = match place {
        Place::Slot(shift) => (slot.left() + shift - origin, false),
        Place::Lifted(left) => (left - origin, true),
    };
    let anim = ui.id().with(("tab_x", key));
    let x = ui
        .ctx()
        .animate_value_with_time(anim, target, if lifted { 0.0 } else { SLIDE });
    let rect = Rect::from_min_size(pos2(origin + x, slot.top()), slot.size());
    let p = if lifted {
        ui.ctx()
            .layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("tab_lifted")))
            .with_clip_rect(ui.clip_rect())
    } else {
        ui.painter().clone()
    };
    if lifted {
        p.rect(
            rect,
            0,
            if active { c::MAIN } else { c::PANEL },
            stroke(1.0, c::LINE_STRONG),
            egui::StrokeKind::Inside,
        );
    }

    if active {
        p.rect_filled(rect, 0, c::MAIN);
        p.rect_filled(
            Rect::from_min_size(rect.min, vec2(rect.width(), 2.0)),
            0,
            badge_color(badge),
        );
    }
    p.vline(rect.max.x - 0.5, rect.y_range(), stroke(1.0, c::LINE));

    let y = rect.center().y;
    let mut x = rect.min.x + 14.0;
    let bw = badge_galley.size().x;
    p.galley(pos2(x, y - badge_galley.size().y / 2.0), badge_galley, c::TEXT);
    x += bw + 8.0;
    let max_name = rect.max.x - 30.0 - dot_room - x;
    let clip = Rect::from_min_max(pos2(x, rect.min.y), pos2(x + max_name, rect.max.y));
    p.with_clip_rect(clip)
        .galley(pos2(x, y - name_galley.size().y / 2.0), name_galley, c::TEXT);

    let close = Rect::from_center_size(pos2(rect.max.x - 16.0, y), vec2(16.0, 16.0));
    let close_resp = ui.interact(close, resp.id.with("close"), Sense::click());
    if active || hovered || close_resp.hovered() {
        p.text(
            close.center(),
            Align2::CENTER_CENTER,
            "×",
            font::sans(13.0),
            if close_resp.hovered() { c::TEXT } else { c::MUTED },
        );
        if close_resp.clicked() {
            out.push(Action::CloseTab(i));
            return resp;
        }
    } else if dirty {
        p.circle_filled(close.center(), 3.0, c::ACCENT);
    }
    if dirty && (active || hovered) {
        // 5 px clear of ×, 7 px clear of the name.
        p.circle_filled(pos2(close.min.x - 8.0, y), 3.0, c::ACCENT);
    }

    if resp.middle_clicked() {
        out.push(Action::CloseTab(i));
    } else if resp.double_clicked() {
        rename(state, i, out);
    } else if resp.clicked() {
        out.push(Action::ActivateTab(i));
    }
    resp.context_menu(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        if menu::item(ui, "Rename…", "", true) {
            rename(state, i, out);
        }
        if menu::item(ui, "Close", "", true) {
            out.push(Action::CloseTab(i));
        }
        if menu::item(ui, "Close others", "", true) {
            out.push(Action::CloseOtherTabs(i));
        }
        if menu::item(ui, "Close all", "", true) {
            out.push(Action::CloseAllTabs);
        }
        // The same as dragging, for the keyboard and screen readers.
        if menu::item(ui, "Move left", "", i > 0) {
            out.push(Action::MoveTab { from: i, to: i - 1 });
        }
        if menu::item(ui, "Move right", "", i + 1 < state.tabs.len()) {
            out.push(Action::MoveTab { from: i, to: i + 1 });
        }
    });
    resp
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dragged_tab_lands_by_the_middle_of_its_neighbours() {
        // Three tabs 100 px wide at 0, 100, 200.
        let rects: Vec<Rect> = (0..3)
            .map(|i| Rect::from_min_size(pos2(i as f32 * 100.0, 0.0), vec2(100.0, 34.0)))
            .collect();
        assert_eq!(drop_index(&rects, 0, 20.0), 0, "stays first");
        assert_eq!(drop_index(&rects, 0, 160.0), 1, "past the middle of the 2nd");
        assert_eq!(drop_index(&rects, 0, 290.0), 2, "after the last");
        assert_eq!(drop_index(&rects, 2, 10.0), 0, "last to first");
        assert_eq!(drop_index(&rects, 1, 140.0), 1, "over itself: no move");
    }

    #[test]
    fn a_lifted_tab_follows_the_pointer_inside_the_strip() {
        let rects: Vec<Rect> = (0..3)
            .map(|i| Rect::from_min_size(pos2(i as f32 * 100.0, 0.0), vec2(100.0, 34.0)))
            .collect();
        // Taken 20 px from its left edge.
        let g = Grab { from: 0, dx: 20.0 };
        assert_eq!(
            lifted(&rects, g, 90.0),
            (0, 70.0, 100.0, 0),
            "its middle not yet past the 2nd's"
        );
        assert_eq!(
            lifted(&rects, g, 150.0),
            (0, 130.0, 100.0, 1),
            "its middle past the 2nd's"
        );
        assert_eq!(lifted(&rects, g, -500.0).1, 0.0, "never left of the strip");
        assert_eq!(
            lifted(&rects, g, 900.0),
            (0, 200.0, 100.0, 2),
            "never right of the last tab"
        );
        // A wide tab dragged onto a narrow last one: held at the end, it still lands last.
        let mixed = [
            Rect::from_min_size(pos2(0.0, 0.0), vec2(200.0, 34.0)),
            Rect::from_min_size(pos2(200.0, 0.0), vec2(100.0, 34.0)),
            Rect::from_min_size(pos2(300.0, 0.0), vec2(60.0, 34.0)),
        ];
        let g = Grab { from: 0, dx: 100.0 };
        assert_eq!(lifted(&mixed, g, 360.0), (0, 160.0, 200.0, 2));
    }
}
