//! Tests sidebar (screen 17): test suites with their last result, then the
//! most recent runs.

use super::menu;
use crate::actions::Action;
use crate::state::{AppState, DeleteTarget, RenameTarget};
use crate::ui::kit::{caption, elided, primary_button};
use crate::ui::theme::{c, font, tint};
use egui::{pos2, vec2, Align2, Frame, Margin, Rect, ScrollArea, Sense, Ui};
use funnel_domain::loadtest::LoadRun;
use funnel_domain::TestRun;

const ROW_H: f32 = 30.0;

pub fn show(ui: &mut Ui, state: &mut AppState, out: &mut Vec<Action>) {
    Frame::new().inner_margin(Margin::symmetric(10, 10)).show(ui, |ui| {
        let w = ui.available_width();
        ui.allocate_ui_with_layout(vec2(w, 30.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let resp = primary_button(ui, "+ New test");
            let popup = ui.make_persistent_id("new_test_menu");
            if resp.clicked() {
                ui.memory_mut(|m| m.toggle_popup(popup));
            }
            egui::popup_below_widget(ui, popup, &resp, egui::PopupCloseBehavior::CloseOnClick, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                if menu::item(ui, "Functional test", "", true) {
                    out.push(Action::NewTestSuite);
                }
                if menu::item(ui, "Load test", "", true) {
                    out.push(Action::NewLoadTest(None));
                }
            });
            let w = ui.available_width();
            crate::ui::kit::search_input(ui, &mut state.tests.search, w, "Search tests…");
        });
    });
    let query = state.tests.search.trim().to_lowercase();

    // The hint sits at the bottom and sizes to its text; the list stops above it.
    let hint_top = super::sidebar::hint_box(ui, |ui| {
        // One paragraph, so the lines are evenly spaced.
        let mut job = egui::text::LayoutJob::default();
        for (t, strong) in [
            ("Tests run requests from ", false),
            ("Collections", true),
            (
                " and keep the reports. A load test sends one request many times.",
                false,
            ),
        ] {
            job.append(
                t,
                0.0,
                egui::TextFormat {
                    font_id: font::sans(11.5),
                    color: if strong { c::TEXT } else { c::MUTED },
                    ..Default::default()
                },
            );
        }
        ui.add(egui::Label::new(job).wrap());
        ui.label(
            egui::RichText::new("Right-click a request › Add to test or Load test.")
                .font(font::sans(11.5))
                .color(c::DIM),
        );
    });
    let rect = ui.available_rect_before_wrap();
    let list = Rect::from_min_max(rect.min, pos2(rect.max.x, hint_top - 12.0));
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
            if suites.is_empty() && state.tests.load.tests.is_empty() {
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
            let on_load = state.tests.load.selected.is_some();
            for (id, name) in suites {
                let selected = !on_load && state.tests.selected == Some(id);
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
                // While hovered the ⋯ takes the place of the run number.
                let hovered = ui.rect_contains_pointer(rect);
                let right = right.filter(|_| !hovered);
                let right_w = if hovered {
                    32.0
                } else {
                    // `running` is wider than a run number.
                    right.as_ref().map_or(0.0, |_| if running { 76.0 } else { 52.0 })
                };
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
                resp.context_menu(|ui| suite_menu(ui, id, running, out));
                let btn = Rect::from_center_size(rect.right_center() - vec2(18.0, 0.0), vec2(22.0, 20.0));
                menu::more_button(ui, rect, btn, false, ui.id().with(("suite_more", id)), |ui| {
                    suite_menu(ui, id, running, out)
                });
            }

            load_rows(ui, state, &query, out);

            ui.add_space(14.0);
            ui.horizontal(|ui| {
                ui.add_space(12.0);
                caption(ui, "Recent runs");
                if !state.tests.runs.is_empty() || !state.tests.load.runs.is_empty() {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_space(12.0);
                        if crate::ui::kit::small_link(ui, "Clear all…", c::MUTED).clicked() {
                            out.push(Action::AskDelete(DeleteTarget::AllReports));
                        }
                    });
                }
            });
            ui.add_space(4.0);
            if state.tests.runs.is_empty() && state.tests.load.runs.is_empty() {
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    ui.label(
                        egui::RichText::new("Reports appear here after a run.")
                            .font(font::sans(12.0))
                            .color(c::MUTED),
                    );
                });
            }
            // Functional and load runs together, newest first.
            let mut recent: Vec<(chrono::DateTime<chrono::Utc>, Option<TestRun>, Option<LoadRun>)> = state
                .tests
                .runs
                .iter()
                .take(12)
                .map(|r| (r.started_at, Some(r.clone()), None))
                .chain(
                    state
                        .tests
                        .load
                        .runs
                        .iter()
                        .take(12)
                        .map(|r| (r.started_at, None, Some(r.clone()))),
                )
                .collect();
            recent.sort_by_key(|r| std::cmp::Reverse(r.0));
            recent.truncate(12);
            for (_, run, load_run) in recent {
                if let Some(lr) = load_run {
                    load_run_row(ui, state, &lr, out);
                    continue;
                }
                let Some(run) = run else { continue };
                let selected = state.tests.load.selected.is_none() && state.tests.report == Some(run.id);
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
                if selected {
                    ui.painter().rect_filled(rect, 0, c::INPUT);
                } else if resp.hovered() {
                    ui.painter().rect_filled(rect, 0, c::INPUT.gamma_multiply(0.5));
                }
                let y = rect.center().y;
                ui.painter()
                    .circle_filled(pos2(rect.min.x + 16.0, y), 3.5, run_color(&run));
                let when = crate::ui::kit::ago(run.started_at);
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
                if !ui.rect_contains_pointer(rect) {
                    ui.painter().text(
                        pos2(rect.max.x - 12.0, y),
                        Align2::RIGHT_CENTER,
                        when,
                        font::sans(11.0),
                        c::DIM,
                    );
                }
                let resp = resp.on_hover_text(run.headline());
                if resp.clicked() {
                    out.push(Action::OpenRun(run.id));
                }
                let report = crate::actions::ReportRun::Test(run.id);
                resp.context_menu(|ui| export_menu(ui, report, out));
                run_more(ui, rect, report, out);
            }
        });
}

