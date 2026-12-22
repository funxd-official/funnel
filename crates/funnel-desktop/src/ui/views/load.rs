//! Load tests: the config (screen 19, ghz-style with the equivalent
//! command), the run in progress with live numbers, and the report
//! (screen 20, oha-style: summary, histogram, percentiles, status codes,
//! top errors).

use super::common::{elided_line, elided_title, header_row};
use super::load_terminal::{self, Source};
use crate::actions::Action;
use crate::state::{AppState, LoadPreview, RenameTarget};
use crate::ui::kit::{
    caption, elided, hline, muted, plural, primary_button_enabled, secondary_button, segmented, small_link, unit_input,
};
use crate::ui::theme::{badge_color, c, font, shortcut, stroke, tint, BORDER_45, FILL_8};
use egui::text::{LayoutJob, TextFormat};
use egui::{pos2, vec2, Align2, Color32, Frame, Margin, Rect, RichText, ScrollArea, Sense, StrokeKind, Ui};
use funnel_domain::loadtest::{
    error_labels, errors_within, latency_within, limit_label, pct_label, Limits, LoadRun, LoadSummary, LoadTest,
    LoadTestId, StopWhen,
};
use funnel_domain::response::format_ms;
use funnel_domain::RequestKind;

pub(super) const PAD: i8 = 24;
const RIGHT_W: f32 = 300.0;
/// The form needs this much; a narrower window (or a large text size)
/// hides the side panel rather than letting the two overlap.
const FORM_MIN_W: f32 = 620.0;
const LABEL_W: f32 = 150.0;

pub fn show(ui: &mut Ui, state: &mut AppState, out: &mut Vec<Action>) {
    let Some(id) = state
        .tests
        .load
        .selected
        .filter(|id| state.tests.load.test(*id).is_some())
    else {
        state.tests.load.selected = None;
        return;
    };
    let live = state
        .tests
        .load
        .running
        .as_ref()
        .filter(|r| r.test == id && state.tests.load.report.is_none())
        .map(|r| r.live.clone());
    if let Some(live) = live {
        let test = state.tests.load.test(id).cloned().expect("checked above");
        live_view(ui, state, &test, live.as_ref(), out);
        return;
    }
    if let Some(run) = state.tests.load.report.and_then(|r| state.tests.load.run(r)).cloned() {
        report(ui, state, &run, out);
        return;
    }
    config(ui, state, id, out);
}

// ---------------------------------------------------------------- shared bits

/// `● Staging` chip: accent, or danger when the environment is protected.
fn env_chip(ui: &mut Ui, name: Option<&str>, protected: bool) {
    let color = match (name, protected) {
        (None, _) => c::MUTED,
        (_, true) => c::ERR,
        _ => c::ACCENT,
    };
    let label = name.unwrap_or("No environment");
    let most = (ui.available_width() * 0.25).clamp(90.0, 220.0);
    let g = elided(ui, label, font::strong(12.0), c::TEXT, most);
    let cut = g.elided;
    let (rect, resp) = ui.allocate_exact_size(vec2(g.size().x + 30.0, 24.0), Sense::hover());
    if cut {
        resp.on_hover_text(label);
    }
    ui.painter().rect(
        rect,
        4,
        tint(color, FILL_8),
        stroke(1.0, tint(color, BORDER_45)),
        StrokeKind::Inside,
    );
    ui.painter()
        .circle_filled(rect.left_center() + vec2(11.0, 0.0), 3.0, color);
    ui.painter()
        .galley(rect.left_center() + vec2(20.0, -g.size().y / 2.0), g, c::TEXT);
}

/// Status chip next to a title: `Running · 0:20 / 1:00`, `Passed`, `Failed · …`.
fn pill_width(ui: &Ui, text: &str) -> f32 {
    ui.painter()
        .layout_no_wrap(text.into(), font::sans(11.5), c::TEXT)
        .size()
        .x
        + 16.0
}

fn status_pill(ui: &mut Ui, text: &str, color: Color32) {
    let g = ui.painter().layout_no_wrap(text.into(), font::sans(11.5), color);
    let (rect, _) = ui.allocate_exact_size(g.size() + vec2(16.0, 6.0), Sense::hover());
    ui.painter().rect_filled(rect, 3, tint(color, 30));
    ui.painter().galley(rect.center() - g.size() / 2.0, g, color);
}

fn card(ui: &mut Ui, width: f32, add: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(c::PANEL)
        .stroke(stroke(1.0, c::LINE))
        .corner_radius(4)
        .inner_margin(Margin::symmetric(14, 12))
        .show(ui, |ui| {
            ui.set_width(width - 28.0);
            // Cards sit in rows; their content always stacks.
            ui.vertical(|ui| {
                ui.set_width(width - 28.0);
                add(ui);
            });
        });
}

/// The size, `size` or smaller, at which each of these numbers fits in
/// `width` on one line (`211 ms` in a small window).
fn fitting<'a>(ui: &Ui, values: impl Iterator<Item = &'a String>, size: f32, width: f32) -> f32 {
    let widest = values.fold(1.0_f32, |w, v| {
        let g = ui.painter().layout_no_wrap(v.clone(), font::mono_strong(size), c::TEXT);
        w.max(g.size().x)
    });
    (size * width / widest).clamp(8.0, size)
}

/// A number with its label (and an optional line under it).
fn metric(
    ui: &mut Ui,
    (width, size): (f32, f32),
    label: &str,
    value: &str,
    sub: Option<(&str, Color32)>,
    color: Color32,
) {
    card(ui, width, |ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        ui.label(RichText::new(label).font(font::sans(11.5)).color(c::MUTED));
        ui.label(RichText::new(value).font(font::mono_strong(size)).color(color));
        if let Some((s, col)) = sub {
            ui.label(RichText::new(s).font(font::sans(11.0)).color(col));
        }
    });
}

/// `(label, value, line under it, value colour)`.
type Metric = (String, String, Option<(String, Color32)>, Color32);

/// Cards side by side, filling the row.
fn metric_row(ui: &mut Ui, items: Vec<Metric>) {
    let n = items.len() as f32;
    let gap = 10.0;
    // Frames add their 1 px stroke outside the width; keep it inside the row.
    let w = ((ui.available_width() - gap * (n - 1.0)) / n).floor() - 2.0;
    let size = fitting(ui, items.iter().map(|i| &i.1), 19.0, w - 30.0);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        for (label, value, sub, color) in items {
            metric(
                ui,
                (w, size),
                &label,
                &value,
                sub.as_ref().map(|(s, c)| (s.as_str(), *c)),
                color,
            );
        }
    });
}

pub(super) fn count(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

pub(super) fn clock(secs: u64) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

fn header(
    ui: &mut Ui,
    out: &mut Vec<Action>,
    text: impl FnOnce(&mut Ui, &mut Vec<Action>),
    actions: impl FnOnce(&mut Ui, &mut Vec<Action>),
) {
    Frame::new()
        .inner_margin(Margin {
            left: PAD,
            right: PAD,
            top: 16,
            bottom: 14,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| header_row(ui, out, text, actions));
        });
    hline(ui);
}

