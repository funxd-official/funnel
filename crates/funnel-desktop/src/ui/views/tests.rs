//! Tests (screen 17). The editor lists a suite's steps with their checks;
//! the report shows a run like the mock: summary, filter, and the failed
//! assertions with what was actually received.

use crate::actions::Action;
use crate::state::{AppState, CaseFilter, DeleteTarget, RenameTarget};
use crate::ui::kit::{
    badge, caption, checkbox, elided, empty_state, icons::Icon, input, link_within, muted, plural, secondary_button,
    segmented, small_link, unit_input,
};
use crate::ui::theme::{badge_color, c, font, shortcut, stroke, tint, BORDER_45, FILL_8};
use chrono::{Local, Utc};
use egui::{pos2, vec2, Align2, Color32, Frame, Margin, Rect, RichText, Sense, Stroke, StrokeKind, Ui};
use funnel_domain::response::format_ms;
use funnel_domain::testing::{Assertion, Capture, CaseOutcome, CaseResult, Op, SuiteId, Target};
use funnel_domain::{CollectionId, Node, RequestId, RequestKind, TestRun, TestStep, TestSuite};
use std::collections::HashMap;

const PAD: i8 = 24;

/// What the editor needs to know about a request a step points at.
#[derive(Clone)]
struct RequestInfo {
    collection: CollectionId,
    id: RequestId,
    name: String,
    badge: String,
    place: String,
    websocket: bool,
}

pub fn show(ui: &mut Ui, state: &mut AppState, out: &mut Vec<Action>) {
    if state.tests.load.selected.is_some() {
        super::load::show(ui, state, out);
        if state.tests.load.selected.is_some() {
            return;
        }
    }
    let nothing = state.tests.suites.is_empty() && state.tests.runs.is_empty();
    if nothing && !state.tests.load.tests.is_empty() {
        let first = state.tests.load.tests[0].id;
        state.tests.load.selected = Some(first);
        super::load::show(ui, state, out);
        return;
    }
    if nothing {
        ui.add_space(ui.available_height() * 0.28);
        let (primary, load) = empty_state(
            ui,
            Icon::Tests,
            "No tests yet",
            "A test sends requests from your collections in order and checks each response: status, time, \
             or a field in the body. A load test sends one request many times and measures how it holds up.",
            Some("+ New test"),
            Some("New load test"),
        );
        if primary {
            out.push(Action::NewTestSuite);
        }
        if load {
            out.push(Action::NewLoadTest(None));
        }
        return;
    }

    let selected = state
        .tests
        .selected
        .filter(|id| state.tests.suite(*id).is_some())
        .or_else(|| state.tests.suites.first().map(|s| s.id));
    state.tests.selected = selected;

    // A report is shown when asked for, or live while the selected suite runs.
    let live = state
        .tests
        .running
        .as_ref()
        .filter(|r| Some(r.suite) == selected && state.tests.report.is_none())
        .map(|r| (r.partial.clone(), r.total));
    if let Some((partial, total)) = live {
        let suite = selected.and_then(|id| state.tests.suite(id)).cloned();
        let run = partial.unwrap_or_else(|| empty_run(suite.as_ref()));
        report(ui, state, &run, Some(total), out);
        return;
    }
    if let Some(run) = state.tests.report.and_then(|id| state.tests.run(id)).cloned() {
        report(ui, state, &run, None, out);
        return;
    }
    match selected {
        Some(id) => editor(ui, state, id, out),
        None => {
            ui.add_space(ui.available_height() * 0.3);
            ui.vertical_centered(|ui| muted(ui, "Pick a test on the left, or open a report under Recent runs."));
        }
    }
}

fn empty_run(suite: Option<&TestSuite>) -> TestRun {
    TestRun {
        id: Default::default(),
        suite: suite.map(|s| s.id).unwrap_or_default(),
        suite_name: suite.map(|s| s.name.clone()).unwrap_or_default(),
        number: 0,
        started_at: Utc::now(),
        duration_ms: 0.0,
        environment: None,
        iterations: suite.map_or(1, |s| s.iterations),
        cases: Vec::new(),
        cancelled: false,
    }
}

// ---------------------------------------------------------------- editor

