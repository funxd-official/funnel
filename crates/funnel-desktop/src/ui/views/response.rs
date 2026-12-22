//! Response pane shared by REST and gRPC, including every request state
//! (screens 03–04, 38–42).

use super::common::{pane_header, PAD};
use super::Cx;
use crate::actions::Action;
use crate::controller::elapsed_label;
use crate::state::{ResponsePane, RunState, Tab, TabId};
use crate::ui::kit::{
    banner, caption, code_view_menu, input, link, muted, primary_button, secondary_button, small_link, tab_strip,
    BannerKind, BannerOutcome, Lang, TabItem,
};
use crate::ui::theme::{c, font, shortcut, stroke};
use egui::{pos2, vec2, Align2, Frame, Margin, Rect, RichText, Sense, Ui};
use funnel_domain::env_save;
use funnel_domain::response::{format_bytes, format_ms};
use funnel_domain::Auth;
use funnel_domain::{RequestError, RequestKind, Response, ResponseStatus, Settings};
use std::time::{Duration, Instant};

pub fn show(ui: &mut Ui, tab: &mut Tab, cx: &Cx, out: &mut Vec<Action>, tab_id: TabId) {
    let grpc = matches!(tab.draft.kind, RequestKind::Grpc(_));
    let header_count = match &tab.view.run {
        RunState::Done(r) => {
            if grpc {
                r.trailers.len()
            } else {
                r.headers.len()
            }
        }
        _ => 0,
    };
    let has_body = matches!(tab.view.run, RunState::Done(_));
    let console_item = console_tab(&tab.view);
    // On the Console there's no response to save, and the tabs need the room.
    let on_console = tab.view.response_pane == ResponsePane::Console;
    let below_layout = cx.settings.response_below;
    let live = match &tab.view.run {
        RunState::Done(r) => Some(crate::examples::menu_live(r)),
        _ => None,
    };
    let name = tab.draft.name.clone();
    pane_header(
        ui,
        |ui| {
            tab_strip(
                ui,
                &mut tab.view.response_pane,
                &[
                    TabItem::new(ResponsePane::Body, if grpc { "Response" } else { "Body" }),
                    TabItem::new(ResponsePane::Headers, if grpc { "Trailers" } else { "Headers" }).count(header_count),
                    TabItem::new(ResponsePane::Timing, "Timing"),
                    console_item,
                ],
            );
        },
        |ui| {
            // Right to left: the layout buttons sit in the corner, Copy before them.
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let below = cx.settings.response_below;
                if layout_button(ui, true, below, "Response below").clicked() {
                    out.push(Action::SetResponseBelow(true));
                }
                if layout_button(ui, false, !below, "Response on the right").clicked() {
                    out.push(Action::SetResponseBelow(false));
                }
            });
            // Response below: Save Response in the header, as before. On the
            // right the header is narrow, so it's in the footer instead.
            if below_layout && !on_console {
                save_menu(ui, live.as_ref(), &name, tab_id, out);
            }
            if let (RunState::Done(r), false) = (&tab.view.run, on_console) {
                if small_link(ui, "Copy", c::SOFT).clicked() {
                    out.push(Action::Copy(r.body.clone()));
                }
            }
            if tab.view.banner_closed && status_label(ui, &tab.view.run) {
                tab.view.banner_closed = false;
                tab.view.banner_since = Some(Instant::now());
            }
        },
    );

    let rect = ui.available_rect_before_wrap();
    let footer_h = 36.0;
    let content = Rect::from_min_max(rect.min, pos2(rect.max.x, rect.max.y - footer_h));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(content.shrink2(vec2(PAD as f32, 12.0))));
    child.spacing_mut().item_spacing.y = 10.0;
    if tab.view.response_pane == ResponsePane::Console {
        console(&mut child, &tab.view, tab_id, out);
    } else {
        response_content(&mut child, tab, cx, tab_id, out);
    }

    footer(ui, rect, footer_h, tab, has_body, !below_layout, out);
}

/// Save Response ▾ (as an example, to a file); greyed out until there's a response.
fn save_menu(
    ui: &mut Ui,
    live: Option<&funnel_save_response::model::LiveResponse>,
    name: &str,
    tab_id: TabId,
    out: &mut Vec<Action>,
) {
    match funnel_save_response::ui::save_response_menu(ui, live, name) {
        Some(funnel_save_response::ui::SaveAction::SaveAsExample) => out.push(Action::SaveResponseAsExample(tab_id)),
        Some(funnel_save_response::ui::SaveAction::SaveToFile) => out.push(Action::SaveResponse(tab_id)),
        None => {}
    }
}

fn response_content(child: &mut Ui, tab: &mut Tab, cx: &Cx, tab_id: TabId, out: &mut Vec<Action>) {
    let child = &mut *child;
    match &tab.view.run {
        RunState::Idle => idle(child),
        RunState::Sending { started, phases, .. } => {
            let host = cx.envs.scope().interpolate(&target_host(tab)).0;
            sending(child, &host, *started, phases, cx.settings, tab_id, out)
        }
        RunState::Done(_) | RunState::Failed(_) => {}
    }
    let view = &mut tab.view;
    match &view.run {
        RunState::Done(resp) => done(
            child,
            resp,
            view.response_pane,
            (&mut view.banner_closed, &mut view.banner_since),
            view.show_full_body,
            &tab.draft,
            cx,
            tab_id,
            out,
        ),
        RunState::Failed(err) => {
            let err = err.clone();
            failed(
                child,
                &err,
                (&mut view.banner_closed, &mut view.banner_since),
                &mut view.retry_timeout,
                &tab.draft,
                cx,
                tab_id,
                out,
            )
        }
        _ => {}
    }
}