/// Load tests under the functional ones, with a LOAD chip.
fn load_rows(ui: &mut Ui, state: &AppState, query: &str, out: &mut Vec<Action>) {
    let tests: Vec<_> = state
        .tests
        .load
        .tests
        .iter()
        .filter(|t| query.is_empty() || t.name.to_lowercase().contains(query))
        .map(|t| (t.id, t.name.clone()))
        .collect();
    for (id, name) in tests {
        let selected = state.tests.load.selected == Some(id);
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
        if selected {
            ui.painter().rect_filled(rect, 0, c::INPUT);
            ui.painter()
                .rect_filled(Rect::from_min_size(rect.min, vec2(2.0, rect.height())), 0, c::ACCENT);
        } else if resp.hovered() || resp.context_menu_opened() {
            ui.painter().rect_filled(rect, 0, c::INPUT.gamma_multiply(0.5));
        }
        let y = rect.center().y;
        let chip = Rect::from_min_size(pos2(rect.min.x + 12.0, y - 8.0), vec2(30.0, 16.0));
        ui.painter().rect_filled(chip, 3, tint(c::INFO, 34));
        ui.painter().text(
            chip.center(),
            Align2::CENTER_CENTER,
            "LOAD",
            font::mono_strong(9.0),
            c::INFO,
        );
        let running = state.tests.load.is_running(id);
        let right = match (running, state.tests.load.last_run(id)) {
            (true, _) => Some(("live".to_string(), c::ACCENT)),
            (false, Some(r)) => Some((format!("#{}", r.number), load_color(r))),
            (false, None) => Some(("new".to_string(), c::ACCENT)),
        };
        // While hovered the ⋯ takes the place of the run number.
        let right = right.filter(|_| !ui.rect_contains_pointer(rect));
        let name_x = chip.max.x + 8.0;
        let g = elided(
            ui,
            &name,
            font::sans(font::BODY),
            if selected { c::TEXT } else { c::SOFT },
            rect.max.x - 12.0 - 52.0 - name_x,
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
            out.push(Action::SelectLoadTest(id));
        }
        let can_run = state.tests.load.running.is_none();
        resp.context_menu(|ui| load_menu(ui, id, can_run, out));
        let btn = Rect::from_center_size(rect.right_center() - vec2(18.0, 0.0), vec2(22.0, 20.0));
        menu::more_button(ui, rect, btn, false, ui.id().with(("load_more", id)), |ui| {
            load_menu(ui, id, can_run, out)
        });
    }
}

fn suite_menu(ui: &mut egui::Ui, id: funnel_domain::testing::SuiteId, running: bool, out: &mut Vec<Action>) {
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
}