fn editor(ui: &mut Ui, state: &mut AppState, id: SuiteId, out: &mut Vec<Action>) {
    let requests = request_index(state);
    let running = state.tests.running.is_some();
    let last = state
        .tests
        .last_run(id)
        .map(|r| (r.id, r.headline(), r.summary().failed > 0));
    let env = state.envs.active_env().map(|e| e.name.clone());
    let Some(suite) = state.tests.suites.iter_mut().find(|s| s.id == id) else {
        return;
    };
    let before = suite.clone();

    // Header: name + what will happen, then the one primary action.
    Frame::new()
        .inner_margin(Margin {
            left: PAD,
            right: PAD,
            top: 16,
            bottom: 14,
        })
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    let reserve = if last.is_some() { 520.0 } else { 340.0 };
                    ui.horizontal(|ui| {
                        super::common::elided_title(ui, &suite.name, 18.0, reserve);
                        if small_link(ui, "Rename", c::MUTED).clicked() {
                            out.push(Action::AskRename(RenameTarget::TestSuite(id)));
                        }
                    });
                    let mut parts = vec![
                        plural(suite.steps.len(), "step"),
                        plural(suite.assertion_count(), "check"),
                    ];
                    if suite.iterations > 1 {
                        parts.push(format!("runs {} times", suite.iterations));
                    }
                    parts.push(format!("in {}", env.as_deref().unwrap_or("no environment")));
                    // The Run row is beside it: a long environment name is cut before it.
                    let (text, font) = (parts.join(" · "), font::sans(font::SMALL + 0.5));
                    super::common::elided_text(ui, &text, font, c::MUTED, reserve - 60.0);
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let can_run = !suite.steps.is_empty() && !running;
                    if crate::ui::kit::primary_button_enabled(ui, &format!("▶ Run  {}", shortcut("↵")), can_run)
                        .on_hover_text(if running {
                            "Another test is running"
                        } else if suite.steps.is_empty() {
                            "Add a step first"
                        } else {
                            "Run all steps and open the report"
                        })
                        .clicked()
                        && can_run
                    {
                        out.push(Action::RunSuite(id));
                    }
                    ui.label(RichText::new("times").font(font::sans(12.0)).color(c::MUTED));
                    let mut text = suite.iterations.to_string();
                    if unit_input(ui, &mut text, "", "1")
                        .on_hover_text("How many times the whole list runs")
                        .changed()
                    {
                        if let Ok(n) = text.trim().parse::<u32>() {
                            suite.iterations = n.clamp(1, 1000);
                        }
                    }
                    ui.label(RichText::new("Run").font(font::sans(12.0)).color(c::MUTED));
                    if let Some((run, headline, failed)) = &last {
                        let color = if *failed { c::ERR } else { c::OK };
                        if small_link(ui, &format!("Last: {headline}"), color).clicked() {
                            out.push(Action::OpenRun(*run));
                        }
                    }
                });
            });
        });
    crate::ui::kit::hline(ui);

    egui::ScrollArea::vertical()
        .id_salt(("suite", id.to_string()))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            Frame::new().inner_margin(Margin::symmetric(PAD, 16)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 10.0;
                if suite.steps.is_empty() {
                    muted(
                        ui,
                        "Add the requests to run, in order. Each one gets a check that it succeeds; add more checks as you need.",
                    );
                }
                let count = suite.steps.len();
                let mut action: Option<StepAction> = None;
                for (i, step) in suite.steps.iter_mut().enumerate() {
                    if let Some(a) = step_card(ui, i, count, step, &requests, out) {
                        action = Some(a);
                    }
                }
                match action {
                    Some(StepAction::Up(i)) if i > 0 => suite.steps.swap(i, i - 1),
                    Some(StepAction::Down(i)) if i + 1 < count => suite.steps.swap(i, i + 1),
                    Some(StepAction::Remove(i)) => {
                        suite.steps.remove(i);
                    }
                    _ => {}
                }
                ui.add_space(2.0);
                add_step(ui, suite, &requests, &mut state.tests.step_query);
                ui.add_space(18.0);
                ui.horizontal(|ui| {
                    if small_link(ui, "Delete this test…", c::ERR).clicked() {
                        out.push(Action::AskDelete(DeleteTarget::TestSuite(id)));
                    }
                });
            });
        });

    if *suite != before {
        state.mark_suite_dirty(id);
    }
}

enum StepAction {
    Up(usize),
    Down(usize),
    Remove(usize),
}

