//! Settings › About & updates (37.1–37.4): who made Funnel and which
//! version this is, the update status card, what's new, update settings
//! and build details.

use super::common::toggle_row;
use crate::actions::Action;
use crate::state::AppState;
use crate::ui::kit::{caption, muted, pill, primary_button, secondary_button, segmented, setting_row, small_link};
use crate::ui::theme::{c, font, stroke, tint};
use egui::{pos2, vec2, Align2, Color32, Frame, Margin, Rect, RichText, Sense, Ui};
use funnel_domain::update::{mb, mb_progress, Channel, FailReason, UpdateState};

pub const AUTHOR: &str = "Imam Hidayat";
pub const AUTHOR_EMAIL: &str = "imamhidayat1998@gmail.com";
pub const AUTHOR_PROFILE: &str = "https://www.linkedin.com/in/imamhida1998";
pub const DOCS: &str = "https://funnel.app/docs";
pub const ISSUES: &str = "https://funnel.app/issues";
pub const RELEASE_NOTES: &str = "https://funnel.app/releases";
pub const DOWNLOAD: &str = "https://funnel.app/download";

/// Logo, version, channel badge and the "by …" line (replaces the page title).
pub fn header(ui: &mut Ui, out: &mut Vec<Action>) {
    Frame::new()
        .inner_margin(Margin {
            left: 28,
            right: 28,
            top: 18,
            bottom: 16,
        })
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 16.0;
                let (tile, _) = ui.allocate_exact_size(vec2(56.0, 56.0), Sense::hover());
                ui.painter().rect(
                    tile,
                    10,
                    c::CHROME,
                    stroke(1.0, c::LINE_STRONG),
                    egui::StrokeKind::Inside,
                );
                let h = 26.0;
                let w = crate::ui::brand::mark_width(h);
                crate::ui::brand::paint_mark(
                    ui.painter(),
                    tile.center() - vec2(w / 2.0, h / 2.0),
                    h,
                    crate::ui::brand::ON_DARK,
                );
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        ui.label(RichText::new("Funnel").font(font::strong(20.0)).color(c::TEXT));
                        ui.label(
                            RichText::new(crate::build_info::version())
                                .font(font::mono_strong(13.0))
                                .color(c::SOFT),
                        );
                        if crate::build_info::is_beta() {
                            pill(ui, "BETA", c::ACCENT, true);
                        } else {
                            pill(ui, "STABLE", c::OK, true);
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        muted(ui, "gRPC, REST and WebSocket client · by");
                        if small_link(ui, AUTHOR, c::ACCENT)
                            .on_hover_text(format!("{AUTHOR} on LinkedIn"))
                            .clicked()
                        {
                            out.push(Action::OpenUrl(AUTHOR_PROFILE.into()));
                        }
                    });
                });
            });
        });
}

pub fn page(ui: &mut Ui, state: &AppState, out: &mut Vec<Action>) {
    let w = (ui.available_width() - 36.0).max(0.0);
    let (left_w, right_w) = (w * 0.55, w * 0.45);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 36.0;
        ui.vertical(|ui| {
            ui.set_width(left_w);
            status_card(ui, state, out);
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (slot, _) = ui.allocate_exact_size(vec2(10.0, 14.0), Sense::hover());
                crate::ui::kit::icons::mark(ui.painter(), slot.center(), true, c::DIM);
                ui.label(
                    RichText::new("Updates are signed and checked before installing.")
                        .font(font::sans(font::SMALL))
                        .color(c::DIM),
                );
            });
            latest_line(ui, &state.update.latest);
            ui.add_space(18.0);
            whats_new(ui, state, out);
        });
        ui.vertical(|ui| {
            ui.set_width(right_w);
            settings(ui, state, out);
            ui.add_space(18.0);
            about(ui, out);
        });
    });
}

