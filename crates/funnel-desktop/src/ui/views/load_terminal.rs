//! The Terminal under a load test (18.1–18.3, 20.5–20.6): one line when
//! closed. Open, it has a line per second while the test runs, and the
//! command with its numbers once it's done. Its top edge can be dragged.

use super::load::{clock, count, PAD};
use crate::actions::Action;
use crate::state::AppState;
use crate::ui::kit::{elided, muted, secondary_button};
use crate::ui::theme::{c, font, stroke};
use egui::text::{LayoutJob, TextFormat};
use egui::{pos2, vec2, Align, Align2, Color32, Frame, Layout, Margin, Rect, RichText, ScrollArea, Sense, Ui};
use funnel_domain::loadtest::{LoadRun, LoadSummary, Tick};
use funnel_domain::report::Report;
use funnel_domain::response::format_ms;

/// Height while closed, and of the title row while open.
const BAR_H: f32 = 40.0;
const DEFAULT_H: f32 = 240.0;
/// Dragged lower than this, it closes.
const MIN_H: f32 = 100.0;

pub enum Source<'a> {
    /// No numbers yet.
    Starting,
    Live(&'a LoadRun),
    Report(&'a LoadRun),
}

/// The page (`page`) with the Terminal under it.
pub fn show(ui: &mut Ui, state: &AppState, source: Source, out: &mut Vec<Action>, page: impl FnOnce(&mut Ui)) {
    let report = match &source {
        Source::Report(run) => {
            // Nothing was sent: nothing to show.
            if run.summary.count == 0 {
                page(ui);
                return;
            }
            true
        }
        _ => false,
    };
    let area = ui.available_rect_before_wrap();
    let id = egui::Id::new("load_terminal");
    let open = state.tests.load.terminal_open;
    let most = area.height().max(BAR_H);
    // While dragging, the edge follows the pointer before it's saved.
    let dragged = ui.data(|d| d.get_temp::<f32>(id));
    let wanted = dragged.or(state.settings.terminal_height).unwrap_or(DEFAULT_H);
    let height = match (open, dragged) {
        (false, _) => BAR_H,
        (true, Some(h)) => h.clamp(BAR_H, most),
        (true, None) => wanted.max(MIN_H).min(most),
    };
    let top = (area.bottom() - height).round();
    let above = Rect::from_min_max(area.min, pos2(area.right(), top));
    let panel = Rect::from_min_max(pos2(area.left(), top), area.max);
    if above.height() >= 1.0 {
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(above));
        child.set_clip_rect(above.intersect(ui.clip_rect()));
        page(&mut child);
    }

    ui.painter().rect_filled(panel, 0, c::CHROME);
    ui.painter().hline(
        panel.x_range(),
        top + 0.5,
        stroke(1.0, if open { c::LINE_STRONG } else { c::LINE }),
    );
    let bar = Rect::from_min_size(panel.min, vec2(panel.width(), BAR_H));
    let body = Rect::from_min_max(pos2(panel.left(), bar.bottom()), panel.max);
    let last = match &source {
        Source::Starting => "Waiting for the first calls…".to_string(),
        Source::Live(run) => match run.summary.timeline.split_last() {
            Some((tick, rest)) => line(rest.len(), tick).text,
            None => "Waiting for the first calls…".to_string(),
        },
        Source::Report(run) => finished(run),
    };
    ui.data_mut(|d| d.insert_temp(egui::Id::new("terminal_last"), last.clone()));
    title_row(ui, bar, open, report, &source, &last, out);
    if open && body.height() >= 1.0 {
        ui.painter()
            .hline(panel.x_range(), bar.bottom() + 0.5, stroke(1.0, c::LINE));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(body));
        child.set_clip_rect(body.intersect(ui.clip_rect()));
        text(&mut child, &source);
    }
    if open {
        edge(ui, id, area, panel, state.settings.terminal_height, out);
    }
    ui.allocate_rect(area, Sense::hover());
}