fn step_card(
    ui: &mut Ui,
    i: usize,
    count: usize,
    step: &mut TestStep,
    requests: &HashMap<RequestId, RequestInfo>,
    out: &mut Vec<Action>,
) -> Option<StepAction> {
    let mut action = None;
    let info = requests.get(&step.request);
    Frame::new()
        .fill(c::PANEL)
        .stroke(stroke(1.0, c::LINE))
        .corner_radius(6)
        .inner_margin(Margin::symmetric(14, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            // Title row: number, request, and the step's own actions.
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::hover());
                ui.painter().circle_filled(r.center(), 11.0, c::INPUT);
                ui.painter().text(
                    r.center(),
                    Align2::CENTER_CENTER,
                    (i + 1).to_string(),
                    font::mono_strong(11.0),
                    c::SOFT,
                );
                match info {
                    Some(info) => {
                        badge(ui, &info.badge);
                        // Room for the step's own actions, and the WebSocket note.
                        let after = if info.websocket { 350.0 } else { 115.0 };
                        let w = (ui.available_width() - after).max(0.0) * 0.6;
                        if link_within(ui, &info.name, c::TEXT, font::sans(font::BODY), w)
                            .on_hover_text("Open request")
                            .clicked()
                        {
                            out.push(Action::OpenRequest {
                                collection: info.collection,
                                request: info.id,
                                preview: false,
                            });
                        }
                        super::common::elided_text(ui, &info.place, font::sans(font::SMALL + 0.5), c::MUTED, after);
                        if info.websocket {
                            ui.label(
                                RichText::new("WebSocket steps aren't supported yet")
                                    .font(font::sans(11.5))
                                    .color(c::ERR),
                            );
                        }
                    }
                    None => {
                        ui.label(
                            RichText::new("This request was deleted — remove the step or pick another")
                                .font(font::sans(12.0))
                                .color(c::ERR),
                        );
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    if small_link(ui, "Remove", c::MUTED).clicked() {
                        action = Some(StepAction::Remove(i));
                    }
                    if i + 1 < count && small_link(ui, "↓", c::MUTED).on_hover_text("Move down").clicked() {
                        action = Some(StepAction::Down(i));
                    }
                    if i > 0 && small_link(ui, "↑", c::MUTED).on_hover_text("Move up").clicked() {
                        action = Some(StepAction::Up(i));
                    }
                });
            });

            ui.add_space(2.0);
            caption(ui, "Checks");
            let mut remove = None;
            for (a, assertion) in step.assertions.iter_mut().enumerate() {
                if assertion_row(ui, (step.id.to_string(), a), assertion) {
                    remove = Some(a);
                }
            }
            if let Some(a) = remove {
                step.assertions.remove(a);
            }
            if step.assertions.is_empty() {
                muted(ui, "No checks: this step only has to get a response.");
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 16.0;
                if small_link(ui, "+ Status succeeds", c::ACCENT).clicked() {
                    step.assertions.push(Assertion::succeeds());
                }
                if small_link(ui, "+ Response time", c::ACCENT).clicked() {
                    step.assertions.push(Assertion {
                        target: Target::ResponseTime,
                        op: Op::LessThan,
                        expected: "1000".into(),
                        enabled: true,
                    });
                }
                if small_link(ui, "+ Body field", c::ACCENT).clicked() {
                    step.assertions.push(Assertion {
                        target: Target::Body(String::new()),
                        op: Op::Equals,
                        expected: String::new(),
                        enabled: true,
                    });
                }
                if small_link(ui, "+ Header", c::ACCENT).clicked() {
                    step.assertions.push(Assertion {
                        target: Target::Header("content-type".into()),
                        op: Op::Contains,
                        expected: "json".into(),
                        enabled: true,
                    });
                }
            });

            if !step.captures.is_empty() {
                ui.add_space(4.0);
                caption(ui, "Save for later steps");
            }
            let mut remove = None;
            for (k, capture) in step.captures.iter_mut().enumerate() {
                if capture_row(ui, capture) {
                    remove = Some(k);
                }
            }
            if let Some(k) = remove {
                step.captures.remove(k);
            }
            if small_link(ui, "+ Capture a value from the response as {{variable}}", c::MUTED).clicked() {
                step.captures.push(Capture {
                    variable: String::new(),
                    path: String::new(),
                });
            }
        });
    action
}