fn status_card(ui: &mut Ui, state: &AppState, out: &mut Vec<Action>) {
    let current = crate::build_info::version();
    let update = &state.update;
    let border = match &update.state {
        UpdateState::UpToDate { .. } => c::OK,
        UpdateState::Failed { .. } => c::ERR,
        UpdateState::Available { .. }
        | UpdateState::Downloading { .. }
        | UpdateState::Paused { .. }
        | UpdateState::Ready { .. } => c::ACCENT,
        _ => c::LINE_STRONG,
    };
    Frame::new()
        .fill(tint(border, 14))
        .stroke(stroke(1.0, tint(border, 150)))
        .corner_radius(6)
        .inner_margin(Margin::symmetric(16, 14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 4.0;
            match &update.state {
                UpdateState::Idle | UpdateState::UpToDate { .. } => {
                    let when = state
                        .settings
                        .update_last_checked
                        .map(checked_label)
                        .unwrap_or_else(|| "not checked yet".into());
                    let detail = match state.settings.update_channel {
                        funnel_domain::update::Channel::Stable => {
                            format!("Funnel {current} is the latest Stable version · {when}")
                        }
                        // Beta gets Stable releases too: no beta newer than this yet.
                        funnel_domain::update::Channel::Beta => {
                            format!("Funnel {current} is the latest version, and no beta is newer · {when}")
                        }
                    };
                    let skipped = (state.settings.update_skipped.as_deref())
                        .filter(|v| funnel_domain::update::offer(v, current, None));
                    if let Some(v) = skipped {
                        let detail = format!("You have Funnel {current}. The next version is offered again · {when}");
                        title_row(ui, None, &format!("Funnel {v} was skipped"), &detail, |ui| {
                            if secondary_button(ui, &format!("Get {v}")).clicked() {
                                out.push(Action::UnskipUpdate);
                            }
                        });
                        return;
                    }
                    title_row(ui, Some(c::OK), "You’re up to date", &detail, |ui| {
                        if secondary_button(ui, "Check now").clicked() {
                            out.push(Action::CheckForUpdates);
                        }
                    });
                }
                UpdateState::Offline { checked_at } => {
                    let detail = format!("You have Funnel {current} · last tried {}", when_label(*checked_at));
                    title_row(ui, None, &format!("Funnel {current}"), &detail, |_| {});
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        muted(ui, "Couldn’t check ·");
                        if small_link(ui, "Try again", c::ACCENT).clicked() {
                            out.push(Action::CheckForUpdates);
                        }
                    });
                }
                UpdateState::Checking => {
                    ui.horizontal(|ui| {
                        ui.add(egui::Spinner::new().size(14.0).color(c::MUTED));
                        ui.label(
                            RichText::new("Checking for updates…")
                                .font(font::strong(13.0))
                                .color(c::TEXT),
                        );
                    });
                }
                UpdateState::Available { version } if update.back_to_stable => {
                    labelled(
                        ui,
                        ("STABLE", c::OK),
                        &format!("Go back to Stable {version}"),
                        &format!(
                            "You have beta {current}, newer than Stable. Settings added in the beta may be reset; collections stay."
                        ),
                    );
                    ui.add_space(8.0);
                    footer(ui, out, skip_link, |ui, out| {
                        if primary_button(ui, &format!("Download Stable {version}")).clicked() {
                            out.push(Action::ResumeUpdate);
                        }
                    });
                }
                UpdateState::Available { version } => {
                    labelled(
                        ui,
                        ("NEW", c::ACCENT),
                        &format!("Funnel {version} is available"),
                        &release_line(state),
                    );
                    ui.add_space(8.0);
                    footer(ui, out, skip_link, |ui, out| {
                        if primary_button(ui, "Download").clicked() {
                            out.push(Action::ResumeUpdate);
                        }
                    });
                }
                UpdateState::Downloading { version, done, total } | UpdateState::Paused { version, done, total } => {
                    let paused = matches!(update.state, UpdateState::Paused { .. });
                    labelled(
                        ui,
                        ("NEW", c::ACCENT),
                        &format!("Funnel {version} is available"),
                        &release_line(state),
                    );
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        let left = if paused {
                            format!("Download paused at {}", mb_progress(*done, *total))
                        } else {
                            "Downloading in the background…".to_string()
                        };
                        ui.label(RichText::new(left).font(font::sans(12.0)).color(c::SOFT));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let pct = update.state.percent().unwrap_or(0);
                            // Paused already says how far it got on the left.
                            let right = if paused {
                                format!("{pct}%")
                            } else {
                                format!("{pct}% · {}", mb_progress(*done, *total))
                            };
                            ui.label(RichText::new(right).font(font::sans(font::SMALL)).color(c::MUTED));
                        });
                    });
                    progress_bar(ui, *done, *total, if paused { c::MUTED } else { c::ACCENT });
                    ui.add_space(6.0);
                    footer(ui, out, skip_link, |ui, out| {
                        if paused {
                            if primary_button(ui, "Resume").clicked() {
                                out.push(Action::ResumeUpdate);
                            }
                        } else if secondary_button(ui, "Pause").clicked() {
                            out.push(Action::PauseUpdate);
                        }
                    });
                }
                UpdateState::Ready { version } => ready(ui, state, version, out),
                UpdateState::Failed {
                    version,
                    reason,
                    done,
                    total,
                } => {
                    let detail = match reason {
                        FailReason::Network if *done == 0 => format!(
                            "The download couldn’t start. Funnel {current} is still installed and works as before."
                        ),
                        FailReason::Network => format!(
                            "The download stopped at {}. Funnel {current} is still installed and works as before.",
                            mb_progress(*done, *total)
                        ),
                        FailReason::Damaged => format!(
                            "The download was damaged, so Funnel removed it. Funnel {current} is still installed \
                             and works as before."
                        ),
                    };
                    labelled(
                        ui,
                        ("FAILED", c::ERR),
                        &format!("Couldn’t update to {version}"),
                        &detail,
                    );
                    ui.add_space(8.0);
                    let hint = match reason {
                        FailReason::Network if *done > 0 => format!("Try again resumes from {}.", mb(*done)),
                        _ => "Try again starts the download again.".to_string(),
                    };
                    // On its own line: beside two buttons it has no room in a small window.
                    ui.label(RichText::new(hint).font(font::sans(font::SMALL)).color(c::DIM));
                    footer(
                        ui,
                        out,
                        |_, _| {},
                        |ui, out| {
                            if primary_button(ui, "Try again").clicked() {
                                out.push(Action::ResumeUpdate);
                            }
                            if secondary_button(ui, "Download from funnel.app ↗").clicked() {
                                out.push(Action::OpenUrl(DOWNLOAD.into()));
                            }
                        },
                    );
                }
            }
        });
}

