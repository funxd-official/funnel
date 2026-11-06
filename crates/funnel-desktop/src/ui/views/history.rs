//! History detail (screens 10–11): a failed request is compared with the
//! closest successful attempt automatically.

use super::common::{pane_header, split, Side, PAD};
use crate::actions::Action;
use crate::state::{AppState, HistoryPane};
use crate::ui::kit::{
    badge, banner, caption, code_view, dashed_rect, empty_state, icons::Icon, muted, primary_button, secondary_button,
    tab_strip, BannerKind, Lang, TabItem,
};
use crate::ui::theme::{c, font, shortcut, stroke};
use chrono::Local;
use egui::{vec2, Frame, Margin, RichText, Ui};
use funnel_domain::history::{diff_headers, DiffLine};
use funnel_domain::response::{format_bytes, format_ms};
use funnel_domain::{HistoryEntry, HistoryOutcome};

pub fn show(ui: &mut Ui, state: &mut AppState, out: &mut Vec<Action>) {
    let entry = state
        .history
        .selected
        .and_then(|id| state.history.entries.iter().find(|e| e.id == id))
        .or_else(|| state.history.entries.first())
        .cloned();
    let Some(entry) = entry else {
        ui.add_space(ui.available_height() * 0.3);
        let (primary, link) = empty_state(
            ui,
            Icon::History,
            "Nothing sent yet",
            "Every request you send is saved here with its response, so you can compare or resend it.",
            Some(&format!("Send a request {}", shortcut("↵"))),
            Some("Change how long history is kept"),
        );
        if primary {
            out.push(Action::Section(crate::state::Section::Collections));
        }
        if link {
            out.push(Action::OpenSettings(crate::state::SettingsPage::DataPrivacy));
        }
        return;
    };
    state.history.selected = Some(entry.id);
    let sibling = entry.find_successful_sibling(&state.history.entries).cloned();

    header(ui, &entry, sibling.as_ref(), &mut state.history.banner_closed, out);
    let pane = &mut state.history.pane;
    match &sibling {
        Some(ok) => split(ui, 0.5, |ui, side| match side {
            Side::Left => detail(ui, &entry, pane),
            Side::Right => diff(ui, &entry, ok, out),
        }),
        None => detail(ui, &entry, pane),
    }
}

fn header(ui: &mut Ui, e: &HistoryEntry, sibling: Option<&HistoryEntry>, closed: &mut bool, out: &mut Vec<Action>) {
    Frame::new()
        .inner_margin(Margin {
            left: 24,
            right: 24,
            top: 16,
            bottom: 14,
        })
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            ui.horizontal(|ui| {
                badge(ui, &e.badge);
                ui.label(RichText::new(&e.name).font(font::strong(16.0)).color(c::TEXT));
                let target = e.sent.target.split_once(' ').map_or(e.sent.target.as_str(), |(_, t)| t);
                let path = funnel_domain::url::split_query(target).0;
                let path = path
                    .split_once("://")
                    .map_or(path, |(_, r)| r.find('/').map_or(r, |i| &r[i..]));
                ui.label(RichText::new(path).font(font::mono(12.0)).color(c::DIM));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if primary_button(ui, "↻ Resend").clicked() {
                        out.push(Action::Resend(e.id));
                    }
                    if secondary_button(ui, "Open in tab").clicked() {
                        out.push(Action::OpenHistoryInTab(e.id));
                    }
                });
            });
            ui.horizontal(|ui| {
                let local = e.at.with_timezone(&Local);
                let day = if local.date_naive() == Local::now().date_naive() {
                    "Today".to_string()
                } else {
                    local.format("%d %b").to_string()
                };
                ui.label(
                    RichText::new(format!("{day} {}", local.format("%H:%M:%S")))
                        .font(font::sans(12.0))
                        .color(c::SOFT),
                );
                if let Some(env) = &e.environment {
                    ui.add_space(8.0);
                    ui.label(RichText::new("Environment").font(font::sans(12.0)).color(c::SOFT));
                    ui.label(RichText::new(env).font(font::sans(12.0)).color(c::ACCENT));
                }
                ui.add_space(8.0);
                ui.label(
                    RichText::new(format!(
                        "{} · {}",
                        format_ms(e.duration_ms),
                        format_bytes(e.size_bytes())
                    ))
                    .font(font::mono(12.0))
                    .color(c::SOFT),
                );
            });
            if !e.succeeded() && !*closed {
                let (label, sentence) = match &e.outcome {
                    HistoryOutcome::Response(r) => (r.status.label(), r.status.label()),
                    HistoryOutcome::Failed(err) => (err.label(), err.sentence()),
                };
                let mut sentence = match &e.outcome {
                    HistoryOutcome::Response(r) if r.status.is_unauthenticated() => {
                        "The server rejected the login credentials.".to_string()
                    }
                    HistoryOutcome::Response(_) => "The server rejected the request.".to_string(),
                    _ => sentence,
                };
                if let Some(ok) = sibling {
                    sentence.push_str(&format!(
                        " The attempt at {} succeeded — see the difference below.",
                        ok.at.with_timezone(&Local).format("%H:%M")
                    ));
                }
                if banner(ui, BannerKind::Error, &label, &sentence, None, None, true).closed {
                    *closed = true;
                }
            }
        });
    crate::ui::kit::hline(ui);
}