/// `[✓] [body ▾] [data.id] [equals ▾] [usr_1] ×`. Returns true to remove.
fn assertion_row(ui: &mut Ui, salt: (String, usize), a: &mut Assertion) -> bool {
    let mut remove = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        checkbox(ui, &mut a.enabled).on_hover_text("Turn this check on or off");
        let kinds = [(0, "status"), (1, "response time"), (2, "body field"), (3, "header")];
        let mut kind = match a.target {
            Target::Status => 0,
            Target::ResponseTime => 1,
            Target::Body(_) => 2,
            Target::Header(_) => 3,
        };
        let before = kind;
        egui::ComboBox::from_id_salt(("target", &salt))
            .icon(crate::ui::kit::caret)
            .width(120.0)
            .selected_text(RichText::new(kinds[kind].1).font(font::sans(12.5)))
            .show_ui(ui, |ui| {
                for (k, label) in kinds {
                    ui.selectable_value(&mut kind, k, label);
                }
            });
        if kind != before {
            *a = match kind {
                0 => Assertion::succeeds(),
                1 => Assertion {
                    target: Target::ResponseTime,
                    op: Op::LessThan,
                    expected: "1000".into(),
                    enabled: true,
                },
                2 => Assertion {
                    target: Target::Body(String::new()),
                    op: Op::Equals,
                    expected: String::new(),
                    enabled: true,
                },
                _ => Assertion {
                    target: Target::Header(String::new()),
                    op: Op::Equals,
                    expected: String::new(),
                    enabled: true,
                },
            };
        }
        match &mut a.target {
            Target::Body(path) => {
                input(ui, path, 160.0, true, "data.items[0].id");
            }
            Target::Header(name) => {
                input(ui, name, 140.0, true, "content-type");
            }
            _ => {}
        }
        let ops = Op::for_target(&a.target);
        if !ops.contains(&a.op) {
            a.op = ops[0];
        }
        egui::ComboBox::from_id_salt(("op", &salt))
            .icon(crate::ui::kit::caret)
            .width(96.0)
            .selected_text(RichText::new(a.op.label()).font(font::sans(12.5)))
            .show_ui(ui, |ui| {
                for op in ops {
                    ui.selectable_value(&mut a.op, *op, op.label());
                }
            });
        if a.op.takes_value() {
            match a.target {
                Target::ResponseTime => {
                    unit_input(ui, &mut a.expected, "ms", "1000");
                }
                Target::Status => {
                    input(ui, &mut a.expected, 110.0, true, "200 or OK");
                }
                _ => {
                    input(ui, &mut a.expected, 180.0, true, "expected value");
                }
            }
        }
        if small_link(ui, "×", c::MUTED).on_hover_text("Remove check").clicked() {
            remove = true;
        }
    });
    remove
}

/// `body. [token] → {{ [token] }}`. Returns true to remove.
fn capture_row(ui: &mut Ui, cap: &mut Capture) -> bool {
    let mut remove = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.label(RichText::new("body.").font(font::mono(12.5)).color(c::MUTED));
        input(ui, &mut cap.path, 180.0, true, "data.token");
        ui.label(RichText::new("→  {{").font(font::mono(12.5)).color(c::ACCENT));
        input(ui, &mut cap.variable, 120.0, true, "token");
        ui.label(RichText::new("}}").font(font::mono(12.5)).color(c::ACCENT));
        if small_link(ui, "×", c::MUTED).on_hover_text("Remove").clicked() {
            remove = true;
        }
    });
    remove
}

/// "+ Add step" with a searchable list of every request.
fn add_step(ui: &mut Ui, suite: &mut TestSuite, requests: &HashMap<RequestId, RequestInfo>, query: &mut String) {
    let resp = secondary_button(ui, "+ Add step");
    let popup = ui.make_persistent_id("add_step");
    if resp.clicked() {
        query.clear();
        ui.memory_mut(|m| m.toggle_popup(popup));
    }
    egui::popup_below_widget(ui, popup, &resp, egui::PopupCloseBehavior::CloseOnClickOutside, |ui| {
        ui.set_width(420.0);
        ui.spacing_mut().item_spacing.y = 2.0;
        let r = input(ui, query, 404.0, false, "Search requests…");
        r.request_focus();
        let q = query.trim().to_lowercase();
        let mut list: Vec<&RequestInfo> = requests
            .values()
            .filter(|i| !i.websocket)
            .filter(|i| q.is_empty() || i.name.to_lowercase().contains(&q) || i.place.to_lowercase().contains(&q))
            .collect();
        list.sort_by(|a, b| (&a.place, &a.name).cmp(&(&b.place, &b.name)));
        egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
            if list.is_empty() {
                muted(ui, "No HTTP or gRPC requests match. Create them in Collections first.");
            }
            for info in list {
                let (rect, row) = ui.allocate_exact_size(vec2(404.0, 30.0), Sense::click());
                if row.hovered() {
                    ui.painter().rect_filled(rect, 3, c::INPUT);
                }
                ui.painter().text(
                    rect.left_center() + vec2(8.0, 0.0),
                    Align2::LEFT_CENTER,
                    &info.badge,
                    font::mono_strong(font::CAPTION),
                    badge_color(&info.badge),
                );
                let g = elided(ui, &info.name, font::sans(font::BODY), c::TEXT, 200.0);
                ui.painter()
                    .galley(rect.left_center() + vec2(52.0, -g.size().y / 2.0), g, c::TEXT);
                let p = elided(ui, &info.place, font::sans(11.0), c::DIM, 140.0);
                ui.painter().galley(
                    pos2(rect.max.x - 8.0 - p.size().x, rect.center().y - p.size().y / 2.0),
                    p,
                    c::DIM,
                );
                if row.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    suite.steps.push(TestStep::new(info.collection, info.id));
                    ui.memory_mut(|m| m.close_popup());
                }
            }
        });
    });
}