/// 37.3: ready to restart; a running job turns the main button into
/// "Restart when the test finishes".
fn ready(ui: &mut Ui, state: &AppState, version: &str, out: &mut Vec<Action>) {
    if let Some(why) = &state.update.blocked {
        labelled(
            ui,
            ("READY", c::ACCENT),
            &format!("Move Funnel to finish updating to {version}"),
            why,
        );
        ui.add_space(10.0);
        footer(
            ui,
            out,
            |ui, out| {
                if small_link(ui, "Later", c::MUTED).clicked() {
                    out.push(Action::UpdateLater);
                }
            },
            |_, _| {},
        );
        return;
    }
    labelled(
        ui,
        ("READY", c::ACCENT),
        &format!("Restart to finish updating to {version}"),
        "Downloaded and signature checked. Your tabs and unsaved edits are restored after restart.",
    );
    let jobs = crate::controller::update_jobs(state);
    if let Some((what, name)) = jobs.first() {
        ui.add_space(10.0);
        Frame::new()
            .fill(c::MAIN)
            .stroke(stroke(1.0, c::LINE))
            .corner_radius(5)
            .inner_margin(Margin::symmetric(12, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let (dot, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                    ui.painter().circle_filled(dot.center(), 4.0, c::INFO);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        let line = if jobs.len() == 1 {
                            let left = load_time_left(state).map(|t| format!(" · {t}")).unwrap_or_default();
                            format!("1 {what} is running · {name}{left}")
                        } else {
                            format!("{} jobs are running", jobs.len())
                        };
                        ui.label(RichText::new(line).font(font::sans(12.5)).color(c::TEXT));
                        let stop = if jobs.len() == 1 { "it" } else { "them" };
                        ui.label(
                            RichText::new(format!("Restarting now would stop {stop}."))
                                .font(font::sans(font::SMALL))
                                .color(c::DIM),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let open = if jobs.len() == 1 && what == "load test" {
                            "Open load test"
                        } else if jobs.len() == 1 {
                            "Open test"
                        } else {
                            "Open Activity"
                        };
                        if secondary_button(ui, open).clicked() {
                            out.push(Action::OpenRunningJob);
                        }
                    });
                });
            });
    }
    ui.add_space(10.0);
    let waiting = state.update.restart_when_idle;
    footer(
        ui,
        out,
        |ui, out| {
            if small_link(ui, "Later", c::MUTED).clicked() {
                out.push(Action::UpdateLater);
            }
        },
        |ui, out| {
            if jobs.is_empty() {
                if primary_button(ui, "Restart now").clicked() {
                    out.push(Action::RestartToUpdate);
                }
            } else {
                let label = if waiting {
                    "Restarts when the test finishes"
                } else {
                    "Restart when the test finishes"
                };
                if crate::ui::kit::primary_button_enabled(ui, label, !waiting).clicked() {
                    out.push(Action::RestartWhenIdle);
                }
                if secondary_button(ui, "Restart now").clicked() {
                    out.push(Action::RestartToUpdate);
                }
            }
        },
    );
}

