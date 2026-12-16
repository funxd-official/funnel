use super::menu;
use crate::actions::Action;
use crate::state::{AppState, Section};
use crate::ui::kit::{dashed_rect, small_link};
use crate::ui::theme::{c, font, stroke, tint, BORDER_45, FILL_8};
use egui::{vec2, Align2, Frame, Margin, RichText, Sense, StrokeKind, Ui};

pub fn show(ctx: &egui::Context, state: &AppState, out: &mut Vec<Action>) {
    // Windows: Funnel draws the whole bar, caption buttons flush right (WINDOWS.md §2).
    let own_controls = crate::platform::draws_window_controls();
    let margin = if own_controls {
        Margin {
            left: 12,
            right: 0,
            top: 0,
            bottom: 0,
        }
    } else {
        Margin::symmetric(14, 0)
    };
    egui::TopBottomPanel::top("title_bar")
        .exact_height(40.0)
        .frame(Frame::new().fill(c::CHROME).inner_margin(margin))
        .show(ctx, |ui| {
            // Empty space drags the window (there's no native title bar to grab).
            let bg = ui.interact(ui.max_rect(), ui.id().with("drag"), Sense::click_and_drag());
            if bg.drag_started() {
                ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }
            if bg.double_clicked() {
                let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
            }

            ui.horizontal_centered(|ui| {
                if own_controls {
                    // The F-funnel mark where macOS has its traffic lights.
                    let (r, _) = ui.allocate_exact_size(vec2(crate::ui::brand::mark_width(16.0), 16.0), Sense::hover());
                    crate::ui::brand::paint_mark(ui.painter(), r.min, 16.0, crate::ui::brand::ON_DARK);
                    ui.add_space(8.0 - ui.spacing().item_spacing.x);
                } else if cfg!(target_os = "macos") {
                    // The traffic lights are drawn by macOS and don't follow Interface
                    // size, so their room is fixed in screen points (84 = margin + 62 + gap).
                    let room = 84.0 / ui.ctx().zoom_factor();
                    ui.add_space(room - 14.0 - ui.spacing().item_spacing.x);
                }
                ui.label(RichText::new("Funnel").font(font::strong(13.0)).color(c::TEXT));
                ui.add_space(if own_controls {
                    12.0 - ui.spacing().item_spacing.x
                } else {
                    6.0
                });
                // `menu::bar` claims the full row; give it only what the menus need.
                ui.allocate_ui_with_layout(
                    egui::vec2(236.0, 40.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| menu::bar(ui, state, out),
                );
                ui.add_space(6.0);
                let r = ui.max_rect();
                let x = ui.cursor().min.x;
                ui.painter()
                    .vline(x, r.center().y - 9.0..=r.center().y + 9.0, stroke(1.0, c::LINE));
                ui.add_space(12.0);

                // The right side takes its room first: a long name in the trail
                // is cut short instead of running over the environment.
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if own_controls {
                        super::window_frame::caption_buttons(ui);
                        ui.spacing_mut().item_spacing.x = 8.0;
                        ui.add_space(8.0);
                    }
                    quick_look_button(ui, state, out);
                    env_chip(ui, state, out);
                    ui.label(RichText::new("Environment").font(font::sans(font::BODY)).color(c::DIM));
                    ui.add_space(12.0);
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        breadcrumb(ui, state)
                    });
                });
            });
        });
}