fn title_row(ui: &mut Ui, bar: Rect, open: bool, report: bool, source: &Source, last: &str, out: &mut Vec<Action>) {
    let mut row = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(bar.shrink2(vec2(PAD as f32, 0.0)))
            .layout(Layout::left_to_right(Align::Center)),
    );
    row.set_clip_rect(bar.intersect(ui.clip_rect()));
    row.spacing_mut().item_spacing.x = 10.0;
    let (arrow, _) = row.allocate_exact_size(vec2(10.0, 20.0), Sense::hover());
    crate::ui::shell::sidebar::chevron(&row, arrow.center(), !open);
    let title = row.add(
        egui::Label::new(RichText::new("Terminal").font(font::strong(12.5)).color(c::TEXT))
            .selectable(false)
            .sense(Sense::click()),
    );
    if title.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
        out.push(Action::ShowTerminal(!open));
    }
    row.with_layout(Layout::right_to_left(Align::Center), |ui| {
        if secondary_button(ui, if open { "Close" } else { "Open" }).clicked() {
            out.push(Action::ShowTerminal(!open));
        }
        if open {
            let copy = match source {
                Source::Report(run) => Some(Action::ExportReport(
                    crate::actions::ReportRun::Load(run.id),
                    crate::actions::ReportFormat::Terminal,
                )),
                Source::Live(run) if !run.summary.timeline.is_empty() => Some(Action::Copy(live_text(&run.summary))),
                _ => None,
            };
            if let Some(copy) = copy {
                if secondary_button(ui, "Copy").clicked() {
                    out.push(copy);
                }
            }
        }
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            let w = ui.available_width();
            if !open {
                let g = elided(ui, last, font::mono(12.0), c::SOFT, w);
                ui.add(egui::Label::new(g).selectable(false));
            } else if report {
                muted(ui, "Command and numbers, as ghz / oha print them");
            } else {
                muted(ui, "One line per second, newest at the bottom");
            }
        });
    });
}

/// The lines, only those in view laid out: an hour-long test has 3,600.
fn text(ui: &mut Ui, source: &Source) {
    let rows: Vec<LayoutJob> = match source {
        Source::Report(run) => report_lines(run),
        _ => Vec::new(),
    };
    let (n, salt, live) = match source {
        Source::Starting => {
            ui.painter().text(
                ui.max_rect().left_top() + vec2(PAD as f32, 12.0),
                Align2::LEFT_TOP,
                "Waiting for the first calls…",
                font::mono(12.0),
                c::DIM,
            );
            return;
        }
        Source::Live(run) => (run.summary.timeline.len(), run.id, true),
        Source::Report(run) => (rows.len(), run.id, false),
    };
    Frame::new()
        .inner_margin(Margin {
            left: PAD,
            right: 4,
            top: 10,
            bottom: 6,
        })
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            let row_h = ui.fonts(|f| f.row_height(&font::mono(12.0)));
            ScrollArea::both()
                .id_salt(("load_terminal", salt, live))
                .auto_shrink([false, false])
                .stick_to_bottom(live)
                .show_rows(ui, row_h, n, |ui, range| {
                    for i in range {
                        let job = match source {
                            Source::Live(run) => line(i, &run.summary.timeline[i]),
                            _ => rows[i].clone(),
                        };
                        ui.add(egui::Label::new(job).extend().selectable(true));
                    }
                });
        });
}