/// Badge + target, e.g. `POST /v1/sessions`.
fn target_line(ui: &mut Ui, target: &str, rest: &str) {
    let (badge, path) = target.split_once(' ').unwrap_or(("", target));
    let shown = if badge == "DELETE" { "DEL" } else { badge };
    let format = |font_id, color| TextFormat {
        font_id,
        color,
        ..Default::default()
    };
    let mut job = LayoutJob::default();
    job.append(shown, 0.0, format(font::mono_strong(font::CAPTION), badge_color(shown)));
    job.append(path, 6.0, format(font::mono(12.0), c::SOFT));
    if !rest.is_empty() {
        job.append(rest, 6.0, format(font::sans(12.0), c::DIM));
    }
    elided_line(ui, job, ui.available_width());
}

/// "GET Get user · Shop" with the method in its colour, as everywhere else.
fn method_label(label: &str) -> LayoutJob {
    let (method, rest) = label.split_once(' ').unwrap_or(("", label));
    let shown = if method == "DELETE" { "DEL" } else { method };
    let color = badge_color(shown);
    let (method, rest) = if color == c::MUTED { ("", label) } else { (shown, rest) };
    let format = |font_id, color| TextFormat {
        font_id,
        color,
        ..Default::default()
    };
    let mut job = LayoutJob::default();
    job.append(method, 0.0, format(font::mono_strong(font::CAPTION), color));
    job.append(
        rest,
        if method.is_empty() { 0.0 } else { 6.0 },
        format(font::sans(12.5), c::TEXT),
    );
    job
}

fn env_of(state: &AppState) -> (Option<String>, bool) {
    state
        .envs
        .active_env()
        .map_or((None, false), |e| (Some(e.name.clone()), e.protected))
}

// ---------------------------------------------------------------- config (19)

fn config(ui: &mut Ui, state: &mut AppState, id: LoadTestId, out: &mut Vec<Action>) {
    let Some(mut test) = state.tests.load.test(id).cloned() else {
        return;
    };
    let before = test.clone();
    let preview = state
        .tests
        .load
        .preview
        .clone()
        .filter(|p| p.test == Some(id))
        .unwrap_or_default();
    let (env, protected) = env_of(state);
    let last = state.tests.load.last_run(id).map(|r| (r.id, r.number));
    let busy = state.tests.load.running.is_some();
    let requests = load_requests(state);
    let scripted = state
        .collections
        .iter()
        .flat_map(|c| c.requests())
        .any(|r| r.id == test.request && !r.scripts.is_empty());

    header(
        ui,
        out,
        |ui, out| {
            env_chip(ui, env.as_deref(), protected);
            ui.add_space(6.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                ui.horizontal(|ui| {
                    elided_title(ui, &test.name, 17.0, 64.0);
                    if small_link(ui, "Rename", c::MUTED).clicked() {
                        out.push(Action::AskRename(RenameTarget::LoadTest(id)));
                    }
                });
                target_line(ui, &preview.target, "");
            });
        },
        |ui, out| {
            if let Some((run, number)) = last {
                if secondary_button(ui, &format!("Last report #{number}")).clicked() {
                    out.push(Action::OpenLoadRun(run));
                }
            }
        },
    );

    let body = ui.available_rect_before_wrap();
    let side = body.width() - RIGHT_W >= FORM_MIN_W;
    let right_w = if side { RIGHT_W } else { 0.0 };
    let left = Rect::from_min_max(body.min, pos2(body.max.x - right_w, body.max.y));
    let right = Rect::from_min_max(pos2(body.max.x - right_w, body.min.y), body.max);
    if side {
        ui.painter().vline(right.min.x, right.y_range(), stroke(1.0, c::LINE));
    }

    // Left: the form, with the start row pinned under it.
    let footer_h = 64.0;
    let form = Rect::from_min_max(left.min, pos2(left.max.x, left.max.y - footer_h));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(form));
    ScrollArea::vertical()
        .id_salt("load_form")
        .max_width(form.width())
        .auto_shrink([false, false])
        .show(&mut child, |ui| {
            Frame::new()
                .inner_margin(Margin {
                    left: PAD,
                    right: PAD,
                    top: 8,
                    bottom: 16,
                })
                .show(ui, |ui| {
                    let w = ui.available_width();
                    ui.set_width(w);
                    ui.set_max_width(w);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    form_body(ui, &mut test, &preview, &requests, scripted, env.as_deref(), out);
                    // Without the panel on the right, the limits are the form's last section.
                    if !side {
                        rule(ui);
                        pass_if(ui, &mut test.limits, false);
                    }
                });
        });
    let foot = Rect::from_min_max(pos2(left.min.x, left.max.y - footer_h), left.max);
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(foot));
    child.painter().hline(foot.x_range(), foot.min.y, stroke(1.0, c::LINE));
    start_row(&mut child, &test, &preview, env.as_deref(), protected, busy, foot, out);

    if side {
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(right.shrink2(vec2(16.0, 16.0))));
        side_panel(&mut child, state, id, &preview, &mut test.limits, out);
    }
    ui.allocate_rect(body, Sense::hover());

    if test != before {
        if let Some(t) = state.tests.load.test_mut(id) {
            *t = test;
        }
        state.mark_load_dirty(id);
    }
}

/// `(collection, request, label)` of every request a load test can send.
fn load_requests(state: &AppState) -> Vec<(funnel_domain::CollectionId, funnel_domain::RequestId, String)> {
    let mut out = Vec::new();
    for c in &state.collections {
        for r in c.requests() {
            if !matches!(r.kind, RequestKind::WebSocket(_)) {
                out.push((c.id, r.id, format!("{} {}  ·  {}", r.badge(), r.name, c.name)));
            }
        }
    }
    out
}

fn section(ui: &mut Ui, title: &str) {
    ui.add_space(14.0);
    caption(ui, title);
    ui.add_space(4.0);
}

fn rule(ui: &mut Ui) {
    ui.add_space(8.0);
    hline(ui);
    ui.add_space(2.0);
}

/// Label on the left, control and a short hint on the right.
fn row(ui: &mut Ui, label: &str, hint: &str, control: impl FnOnce(&mut Ui)) {
    row_at(ui, LABEL_W, (label, ""), hint, control);
}

/// A row whose label has a "?" that explains it while the pointer is on it.
fn row_help(ui: &mut Ui, label: &str, help: &str, hint: &str, control: impl FnOnce(&mut Ui)) {
    row_at(ui, LABEL_W, (label, help), hint, control);
}