fn detail(ui: &mut Ui, e: &HistoryEntry, pane: &mut HistoryPane) {
    pane_header(
        ui,
        |ui| {
            tab_strip(
                ui,
                pane,
                &[
                    TabItem::new(HistoryPane::Sent, "Sent request"),
                    TabItem::new(HistoryPane::Response, "Response"),
                    TabItem::new(HistoryPane::Timing, "Timing"),
                ],
            );
        },
        |_| {},
    );
    Frame::new().inner_margin(Margin::same(PAD)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 6.0;
        match pane {
            HistoryPane::Sent => {
                caption(ui, "Target");
                ui.add(egui::Label::new(RichText::new(&e.sent.target).font(font::mono(12.0)).color(c::TEXT)).wrap());
                ui.add_space(6.0);
                caption(
                    ui,
                    if e.protocol == funnel_domain::Protocol::Grpc {
                        "Metadata"
                    } else {
                        "Headers"
                    },
                );
                if e.sent.headers.is_empty() {
                    muted(ui, "None sent.");
                }
                egui::Grid::new("sent_headers")
                    .num_columns(2)
                    .spacing(vec2(24.0, 6.0))
                    .show(ui, |ui| {
                        for (k, v) in &e.sent.headers {
                            ui.label(RichText::new(k).font(font::mono(12.0)).color(c::SOFT));
                            ui.label(RichText::new(v).font(font::mono(12.0)).color(c::TEXT));
                            ui.end_row();
                        }
                    });
                if !e.sent.headers.is_empty() {
                    muted(ui, "Secret values are masked in history.");
                }
                if !e.sent.body.is_empty() {
                    ui.add_space(6.0);
                    caption(ui, "Body");
                    let body = serde_json::from_str::<serde_json::Value>(&e.sent.body)
                        .ok()
                        .and_then(|v| serde_json::to_string_pretty(&v).ok())
                        .unwrap_or_else(|| e.sent.body.clone());
                    code_view(ui, ("hist_body", e.id.to_string()), &body, Lang::guess(&body));
                }
            }
            HistoryPane::Response => match &e.outcome {
                HistoryOutcome::Response(r) => {
                    ui.horizontal(|ui| {
                        let color = if r.status.is_success() { c::OK } else { c::ERR };
                        ui.label(
                            RichText::new(r.status.label())
                                .font(font::mono_strong(12.0))
                                .color(color),
                        );
                        muted(
                            ui,
                            format!("{} · {}", format_ms(r.timing.total_ms), format_bytes(r.size_bytes)),
                        );
                    });
                    if r.truncated {
                        muted(
                            ui,
                            format!("History keeps the first {} of the body.", format_bytes(r.body.len())),
                        );
                    }
                    code_view(ui, ("hist_resp", e.id.to_string()), &r.body, Lang::guess(&r.body));
                }
                HistoryOutcome::Failed(err) => {
                    ui.label(RichText::new(err.label()).font(font::mono_strong(12.0)).color(c::ERR));
                    ui.label(RichText::new(err.sentence()).font(font::sans(12.5)).color(c::TEXT));
                }
            },
            HistoryPane::Timing => match &e.outcome {
                HistoryOutcome::Response(r) => {
                    for (name, ms) in &r.timing.phases {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(name).font(font::sans(12.0)).color(c::SOFT));
                            ui.label(RichText::new(format_ms(*ms)).font(font::mono(12.0)).color(c::TEXT));
                        });
                    }
                    ui.label(
                        RichText::new(format!("Total {}", format_ms(r.timing.total_ms)))
                            .font(font::strong(12.0))
                            .color(c::TEXT),
                    );
                }
                HistoryOutcome::Failed(_) => {
                    muted(ui, format!("Failed after {}", format_ms(e.duration_ms)));
                }
            },
        }
    });
}