/// Copy as cURL / grpcurl, Save to file, Copy error.
fn footer(ui: &mut Ui, rect: Rect, footer_h: f32, tab: &Tab, has_body: bool, save: bool, out: &mut Vec<Action>) {
    let (tab_id, grpc) = (tab.id, matches!(tab.draft.kind, RequestKind::Grpc(_)));
    let footer = Rect::from_min_max(pos2(rect.min.x, rect.max.y - footer_h), rect.max);
    ui.painter().hline(footer.x_range(), footer.min.y, stroke(1.0, c::LINE));
    crate::ui::dialogs::toasts::keep_clear(ui.ctx(), footer);
    let mut f = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(footer.shrink2(vec2(PAD as f32, 0.0)))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    f.spacing_mut().item_spacing.x = 16.0;
    if grpc {
        if small_link(&mut f, "Copy as grpcurl", c::SOFT).clicked() {
            out.push(Action::CopyAsGrpcurl(tab_id));
        }
    } else if small_link(&mut f, "Copy as cURL", c::SOFT).clicked() {
        out.push(Action::CopyAsCurl(tab_id));
    }
    // Response on the right: Save Response sits here, so the header's tabs keep their room.
    if save {
        let live = match &tab.view.run {
            RunState::Done(r) => Some(crate::examples::menu_live(r)),
            _ => None,
        };
        save_menu(&mut f, live.as_ref(), &tab.draft.name, tab_id, out);
    } else if has_body && small_link(&mut f, "Save to file", c::SOFT).clicked() {
        out.push(Action::SaveResponse(tab_id));
    }
    // Same footer row as every other state, rather than a line of its own.
    if let RunState::Failed(err) = &tab.view.run {
        if small_link(&mut f, "Copy error", c::SOFT).clicked() {
            out.push(Action::Copy(format!("{}: {}", err.label(), err.sentence())));
        }
    }
    ui.allocate_rect(rect, Sense::hover());
}

/// The right side of an example's tab (06.9 / 06.11): its response, to read.
pub fn example(ui: &mut Ui, tab: &mut Tab, out: &mut Vec<Action>) {
    let Some(e) = tab.example.as_mut() else {
        return;
    };
    let mut delete = false;
    Frame::new().inner_margin(Margin::same(PAD)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        delete = e.view.show(ui);
    });
    if delete {
        out.push(Action::DeleteExample {
            request: e.request,
            id: e.view.example.id.clone(),
        });
    }
}

/// A status banner folds away by itself, 3 s after a success and 8 s after an
/// error, but not while the pointer is on it; the header keeps a short label.
/// Nor while a mouse button is held: the text under a selection being
/// dragged would jump up, and the selection with it.
fn folding(
    ui: &mut Ui,
    closed: &mut bool,
    since: &mut Option<Instant>,
    error: bool,
    show: impl FnOnce(&mut Ui) -> BannerOutcome,
) -> BannerOutcome {
    let shown = ui.scope(show);
    if let Some(at) = *since {
        let stay = Duration::from_secs(if error { 8 } else { 3 });
        let held = ui.input(|i| i.pointer.any_down());
        if ui.rect_contains_pointer(shown.response.rect) {
            *since = Some(Instant::now());
        } else if at.elapsed() >= stay && !held {
            *closed = true;
            *since = None;
        } else {
            // The time is read again here: it can have passed `stay` since.
            ui.ctx().request_repaint_after(stay.saturating_sub(at.elapsed()));
        }
    }
    shown.inner
}

/// `● 200 OK · 120 ms` in the header once the banner is folded; a click
/// shows the banner again.
fn status_label(ui: &mut Ui, run: &RunState) -> bool {
    let (status, time, color) = match run {
        RunState::Done(r) => (
            r.status.short(),
            format!(" · {}", format_ms(r.timing.total_ms)),
            if r.status.is_success() { c::OK } else { c::ERR },
        ),
        RunState::Failed(e) => (e.label(), String::new(), c::ERR),
        _ => return false,
    };
    // Only the room the tabs leave: the time goes first, then the words.
    let room = ui.available_width() - 12.0;
    let width = |t: &str| {
        ui.painter()
            .layout_no_wrap(t.into(), font::mono(11.5), c::SOFT)
            .size()
            .x
            + 14.0
    };
    // Not even the dot fits: show nothing rather than run into the tabs.
    if room < width("") {
        return false;
    }
    let text = [format!("{status}{time}"), status, String::new()]
        .into_iter()
        .find(|t| t.is_empty() || width(t) <= room)
        .unwrap_or_default();
    let mut job = egui::text::LayoutJob::default();
    let fmt = |color| egui::TextFormat {
        font_id: font::mono(11.5),
        color,
        ..Default::default()
    };
    job.append("●", 0.0, fmt(color));
    if !text.is_empty() {
        job.append(&format!(" {text}"), 0.0, fmt(c::SOFT));
    }
    ui.add(egui::Label::new(job).sense(Sense::click()))
        .on_hover_text("Show the status again")
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

/// A window with its response half filled: on the right, or `below`.
fn layout_button(ui: &mut Ui, below: bool, on: bool, tip: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(24.0, 22.0), Sense::click());
    let resp = resp.on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.hovered() {
        ui.painter().rect_filled(rect, 3, c::INPUT);
    }
    let color = if on {
        c::ACCENT
    } else if resp.hovered() {
        c::SOFT
    } else {
        c::DIM
    };
    let frame = Rect::from_center_size(rect.center(), vec2(14.0, 11.0));
    let half = if below {
        Rect::from_min_max(pos2(frame.min.x, frame.center().y), frame.max)
    } else {
        Rect::from_min_max(pos2(frame.center().x, frame.min.y), frame.max)
    };
    ui.painter().rect_filled(half, 1, color.gamma_multiply(0.55));
    ui.painter()
        .rect_stroke(frame, 2, stroke(1.2, color), egui::StrokeKind::Inside);
    #[cfg(feature = "screenshot")]
    ui.data_mut(|d| d.insert_temp(egui::Id::new(("layout_button", below)), rect.center()));
    resp
}