fn breadcrumb(ui: &mut Ui, state: &AppState) {
    let parts: Vec<String> = match state.section {
        Section::Collections => match state.active_tab() {
            Some(tab) => {
                let mut v = Vec::new();
                // An example sits under its request: … › Request › Example.
                let request = tab.example.as_ref().map_or(tab.request_id, |e| e.request);
                if let Some(col) = state.collection(tab.collection) {
                    v.push(col.name.clone());
                    v.extend(col.folder_trail(request).unwrap_or_default());
                }
                if let Some(e) = &tab.example {
                    v.push(e.request_name.clone());
                }
                v.push(tab.draft.name.clone());
                v
            }
            None => vec!["Welcome".into()],
        },
        Section::History => {
            let mut v = vec!["History".into()];
            if let Some(e) = state
                .history
                .selected
                .and_then(|id| state.history.entries.iter().find(|e| e.id == id))
            {
                v.push(format!(
                    "{} · {}",
                    e.name,
                    e.at.with_timezone(&chrono::Local).format("%H:%M")
                ));
            }
            v
        }
        Section::Env => vec!["Environments".into()],
        Section::Tests => {
            let mut v = vec!["Tests".to_string()];
            // A load test shows instead of the suite while one is selected.
            if let Some(t) = state.tests.load.selected.and_then(|id| state.tests.load.test(id)) {
                v.push(t.name.clone());
                if let Some(r) = state.tests.load.report.and_then(|id| state.tests.load.run(id)) {
                    v.push(format!("Run #{}", r.number));
                }
            } else {
                if let Some(s) = state.tests.selected.and_then(|id| state.tests.suite(id)) {
                    v.push(s.name.clone());
                }
                if let Some(r) = state.tests.report.and_then(|id| state.tests.run(id)) {
                    v.push(format!("Run #{}", r.number));
                }
            }
            v
        }
        Section::Git if state.git.snapshot.is_none() => vec!["Git".into()],
        Section::Git => match (state.git.tab, state.git.commit.as_deref()) {
            (crate::state::GitTab::Commits, Some(hash)) => {
                vec![
                    "Git".into(),
                    format!("Commits · {}", hash.chars().take(7).collect::<String>()),
                ]
            }
            (crate::state::GitTab::Commits, None) => vec!["Git".into(), "Commits".into()],
            _ => vec!["Git".into(), "Changes".into()],
        },
        Section::Tools => vec!["Tools".into(), state.tools.tool.title().into()],
        Section::Settings => vec!["Settings".into(), state.settings_page.title().into()],
    };
    let last = parts.len().saturating_sub(1);
    let gap = ui.spacing().item_spacing.x;
    let mark = ui.painter().layout_no_wrap("›".into(), font::sans(font::BODY), c::DIM);
    let room = ui.available_width() - last as f32 * (mark.size().x + 2.0 * gap);
    let widths: Vec<f32> = parts
        .iter()
        .map(|p| {
            let g = ui.painter().layout_no_wrap(p.clone(), font::sans(font::BODY), c::TEXT);
            g.size().x
        })
        .collect();
    let caps = crumb_widths(&widths, room);
    for (i, (p, cap)) in parts.iter().zip(caps).enumerate() {
        if i > 0 {
            ui.label(mark.clone());
        }
        let color = if i == last { c::TEXT } else { c::SOFT };
        let job = egui::text::LayoutJob::simple_singleline(p.clone(), font::sans(font::BODY), color);
        crate::ui::views::common::elided_line(ui, job, cap);
    }
}

/// The width each part of the trail gets in `room`: its own when all fit,
/// otherwise the long ones share what the short ones leave.
fn crumb_widths(widths: &[f32], room: f32) -> Vec<f32> {
    let mut caps = widths.to_vec();
    let mut order: Vec<usize> = (0..widths.len()).collect();
    order.sort_by(|a, b| widths[*a].total_cmp(&widths[*b]));
    let mut left = room.max(0.0);
    for (done, i) in order.iter().enumerate() {
        // Shortest first: what it doesn't use goes to the longer ones.
        let share = left / (widths.len() - done) as f32;
        caps[*i] = widths[*i].min(share);
        left -= caps[*i];
    }
    caps
}

/// 👁: Quick look at the active environment's values (E3). Its rect is kept
/// so the popover opens under it.
fn quick_look_button(ui: &mut Ui, state: &AppState, out: &mut Vec<Action>) {
    let (rect, resp) = ui.allocate_exact_size(vec2(28.0, 26.0), Sense::click());
    let open = state.env_view.quick_look;
    let border = if open { c::ACCENT } else { c::LINE_STRONG };
    let fill = if resp.hovered() {
        c::INPUT
    } else {
        egui::Color32::TRANSPARENT
    };
    ui.painter()
        .rect(rect, 4, fill, stroke(1.0, border), StrokeKind::Inside);
    let color = if open { c::ACCENT } else { c::SOFT };
    crate::ui::kit::icons::paint(ui.painter(), crate::ui::kit::icons::Icon::Eye, rect.center(), color);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Quick look variables"));
    let resp = resp
        .on_hover_text("Quick look variables")
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    ui.ctx()
        .data_mut(|d| d.insert_temp(egui::Id::new(super::quick_look::ANCHOR), rect));
    if resp.clicked() {
        out.push(Action::ToggleQuickLook);
    }
}