/// `1 min left` for a load test that runs for a set time.
fn load_time_left(state: &AppState) -> Option<String> {
    let running = state.tests.load.running.as_ref()?;
    let test = state.tests.load.test(running.test)?;
    let funnel_domain::loadtest::StopWhen::Seconds(secs) = test.stop else {
        return None;
    };
    let elapsed = running.live.as_ref().map_or(0.0, |r| r.summary.duration_ms / 1000.0);
    let left = (secs as f64 - elapsed).max(0.0);
    Some(if left < 60.0 {
        format!("{} s left", left.ceil() as u64)
    } else {
        format!("{} min left", (left / 60.0).ceil() as u64)
    })
}

fn whats_new(ui: &mut Ui, state: &AppState, out: &mut Vec<Action>) {
    if let Some((version, lines)) = state.update.notes(crate::build_info::version()) {
        if !lines.is_empty() {
            caption(ui, &format!("What’s new in {version}"));
            ui.add_space(6.0);
            for line in lines.iter().take(8) {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    ui.label(RichText::new("•").font(font::sans(12.5)).color(c::DIM));
                    ui.add(egui::Label::new(RichText::new(line).font(font::sans(12.5)).color(c::TEXT)).wrap());
                });
                ui.add_space(4.0);
            }
            ui.add_space(6.0);
        }
    }
    if small_link(ui, "All release notes ↗", c::ACCENT).clicked() {
        out.push(Action::OpenUrl(RELEASE_NOTES.into()));
    }
}

fn settings(ui: &mut Ui, state: &AppState, out: &mut Vec<Action>) {
    caption(ui, "Update settings");
    ui.add_space(4.0);
    let mut check = state.settings.update_auto_check;
    if toggle_row(
        ui,
        "Check automatically",
        "Every 6 hours, and when Funnel starts",
        &mut check,
    ) {
        out.push(Action::SetUpdateAutoCheck(check));
    }
    let mut download = state.settings.update_auto_download;
    if toggle_row(
        ui,
        "Download in the background",
        "You still choose when to restart",
        &mut download,
    ) {
        out.push(Action::SetUpdateAutoDownload(download));
    }
    let mut channel = state.settings.update_channel;
    wrapping_row(
        ui,
        "Channel",
        "Stable is tested. Beta gets new features first, but may have bugs.",
        |ui| {
            if segmented(
                ui,
                &mut channel,
                &[(Channel::Stable, "Stable"), (Channel::Beta, "Beta")],
            ) {
                out.push(Action::SetUpdateChannel(channel));
            }
        },
    );
}

/// Like `setting_row`, but a long description wraps instead of running
/// under the control.
fn wrapping_row(ui: &mut Ui, title: &str, desc: &str, control: impl FnOnce(&mut Ui)) {
    const CONTROL_W: f32 = 150.0;
    let text_w = (ui.available_width() - CONTROL_W - 16.0).max(120.0);
    ui.horizontal(|ui| {
        ui.set_min_height(44.0);
        ui.vertical(|ui| {
            ui.set_width(text_w);
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.add_space(6.0);
            ui.label(RichText::new(title).font(font::sans(13.0)).color(c::TEXT));
            ui.add(egui::Label::new(RichText::new(desc).font(font::sans(font::SMALL)).color(c::DIM)).wrap());
            ui.add_space(6.0);
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), control);
    });
    let r = ui.min_rect();
    ui.painter()
        .hline(r.x_range(), ui.cursor().min.y + 2.0, stroke(1.0, c::LINE));
    ui.add_space(6.0);
}