fn target_host(tab: &Tab) -> String {
    match &tab.draft.kind {
        RequestKind::Http(h) => funnel_domain::url::host_of(&h.url),
        RequestKind::Grpc(g) => g.address.clone(),
        RequestKind::WebSocket(w) => funnel_domain::url::host_of(&w.url),
    }
}

/// Console tab: a red count of failed tests, a red ! when a script threw,
/// ✓ when tests ran and all passed.
fn console_tab(view: &crate::state::RequestView) -> TabItem<'static, ResponsePane> {
    use crate::state::ConsoleKind;
    let fails = view.console.iter().filter(|l| l.kind == ConsoleKind::Fail).count();
    let error = view.console.iter().any(|l| l.kind == ConsoleKind::Error);
    let passes = view.console.iter().any(|l| l.kind == ConsoleKind::Pass);
    TabItem::new(ResponsePane::Console, "Console")
        .count(fails)
        .alert(fails > 0 || error)
        .check(passes && fails == 0 && !error)
}

/// What the scripts did on the last send; when the Before request script
/// threw, why the request wasn't sent and what to do (S1).
fn console(ui: &mut Ui, view: &crate::state::RequestView, tab_id: TabId, out: &mut Vec<Action>) {
    use crate::state::ConsoleKind;
    if let Some(f) = &view.script_failed {
        let at = f.line.map(|n| format!(" (before.js:{n})")).unwrap_or_default();
        let reason = match &f.fill {
            Some(name) => format!("Before request script failed: {name} has no value in {}.{at}", f.env),
            None => format!("Before request script failed: {}{at}", f.message),
        };
        let fill = f.fill.as_ref().map(|n| format!("Fill {n}"));
        let o = banner(ui, BannerKind::Error, "Not sent", &reason, None, fill.as_deref(), false);
        if o.action {
            if let Some(n) = &f.fill {
                out.push(Action::FillVariable(n.clone()));
            }
        }
        // The hint sits beside the button when it fits, else on its own line under it.
        let hint = "Fix the script or the value, then Send again.";
        let hint_w = ui.fonts(|f| {
            f.layout_no_wrap(hint.into(), font::sans(font::SMALL + 0.5), c::MUTED)
                .size()
                .x
        });
        let fits = ui.available_width() > hint_w + 190.0;
        ui.horizontal(|ui| {
            if secondary_button(ui, "Send without scripts").clicked() {
                out.push(Action::SendWithoutScripts(tab_id));
            }
            if fits {
                muted(ui, hint);
            }
        });
        if !fits {
            muted(ui, hint);
        }
    }
    if view.console.is_empty() {
        ui.add_space(ui.available_height() * 0.3);
        ui.vertical_centered(|ui| {
            ui.label(RichText::new("No script ran").font(font::strong(13.0)).color(c::TEXT));
            ui.label(
                RichText::new("Add a Before request or After response script in the Scripts tab.")
                    .font(font::sans(12.0))
                    .color(c::MUTED),
            );
        });
        return;
    }
    let count = |k: ConsoleKind| view.console.iter().filter(|l| l.kind == k).count();
    let (pass, fail, skip) = (
        count(ConsoleKind::Pass),
        count(ConsoleKind::Fail),
        count(ConsoleKind::Skip),
    );
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        if pass + fail + skip > 0 {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                crate::ui::kit::pill(ui, &crate::ui::kit::plural(pass + fail + skip, "test"), c::SOFT, false);
                for (n, word, color) in [
                    (pass, "passed", c::OK),
                    (fail, "failed", c::ERR),
                    (skip, "skipped", c::MUTED),
                ] {
                    if n > 0 {
                        crate::ui::kit::pill(ui, &format!("{n} {word}"), color, false);
                    }
                }
            });
        }
        for (phase, title) in [
            ("before", "Before request"),
            ("request", "Request"),
            ("after", "After response"),
        ] {
            let lines: Vec<_> = view.console.iter().filter(|l| l.phase == phase).collect();
            if lines.is_empty() {
                continue;
            }
            caption(ui, title);
            Frame::new()
                .fill(c::PANEL)
                .stroke(stroke(1.0, c::LINE))
                .corner_radius(4)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for (i, l) in lines.iter().enumerate() {
                        if i > 0 {
                            crate::ui::kit::hline(ui);
                        }
                        console_row(ui, l);
                    }
                });
        }
    });
}