fn row_at(ui: &mut Ui, label_w: f32, (label, help): (&str, &str), hint: &str, control: impl FnOnce(&mut Ui)) {
    ui.add_space(6.0);
    // Each row gets its own id space: two segmented controls never clash.
    ui.push_id(label, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let (r, _) = ui.allocate_exact_size(vec2(label_w, 28.0), Sense::hover());
            let text = ui
                .painter()
                .text(r.left_center(), Align2::LEFT_CENTER, label, font::sans(12.5), c::TEXT);
            if !help.is_empty() {
                let at = pos2(text.right() + 13.0, r.center().y);
                let icon = Rect::from_center_size(at, vec2(20.0, 20.0));
                let resp = ui.interact(icon, ui.id().with("help"), Sense::hover());
                let color = if resp.hovered() { c::ACCENT } else { c::MUTED };
                ui.painter().circle_stroke(at, 7.0, stroke(1.0, color));
                ui.painter()
                    .text(at, Align2::CENTER_CENTER, "?", font::strong(10.0), color);
                #[cfg(feature = "screenshot")]
                crate::debug::mark(ui.ctx(), &format!("help:{label}"), icon);
                if resp.hovered() {
                    resp.show_tooltip_ui(|ui| {
                        ui.set_max_width(320.0);
                        ui.label(help);
                    });
                }
            }
            control(ui);
            if !hint.is_empty() {
                ui.add_space(4.0);
                // Never wider than the form: a wider row would push the
                // form's scrollbar into the panel next to it.
                let room = ui.available_width() - 4.0;
                if room > 24.0 {
                    let g = elided(ui, hint, font::sans(11.5), c::DIM, room);
                    let cut = g.elided;
                    let resp = ui.add(egui::Label::new(g).selectable(false));
                    if cut {
                        resp.on_hover_text(hint);
                    }
                }
            }
        })
    });
}

fn num(ui: &mut Ui, value: &mut u32, unit: &str, min: u32) {
    let mut text = value.to_string();
    if unit_input(ui, &mut text, unit, "").changed() {
        if let Ok(v) = text.trim().replace(',', "").parse::<u32>() {
            *value = v.max(min);
        }
    }
}

fn num64(ui: &mut Ui, value: &mut u64, unit: &str) {
    let mut text = value.to_string();
    if unit_input(ui, &mut text, unit, "").changed() {
        if let Ok(v) = text.trim().replace(',', "").parse::<u64>() {
            *value = v.max(1);
        }
    }
}

/// Saved as a number: 0 is "none", shown as an empty box.
fn zero_is_empty(ui: &mut Ui, value: &mut u32, unit: &str, hint: &str) {
    let mut some = Some(*value).filter(|v| *v > 0);
    opt_num(ui, &mut some, unit, hint);
    *value = some.unwrap_or(0);
}

/// Empty means "none".
fn opt_num(ui: &mut Ui, value: &mut Option<u32>, unit: &str, hint: &str) {
    let mut text = value.map(|v| v.to_string()).unwrap_or_default();
    if unit_input(ui, &mut text, unit, hint).changed() {
        let t = text.trim();
        if t.is_empty() {
            *value = None;
        } else if let Ok(v) = t.parse::<u32>() {
            *value = Some(v);
        }
    }
}

fn opt_pct(ui: &mut Ui, value: &mut Option<f64>, hint: &str) {
    let mut text = value.map(|v| format!("{v}")).unwrap_or_default();
    if unit_input(ui, &mut text, "%", hint).changed() {
        let t = text.trim().replace(',', ".");
        if t.is_empty() {
            *value = None;
        } else if let Ok(v) = t.parse::<f64>() {
            *value = Some(v.clamp(0.0, 100.0));
        }
    }
}

fn form_body(
    ui: &mut Ui,
    test: &mut LoadTest,
    preview: &LoadPreview,
    requests: &[(funnel_domain::CollectionId, funnel_domain::RequestId, String)],
    scripted: bool,
    env: Option<&str>,
    out: &mut Vec<Action>,
) {
    section(ui, "Request");
    row(ui, "Sends", "", |ui| {
        let current = requests
            .iter()
            .find(|(_, r, _)| *r == test.request)
            .map(|(_, _, l)| l.clone())
            .unwrap_or_else(|| "Pick a request".into());
        let search_id = egui::Id::new("load_request_search");
        let combo = egui::ComboBox::from_id_salt("load_request")
            .width(340.0)
            .truncate()
            .height(420.0)
            // Typing in the search box mustn't close it; a pick closes it below.
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .selected_text(method_label(&current))
            .show_ui(ui, |ui| {
                ui.set_max_width(520.0);
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                let mut search: String = ui.data(|d| d.get_temp(search_id)).unwrap_or_default();
                let field = ui.add(
                    egui::TextEdit::singleline(&mut search)
                        .hint_text("Search requests")
                        .font(font::sans(12.5))
                        .desired_width(ui.available_width()),
                );
                if !field.has_focus() && !field.lost_focus() {
                    field.request_focus();
                }
                let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                ui.data_mut(|d| d.insert_temp(search_id, search.clone()));
                let query = search.trim().to_lowercase();
                let found: Vec<_> = requests
                    .iter()
                    .filter(|(_, _, l)| query.is_empty() || l.to_lowercase().contains(&query))
                    .collect();
                if found.is_empty() {
                    ui.label(
                        RichText::new(format!("No request matches \u{201c}{}\u{201d}", search.trim())).color(c::MUTED),
                    );
                }
                let mut pick = enter.then(|| found.first().copied()).flatten();
                for item in &found {
                    if ui.selectable_label(item.1 == test.request, &item.2).clicked() {
                        pick = Some(*item);
                    }
                }
                if let Some((col, req, _)) = pick {
                    test.collection = *col;
                    test.request = *req;
                    ui.memory_mut(|m| m.close_popup());
                }
            });
        // A new search each time it opens.
        if combo.response.clicked() {
            ui.data_mut(|d| d.remove::<String>(search_id));
        }
    });
    if scripted {
        muted(
            ui,
            "This request has scripts. They don't run in a load test, so calls that need one may fail.",
        );
    }

    rule(ui);
    section(ui, "Stop when");
    let mut by_count = matches!(test.stop, StopWhen::Requests(_));
    row(ui, "Run until", "", |ui| {
        if segmented(ui, &mut by_count, &[(true, "Total requests"), (false, "Duration")]) {
            test.stop = if by_count {
                StopWhen::Requests(1000)
            } else {
                StopWhen::Seconds(60)
            };
        }
    });
    match &mut test.stop {
        StopWhen::Requests(n) => row(ui, "Total requests", "Stops after this many calls.", |ui| {
            num64(ui, n, "")
        }),
        StopWhen::Seconds(s) => row(ui, "Duration", "Stops after this long.", |ui| num64(ui, s, "s")),
    }

    rule(ui);
    section(ui, "Load");
    row_help(ui, "Concurrency", HELP_CONCURRENCY, "Calls sent in parallel.", |ui| {
        num(ui, &mut test.concurrency, "workers", 1)
    });
    row_help(ui, "Rate limit", HELP_RATE, "Leave empty for no limit.", |ui| {
        opt_num(ui, &mut test.rate, "rps", "")
    });
    row_help(ui, "Ramp-up", HELP_RAMP, "", |ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let words = |ui: &mut Ui, text: String| {
            ui.label(RichText::new(text).font(font::sans(12.0)).color(c::MUTED));
        };
        words(ui, "Start at".into());
        opt_num(ui, &mut test.ramp_from, "workers", "off");
        words(ui, format!("and reach {} over", test.concurrency));
        zero_is_empty(ui, &mut test.ramp_secs, "s", "off");
    });
    // Under the row: next to two boxes there is no room for it.
    let ramp = ramp_hint(test.ramp_from, test.ramp_secs, test.concurrency);
    if !ramp.is_empty() {
        ui.horizontal(|ui| {
            ui.add_space(LABEL_W + 8.0);
            ui.label(RichText::new(ramp).font(font::sans(11.5)).color(c::ACCENT));
        });
    }

    rule(ui);
    section(ui, "Connection");
    if preview.grpc {
        row(
            ui,
            "Connections",
            "Shared HTTP/2 connections. Leave empty for one per worker, as gRPC-Web always has.",
            |ui| zero_is_empty(ui, &mut test.connections, "", "per worker"),
        );
    }
    row(
        ui,
        "Timeout per call",
        "Calls slower than this fail. Leave empty for no timeout.",
        |ui| zero_is_empty(ui, &mut test.timeout_secs, "s", "none"),
    );

    rule(ui);
    section(ui, "Data");
    let mut from_file = test.data_file.is_some();
    let from = match env {
        Some(_) => "From environment",
        None => "None",
    };
    row(ui, "Variables", "", |ui| {
        if segmented(ui, &mut from_file, &[(false, from), (true, "Data file")]) {
            test.data_file = from_file.then(String::new);
        }
    });
    if let Some(file) = test.data_file.clone() {
        row(
            ui,
            "Data file",
            "Columns become {{variables}}, one row per call.",
            |ui| {
                let label = if file.is_empty() { "No file yet" } else { file.as_str() };
                let g = elided(ui, label, font::mono(12.0), c::TEXT, 200.0);
                let (r, _) = ui.allocate_exact_size(vec2(g.size().x + 20.0, 28.0), Sense::hover());
                ui.painter().rect_filled(r, 3, c::INPUT);
                ui.painter()
                    .galley(r.left_center() + vec2(10.0, -g.size().y / 2.0), g, c::TEXT);
                if secondary_button(ui, "Choose…").clicked() {
                    out.push(Action::ChooseLoadDataFile(test.id));
                }
            },
        );
    }
    let what = if preview.grpc { "Metadata" } else { "Headers" };
    row(ui, what, "", |ui| {
        ui.label(
            RichText::new(format!("{} from the request", preview.headers))
                .font(font::sans(12.5))
                .color(c::TEXT),
        );
        if let Some(env) = env {
            ui.label(
                RichText::new(format!("· variables from {env}"))
                    .font(font::sans(11.5))
                    .color(c::DIM),
            );
        }
    });
}