fn request_index(state: &AppState) -> HashMap<RequestId, RequestInfo> {
    fn walk(
        nodes: &[Node],
        collection: CollectionId,
        trail: &mut Vec<String>,
        out: &mut HashMap<RequestId, RequestInfo>,
    ) {
        for n in nodes {
            match n {
                Node::Request(r) => {
                    out.insert(
                        r.id,
                        RequestInfo {
                            collection,
                            id: r.id,
                            name: r.name.clone(),
                            badge: r.badge().to_string(),
                            place: trail.join(" › "),
                            websocket: matches!(r.kind, RequestKind::WebSocket(_)),
                        },
                    );
                }
                Node::Folder(f) => {
                    trail.push(f.name.clone());
                    walk(&f.children, collection, trail, out);
                    trail.pop();
                }
            }
        }
    }
    let mut out = HashMap::new();
    for c in &state.collections {
        let mut trail = vec![c.name.clone()];
        walk(&c.nodes, c.id, &mut trail, &mut out);
    }
    out
}

// ---------------------------------------------------------------- report

fn report(ui: &mut Ui, state: &mut AppState, run: &TestRun, live_total: Option<usize>, out: &mut Vec<Action>) {
    let summary = run.summary();
    let suite_exists = state.tests.suite(run.suite).is_some();
    let steps: Vec<Option<(CollectionId, RequestId)>> = state
        .tests
        .suite(run.suite)
        .map(|s| s.steps.iter().map(|st| Some((st.collection, st.request))).collect())
        .unwrap_or_default();

    // Header.
    Frame::new()
        .inner_margin(Margin {
            left: PAD,
            right: PAD,
            top: 16,
            bottom: 14,
        })
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                super::common::header_row(
                    ui,
                    out,
                    |ui, _| {
                        if let Some(env) = &run.environment {
                            env_chip(ui, env);
                        }
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 4.0;
                            let title = if live_total.is_some() {
                                format!("{} · running", run.suite_name)
                            } else {
                                format!("{} · Run #{}", run.suite_name, run.number)
                            };
                            super::common::elided_title(ui, &title, 18.0, 0.0);
                            let started = run.started_at.with_timezone(&Local).format("%-d %b %H:%M");
                            let line = format!(
                                "Functional test · {} · started {started}{}",
                                plural(run.iterations as usize, "iteration"),
                                if run.cancelled { " · stopped early" } else { "" }
                            );
                            let job =
                                egui::text::LayoutJob::simple_singleline(line, font::sans(font::SMALL + 0.5), c::MUTED);
                            super::common::elided_line(ui, job, ui.available_width());
                        });
                    },
                    |ui, out| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        if live_total.is_some() {
                            if crate::ui::kit::danger_outline_button(ui, "■ Stop").clicked() {
                                out.push(Action::StopTestRun);
                            }
                        } else {
                            let can_run = suite_exists && state.tests.running.is_none();
                            if crate::ui::kit::primary_button_enabled(
                                ui,
                                &format!("Run again  {}", shortcut("↵")),
                                can_run,
                            )
                            .clicked()
                                && can_run
                            {
                                out.push(Action::RunSuite(run.suite));
                            }
                            super::report_export::export_button(ui, crate::actions::ReportRun::Test(run.id), out);
                            if suite_exists && secondary_button(ui, "Edit test").clicked() {
                                out.push(Action::SelectSuite(run.suite));
                            }
                        }
                    },
                );
            });
        });
    if let Some(total) = live_total {
        let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 2.0), Sense::hover());
        ui.painter().rect_filled(bar, 0, c::LINE);
        let done = run.cases.len() as f32 / total.max(1) as f32;
        ui.painter().rect_filled(
            Rect::from_min_size(bar.min, vec2(bar.width() * done.min(1.0), 2.0)),
            0,
            c::ACCENT,
        );
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
    } else {
        crate::ui::kit::hline(ui);
    }

    egui::ScrollArea::vertical()
        .id_salt(("report", run.id.to_string()))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            Frame::new().inner_margin(Margin::symmetric(PAD, 16)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 12.0;
                summary_card(ui, run, live_total);

                // Filter.
                ui.horizontal(|ui| {
                    let all = format!("All {}", run.cases.len());
                    let passed = format!("Passed {}", summary.passed);
                    let failed = format!("Failed {}", summary.failed + summary.skipped);
                    segmented(
                        ui,
                        &mut state.tests.filter,
                        &[
                            (CaseFilter::All, all.as_str()),
                            (CaseFilter::Passed, passed.as_str()),
                            (CaseFilter::Failed, failed.as_str()),
                        ],
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if !run.cases.is_empty() {
                            muted(ui, "Click a row for details");
                        }
                    });
                });

                let filter = state.tests.filter;
                let cases: Vec<&CaseResult> = run.cases.iter().filter(|c| filter.accepts(c.outcome)).collect();
                if cases.is_empty() {
                    muted(
                        ui,
                        if run.cases.is_empty() {
                            "Waiting for the first step…"
                        } else {
                            "Nothing here with this filter."
                        },
                    );
                    return;
                }
                Frame::new()
                    .stroke(stroke(1.0, c::LINE))
                    .corner_radius(6)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for (n, case) in cases.into_iter().enumerate() {
                            if n > 0 {
                                crate::ui::kit::hline(ui);
                            }
                            let key = (case.step, case.iteration);
                            let open = state.tests.expanded.contains(&key);
                            if case_row(ui, case, run.iterations > 1, open) {
                                if open {
                                    state.tests.expanded.remove(&key);
                                } else {
                                    state.tests.expanded.insert(key);
                                }
                            }
                            if open {
                                case_detail(ui, case, steps.get(case.step).copied().flatten(), out);
                            }
                        }
                    });
            });
        });
}