/// One Console line: an icon in its own column, the text, and a dim detail under it.
fn console_row(ui: &mut Ui, l: &crate::state::ConsoleLine) {
    use crate::state::ConsoleKind;
    let (icon, icon_color, text_color) = match l.kind {
        ConsoleKind::Set => ("=", c::INFO, c::INFO),
        ConsoleKind::Change => ("~", c::ACCENT, c::TEXT),
        ConsoleKind::Log => ("›", c::DIM, c::TEXT),
        ConsoleKind::Pass => ("✓", c::OK, c::TEXT),
        ConsoleKind::Fail => ("✕", c::ERR, c::TEXT),
        ConsoleKind::Skip => ("○", c::MUTED, c::MUTED),
        ConsoleKind::Error => ("!", c::ERR, c::ERR),
        ConsoleKind::NotSent => ("—", c::MUTED, c::MUTED),
        ConsoleKind::Note => ("›", c::MUTED, c::SOFT),
    };
    Frame::new().inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            ui.add_sized(
                [14.0, 18.0],
                egui::Label::new(RichText::new(icon).font(font::mono_strong(12.5)).color(icon_color)),
            );
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.add(egui::Label::new(RichText::new(&l.text).font(font::mono(12.5)).color(text_color)).wrap());
                if !l.detail.is_empty() {
                    let detail_color = if l.kind == ConsoleKind::Fail { c::SOFT } else { c::DIM };
                    ui.add(
                        egui::Label::new(RichText::new(&l.detail).font(font::sans(11.5)).color(detail_color)).wrap(),
                    );
                }
            });
        });
    });
}

fn idle(ui: &mut Ui) {
    ui.add_space(ui.available_height() * 0.35);
    ui.vertical_centered(|ui| {
        ui.label(RichText::new("No response yet").font(font::strong(13.0)).color(c::TEXT));
        ui.label(
            RichText::new(format!("Press Send or {} to see the response here.", shortcut("↵")))
                .font(font::sans(12.0))
                .color(c::MUTED),
        );
    });
}

/// Screen 38: per-phase progress while the request is in flight.
fn sending(
    ui: &mut Ui,
    host: &str,
    started: std::time::Instant,
    phases: &[funnel_application::ports::Phase],
    settings: &Settings,
    tab_id: TabId,
    out: &mut Vec<Action>,
) {
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
    Frame::new()
        .stroke(stroke(1.0, c::LINE_STRONG))
        .corner_radius(4)
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(14.0).color(c::MUTED));
                ui.label(RichText::new("Waiting for").font(font::sans(font::BODY)).color(c::TEXT));
                // Room for the time and Cancel on the right.
                super::common::elided_text(ui, host, font::mono(12.0), c::TEXT, 105.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if link(ui, "Cancel", c::ACCENT).clicked() {
                        out.push(Action::Cancel(tab_id));
                    }
                    ui.label(
                        RichText::new(elapsed_label(started))
                            .font(font::mono(11.5))
                            .color(c::MUTED),
                    );
                });
            });
        });
    ui.add_space(4.0);
    let rows: Vec<(String, Option<f64>)> = if phases.is_empty() {
        vec![("Preparing request".into(), None)]
    } else {
        phases.iter().map(|p| (p.name.clone(), p.done_ms)).collect()
    };
    for (name, done) in rows {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
        ui.painter().hline(rect.x_range(), rect.max.y, stroke(1.0, c::LINE));
        let at = rect.left_center() + vec2(5.0, 0.0);
        if done.is_some() {
            crate::ui::kit::icons::mark(ui.painter(), at, true, c::OK);
        } else {
            ui.painter().circle_stroke(at, 4.0, stroke(1.2, c::DIM));
        }
        ui.painter().text(
            rect.left_center() + vec2(24.0, 0.0),
            Align2::LEFT_CENTER,
            name,
            font::sans(font::BODY),
            c::TEXT,
        );
        let right = match done {
            Some(ms) => format_ms(ms),
            None => elapsed_label(started),
        };
        ui.painter().text(
            rect.right_center(),
            Align2::RIGHT_CENTER,
            right,
            font::mono(11.5),
            c::MUTED,
        );
    }
    ui.add_space(14.0);
    for w in [0.36, 0.56, 0.49, 0.27] {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 8.0), Sense::hover());
        ui.painter()
            .rect_filled(Rect::from_min_size(r.min, vec2(r.width() * w, 8.0)), 4, c::INPUT);
    }
    ui.add_space((ui.available_height() - 20.0).max(0.0));
    muted(
        ui,
        format!(
            "Timeout after {} s · change in Settings › Requests",
            settings.timeout_secs
        ),
    );
}