/// The handle on the top edge: drag to resize, double-click for the default
/// height, all the way down to close.
fn edge(ui: &mut Ui, id: egui::Id, area: Rect, panel: Rect, saved: Option<f32>, out: &mut Vec<Action>) {
    let top = panel.top();
    let handle = Rect::from_x_y_ranges(panel.x_range(), top - 3.0..=top + 7.0);
    let resp = ui.interact(handle, id, Sense::click_and_drag());
    let hot = resp.hovered() || resp.dragged();
    if hot {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
    }
    let color = match (resp.dragged(), hot) {
        (true, _) => c::ACCENT,
        (_, true) => c::MUTED,
        _ => c::DIM,
    };
    ui.painter().rect_filled(
        Rect::from_center_size(pos2(panel.center().x, top + 4.0), vec2(36.0, 3.0)),
        2,
        color,
    );
    if resp.double_clicked() {
        ui.data_mut(|d| d.remove::<f32>(id));
        if saved.is_some() {
            out.push(Action::SetTerminalHeight(None));
        }
        return;
    }
    if resp.dragged() {
        // A press that doesn't move is a click, not a new height.
        if resp.drag_delta().y != 0.0 || ui.data(|d| d.get_temp::<f32>(id)).is_some() {
            if let Some(p) = resp.interact_pointer_pos() {
                ui.data_mut(|d| d.insert_temp(id, area.bottom() - p.y));
            }
        }
    }
    // Also after a drag whose end was missed (another page was opened by key).
    if !resp.dragged() {
        match ui.data_mut(|d| d.remove_temp::<f32>(id)) {
            Some(h) if h < MIN_H => out.push(Action::ShowTerminal(false)),
            Some(h) => out.push(Action::SetTerminalHeight(Some(h.min(area.height()).round()))),
            None => {}
        }
    }
}

fn part(job: &mut LayoutJob, text: &str, color: Color32) {
    job.append(text, 0.0, TextFormat::simple(font::mono(12.0), color));
}

/// `1:20   412 requests, 2 failed  503 Service Unavailable`
fn line(second: usize, tick: &Tick) -> LayoutJob {
    let mut job = LayoutJob::default();
    part(&mut job, &format!("{}   ", clock(second as u64)), c::MUTED);
    let requests = if tick.calls == 1 { "request" } else { "requests" };
    part(&mut job, &format!("{} {requests}", count(tick.calls)), c::TEXT);
    if tick.failed > 0 {
        part(&mut job, ", ", c::TEXT);
        part(&mut job, &format!("{} failed", count(tick.failed)), c::ERR);
        if let Some(e) = &tick.error {
            // One line each, whatever the message has.
            part(
                &mut job,
                &format!("  {}", e.split_whitespace().collect::<Vec<_>>().join(" ")),
                c::SOFT,
            );
        }
    } else if tick.calls > 0 {
        part(&mut job, ", all OK", c::SOFT);
    }
    job
}

fn live_text(s: &LoadSummary) -> String {
    let lines: Vec<String> = s.timeline.iter().enumerate().map(|(i, t)| line(i, t).text).collect();
    lines.join("\n")
}

/// The closed row of a report.
fn finished(run: &LoadRun) -> String {
    let s = &run.summary;
    format!(
        "{} {}: {} OK, {} failed",
        if run.cancelled { "Stopped after" } else { "Finished in" },
        format_ms(s.duration_ms),
        count(s.count - s.failed.min(s.count)),
        count(s.failed)
    )
}