fn env_chip(ui: &mut Ui, env: &str) {
    // A quarter of the row at most: the title and the buttons keep their room.
    let most = (ui.available_width() * 0.25).clamp(90.0, 220.0);
    let g = elided(ui, env, font::sans(12.0), c::TEXT, most);
    let cut = g.elided;
    let (r, resp) = ui.allocate_exact_size(vec2(g.size().x + 30.0, 24.0), Sense::hover());
    if cut {
        resp.on_hover_text(env);
    }
    ui.painter().rect(
        r,
        4,
        tint(c::ACCENT, FILL_8),
        stroke(1.0, tint(c::ACCENT, BORDER_45)),
        StrokeKind::Inside,
    );
    ui.painter()
        .circle_filled(r.left_center() + vec2(11.0, 0.0), 3.5, c::ACCENT);
    ui.painter()
        .galley(r.left_center() + vec2(20.0, -g.size().y / 2.0), g, c::TEXT);
    ui.add_space(6.0);
}

fn summary_card(ui: &mut Ui, run: &TestRun, live_total: Option<usize>) {
    let s = run.summary();
    Frame::new()
        .fill(c::PANEL)
        .stroke(stroke(1.0, c::LINE))
        .corner_radius(6)
        .inner_margin(Margin::symmetric(20, 16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 18.0;
                donut(ui, s.passed, s.failed + s.skipped, live_total);
                ui.vertical(|ui| {
                    ui.add_space(26.0);
                    let total = run.cases.len().max(1) as f32;
                    legend(ui, c::OK, "Passed", s.passed, s.passed as f32 / total);
                    legend(ui, c::ERR, "Failed", s.failed, s.failed as f32 / total);
                    if s.skipped > 0 {
                        legend(ui, c::MUTED, "Skipped", s.skipped, s.skipped as f32 / total);
                    }
                });
                let (sep, _) = ui.allocate_exact_size(vec2(1.0, 104.0), Sense::hover());
                ui.painter().vline(sep.center().x, sep.y_range(), stroke(1.0, c::LINE));
                let w = ((ui.available_width() - 36.0) / 3.0).max(120.0);
                metric(ui, w, "Duration", &format_ms(run.duration_ms), "");
                metric(
                    ui,
                    w,
                    "Avg response",
                    &if s.finished() > 0 {
                        format_ms(s.avg_ms)
                    } else {
                        "—".into()
                    },
                    &if s.finished() > 0 {
                        format!("p95 {}", format_ms(s.p95_ms))
                    } else {
                        String::new()
                    },
                );
                metric(
                    ui,
                    w,
                    "Checks",
                    &format!("{} / {}", s.assertions_passed, s.assertions_total),
                    &format!(
                        "{} · {} failed",
                        plural(run.iterations as usize, "iteration"),
                        s.assertions_total - s.assertions_passed
                    ),
                );
            });
        });
}