#[allow(clippy::too_many_arguments)]
fn done(
    ui: &mut Ui,
    resp: &Response,
    pane: ResponsePane,
    (closed, since): (&mut bool, &mut Option<Instant>),
    full: bool,
    request: &funnel_domain::Request,
    cx: &Cx,
    tab_id: TabId,
    out: &mut Vec<Action>,
) {
    let meta = format!(
        "{} · {}{}",
        format_ms(resp.timing.total_ms),
        format_bytes(resp.size_bytes),
        if resp.grpc_web() { " · gRPC-Web" } else { "" }
    );
    if let (true, funnel_domain::RequestKind::Grpc(g)) = (resp.switched_to_grpc_web(), &request.kind) {
        let host = cx.envs.scope().interpolate(g.address.trim()).0;
        let said = format!(
            "Sent again over gRPC-Web, automatically. {host} only accepts gRPC-Web, so Funnel will use it for this server from now on."
        );
        if banner(ui, BannerKind::Info, "gRPC-Web", &said, None, Some("Change"), false).action {
            out.push(Action::OpenSettings(crate::state::SettingsPage::Requests));
        }
    }
    if !*closed {
        let (kind, sentence, action) = status_message(resp, request, cx, tab_id);
        let error = !resp.status.is_success();
        let o = folding(ui, closed, since, error, |ui| {
            banner(
                ui,
                kind,
                &resp.status.label(),
                &sentence,
                Some(&meta),
                action.as_ref().map(|(l, _)| *l),
                true,
            )
        });
        if o.closed {
            *closed = true;
        }
        if o.action {
            if let Some((_, a)) = action {
                out.push(a);
            }
        }
    }
    if resp.truncated && !full {
        let o = banner(
            ui,
            BannerKind::Warning,
            "Large",
            &format!(
                "Showing the first {} of {}.",
                format_bytes(resp.body.len()),
                format_bytes(resp.size_bytes)
            ),
            None,
            Some("Save to file"),
            false,
        );
        if o.action {
            out.push(Action::SaveResponse(tab_id));
        }
    }
    match pane {
        ResponsePane::Console => {}
        // Keyed by the response too, so a new response starts at the top-left.
        ResponsePane::Body => {
            let key = ("resp", tab_id.0, resp.size_bytes, resp.timing.total_ms.to_bits());
            let lang = Lang::guess(&resp.body);
            let json = lang == Lang::Json && !matches!(request.kind, funnel_domain::RequestKind::WebSocket(_));
            let mut menu = |ui: &mut Ui, line: usize| {
                if json {
                    line_menu(ui, resp, key, line, tab_id, out);
                }
                tools_menu(ui, resp, &request.name, out);
            };
            code_view_menu(ui, key, &resp.body, lang, Some(&mut menu));
        }
        ResponsePane::Headers => {
            let list = if resp.headers.is_empty() {
                &resp.trailers
            } else {
                &resp.headers
            };
            if list.is_empty() {
                muted(ui, "No headers or trailers in this response.");
            }
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                egui::Grid::new("resp_headers")
                    .num_columns(2)
                    .spacing(vec2(18.0, 8.0))
                    .show(ui, |ui| {
                        for (k, v) in list {
                            ui.label(RichText::new(k).font(font::mono(12.0)).color(c::INFO));
                            ui.add(
                                egui::Label::new(RichText::new(v).font(font::mono(12.0)).color(c::TEXT))
                                    .wrap()
                                    .selectable(true),
                            );
                            ui.end_row();
                        }
                    });
            });
        }
        ResponsePane::Timing => timing(ui, &resp.timing),
    }
}

/// Right-click on a line of a JSON body: copy its value, or save it to a
/// variable (once, or on every send), or decode its Base64.
fn line_menu(
    ui: &mut Ui,
    resp: &Response,
    key: impl std::hash::Hash,
    line: usize,
    tab_id: TabId,
    out: &mut Vec<Action>,
) {
    ui.spacing_mut().item_spacing.y = 0.0;
    // Worked out once per opened menu, not every frame.
    let id = egui::Id::new(("line_path", key, line));
    let path = match ui.data(|d| d.get_temp::<Option<String>>(id)) {
        Some(p) => p,
        None => {
            let p = env_save::path_at_line(&resp.body, line);
            ui.data_mut(|d| d.insert_temp(id, p.clone()));
            p
        }
    };
    let Some(path) = path else {
        crate::ui::shell::menu::item(ui, "No value on this line", "", false);
        crate::ui::shell::menu::sep(ui);
        return;
    };
    // The heading fits the menu: a long path keeps its end.
    let shown: String = if path.chars().count() > 38 {
        let tail: String = path
            .chars()
            .rev()
            .take(37)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        format!("…{tail}")
    } else {
        path.clone()
    };
    crate::ui::shell::menu::heading(ui, &shown);
    if crate::ui::shell::menu::item(ui, "Copy value", "", true) {
        if let Some(v) = env_save::value_of(env_save::SaveFrom::Body, &path, resp) {
            ui.ctx().copy_text(v);
        }
    }
    if crate::ui::shell::menu::item(ui, "Capture to variable…", "", true) {
        out.push(Action::AskSaveVariable(tab_id, path.clone()));
    }
    if crate::ui::shell::menu::item(ui, "Capture on every send", "", true) {
        out.push(Action::AddSaveRule(tab_id, path.clone()));
    }
    crate::ui::shell::menu::sep(ui);
    // Only whether it is, not the value: it can be large, and this is kept.
    let id = id.with("base64");
    let value = || env_save::value_of(env_save::SaveFrom::Body, &path, resp);
    let is_base64 = match ui.data(|d| d.get_temp::<bool>(id)) {
        Some(known) => known,
        None => {
            let is = value().is_some_and(|v| funnel_domain::tools::looks_like_base64(&v));
            ui.data_mut(|d| d.insert_temp(id, is));
            is
        }
    };
    if is_base64 && crate::ui::shell::menu::item(ui, "Decode Base64", "", true) {
        out.extend(value().map(|v| Action::Tool(crate::state::ToolAction::DecodeValue(v))));
    }
}

