//! Tests sidebar (screen 17): test suites with their last result, then the
//! most recent runs.

use super::menu;
use crate::actions::Action;
use crate::state::{AppState, DeleteTarget, RenameTarget};
use crate::ui::kit::{caption, elided, input, primary_button};
use crate::ui::theme::{c, font, tint};
use chrono::{Local, Utc};
use egui::{pos2, vec2, Align2, Frame, Margin, Rect, ScrollArea, Sense, Ui};
use funnel_domain::TestRun;

const ROW_H: f32 = 30.0;

pub fn show(ui: &mut Ui, state: &mut AppState, out: &mut Vec<Action>) {
    Frame::new().inner_margin(Margin::symmetric(10, 10)).show(ui, |ui| {
        let w = ui.available_width();
        ui.allocate_ui_with_layout(vec2(w, 30.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            if primary_button(ui, "+ New test").clicked() {
                out.push(Action::NewTestSuite);
            }
            let w = ui.available_width();
            input(ui, &mut state.tests.search, w, false, "Search tests…");
        });
    });
    let query = state.tests.search.trim().to_lowercase();

    let rect = ui.available_rect_before_wrap();
    let list = Rect::from_min_max(rect.min, pos2(rect.max.x, rect.max.y - 96.0));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(list));
    ScrollArea::vertical()
        .id_salt("tests_list")
        .auto_shrink([false, false])
        .show(&mut child, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.horizontal(|ui| {
                ui.add_space(12.0);
                caption(ui, "Test suites");
            });
            ui.add_space(4.0);
            let suites: Vec<_> = state
                .tests
                .suites
                .iter()
                .filter(|s| query.is_empty() || s.name.to_lowercase().contains(&query))
                .map(|s| (s.id, s.name.clone()))
                .collect();
            if suites.is_empty() {
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    ui.label(
                        egui::RichText::new(if query.is_empty() {
                            "No tests yet."
                        } else {
                            "No test matches."
                        })
                        .font(font::sans(12.0))
                        .color(c::MUTED),
                    );
                });
            }
            for (id, name) in suites {
                let selected = state.tests.selected == Some(id);
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
                if selected {
                    ui.painter().rect_filled(rect, 0, c::INPUT);
                    ui.painter()
                        .rect_filled(Rect::from_min_size(rect.min, vec2(2.0, rect.height())), 0, c::ACCENT);
                } else if resp.hovered() || resp.context_menu_opened() {
                    ui.painter().rect_filled(rect, 0, c::INPUT.gamma_multiply(0.5));
                }
                let y = rect.center().y;
                // FUNC chip, as in the mock.
                let chip = Rect::from_min_size(pos2(rect.min.x + 12.0, y - 8.0), vec2(30.0, 16.0));
                ui.painter().rect_filled(chip, 3, tint(c::OK, 34));
                ui.painter().text(
                    chip.center(),
                    Align2::CENTER_CENTER,
                    "FUNC",
                    font::mono_strong(9.0),
                    c::OK,
                );
                let last = state.tests.last_run(id);
                let running = state.tests.is_running(id);
                let right = match (running, last) {
                    (true, _) => Some(("running".to_string(), c::ACCENT)),
                    (false, Some(r)) => Some((format!("#{}", r.number), run_color(r))),
                    (false, None) => None,
                };
                let right_w = right.as_ref().map_or(0.0, |_| 52.0);
                let name_x = chip.max.x + 8.0;
                let g = elided(
                    ui,
                    &name,
                    font::sans(font::BODY),
                    if selected { c::TEXT } else { c::SOFT },
                    rect.max.x - 12.0 - right_w - name_x,
                );
                let cut = g.elided;
                ui.painter().galley(pos2(name_x, y - g.size().y / 2.0), g, c::TEXT);
                if let Some((label, color)) = right {
                    ui.painter().circle_filled(pos2(rect.max.x - 16.0, y), 3.5, color);
                    ui.painter().text(
                        pos2(rect.max.x - 26.0, y),
                        Align2::RIGHT_CENTER,
                        label,
                        font::mono(11.0),
                        c::DIM,
                    );
                }
                let resp = if cut { resp.on_hover_text(&name) } else { resp };
                if resp.clicked() {
                    out.push(Action::SelectSuite(id));
                }
                resp.context_menu(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    if menu::item(ui, "Run", "", !running) {
                        out.push(Action::RunSuite(id));
                    }
                    if menu::item(ui, "Rename…", "", true) {
                        out.push(Action::AskRename(RenameTarget::TestSuite(id)));
                    }
                    menu::sep(ui);
                    if menu::danger_item(ui, "Delete test…", "") {
                        out.push(Action::AskDelete(DeleteTarget::TestSuite(id)));
                    }
                });
            }

            ui.add_space(14.0);
            ui.horizontal(|ui| {
                ui.add_space(12.0);
                caption(ui, "Recent runs");
            });
            ui.add_space(4.0);
            if state.tests.runs.is_empty() {
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    ui.label(
                        egui::RichText::new("Reports appear here after a run.")
                            .font(font::sans(12.0))
                            .color(c::MUTED),
                    );
                });
            }
            let runs: Vec<_> = state.tests.runs.iter().take(12).cloned().collect();
            for run in runs {
                let selected = state.tests.report == Some(run.id);
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
                if selected {
                    ui.painter().rect_filled(rect, 0, c::INPUT);
                } else if resp.hovered() {
                    ui.painter().rect_filled(rect, 0, c::INPUT.gamma_multiply(0.5));
                }
                let y = rect.center().y;
                ui.painter()
                    .circle_filled(pos2(rect.min.x + 16.0, y), 3.5, run_color(&run));
                let when = ago(&run);
                let when_w = 70.0;
                let label = format!("{} #{}", run.suite_name, run.number);
                let g = elided(
                    ui,
                    &label,
                    font::sans(font::BODY),
                    c::SOFT,
                    rect.max.x - 12.0 - when_w - (rect.min.x + 28.0),
                );
                ui.painter()
                    .galley(pos2(rect.min.x + 28.0, y - g.size().y / 2.0), g, c::SOFT);
                ui.painter().text(
                    pos2(rect.max.x - 12.0, y),
                    Align2::RIGHT_CENTER,
                    when,
                    font::sans(11.0),
                    c::DIM,
                );
                if resp.on_hover_text(run.headline()).clicked() {
                    out.push(Action::OpenRun(run.id));
                }
            }
        });

    let full = ui.max_rect();
    let hint = Rect::from_min_max(
        pos2(full.min.x + 10.0, full.max.y - 86.0),
        pos2(full.max.x - 10.0, full.max.y - 10.0),
    );
    crate::ui::kit::dashed_rect(ui, hint, c::LINE_STRONG);
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(hint.shrink(12.0)));
    child.spacing_mut().item_spacing.y = 4.0;
    child.add(
        egui::Label::new(
            egui::RichText::new(
                "A test runs requests from your Collections in order and checks each response. \
                 Right-click a request › Add to test.",
            )
            .font(font::sans(11.5))
            .color(c::MUTED),
        )
        .wrap(),
    );
}

fn run_color(run: &TestRun) -> egui::Color32 {
    let s = run.summary();
    if s.failed > 0 {
        c::ERR
    } else if run.cancelled {
        c::MUTED
    } else {
        c::OK
    }
}

/// "2 min ago", "1 h ago", "yesterday", "12 Oct".
fn ago(run: &TestRun) -> String {
    let secs = (Utc::now() - run.started_at).num_seconds().max(0);
    match secs {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", secs / 60),
        3600..=86_399 => format!("{} h ago", secs / 3600),
        86_400..=172_799 => "yesterday".into(),
        _ => run.started_at.with_timezone(&Local).format("%-d %b").to_string(),
    }
}