/// The same text as Copy terminal output.
fn report_lines(run: &LoadRun) -> Vec<LayoutJob> {
    let text = Report::from_load(run).terminal_text().unwrap_or_default();
    let mut command = true;
    text.lines()
        .map(|l| {
            let mut job = LayoutJob::default();
            command &= !l.is_empty();
            let heading = !l.starts_with(' ') && l.ends_with(':');
            let status = run
                .summary
                .statuses
                .iter()
                .find(|s| l.starts_with(&format!("  [{}] ", s.label)));
            let color = match status {
                Some(s) if s.ok => c::OK,
                Some(_) => c::ERR,
                None if command || heading => c::TEXT,
                None => c::SOFT,
            };
            part(&mut job, l, color);
            job
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_reads_like_a_sentence() {
        let tick = |calls, failed, error: Option<&str>| Tick {
            calls,
            failed,
            p95_ms: 0.0,
            p99_ms: None,
            error: error.map(Into::into),
        };
        assert_eq!(line(80, &tick(1412, 0, None)).text, "1:20   1,412 requests, all OK");
        assert_eq!(
            line(0, &tick(1, 1, Some("503\nbusy"))).text,
            "0:00   1 request, 1 failed  503 busy"
        );
        assert_eq!(line(5, &tick(0, 0, None)).text, "0:05   0 requests");
        let s = LoadSummary {
            timeline: vec![tick(2, 0, None), tick(3, 1, None)],
            ..Default::default()
        };
        assert_eq!(live_text(&s), "0:00   2 requests, all OK\n0:01   3 requests, 1 failed");
    }

    use crate::state::RunningLoad;
    use egui::{Event, PointerButton};
    use funnel_domain::loadtest::{CallResult, LoadRunId, LoadStats, LoadTest};

    fn frame(ctx: &egui::Context, state: &mut AppState, time: f64, events: Vec<Event>) {
        let mut out = Vec::new();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 700.0))),
            time: Some(time),
            events,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| crate::ui::views::central(ctx, state, &mut out));
        for a in out {
            match a {
                Action::ShowTerminal(open) => state.tests.load.terminal_open = open,
                Action::SetTerminalHeight(h) => state.settings.terminal_height = h,
                _ => {}
            }
        }
    }

    #[test]
    fn the_edge_drags_up_to_the_header_and_closes_at_the_bottom() {
        let ctx = egui::Context::default();
        crate::ui::theme::install(&ctx);
        let mut state = AppState::new(Vec::new(), Default::default(), Default::default(), String::new());
        state.section = crate::state::Section::Tests;
        let test = LoadTest::new("a", funnel_domain::CollectionId::new(), funnel_domain::RequestId::new());
        let mut stats = LoadStats::default();
        stats.record(0.0, 5.0, CallResult::Failed("no".into()));
        state.tests.load.selected = Some(test.id);
        state.tests.load.running = Some(RunningLoad {
            test: test.id,
            job: 1,
            cancel: Default::default(),
            live: Some(LoadRun {
                id: LoadRunId::new(),
                test: test.id,
                name: "a".into(),
                number: 1,
                started_at: chrono::Utc::now(),
                environment: None,
                target: "GET /".into(),
                host: String::new(),
                scheme: String::new(),
                command: String::new(),
                config: test.clone(),
                summary: stats.summary(1000.0),
                cancelled: false,
                error: None,
                not_saved: None,
            }),
        });
        state.tests.load.tests.push(test);
        state.tests.load.terminal_open = true;
        let mut time = 0.0;
        let mut drag = |state: &mut AppState, from: f32, to: f32| {
            let button = |y: f32, pressed| Event::PointerButton {
                pos: pos2(300.0, y),
                button: PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            for events in [
                vec![Event::PointerMoved(pos2(300.0, from))],
                vec![button(from, true)],
                vec![Event::PointerMoved(pos2(300.0, (from + to) / 2.0))],
                vec![Event::PointerMoved(pos2(300.0, to))],
                vec![button(to, false)],
                vec![],
            ] {
                time += 0.3;
                frame(&ctx, state, time, events);
            }
        };
        drag(&mut state, 702.0 - DEFAULT_H, 702.0 - DEFAULT_H);
        assert_eq!(state.settings.terminal_height, None, "a press isn't a drag");
        drag(&mut state, 702.0 - DEFAULT_H, 300.0);
        assert_eq!(state.settings.terminal_height, Some(400.0));
        drag(&mut state, 302.0, -50.0);
        let full = state.settings.terminal_height.unwrap();
        assert!((500.0..660.0).contains(&full), "the header stays in view: {full}");
        drag(&mut state, 702.0 - full, 690.0);
        assert!(!state.tests.load.terminal_open, "all the way down closes it");
        assert_eq!(state.settings.terminal_height, Some(full), "and keeps its height");
    }
}