/// The ways from a response into Tools.
fn tools_menu(ui: &mut Ui, resp: &Response, name: &str, out: &mut Vec<Action>) {
    use crate::state::ToolAction;
    ui.spacing_mut().item_spacing.y = 0.0;
    if crate::ui::shell::menu::item(ui, "Open body in Text Diff", "", !resp.body.is_empty()) {
        out.push(Action::Tool(ToolAction::DiffBody(
            resp.body.clone(),
            name.to_string(),
            resp.truncated,
        )));
    }
}

fn timing(ui: &mut Ui, t: &funnel_domain::Timing) {
    let total = t.total_ms.max(1.0);
    for (name, ms) in &t.phases {
        ui.horizontal(|ui| {
            ui.add_sized(
                vec2(190.0, 20.0),
                egui::Label::new(RichText::new(name).font(font::sans(12.0)).color(c::SOFT)),
            );
            let w = ui.available_width() - 80.0;
            let (r, _) = ui.allocate_exact_size(vec2(w, 8.0), Sense::hover());
            ui.painter().rect_filled(r, 4, c::INPUT);
            ui.painter().rect_filled(
                Rect::from_min_size(r.min, vec2((r.width() * (*ms / total).min(1.0) as f32).max(2.0), 8.0)),
                4,
                c::INFO,
            );
            ui.label(RichText::new(format_ms(*ms)).font(font::mono(11.5)).color(c::MUTED));
        });
    }
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new("Total").font(font::strong(12.0)).color(c::TEXT));
        ui.label(
            RichText::new(format_ms(t.total_ms))
                .font(font::mono_strong(12.0))
                .color(c::TEXT),
        );
    });
}

/// The auth a request sends (WebSocket: none of its own).
fn auth_of(request: &funnel_domain::Request) -> &Auth {
    static NONE: Auth = Auth::None;
    match &request.kind {
        funnel_domain::RequestKind::Http(h) => &h.auth,
        funnel_domain::RequestKind::Grpc(g) => &g.auth,
        funnel_domain::RequestKind::WebSocket(_) => &NONE,
    }
}

/// A header in Headers that carries the credentials: `Authorization`, or the
/// one the Auth tab would set (and which it then replaces).
fn credential_header(request: &funnel_domain::Request) -> Option<&str> {
    let funnel_domain::RequestKind::Http(h) = &request.kind else {
        return None;
    };
    let auth = h.auth.header_name();
    h.headers
        .iter()
        .filter(|kv| kv.enabled)
        .map(|kv| kv.key.trim())
        .find(|k| k.eq_ignore_ascii_case("authorization") || auth.is_some_and(|a| k.eq_ignore_ascii_case(a)))
}

/// 401 / UNAUTHENTICATED: what to check, named after what the request
/// actually sends — a header from Headers, its `{{variables}}` in the
/// environment, or the Auth tab.
fn unauthorized(
    auth: &Auth,
    header: Option<&str>,
    env: &str,
    tab_id: TabId,
) -> (String, Option<(&'static str, Action)>) {
    if let Some(name) = header {
        let sentence = if auth.header_name().is_some_and(|a| a.eq_ignore_ascii_case(name)) {
            format!(
                "The server rejected the {name} header from Headers. It is sent instead of {} from the Auth tab.",
                auth.label()
            )
        } else {
            format!("The server rejected the {name} header from Headers. Check its value.")
        };
        return (sentence, Some(("Open Auth", Action::ShowAuth(tab_id))));
    }
    let vars = |fields: &[&str]| -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for f in fields {
            for seg in funnel_domain::variables::segments(f) {
                if let funnel_domain::Segment::Var { name, .. } = seg {
                    if !names.iter().any(|n| n == name) {
                        names.push(name.to_string());
                    }
                }
            }
        }
        names
    };
    let (what, names) = match auth {
        Auth::None => {
            return (
                "The server wants credentials, and this request sends none. Add them in the Auth tab.".into(),
                Some(("Open Auth", Action::ShowAuth(tab_id))),
            )
        }
        Auth::Bearer { token, .. } => ("the token", vars(&[token])),
        Auth::Basic { username, password } => ("the username and password", vars(&[username, password])),
        Auth::ApiKey { value, .. } => ("the API key", vars(&[value])),
    };
    match names.as_slice() {
        [] => (
            format!("The server rejected {what}. Check them in the Auth tab."),
            Some(("Open Auth", Action::ShowAuth(tab_id))),
        ),
        names => {
            let list = names
                .iter()
                .map(|n| format!("{{{{{n}}}}}"))
                .collect::<Vec<_>>()
                .join(" and ");
            (
                format!("The server rejected {what}. Check {list} in {env}."),
                Some(("Edit environment", Action::EditVariable(names[0].clone()))),
            )
        }
    }
}