fn about(ui: &mut Ui, out: &mut Vec<Action>) {
    caption(ui, "About");
    ui.add_space(4.0);
    setting_row(ui, "Version details", &crate::build_info::details(), |ui| {
        if secondary_button(ui, "Copy").clicked() {
            out.push(Action::CopyVersionInfo);
        }
    });
    setting_row(
        ui,
        "Support Funnel",
        "Funnel is free. If it saves you time, you can support its development.",
        |ui| {
            if primary_button(ui, "Donate").clicked() {
                out.push(Action::OpenDonate);
            }
        },
    );
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 18.0;
        if small_link(ui, "Documentation ↗", c::ACCENT).clicked() {
            out.push(Action::OpenUrl(DOCS.into()));
        }
        if small_link(ui, "Report an issue ↗", c::ACCENT).clicked() {
            out.push(Action::OpenUrl(ISSUES.into()));
        }
        if small_link(ui, "Email the author", c::ACCENT).clicked() {
            out.push(Action::OpenUrl(email_link()));
        }
    });
    ui.add_space(14.0);
    let year = crate::build_info::BUILD_DATE.get(..4).unwrap_or("2026");
    ui.label(
        RichText::new(format!("© {year} FUNXD · Funnel"))
            .font(font::sans(font::SMALL))
            .color(c::DIM),
    );
}

/// A `mailto:` with a subject and the version details filled in, so a
/// message says which build it is about.
pub fn email_link() -> String {
    let version = crate::build_info::version();
    let subject = format!("Funnel {version} feedback");
    let body = format!("\n\n—\nFunnel {}", crate::build_info::details());
    format!(
        "mailto:{AUTHOR_EMAIL}?subject={}&body={}",
        encode(&subject),
        encode(&body)
    )
}

/// Percent-encoding for a `mailto:` query (RFC 6068): everything but
/// unreserved characters.
fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// A check (or a dash when there's no news), title and a detail line, with
/// a control on the right.
fn title_row(ui: &mut Ui, check: Option<Color32>, title: &str, detail: &str, control: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        let (slot, _) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::hover());
        let p = slot.center();
        match check {
            Some(color) => {
                let s = stroke(2.2, color);
                ui.painter().line_segment([p + vec2(-7.0, 0.0), p + vec2(-2.5, 4.5)], s);
                ui.painter().line_segment([p + vec2(-2.5, 4.5), p + vec2(7.0, -5.5)], s);
            }
            None => {
                ui.painter()
                    .line_segment([p + vec2(-5.0, 0.0), p + vec2(5.0, 0.0)], stroke(2.0, c::DIM));
            }
        }
        // The control takes its room first; the text wraps in what is left
        // of the row, so a long detail never runs under the button.
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            control(ui);
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.add(egui::Label::new(RichText::new(title).font(font::strong(13.0)).color(c::TEXT)).wrap());
                ui.add(egui::Label::new(RichText::new(detail).font(font::sans(font::SMALL)).color(c::MUTED)).wrap());
            });
        });
    });
}

/// `NEW` / `READY` / `FAILED` label, title and detail (wrapping).
fn labelled(ui: &mut Ui, label: (&str, Color32), title: &str, detail: &str) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 14.0;
        let (r, _) = ui.allocate_exact_size(vec2(44.0, 18.0), Sense::hover());
        ui.painter().text(
            pos2(r.left(), r.center().y),
            Align2::LEFT_CENTER,
            label.0,
            font::mono_strong(10.5),
            label.1,
        );
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            ui.label(RichText::new(title).font(font::strong(13.5)).color(c::TEXT));
            ui.add(egui::Label::new(RichText::new(detail).font(font::sans(font::SMALL)).color(c::MUTED)).wrap());
        });
    });
}

/// Left: a link or hint; right: buttons (laid out right to left).
fn footer(
    ui: &mut Ui,
    out: &mut Vec<Action>,
    left: impl FnOnce(&mut Ui, &mut Vec<Action>),
    right: impl FnOnce(&mut Ui, &mut Vec<Action>),
) {
    ui.horizontal(|ui| {
        ui.set_min_height(30.0);
        left(ui, out);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            right(ui, out);
        });
    });
}