const HELP_CONCURRENCY: &str =
    "How many calls run at the same time. Each worker sends a call, waits for the answer, then sends the next one.";
const HELP_RATE: &str =
    "The most calls per second, across all workers. Empty: workers send as fast as the server answers.";
const HELP_RAMP: &str = "Starts with a few workers and adds more until it reaches Concurrency, so the server isn't hit by all of them at once.\n\nExample: start at 1 and reach 10 over 30 s adds one worker about every 3 s.\n\nEmpty: all workers start together.";
const HELP_P95: &str =
    "95 of every 100 calls were faster than this. It shows what most users get, without the few slowest calls.";
const HELP_P99: &str =
    "99 of every 100 calls were faster than this. It catches the rare slow calls that an average hides.";

/// Why a filled Ramp-up does nothing: it only runs with both boxes, and from fewer workers.
fn ramp_hint(from: Option<u32>, secs: u32, concurrency: u32) -> &'static str {
    match (from, secs > 0) {
        (Some(_), false) | (None, true) => "Fill both boxes to ramp up; with one it is off.",
        (Some(start), true) if start >= concurrency => "Start with fewer workers than Concurrency; now it is off.",
        _ => "",
    }
}

/// The limits a run must keep to pass. In the side panel (`narrow`) the rows
/// have no room for their hints.
fn pass_if(ui: &mut Ui, l: &mut Limits, narrow: bool) {
    let (label_w, about) = if narrow {
        (120.0, "Every limit must hold. Empty: skipped.")
    } else {
        section(ui, "Pass if");
        (
            LABEL_W,
            "The report says Passed only when every limit below holds. Leave a box empty to skip it.",
        )
    };
    ui.add(egui::Label::new(RichText::new(about).font(font::sans(11.5)).color(c::DIM)).wrap());
    let avg = latency_hint(
        l.avg_ms,
        "the average call takes",
        "Mean time per call, e.g. 3000 ms = 3 s.",
    );
    let p95 = latency_hint(l.p95_ms, "95% of calls take", "95% of calls must be faster than this.");
    let p99 = latency_hint(
        l.p99_ms,
        "99% of calls take",
        "99% of calls must be faster; catches rare spikes.",
    );
    let errors = match l.error_pct {
        Some(e) if e <= 0.0 => "Passes only when no call fails.".into(),
        Some(e) => format!("Passes when at most {} of calls fail.", limit_label(e)),
        None => "Share of calls that fail (any status but OK).".into(),
    };
    let hint = |text: &str| if narrow { String::new() } else { text.to_string() };
    row_at(ui, label_w, ("Average latency", ""), &hint(&avg), |ui| {
        opt_num(ui, &mut l.avg_ms, "ms", "off")
    });
    row_at(ui, label_w, ("p95 latency", HELP_P95), &hint(&p95), |ui| {
        opt_num(ui, &mut l.p95_ms, "ms", "off")
    });
    row_at(ui, label_w, ("p99 latency", HELP_P99), &hint(&p99), |ui| {
        opt_num(ui, &mut l.p99_ms, "ms", "off")
    });
    row_at(ui, label_w, ("Error rate", ""), &hint(&errors), |ui| {
        opt_pct(ui, &mut l.error_pct, "off")
    });
}