fn load_menu(ui: &mut egui::Ui, id: funnel_domain::loadtest::LoadTestId, can_run: bool, out: &mut Vec<Action>) {
    ui.spacing_mut().item_spacing.y = 0.0;
    if menu::item(ui, "Run", "", can_run) {
        out.push(Action::RunLoadTest(id));
    }
    if menu::item(ui, "Rename…", "", true) {
        out.push(Action::AskRename(RenameTarget::LoadTest(id)));
    }
    menu::sep(ui);
    if menu::danger_item(ui, "Delete load test…", "") {
        out.push(Action::AskDelete(DeleteTarget::LoadTest(id)));
    }
}

fn load_run_row(ui: &mut Ui, state: &AppState, run: &LoadRun, out: &mut Vec<Action>) {
    let selected = state.tests.load.report == Some(run.id);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
    if selected {
        ui.painter().rect_filled(rect, 0, c::INPUT);
    } else if resp.hovered() {
        ui.painter().rect_filled(rect, 0, c::INPUT.gamma_multiply(0.5));
    }
    let y = rect.center().y;
    ui.painter()
        .circle_filled(pos2(rect.min.x + 16.0, y), 3.5, load_color(run));
    let when_w = 70.0;
    let g = elided(
        ui,
        &format!("{} #{}", run.name, run.number),
        font::sans(font::BODY),
        c::SOFT,
        rect.max.x - 12.0 - when_w - (rect.min.x + 28.0),
    );
    ui.painter()
        .galley(pos2(rect.min.x + 28.0, y - g.size().y / 2.0), g, c::SOFT);
    if !ui.rect_contains_pointer(rect) {
        ui.painter().text(
            pos2(rect.max.x - 12.0, y),
            Align2::RIGHT_CENTER,
            crate::ui::kit::ago(run.started_at),
            font::sans(11.0),
            c::DIM,
        );
    }
    let resp = resp.on_hover_text(run.headline());
    if resp.clicked() {
        out.push(Action::OpenLoadRun(run.id));
    }
    let report = crate::actions::ReportRun::Load(run.id);
    resp.context_menu(|ui| export_menu(ui, report, out));
    run_more(ui, rect, report, out);
}

/// ⋯ on a hovered run: the same menu as right-click (export, delete), over its time.
fn run_more(ui: &mut Ui, rect: Rect, report: crate::actions::ReportRun, out: &mut Vec<Action>) {
    let btn = Rect::from_center_size(rect.right_center() - vec2(18.0, 0.0), vec2(22.0, 20.0));
    menu::more_button(
        ui,
        rect,
        btn,
        false,
        ui.id().with(("run_more", format!("{report:?}"))),
        |ui| export_menu(ui, report, out),
    );
}

/// Right-click on a run in Recent runs (20.1).
fn export_menu(ui: &mut egui::Ui, run: crate::actions::ReportRun, out: &mut Vec<Action>) {
    use crate::actions::ReportFormat;
    use crate::ui::shell::menu;
    ui.spacing_mut().item_spacing.y = 0.0;
    if menu::item(
        ui,
        "Export report (PDF)…",
        &crate::ui::views::report_export::shift_shortcut(),
        true,
    ) {
        out.push(Action::ExportReport(run, ReportFormat::Pdf));
    }
    if menu::item(ui, "Export as HTML…", "", true) {
        out.push(Action::ExportReport(run, ReportFormat::Html));
    }
    if menu::item(ui, "Export as JSON…", "", true) {
        out.push(Action::ExportReport(run, ReportFormat::Json));
    }
    if menu::item(ui, "Export as CSV…", "", true) {
        out.push(Action::ExportReport(run, ReportFormat::Csv));
    }
    menu::sep(ui);
    if menu::item(ui, "Copy summary", "", true) {
        out.push(Action::ExportReport(run, ReportFormat::Summary));
    }
    if matches!(run, crate::actions::ReportRun::Load(_)) && menu::item(ui, "Copy terminal output", "", true) {
        out.push(Action::ExportReport(run, ReportFormat::Terminal));
    }
    menu::sep(ui);
    if menu::danger_item(ui, "Delete report…", "") {
        out.push(Action::AskDelete(crate::state::DeleteTarget::Report(run)));
    }
}

fn load_color(run: &LoadRun) -> egui::Color32 {
    if run.passed() {
        c::OK
    } else if run.cancelled {
        c::MUTED
    } else {
        c::ERR
    }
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