fn skip_link(ui: &mut Ui, out: &mut Vec<Action>) {
    if small_link(ui, "Skip this version", c::MUTED).clicked() {
        out.push(Action::SkipUpdate);
    }
}

fn progress_bar(ui: &mut Ui, done: u64, total: u64, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 6.0), Sense::hover());
    ui.painter().rect_filled(rect, 3, c::LINE);
    if total > 0 {
        let share = (done.min(total) as f32 / total as f32).clamp(0.0, 1.0);
        let filled = Rect::from_min_size(rect.min, vec2(rect.width() * share, rect.height()));
        ui.painter().rect_filled(filled, 3, color);
    }
}

/// `You have 1.2.4 · 48 MB · released today`.
fn release_line(state: &AppState) -> String {
    let mut parts = vec![format!("You have {}", crate::build_info::version())];
    if let Some(release) = &state.update.release {
        if let Some(asset) = release.asset() {
            parts.push(mb(asset.size));
        }
        if let Some(when) = released_label(&release.date) {
            parts.push(when);
        }
    }
    parts.join(" · ")
}

/// `released today`, `released yesterday`, `released 28 Oct`.
pub fn released_label(date: &str) -> Option<String> {
    let d = chrono::NaiveDate::parse_from_str(date.trim(), "%Y-%m-%d").ok()?;
    let today = chrono::Local::now().date_naive();
    Some(match (today - d).num_days() {
        0 => "released today".into(),
        1 => "released yesterday".into(),
        _ => format!("released {}", d.format("%-d %b")),
    })
}

/// `checked just now`, `checked 5 min ago`, `checked today, 09:20`,
/// `checked 28 Oct, 09:20`.
pub fn checked_label(at: chrono::DateTime<chrono::Utc>) -> String {
    format!("checked {}", when_label(at))
}

/// `just now`, `5 min ago`, `today, 09:20`, `28 Oct, 09:20`.
pub fn when_label(at: chrono::DateTime<chrono::Utc>) -> String {
    let local = at.with_timezone(&chrono::Local);
    let now = chrono::Local::now();
    let mins = (now - local).num_minutes();
    if mins < 1 {
        "just now".into()
    } else if mins < 60 {
        format!("{mins} min ago")
    } else if local.date_naive() == now.date_naive() {
        format!("today, {}", local.format("%H:%M"))
    } else {
        local.format("%-d %b, %H:%M").to_string()
    }
}

/// "Latest: Stable 1.0.1 · Beta 1.0.2-beta.1", from the last check, whichever
/// channel is chosen.
fn latest_line(ui: &mut Ui, latest: &funnel_domain::update::Latest) {
    let parts: Vec<String> = [("Stable", &latest.stable), ("Beta", &latest.beta)]
        .into_iter()
        .filter_map(|(name, v)| v.as_ref().map(|v| format!("{name} {v}")))
        .collect();
    if parts.is_empty() {
        return;
    }
    ui.add_space(4.0);
    ui.label(
        RichText::new(format!("Latest: {}", parts.join(" · ")))
            .font(font::sans(font::SMALL))
            .color(c::DIM),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_email_carries_a_subject_and_the_version() {
        let link = email_link();
        assert!(link.starts_with(&format!("mailto:{AUTHOR_EMAIL}?subject=Funnel%20")));
        assert!(link.contains("%20feedback&body=%0A%0A"));
        assert!(!link.contains(' ') && !link.contains('\n'));
        assert_eq!(encode("a b&c=d/é"), "a%20b%26c%3Dd%2F%C3%A9");
    }

    #[test]
    fn times_read_like_the_design() {
        let now = chrono::Utc::now();
        assert_eq!(checked_label(now), "checked just now");
        assert_eq!(checked_label(now - chrono::Duration::minutes(5)), "checked 5 min ago");
        let today = chrono::Local::now().date_naive().format("%Y-%m-%d").to_string();
        assert_eq!(released_label(&today).as_deref(), Some("released today"));
        assert_eq!(
            released_label("2026-10-28").map(|s| s.starts_with("released")),
            Some(true)
        );
        assert_eq!(released_label("soon"), None);
    }
}