#[allow(clippy::too_many_arguments)]
fn start_row(
    ui: &mut Ui,
    test: &LoadTest,
    preview: &LoadPreview,
    env: Option<&str>,
    protected: bool,
    busy: bool,
    rect: Rect,
    out: &mut Vec<Action>,
) {
    crate::ui::dialogs::toasts::keep_clear(ui.ctx(), rect);
    let inner = rect.shrink2(vec2(PAD as f32, 0.0));
    let mut ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    ui.spacing_mut().item_spacing.x = 10.0;
    let ready = preview.problem.is_none() && !busy;
    let resp = if protected {
        let label = format!("Start on {} anyway", env.unwrap_or("Production"));
        let r = crate::ui::kit::danger_button(&mut ui, &label);
        if ready {
            r
        } else {
            r.on_hover_text("Fix the problem on the left first")
        }
    } else {
        primary_button_enabled(&mut ui, &format!("Start load test {}", shortcut("↵")), ready)
    };
    if resp.clicked() && ready {
        // Its own red button says what it does.
        out.push(if protected {
            Action::ConfirmedRunLoadTest(test.id)
        } else {
            Action::RunLoadTest(test.id)
        });
    }
    let (text, color) = match (&preview.problem, protected, busy) {
        (Some(p), _, _) => (p.clone(), c::ERR),
        (None, _, true) => ("Another load test is running.".to_string(), c::MUTED),
        (None, true, _) => (
            format!(
                "{} is protected: this sends real load to {}.",
                env.unwrap_or("This environment"),
                preview.host
            ),
            c::ERR,
        ),
        (None, false, false) => {
            let (calls, secs) = test.estimate();
            let mut s = String::new();
            match calls {
                Some(n) => s.push_str(&format!("About {} calls", count(n))),
                None => s.push_str("As many calls as the server answers"),
            }
            s.push_str(&format!(" to {}", preview.host));
            if let Some(t) = secs {
                s.push_str(&format!(
                    " in ~{}",
                    if t >= 120 {
                        format!("{} min", t / 60)
                    } else {
                        format!("{t} s")
                    }
                ));
            }
            (s, c::ACCENT)
        }
    };
    // Dot + sentence in the space left of the button: one line, cut with
    // "…" when narrow (the whole sentence on hover), never a letter a line.
    let space = Rect::from_min_max(inner.min, pos2(ui.cursor().max.x - 16.0, inner.max.y));
    if space.width() < 60.0 {
        return;
    }
    let g = crate::ui::kit::elided(&ui, &text, font::sans(12.0), color, space.width() - 16.0);
    let y = space.center().y;
    ui.painter().circle_filled(pos2(space.left() + 4.0, y), 3.5, color);
    let cut = g.elided;
    let size = g.size();
    let at = pos2(space.left() + 16.0, y - size.y / 2.0);
    ui.painter().galley(at, g, color);
    if cut {
        let r = Rect::from_min_size(at, size);
        ui.interact(r, ui.id().with("start_hint"), Sense::hover())
            .on_hover_text(text);
    }
}

/// Paste a command to fill the form; the same settings as a ghz / oha command.
fn side_panel(
    ui: &mut Ui,
    state: &mut AppState,
    id: LoadTestId,
    preview: &LoadPreview,
    limits: &mut Limits,
    out: &mut Vec<Action>,
) {
    // In a short window it scrolls instead of running over the status bar.
    ScrollArea::vertical().id_salt("load_side").show(ui, |ui| {
        side_content(ui, state, id, preview, out);
        ui.add_space(12.0);
        caption(ui, "Pass if");
        ui.spacing_mut().item_spacing.y = 0.0;
        pass_if(ui, limits, true);
        ui.add_space(12.0);
    });
    side_note(ui, preview.grpc);
}

fn side_content(ui: &mut Ui, state: &mut AppState, id: LoadTestId, preview: &LoadPreview, out: &mut Vec<Action>) {
    ui.spacing_mut().item_spacing.y = 6.0;
    ui.set_width(ui.available_width());
    caption(ui, "Paste a command");
    let w = ui.available_width();
    let mut hint = egui::text::LayoutJob::default();
    for (part, strong) in [
        ("Paste a ", false),
        ("ghz", true),
        (", ", false),
        ("oha", true),
        (" or ", false),
        ("hey", true),
        (" command to fill this form.", false),
    ] {
        hint.append(
            part,
            0.0,
            egui::TextFormat {
                font_id: if strong { font::strong(11.0) } else { font::sans(11.0) },
                color: if strong { c::SOFT } else { c::DIM },
                ..Default::default()
            },
        );
    }
    // A dashed box like the mock; it grows with what's pasted.
    let lines = state.tests.load.paste.lines().count().clamp(1, 6) as f32;
    let (box_rect, _) = ui.allocate_exact_size(vec2(w, 18.0 * lines + 18.0), Sense::hover());
    ui.painter().rect_filled(box_rect, 4, c::PANEL);
    let resp = ui.put(
        box_rect.shrink2(vec2(10.0, 9.0)),
        egui::TextEdit::multiline(&mut state.tests.load.paste)
            .id_salt("load_paste")
            .frame(false)
            .font(font::mono(11.5))
            .desired_width(w - 20.0)
            .desired_rows(1)
            .margin(Margin::ZERO)
            .hint_text(hint),
    );
    let border = if resp.has_focus() { c::ACCENT } else { c::LINE_STRONG };
    crate::ui::kit::dashed_rect(ui, box_rect, border);
    if !state.tests.load.paste.trim().is_empty() && secondary_button(ui, "Fill the form").clicked() {
        out.push(Action::ApplyLoadCommand(id));
    }
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        caption(ui, "Equivalent command");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if !preview.command.is_empty() && small_link(ui, "Copy", c::ACCENT).clicked() {
                out.push(Action::Copy(preview.command.clone()));
            }
        });
    });
    Frame::new()
        .fill(c::CHROME)
        .stroke(stroke(1.0, c::LINE))
        .corner_radius(4)
        .inner_margin(Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let text = if preview.command.is_empty() {
                "Shown once the request can be resolved."
            } else {
                preview.command.as_str()
            };
            // Wrapped, so a long URL is read without scrolling; Copy takes it whole.
            ui.add(
                egui::Label::new(RichText::new(text).font(font::mono(11.0)).color(c::SOFT))
                    .wrap()
                    .selectable(true),
            );
        });
    ui.add(
        egui::Label::new(
            RichText::new("Updates as you edit. Run it in CI with the same settings.")
                .font(font::sans(11.0))
                .color(c::DIM),
        )
        .wrap(),
    );
}

/// The protocol's note at the bottom of the panel, when there is room left.
fn side_note(ui: &mut Ui, grpc: bool) {
    let note = if grpc {
        (
            "For gRPC requests",
            "Connections are shared HTTP/2 channels; workers take turns on them. Copies as ghz.",
        )
    } else {
        (
            "For REST requests",
            "Workers reuse keep-alive connections and follow the request's redirect and TLS options. Copies as oha.",
        )
    };
    let bottom = ui.max_rect().bottom();
    let rect = Rect::from_min_max(
        pos2(ui.max_rect().left(), bottom - 84.0),
        pos2(ui.max_rect().right(), bottom),
    );
    if ui.cursor().min.y < rect.min.y {
        ui.painter()
            .rect(rect, 4, c::PANEL, stroke(1.0, c::LINE), StrokeKind::Inside);
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(12.0)));
        child.spacing_mut().item_spacing.y = 4.0;
        child.label(RichText::new(note.0).font(font::strong(12.0)).color(c::TEXT));
        child.add(egui::Label::new(RichText::new(note.1).font(font::sans(11.5)).color(c::SOFT)).wrap());
    }
}

// ---------------------------------------------------------------- live