fn diff(ui: &mut Ui, failed: &HistoryEntry, ok: &HistoryEntry, out: &mut Vec<Action>) {
    let at = ok.at.with_timezone(&Local).format("%H:%M").to_string();
    let mut tab = 0;
    pane_header(
        ui,
        |ui| {
            tab_strip(ui, &mut tab, &[TabItem::new(0, &format!("Diff with {at} attempt"))]);
        },
        |_| {},
    );
    Frame::new().inner_margin(Margin::same(PAD)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let lines = diff_headers(&failed.sent, &ok.sent);
        let body_differs = failed.sent.body != ok.sent.body;
        let count = lines.len() / 2 + body_differs as usize;
        let summary = match count {
            0 => "No difference in what was sent. The server state may have changed between attempts.".to_string(),
            1 => "1 difference found. Everything else is identical.".to_string(),
            n => format!("{n} differences found."),
        };
        ui.label(RichText::new(summary).font(font::sans(12.5)).color(c::SOFT));
        ui.add_space(8.0);
        if !lines.is_empty() {
            Frame::new()
                .stroke(stroke(1.0, c::LINE))
                .corner_radius(4)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    Frame::new()
                        .fill(c::PANEL)
                        .inner_margin(Margin::symmetric(10, 6))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(RichText::new("Headers").font(font::sans(11.5)).color(c::MUTED));
                        });
                    for l in &lines {
                        let (sign, text, color, fill) = match l {
                            DiffLine::Removed(t) => ("-", t, c::ERR, crate::ui::theme::tint(c::ERR, 18)),
                            DiffLine::Added(t) => ("+", t, c::OK, crate::ui::theme::tint(c::OK, 18)),
                        };
                        Frame::new()
                            .fill(fill)
                            .inner_margin(Margin::symmetric(10, 5))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.label(
                                    RichText::new(format!("{sign} {text}"))
                                        .font(font::mono(12.0))
                                        .color(color),
                                );
                            });
                    }
                });
        }
        if body_differs {
            ui.add_space(6.0);
            muted(ui, "The body also differs — open both entries to compare.");
        }
        let missing_on_failed = lines.iter().find_map(|l| match l {
            DiffLine::Removed(t) if t.ends_with("(missing)") => t.split(':').next().map(str::to_string),
            _ => None,
        });
        if let Some(header) = missing_on_failed {
            ui.add_space(10.0);
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 72.0), egui::Sense::hover());
            dashed_rect(ui, r, c::LINE_STRONG);
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r.shrink(12.0)));
            child.label(
                RichText::new(format!(
                    "The {header} header only exists in the successful attempt. Add it to the request?"
                ))
                .font(font::sans(12.0))
                .color(c::SOFT),
            );
            if crate::ui::kit::small_link(&mut child, &format!("Open \"{}\" →", failed.name), c::ACCENT).clicked() {
                out.push(Action::OpenHistoryInTab(failed.id));
            }
        }
    });
}