/// Ring of passed vs. failed with the finished count in the middle.
fn donut(ui: &mut Ui, passed: usize, failed: usize, live_total: Option<usize>) {
    let (rect, _) = ui.allocate_exact_size(vec2(104.0, 104.0), Sense::hover());
    let center = rect.center();
    let radius = 46.0;
    let width: f32 = 9.0;
    let total = passed + failed;
    let arc = |from: f32, to: f32, color: Color32| {
        let steps = ((to - from) * 40.0).ceil().max(2.0) as usize;
        let points: Vec<_> = (0..=steps)
            .map(|k| {
                let t = from + (to - from) * k as f32 / steps as f32;
                let a = -std::f32::consts::FRAC_PI_2 + t * std::f32::consts::TAU;
                center + vec2(a.cos(), a.sin()) * radius
            })
            .collect();
        ui.painter().add(egui::Shape::line(points, Stroke::new(width, color)));
    };
    arc(0.0, 1.0, c::LINE);
    if total > 0 {
        let ok = passed as f32 / total as f32;
        if ok > 0.0 {
            arc(0.0, ok, c::OK);
        }
        if ok < 1.0 {
            arc(ok, 1.0, c::ERR);
        }
    }
    let label = if live_total.is_some() { "Running" } else { "Finished" };
    ui.painter().text(
        center - vec2(0.0, 12.0),
        Align2::CENTER_CENTER,
        label,
        font::sans(11.0),
        c::MUTED,
    );
    let count = match live_total {
        Some(t) => format!("{total}/{t}"),
        None => total.to_string(),
    };
    ui.painter().text(
        center + vec2(0.0, 8.0),
        Align2::CENTER_CENTER,
        count,
        font::mono_strong(if live_total.is_some() { 16.0 } else { 22.0 }),
        c::TEXT,
    );
}

fn legend(ui: &mut Ui, color: Color32, label: &str, n: usize, share: f32) {
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(8.0, 16.0), Sense::hover());
        ui.painter().circle_filled(r.center(), 3.5, color);
        ui.label(RichText::new(label).font(font::sans(12.5)).color(c::SOFT));
        ui.add_space(8.0);
        ui.label(
            RichText::new(n.to_string())
                .font(font::mono_strong(13.0))
                .color(c::TEXT),
        );
        ui.label(
            RichText::new(format!("{}%", (share * 100.0).round() as i64))
                .font(font::mono(11.0))
                .color(c::DIM),
        );
    });
}

fn metric(ui: &mut Ui, w: f32, label: &str, value: &str, sub: &str) {
    ui.allocate_ui_with_layout(vec2(w, 104.0), egui::Layout::top_down(egui::Align::Min), |ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        ui.add_space(26.0);
        ui.label(RichText::new(label).font(font::sans(12.0)).color(c::MUTED));
        ui.label(RichText::new(value).font(font::mono_strong(20.0)).color(c::TEXT));
        if !sub.is_empty() {
            ui.label(RichText::new(sub).font(font::sans(11.0)).color(c::DIM));
        }
    });
}