fn live_view(ui: &mut Ui, state: &AppState, test: &LoadTest, live: Option<&LoadRun>, out: &mut Vec<Action>) {
    let (env, protected) = env_of(state);
    let summary = live.map(|r| r.summary.clone()).unwrap_or_default();
    let elapsed = (summary.duration_ms / 1000.0) as u64;
    let progress = match test.stop {
        StopWhen::Seconds(s) => format!("Running · {} / {}", clock(elapsed), clock(s)),
        StopWhen::Requests(n) => format!("Running · {} / {} calls", count(summary.count), count(n)),
    };
    let target = live.map(|r| r.target.clone()).unwrap_or_default();
    header(
        ui,
        out,
        |ui, _| {
            env_chip(ui, env.as_deref(), protected);
            ui.add_space(6.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                ui.horizontal(|ui| {
                    elided_title(ui, &test.name, 17.0, pill_width(ui, &progress) + 8.0);
                    status_pill(ui, &progress, c::INFO);
                });
                target_line(ui, &target, &format!("· {} requests sent", count(summary.count)));
            });
        },
        |ui, out| {
            if crate::ui::kit::danger_outline_button(ui, "Stop").clicked() {
                out.push(Action::StopLoadTest);
            }
        },
    );
    let source = Source::Live(live.filter(|run| run.error.is_none()));
    load_terminal::show(ui, state, source, out, |ui| {
        ScrollArea::vertical()
            .id_salt("load_live")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                Frame::new().inner_margin(Margin::same(PAD)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 12.0;
                    config_strip(ui, test);
                    let err = summary.error_pct();
                    let err_ok = test.limits.error_pct.is_none_or(|l| errors_within(err, l));
                    // The rate and its limit with the decimals that tell them apart.
                    let (err_label, limit_label) = match test.limits.error_pct {
                        Some(l) => {
                            let (e, l) = error_labels(err, l);
                            (e, Some(l))
                        }
                        None => (pct_label(err), None),
                    };
                    metric_row(
                        ui,
                        vec![
                            (
                                "Requests / s".into(),
                                format!("{:.0}", summary.rps),
                                Some((
                                    test.rate.map_or("no rate limit".into(), |r| format!("target {r}")),
                                    c::DIM,
                                )),
                                c::TEXT,
                            ),
                            limit_metric("Average", summary.avg_ms, test.limits.avg_ms, "mean"),
                            (
                                "p50".into(),
                                format_ms(summary.percentile(50)),
                                Some(("median".into(), c::DIM)),
                                c::TEXT,
                            ),
                            limit_metric("p95", summary.percentile(95), test.limits.p95_ms, "slowest 5%"),
                            limit_metric("p99", summary.percentile(99), test.limits.p99_ms, "slowest 1%"),
                            (
                                "Errors".into(),
                                err_label,
                                Some((
                                    format!(
                                        "{}{} failed",
                                        limit_label
                                            .map(|l| format!("limit {l} {} · ", if err_ok { "✓" } else { "✗" }))
                                            .unwrap_or_default(),
                                        count(summary.failed)
                                    ),
                                    c::DIM,
                                )),
                                if err_ok { c::OK } else { c::ERR },
                            ),
                        ],
                    );
                    charts_and_statuses(ui, &summary, test);
                });
            });
    });
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
}

/// What a latency limit means, with its value read back (`3000` → "3.0 s").
fn latency_hint(limit: Option<u32>, who: &str, unset: &str) -> String {
    match limit {
        Some(ms) => format!("Passes when {who} under {}.", format_ms(ms as f64)),
        None => unset.into(),
    }
}

/// A latency box: green or red against its limit, plain without one.
fn limit_metric(
    name: &str,
    actual: f64,
    limit: Option<u32>,
    note: &str,
) -> (String, String, Option<(String, egui::Color32)>, egui::Color32) {
    match limit {
        Some(l) => {
            let ok = latency_within(actual, l);
            (
                name.into(),
                format_ms(actual),
                Some((format!("limit {l} ms {}", if ok { "✓" } else { "✗" }), c::DIM)),
                if ok { c::OK } else { c::ERR },
            )
        }
        None => (
            name.into(),
            format_ms(actual),
            (!note.is_empty()).then(|| (note.to_string(), c::DIM)),
            c::TEXT,
        ),
    }
}

fn config_strip(ui: &mut Ui, test: &LoadTest) {
    let mut items: Vec<(&str, String)> = vec![("Workers", test.concurrency.to_string())];
    if let Some(from) = test.ramp_from.filter(|_| test.ramp_secs > 0) {
        items.push((
            "Ramp-up",
            format!("{from} → {} over {} s", test.concurrency, test.ramp_secs),
        ));
    }
    items.push(match test.stop {
        StopWhen::Requests(n) => ("Stops after", format!("{} calls", count(n))),
        StopWhen::Seconds(s) => (
            "Duration",
            if s >= 120 {
                format!("{} min", s / 60)
            } else {
                format!("{s} s")
            },
        ),
    });
    items.push(("Rate", test.rate.map_or("no limit".into(), |r| format!("{r} rps"))));
    let limits = test.limits.pass_if();
    Frame::new()
        .stroke(stroke(1.0, c::LINE))
        .corner_radius(4)
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 28.0;
                for (label, value) in &items {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.label(RichText::new(*label).font(font::sans(11.0)).color(c::DIM));
                        ui.label(RichText::new(value).font(font::mono(12.5)).color(c::TEXT));
                    });
                }
                if !limits.is_empty() {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.label(RichText::new("Pass if").font(font::sans(11.0)).color(c::DIM));
                        ui.label(RichText::new(&limits).font(font::mono(12.5)).color(c::TEXT));
                    });
                }
            });
        });
}

/// Throughput and latency per second on the left; status codes and top errors on the right.
fn charts_and_statuses(ui: &mut Ui, summary: &LoadSummary, test: &LoadTest) {
    let gap = 12.0;
    let right_w = 320.0;
    let left_w = ui.available_width() - right_w - gap;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        card(ui, left_w, |ui| timeline(ui, summary, &test.limits));
        ui.vertical(|ui| {
            ui.set_width(right_w);
            ui.spacing_mut().item_spacing.y = gap;
            status_codes(ui, summary, test, right_w);
            top_errors(ui, summary, right_w);
        });
    });
}

fn timeline(ui: &mut Ui, summary: &LoadSummary, limits: &Limits) {
    ui.spacing_mut().item_spacing.y = 6.0;
    ui.horizontal(|ui| {
        ui.label(RichText::new("Throughput").font(font::strong(12.5)).color(c::TEXT));
        let (r, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
        ui.painter().rect_filled(r, 2, c::INFO.gamma_multiply(0.75));
        ui.label(RichText::new("req/s").font(font::sans(11.5)).color(c::MUTED));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(RichText::new("per second").font(font::sans(11.0)).color(c::DIM));
        });
    });
    let ticks = &summary.timeline;
    let calls: Vec<f64> = ticks.iter().map(|t| t.calls as f64).collect();
    bars(ui, &calls, 120.0, c::INFO.gamma_multiply(0.75), None);
    // One chart per latency limit, each with its own limit line.
    for (p, limit, latency) in summary.latency_timelines(limits.p95_ms.map(f64::from), limits.p99_ms.map(f64::from)) {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("p{p} latency"))
                    .font(font::strong(12.5))
                    .color(c::TEXT),
            );
            if let Some(l) = limit {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        RichText::new(format!("limit {l} ms"))
                            .font(font::sans(11.0))
                            .color(c::ERR),
                    );
                });
            }
        });
        bars(ui, &latency, 70.0, c::ACCENT.gamma_multiply(0.55), limit);
    }
    let secs = ticks.len() as u64;
    ui.horizontal(|ui| {
        ui.label(RichText::new("0:00").font(font::mono(10.5)).color(c::DIM));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(RichText::new(clock(secs)).font(font::mono(10.5)).color(c::DIM));
        });
    });
}