/// Plain sentence + optional action for a finished response.
fn status_message(
    resp: &Response,
    request: &funnel_domain::Request,
    cx: &Cx,
    tab_id: TabId,
) -> (BannerKind, String, Option<(&'static str, Action)>) {
    let env = cx
        .envs
        .active_env()
        .map(|e| e.name.clone())
        .unwrap_or_else(|| "the active environment".into());
    if resp.status.is_success() {
        return (BannerKind::Ok, "Request succeeded.".into(), None);
    }
    if resp.status.is_unauthenticated() {
        let (sentence, action) = unauthorized(auth_of(request), credential_header(request), &env, tab_id);
        return (BannerKind::Error, sentence, action);
    }
    // gRPC UNIMPLEMENTED "unknown service": the imported proto doesn't match
    // what this server runs. Offer to read the server's own services.
    if let ResponseStatus::Grpc { code: 12, message, .. } = &resp.status {
        if message.starts_with("unknown service") {
            return (
                BannerKind::Error,
                format!("{message}. This server runs different services than the imported .proto."),
                Some(("Load from server", Action::LoadServicesFromServer(tab_id))),
            );
        }
    }
    let sentence = match &resp.status {
        ResponseStatus::Http { code, .. } if *code >= 500 => {
            "The server failed while handling the request.".to_string()
        }
        ResponseStatus::Http { code, .. } if *code == 404 => "Nothing was found at this URL.".to_string(),
        ResponseStatus::Http { .. } => "The server rejected the request.".to_string(),
        ResponseStatus::Grpc { message, .. } if !message.is_empty() => message.clone(),
        ResponseStatus::Grpc { .. } => "The server returned an error.".to_string(),
    };
    (BannerKind::Error, sentence, None)
}

#[allow(clippy::too_many_arguments)]
fn failed(
    ui: &mut Ui,
    err: &RequestError,
    (closed, since): (&mut bool, &mut Option<Instant>),
    retry_timeout: &mut String,
    draft: &funnel_domain::Request,
    cx: &Cx,
    tab_id: TabId,
    out: &mut Vec<Action>,
) {
    let env_name = cx
        .envs
        .active_env()
        .map(|e| e.name.clone())
        .unwrap_or_else(|| "your environment".into());
    let (action, act): (Option<&str>, Option<Action>) = match err {
        RequestError::Unreachable { .. } | RequestError::Offline { .. } | RequestError::Cancelled => (
            Some(if matches!(err, RequestError::Cancelled) {
                "Send again"
            } else {
                "Retry"
            }),
            Some(Action::Send(tab_id)),
        ),
        RequestError::Timeout { .. } => (Some("Retry"), Some(Action::Send(tab_id))),
        RequestError::UnresolvedVariables(names) => (
            Some("Fill in now"),
            Some(Action::EditVariable(names.first().cloned().unwrap_or_default())),
        ),
        _ => (None, None),
    };
    if !*closed {
        let kind = if matches!(err, RequestError::Cancelled) {
            BannerKind::Warning
        } else {
            BannerKind::Error
        };
        // Name the environment, like the Env page does, so it's clear where to fill it in.
        let sentence = match (err, cx.envs.active_env()) {
            (RequestError::UnresolvedVariables(names), Some(env)) => {
                let vars: Vec<String> = names.iter().map(|n| format!("{{{{{n}}}}}")).collect();
                let verb = if names.len() == 1 { "has" } else { "have" };
                format!("{} {verb} no value in {} yet.", vars.join(", "), env.name)
            }
            _ => err.sentence(),
        };
        let o = folding(ui, closed, since, true, |ui| {
            banner(ui, kind, &err.label(), &sentence, None, action, true)
        });
        if o.closed {
            *closed = true;
        }
        if o.action {
            if let Some(a) = act.clone() {
                out.push(a);
            }
        }
    }

    match err {
        RequestError::Unreachable { host, detail } => {
            caption(ui, "What to check");
            check_row(ui, "Is the server running?", "", None, out);
            check_row(
                ui,
                &format!("Is it right in {env_name}?"),
                host,
                Some(("Edit environment", Action::Section(crate::state::Section::Env))),
                out,
            );
            if let RequestKind::Grpc(g) = &draft.kind {
                check_row(
                    ui,
                    "Is TLS on the right setting?",
                    if g.tls { "TLS on" } else { "TLS off" },
                    None,
                    out,
                );
            } else if matches!(draft.kind, RequestKind::Http(_)) {
                // The system's proxy settings aren't read.
                check_row(ui, "Do you need a VPN or proxy?", "HTTPS_PROXY", None, out);
            }
            ui.add_space(8.0);
            ui.add(egui::Label::new(RichText::new(detail).font(font::mono(11.0)).color(c::DIM)).wrap());
        }
        RequestError::Timeout { .. } => {
            muted(
                ui,
                "The server may be slow or stuck. Retry, or give this request more time.",
            );
            caption(ui, "Timeout for this request");
            ui.horizontal(|ui| {
                input(ui, retry_timeout, 70.0, true, "60");
                ui.label(RichText::new("s").font(font::mono(12.0)).color(c::MUTED));
                muted(
                    ui,
                    format!("Default {} s · Settings › Requests", cx.settings.timeout_secs),
                );
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let secs: u32 = retry_timeout.trim().parse().unwrap_or(60);
                if primary_button(ui, &format!("Retry with {secs} s")).clicked() {
                    out.push(Action::RetryWithTimeout(tab_id, secs));
                }
                if secondary_button(ui, "Cancel").clicked() {
                    *closed = true;
                }
            });
        }
        RequestError::Offline { .. } => {
            muted(
                ui,
                "Requests to localhost still work. Your last response stays readable below once you're back online.",
            );
        }
        RequestError::Tls { detail, .. } => {
            muted(
                ui,
                if matches!(draft.kind, RequestKind::Http(_)) {
                    "For local servers with self-signed certificates, turn off Verify TLS in this request's Options tab."
                } else {
                    "For local servers with self-signed certificates, add the certificate to this computer's trusted ones."
                },
            );
            ui.add(egui::Label::new(RichText::new(detail).font(font::mono(11.0)).color(c::DIM)).wrap());
        }
        RequestError::Schema { .. } => {
            muted(ui, "Fix the highlighted line in the Message tab, then send again.");
            // The server may have a newer schema than the one stored.
            if let RequestKind::Grpc(g) = &draft.kind {
                if let Some(file) = g.server_schema().and_then(|f| f.file_name()) {
                    ui.add_space(8.0);
                    check_row(
                        ui,
                        "Did the server's schema change?",
                        &file.to_string_lossy(),
                        Some((
                            "Reload from server",
                            Action::ReloadSchema(crate::controller::ReloadFrom::Tab(tab_id)),
                        )),
                        out,
                    );
                }
            }
        }
        _ => {}
    }
}

fn check_row(ui: &mut Ui, question: &str, value: &str, action: Option<(&str, Action)>, out: &mut Vec<Action>) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
    ui.painter().hline(rect.x_range(), rect.max.y, stroke(1.0, c::LINE));
    let mut x = rect.max.x;
    if let Some((label, a)) = action {
        let galley = ui
            .painter()
            .layout_no_wrap(label.to_string(), font::sans(font::BODY), c::ACCENT);
        let r = Rect::from_min_size(
            pos2(x - galley.size().x, rect.center().y - galley.size().y / 2.0),
            galley.size(),
        );
        let resp = ui
            .interact(r, ui.id().with(question), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        ui.painter()
            .galley(r.min, galley, if resp.hovered() { c::ACCENT_HOVER } else { c::ACCENT });
        if resp.clicked() {
            out.push(a);
        }
        x = r.min.x - 12.0;
    }
    // A long environment name is cut before the link; the value keeps what it needs, up to 45% of the row.
    let row = x - rect.left();
    let wanted = |text: &str| {
        let g = ui
            .painter()
            .layout_no_wrap(text.to_string(), font::mono(11.5), c::MUTED);
        g.size().x.min(row * 0.45) + 16.0
    };
    let value_w = if value.is_empty() { 0.0 } else { wanted(value) };
    let asked_g = crate::ui::kit::elided(ui, question, font::sans(font::BODY), c::TEXT, row - value_w);
    let asked = Rect::from_min_size(
        pos2(rect.left(), rect.center().y - asked_g.size().y / 2.0),
        asked_g.size(),
    );
    ui.painter().galley(asked.min, asked_g, c::TEXT);
    if !value.is_empty() {
        // A long address is cut with "…" before the question.
        let g = crate::ui::kit::elided(ui, value, font::mono(11.5), c::MUTED, x - asked.max.x - 16.0);
        ui.painter()
            .galley(pos2(x - g.size().x, rect.center().y - g.size().y / 2.0), g, c::MUTED);
    }
}

#[cfg(test)]
mod unauthorized_tests {
    use super::*;

    #[test]
    fn the_banner_names_what_the_request_actually_sends() {
        let tab = TabId(1);
        let basic = Auth::Basic {
            username: "brifast".into(),
            password: "secret".into(),
        };
        let (s, _) = unauthorized(&basic, None, "Staging", tab);
        assert_eq!(
            s,
            "The server rejected the username and password. Check them in the Auth tab."
        );
        let basic_vars = Auth::Basic {
            username: "{{user}}".into(),
            password: "{{pass}}".into(),
        };
        let (s, a) = unauthorized(&basic_vars, None, "Staging", tab);
        assert_eq!(
            s,
            "The server rejected the username and password. Check {{user}} and {{pass}} in Staging."
        );
        assert!(matches!(a, Some((_, Action::EditVariable(v))) if v == "user"));
        let bearer = Auth::Bearer {
            token: "{{access_token}}".into(),
            prefix: "Bearer".into(),
        };
        assert!(unauthorized(&bearer, None, "Staging", tab)
            .0
            .contains("{{access_token}}"));
        assert!(unauthorized(&Auth::None, None, "Staging", tab).0.contains("sends none"));
        // A saved Authorization header replaces Basic from the Auth tab.
        assert_eq!(
            unauthorized(&basic, Some("Authorization"), "Staging", tab).0,
            "The server rejected the Authorization header from Headers. It is sent instead of Basic from the Auth tab."
        );
    }
}