/// One case. Returns true when clicked (toggle details).
fn case_row(ui: &mut Ui, case: &CaseResult, show_iteration: bool, open: bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
    if resp.hovered() || open {
        ui.painter().rect_filled(rect, 0, c::INPUT.gamma_multiply(0.45));
    }
    let y = rect.center().y;
    let (label, color) = match case.outcome {
        CaseOutcome::Passed => ("Passed", c::OK),
        CaseOutcome::Failed => ("Failed", c::ERR),
        CaseOutcome::Skipped => ("Skipped", c::MUTED),
    };
    let pill = Rect::from_min_size(pos2(rect.min.x + 14.0, y - 10.0), vec2(62.0, 20.0));
    ui.painter().rect_filled(pill, 3, tint(color, 40));
    ui.painter()
        .text(pill.center(), Align2::CENTER_CENTER, label, font::strong(11.0), color);

    let x = pill.max.x + 14.0;
    ui.painter().text(
        pos2(x, y),
        Align2::LEFT_CENTER,
        &case.badge,
        font::mono_strong(font::CAPTION),
        badge_color(&case.badge),
    );
    // Right first (status · time), so the name is cut with "…" before it.
    let mut right = rect.max.x - 14.0;
    if case.outcome != CaseOutcome::Skipped {
        let ok_status = case.error.is_none() && !case.status.starts_with(['4', '5']) && case.status != "UNAVAILABLE";
        let status_color = if ok_status && case.status == "OK" || case.status.starts_with(['2', '3']) {
            c::OK
        } else {
            c::ERR
        };
        let time = format!(" · {}", format_ms(case.duration_ms));
        let tg = ui.painter().layout_no_wrap(time, font::mono(11.5), c::DIM);
        let tw = tg.size().x;
        ui.painter()
            .galley(pos2(rect.max.x - 14.0 - tw, y - tg.size().y / 2.0), tg, c::DIM);
        let sg = crate::ui::kit::elided(ui, &case.status, font::mono(11.5), status_color, rect.width() * 0.3);
        right = rect.max.x - 14.0 - tw - sg.size().x;
        ui.painter()
            .galley(pos2(right, y - sg.size().y / 2.0), sg, status_color);
    }
    let mut where_ = format!("Step {}", case.step + 1);
    if show_iteration {
        where_.push_str(&format!(" · iteration {}", case.iteration));
    }
    let wg = ui.painter().layout_no_wrap(where_, font::sans(11.0), c::DIM);
    let name_max = right - 16.0 - wg.size().x - 12.0 - (x + 40.0);
    let name = crate::ui::kit::elided(ui, &case.request_name, font::sans(font::BODY), c::TEXT, name_max);
    let name_w = name.size().x;
    ui.painter()
        .galley(pos2(x + 40.0, y - name.size().y / 2.0), name, c::TEXT);
    ui.painter()
        .galley(pos2(x + 52.0 + name_w, y - wg.size().y / 2.0), wg, c::DIM);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

fn case_detail(ui: &mut Ui, case: &CaseResult, request: Option<(CollectionId, RequestId)>, out: &mut Vec<Action>) {
    Frame::new()
        .inner_margin(Margin {
            left: 90,
            right: 14,
            top: 2,
            bottom: 12,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let failing = case.outcome == CaseOutcome::Failed;
            let border = if failing { tint(c::ERR, BORDER_45) } else { c::LINE };
            Frame::new()
                .fill(c::CHROME)
                .stroke(stroke(1.0, border))
                .corner_radius(4)
                .inner_margin(Margin::symmetric(14, 10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 4.0;
                    if let Some(e) = &case.error {
                        ui.add(
                            egui::Label::new(RichText::new(e).font(font::sans(12.5)).color(if failing {
                                c::ERR
                            } else {
                                c::MUTED
                            }))
                            .wrap(),
                        );
                    }
                    for a in &case.assertions {
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            let (slot, _) = ui.allocate_exact_size(vec2(12.0, 16.0), Sense::hover());
                            let color = if a.passed { c::OK } else { c::ERR };
                            crate::ui::kit::icons::mark(ui.painter(), slot.center(), a.passed, color);
                            ui.label(RichText::new("assert").font(font::mono(12.0)).color(c::DIM));
                            ui.label(RichText::new(&a.description).font(font::mono(12.0)).color(c::TEXT));
                            if !a.passed {
                                ui.label(RichText::new("got").font(font::mono(12.0)).color(c::DIM));
                                ui.label(RichText::new(&a.actual).font(font::mono(12.0)).color(c::ERR));
                            }
                        });
                    }
                    if case.assertions.is_empty() && case.error.is_none() {
                        muted(ui, "No checks on this step.");
                    }
                    if let Some(body) = &case.body {
                        ui.add_space(4.0);
                        caption(ui, "Response body");
                        let preview: String = body.lines().take(12).collect::<Vec<_>>().join("\n");
                        ui.add(egui::Label::new(RichText::new(preview).font(font::mono(11.5)).color(c::SOFT)).wrap());
                    }
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 16.0;
                        if let Some((collection, request)) = request {
                            if small_link(ui, "Open request", c::ACCENT).clicked() {
                                out.push(Action::OpenRequest {
                                    collection,
                                    request,
                                    preview: false,
                                });
                            }
                        }
                        if let Some(body) = &case.body {
                            if small_link(ui, "Copy response", c::SOFT).clicked() {
                                out.push(Action::Copy(body.clone()));
                            }
                        }
                    });
                });
        });
}