/// Bars for each value; a dashed line at `limit` (bars over it in red).
fn bars(ui: &mut Ui, values: &[f64], height: f32, color: Color32, limit: Option<f64>) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let p = ui.painter();
    if values.is_empty() {
        p.text(
            rect.center(),
            Align2::CENTER_CENTER,
            "Waiting for the first calls…",
            font::sans(11.5),
            c::DIM,
        );
        return;
    }
    let max = values
        .iter()
        .copied()
        .fold(0.0, f64::max)
        .max(limit.unwrap_or(0.0) * 1.15)
        .max(1.0);
    let n = values.len().max(30) as f32;
    let slot = rect.width() / n;
    let w = (slot * 0.7).max(1.0);
    for (i, v) in values.iter().enumerate() {
        let h = (*v / max) as f32 * rect.height();
        let x = rect.left() + slot * i as f32;
        let over = limit.is_some_and(|l| *v >= l);
        p.rect_filled(
            Rect::from_min_max(pos2(x, rect.bottom() - h), pos2(x + w, rect.bottom())),
            1,
            if over { c::ERR.gamma_multiply(0.8) } else { color },
        );
    }
    if let Some(l) = limit {
        let y = rect.bottom() - (l / max) as f32 * rect.height();
        p.extend(egui::Shape::dashed_line(
            &[pos2(rect.left(), y), pos2(rect.right(), y)],
            stroke(1.0, c::ERR.gamma_multiply(0.7)),
            4.0,
            3.0,
        ));
    }
}

fn status_codes(ui: &mut Ui, summary: &LoadSummary, test: &LoadTest, width: f32) {
    card(ui, width, |ui| {
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Status codes").font(font::strong(12.5)).color(c::TEXT));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let e = summary.error_pct();
                let (text, color) = match test.limits.error_pct {
                    Some(l) => (
                        {
                            let (e, l) = error_labels(e, l);
                            format!("errors {e} · limit {l}")
                        },
                        if errors_within(e, l) { c::OK } else { c::ERR },
                    ),
                    None => (format!("errors {}", pct_label(e)), c::MUTED),
                };
                ui.label(RichText::new(text).font(font::sans(11.0)).color(color));
            });
        });
        if summary.statuses.is_empty() {
            muted(ui, "No answers yet.");
        }
        for s in &summary.statuses {
            ui.horizontal(|ui| {
                let color = if s.ok {
                    c::OK
                } else if s.label.starts_with('4') {
                    c::ACCENT
                } else {
                    c::ERR
                };
                let (r, _) = ui.allocate_exact_size(vec2(8.0, 14.0), Sense::hover());
                ui.painter().circle_filled(r.center(), 3.0, color);
                super::common::elided_text(ui, &s.label, font::mono(12.0), c::TEXT, 80.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(count(s.count)).font(font::mono(12.0)).color(c::SOFT));
                });
            });
        }
    });
}

fn top_errors(ui: &mut Ui, summary: &LoadSummary, width: f32) {
    card(ui, width, |ui| {
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.label(RichText::new("Top errors").font(font::strong(12.5)).color(c::TEXT));
        if summary.errors.is_empty() {
            muted(ui, "No errors.");
        }
        for (msg, n) in &summary.errors {
            ui.horizontal(|ui| {
                // A server's own sentence: up to three rows, the rest on hover.
                let w = ui.available_width() - 60.0;
                let mut job = egui::text::LayoutJob::simple(msg.clone(), font::mono(11.5), c::TEXT, w.max(12.0));
                job.wrap.max_rows = 3;
                job.wrap.overflow_character = Some('…');
                let g = ui.fonts(|f| f.layout_job(job));
                let cut = g.elided;
                let resp = ui.add(egui::Label::new(g).selectable(false));
                if cut {
                    resp.on_hover_text(msg);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(count(*n)).font(font::mono(12.0)).color(c::SOFT));
                });
            });
        }
    });
}

/// What the server really sent, once per kind: the first success and the
/// first failure. Nothing to show for a run opened from disk.
fn sample_answers(ui: &mut Ui, summary: &LoadSummary) {
    if summary.samples.is_empty() {
        return;
    }
    card(ui, ui.available_width(), |ui| {
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.label(RichText::new("Sample answers").font(font::strong(12.5)).color(c::TEXT));
        muted(
            ui,
            "The first success and the first failure, as the server sent them. Shown until Funnel closes; not saved with the report.",
        );
        for (i, (status, body)) in summary.samples.iter().enumerate() {
            ui.label(RichText::new(status).font(font::mono(12.0)).color(c::SOFT));
            if body.trim().is_empty() {
                muted(ui, "Empty body.");
            } else {
                let lang = if body.trim_start().starts_with(['{', '[']) {
                    crate::ui::kit::Lang::Json
                } else {
                    crate::ui::kit::Lang::Plain
                };
                crate::ui::kit::code_view(ui, ("load_sample", i), body, lang);
            }
        }
    });
}

// ---------------------------------------------------------------- report (20)