/// Coloured dot + name (rule: Staging = accent, protected = danger).
fn env_chip(ui: &mut Ui, state: &AppState, out: &mut Vec<Action>) {
    let popup = ui.make_persistent_id("env_popup");
    let active = state.envs.active_env();
    let (label, color) = match active {
        Some(e) if e.protected => (e.name.clone(), c::ERR),
        Some(e) => (e.name.clone(), crate::ui::theme::env_color(&e.color)),
        None => ("No environment".to_string(), c::MUTED),
    };
    // A very long name would take the whole bar, menus included.
    let galley = crate::ui::kit::elided(ui, &label, font::strong(font::BODY), c::TEXT, 240.0);
    let size = vec2(galley.size().x + 52.0, 26.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let mut resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if galley.elided {
        resp = resp.on_hover_text(&label);
    }
    if active.is_some() {
        ui.painter().rect(
            rect,
            4,
            tint(color, FILL_8),
            stroke(1.0, tint(color, BORDER_45)),
            StrokeKind::Inside,
        );
        ui.painter()
            .circle_filled(rect.left_center() + vec2(14.0, 0.0), 3.5, color);
    } else {
        dashed_rect(ui, rect, c::LINE_STRONG);
    }
    let text_x = if active.is_some() { 26.0 } else { 12.0 };
    ui.painter().galley(
        rect.left_center() + vec2(text_x, -galley.size().y / 2.0),
        galley,
        c::TEXT,
    );
    ui.painter().text(
        rect.right_center() - vec2(12.0, 0.0),
        Align2::CENTER_CENTER,
        "▾",
        font::sans(11.0),
        c::MUTED,
    );
    if resp.clicked() {
        ui.memory_mut(|m| m.toggle_popup(popup));
    }
    egui::popup_below_widget(ui, popup, &resp, egui::PopupCloseBehavior::CloseOnClick, |ui| {
        ui.set_min_width(220.0);
        ui.spacing_mut().item_spacing.y = 0.0;
        for env in &state.envs.environments {
            let dot = crate::ui::theme::env_dot(env, Some(env.id) == state.envs.active);
            let (r, resp) = ui.allocate_exact_size(vec2(220.0, 28.0), Sense::click());
            if resp.hovered() {
                ui.painter().rect_filled(r, 3, c::INPUT);
            }
            ui.painter().circle_filled(r.left_center() + vec2(12.0, 0.0), 3.5, dot);
            // Up to the ✓ on the right (24 px in from each side).
            let name = crate::ui::kit::elided(ui, &env.name, font::sans(font::BODY), c::TEXT, r.width() - 48.0);
            let resp = if name.elided {
                resp.on_hover_text(&env.name)
            } else {
                resp
            };
            ui.painter()
                .galley(r.left_center() + vec2(24.0, -name.size().y / 2.0), name, c::TEXT);
            if Some(env.id) == state.envs.active {
                crate::ui::kit::icons::mark(ui.painter(), r.right_center() - vec2(14.0, 0.0), true, c::ACCENT);
            }
            if resp.clicked() {
                out.push(Action::UseEnv(Some(env.id)));
            }
        }
        if state.envs.active.is_some() {
            let (r, resp) = ui.allocate_exact_size(vec2(220.0, 28.0), Sense::click());
            if resp.hovered() {
                ui.painter().rect_filled(r, 3, c::INPUT);
            }
            ui.painter().text(
                r.left_center() + vec2(24.0, 0.0),
                Align2::LEFT_CENTER,
                "No environment",
                font::sans(font::BODY),
                c::MUTED,
            );
            if resp.clicked() {
                out.push(Action::UseEnv(None));
            }
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.add_space(10.0);
            if small_link(ui, "Manage environments…", c::ACCENT).clicked() {
                out.push(Action::Section(Section::Env));
            }
        });
        ui.add_space(6.0);
    });
}

#[cfg(test)]
mod tests {
    use super::crumb_widths;

    #[test]
    fn a_long_name_in_the_trail_takes_what_the_short_ones_leave() {
        assert_eq!(crumb_widths(&[40.0, 60.0], 300.0), [40.0, 60.0]);
        assert_eq!(crumb_widths(&[40.0, 900.0, 50.0], 300.0), [40.0, 210.0, 50.0]);
        assert_eq!(crumb_widths(&[500.0, 900.0], 300.0), [150.0, 150.0]);
        assert_eq!(crumb_widths(&[40.0, 900.0], -5.0), [0.0, 0.0]);
    }
}