fn report(ui: &mut Ui, state: &AppState, run: &LoadRun, out: &mut Vec<Action>) {
    let s = &run.summary;
    let protected = run
        .environment
        .as_deref()
        .and_then(|n| state.envs.environments.iter().find(|e| e.name == n))
        .is_some_and(|e| e.protected);
    let exists = state.tests.load.test(run.test).is_some();
    let busy = state.tests.load.running.is_some();
    header(
        ui,
        out,
        |ui, _| {
            env_chip(ui, run.environment.as_deref(), protected);
            ui.add_space(6.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                ui.horizontal(|ui| {
                    let verdict = run.verdict();
                    let title = format!("{} #{}", run.name, run.number);
                    elided_title(ui, &title, 17.0, pill_width(ui, &verdict) + 8.0);
                    let color = if run.passed() {
                        c::OK
                    } else if run.cancelled {
                        c::MUTED
                    } else {
                        c::ERR
                    };
                    status_pill(ui, &verdict, color);
                });
                let mut rest = vec![
                    format!("{} requests", count(s.count)),
                    plural(run.config.concurrency as usize, "worker"),
                ];
                if run.target.starts_with("RPC") {
                    rest.push(plural(run.config.connection_count() as usize, "connection"));
                } else {
                    rest.push("keep-alive".into());
                }
                rest.push(
                    run.started_at
                        .with_timezone(&chrono::Local)
                        .format("%-d %b %H:%M")
                        .to_string(),
                );
                target_line(ui, &run.target, &format!("· {}", rest.join(" · ")));
            });
        },
        |ui, out| {
            if exists && primary_button_enabled(ui, &format!("Run again {}", shortcut("↵")), !busy).clicked() {
                out.push(Action::RunLoadTest(run.test));
            }
            super::report_export::export_button(ui, crate::actions::ReportRun::Load(run.id), out);
            if exists && secondary_button(ui, "Edit config").clicked() {
                out.push(Action::SelectLoadTest(run.test));
            }
        },
    );
    load_terminal::show(ui, state, Source::Report(run), out, |ui| {
        ScrollArea::vertical()
            .id_salt("load_report")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                Frame::new().inner_margin(Margin::same(PAD)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 12.0;
                    if let Some(e) = &run.error {
                        crate::ui::kit::banner(
                            ui,
                            crate::ui::kit::BannerKind::Error,
                            "NOT STARTED",
                            e,
                            None,
                            None,
                            false,
                        );
                        return;
                    }
                    if run.cancelled {
                        muted(
                            ui,
                            "Stopped before the end: the numbers cover the calls that were sent.",
                        );
                    }
                    metric_row(
                        ui,
                        vec![
                            ("Count".into(), count(s.count), None, c::TEXT),
                            ("Total time".into(), format_ms(s.duration_ms), None, c::TEXT),
                            ("Requests / s".into(), format!("{:.0}", s.rps), None, c::TEXT),
                            limit_metric("Average", s.avg_ms, run.config.limits.avg_ms, ""),
                            ("Fastest".into(), format_ms(s.fastest_ms), None, c::TEXT),
                            ("Slowest".into(), format_ms(s.slowest_ms), None, c::TEXT),
                        ],
                    );
                    let gap = 12.0;
                    let right_w = (ui.available_width() * 0.44).max(320.0);
                    let left_w = ui.available_width() - right_w - gap;
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        card(ui, left_w, |ui| histogram(ui, s));
                        ui.vertical(|ui| {
                            ui.set_width(right_w);
                            ui.spacing_mut().item_spacing.y = gap;
                            percentiles(ui, s, &run.config.limits, right_w);
                            status_codes(ui, s, &run.config, right_w);
                            top_errors(ui, s, right_w);
                        });
                    });
                    card(ui, ui.available_width(), |ui| timeline(ui, s, &run.config.limits));
                    sample_answers(ui, s);
                });
            });
    });
}

fn histogram(ui: &mut Ui, s: &LoadSummary) {
    ui.spacing_mut().item_spacing.y = 8.0;
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Response time histogram")
                .font(font::strong(12.5))
                .color(c::TEXT),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(
                RichText::new("requests per bucket")
                    .font(font::sans(11.0))
                    .color(c::DIM),
            );
        });
    });
    let max = s.histogram.iter().map(|b| b.1).max().unwrap_or(1).max(1);
    for ((_, n), label) in s.histogram.iter().zip(s.histogram_labels()) {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
        let p = ui.painter();
        p.text(
            pos2(rect.left() + 70.0, rect.center().y),
            Align2::RIGHT_CENTER,
            label,
            font::mono(11.5),
            c::MUTED,
        );
        let bar_left = rect.left() + 80.0;
        let bar_max = rect.width() - 80.0 - 70.0;
        let w = (*n as f32 / max as f32) * bar_max;
        p.rect_filled(
            Rect::from_min_size(
                pos2(bar_left, rect.top() + 4.0),
                vec2(w.max(if *n > 0 { 2.0 } else { 0.0 }), 10.0),
            ),
            1,
            c::INFO.gamma_multiply(0.7),
        );
        p.text(
            pos2(bar_left + w + 8.0, rect.center().y),
            Align2::LEFT_CENTER,
            count(*n),
            font::mono(11.5),
            c::SOFT,
        );
    }
}

fn percentiles(ui: &mut Ui, s: &LoadSummary, limits: &Limits, width: f32) {
    card(ui, width, |ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        // Each percentile with a limit: (p, limit, passed).
        let checked: Vec<(u8, u32, bool)> = [(95, limits.p95_ms), (99, limits.p99_ms)]
            .into_iter()
            .filter_map(|(p, l)| l.map(|l| (p, l, latency_within(s.percentile(p), l))))
            .collect();
        let limit = |ui: &mut Ui, &(p, l, ok): &(u8, u32, bool)| {
            ui.label(
                RichText::new(format!("p{p} limit {l} ms {}", if ok { "✓" } else { "✗" }))
                    .font(font::sans(11.0))
                    .color(if ok { c::OK } else { c::ERR }),
            );
        };
        // Two limits don't fit beside the title in a small window: a row of their own.
        let beside = ui.available_width() > 140.0 + 130.0 * checked.len() as f32;
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Latency distribution")
                    .font(font::strong(12.5))
                    .color(c::TEXT),
            );
            if beside {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    checked.iter().rev().for_each(|c| limit(ui, c));
                });
            }
        });
        if !beside {
            ui.horizontal(|ui| checked.iter().for_each(|c| limit(ui, c)));
        }
        let n = s.percentiles.len().max(1) as f32;
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::hover());
        let slot = rect.width() / n;
        let values: Vec<String> = s.percentiles.iter().map(|(_, v)| format_ms(*v)).collect();
        let size = fitting(ui, values.iter(), 12.0, slot - 4.0);
        for (i, (p, _)) in s.percentiles.iter().enumerate() {
            let r = Rect::from_min_size(
                pos2(rect.left() + slot * i as f32, rect.top()),
                vec2(slot, rect.height()),
            );
            let check = checked.iter().find(|(q, _, _)| q == p);
            let color = match check {
                Some((_, _, true)) => c::OK,
                Some((_, _, false)) => c::ERR,
                None => c::TEXT,
            };
            if check.is_some() {
                ui.painter().rect_filled(r.shrink(1.0), 3, tint(color, 26));
            }
            ui.painter().text(
                pos2(r.center().x, r.top() + 10.0),
                Align2::CENTER_CENTER,
                format!("p{p}"),
                font::sans(10.5),
                c::DIM,
            );
            ui.painter().text(
                pos2(r.center().x, r.top() + 27.0),
                Align2::CENTER_CENTER,
                &values[i],
                font::mono_strong(size),
                color,
            );
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ramp_up_that_does_nothing_says_why() {
        assert_eq!(ramp_hint(None, 0, 10), "", "empty is off, nothing to say");
        assert_eq!(ramp_hint(Some(1), 30, 10), "", "it runs");
        assert!(ramp_hint(Some(1), 0, 10).starts_with("Fill both"));
        assert!(ramp_hint(None, 30, 10).starts_with("Fill both"));
        assert!(ramp_hint(Some(10), 30, 10).starts_with("Start with fewer"));
    }
}
