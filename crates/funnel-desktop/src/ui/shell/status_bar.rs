use crate::actions::Action;
use crate::state::{AppState, Section, StatusKind};
use crate::ui::kit::small_link;
use crate::ui::theme::{c, font, shortcut, stroke};
use egui::{Frame, Margin, RichText, Ui};

pub fn show(ctx: &egui::Context, state: &AppState, out: &mut Vec<Action>) {
    egui::TopBottomPanel::bottom("status_bar")
        .exact_height(26.0)
        .frame(Frame::new().fill(c::CHROME).inner_margin(Margin::symmetric(12, 0)))
        .show(ctx, |ui| {
            // The right side first: the left gets exactly what is free.
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 14.0;
                // ⌘↵ does what the page is for (nothing on About & updates).
                let enter = match state.section {
                    Section::Git if state.git.snapshot.is_some() => Some("commit"),
                    Section::Tests => Some("run test"),
                    Section::Tools => match state.tools.tool {
                        crate::state::Tool::TextDiff if state.tools.diff.result.is_some() => Some("edit"),
                        crate::state::Tool::TextDiff => Some("compare"),
                        _ => None,
                    },
                    Section::Settings if state.settings_page == crate::state::SettingsPage::About => None,
                    _ => Some("send"),
                };
                let mut keys = vec![
                    ("?".to_string(), "shortcuts"),
                    (shortcut("E"), "switch env"),
                    (shortcut("K"), "commands"),
                ];
                if let Some(enter) = enter {
                    keys.push((shortcut("↵"), enter));
                }
                for (keys, label) in keys {
                    ui.label(
                        RichText::new(format!("{keys} {label}"))
                            .font(font::sans(11.0))
                            .color(c::DIM),
                    );
                }
                divider(ui);
                who(ui, state, out);
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.set_clip_rect(ui.max_rect().intersect(ui.clip_rect()));
                    left(ui, state, out);
                });
            });
        });
}

/// Git, what is running, the last status and the update.
fn left(ui: &mut Ui, state: &AppState, out: &mut Vec<Action>) {
    ui.spacing_mut().item_spacing.x = 10.0;
    git_status(ui, state, out);
    let running = state.running_count();
    if running > 0 {
        let resp = small_link(ui, &format!("● {running} running"), c::OK);
        resp.on_hover_text("Requests in flight and open WebSocket connections");
    }
    // A long status is cut before the update chip.
    use funnel_domain::update::UpdateState as U;
    let chip = match state.update.state {
        U::Downloading { .. } => 240.0,
        U::Paused { .. } | U::Failed { .. } | U::Ready { .. } => 160.0,
        _ => 0.0,
    };
    let spinner = if matches!(state.status.kind, StatusKind::Busy) {
        22.0
    } else {
        0.0
    };
    let room = ui.available_width() - chip - spinner;
    let fit = |ui: &Ui, color| crate::ui::kit::elided(ui, &state.status.text, font::sans(11.0), color, room);
    match state.status.kind {
        StatusKind::Busy if state.progress_in_dialog() => {}
        StatusKind::Busy => {
            ui.add(egui::Spinner::new().size(12.0).color(c::ACCENT));
            let g = fit(ui, c::ACCENT);
            status_label(ui, g, &state.status.text);
        }
        StatusKind::Error => {
            let g = fit(ui, c::ERR);
            status_label(ui, g, &state.status.text);
        }
        // About & updates says "Ready" (37.1), whatever was saved last.
        StatusKind::Normal
            if state.section == Section::Settings && state.settings_page == crate::state::SettingsPage::About =>
        {
            ui.label(RichText::new("Ready").font(font::sans(11.0)).color(c::DIM));
        }
        StatusKind::Normal => {
            let g = fit(ui, c::DIM);
            status_label(ui, g, &state.status.text);
        }
    }
    update_chip(ui, state, out);
    if state.section == Section::Env {
        let text = format!("Secrets are stored in {}", crate::platform::secret_store());
        let g = ui.painter().layout_no_wrap(text, font::sans(11.0), c::DIM);
        if g.size().x <= ui.available_width() {
            ui.label(g);
        }
    }
}

/// `● imamhdyx@imam-macbook` when signed in; `○ Signed out · imam-macbook
/// Sign in` when the repository's account is signed out (22.7).
fn who(ui: &mut Ui, state: &AppState, out: &mut Vec<Action>) {
    use crate::state::RepoAuth;
    let host = state
        .user_host
        .rsplit('@')
        .next()
        .unwrap_or(&state.user_host)
        .to_string();
    let signed_out = state.git.repo().is_some_and(|r| r.remote.is_some())
        && matches!(state.git.auth(), RepoAuth::SignedOut | RepoAuth::Expired);
    // Right to left: the link first.
    if signed_out {
        if small_link(ui, "Sign in", c::ACCENT).clicked() {
            out.push(Action::OpenSignIn {
                provider: state.git.provider(),
                server: state
                    .git
                    .remote_repo()
                    .map(|r| format!("{}://{}", r.scheme.as_deref().unwrap_or("https"), r.host)),
            });
        }
        let what = if state.git.auth() == RepoAuth::Expired {
            "Token expired"
        } else {
            "Signed out"
        };
        ui.label(
            RichText::new(format!("○ {what} · {}", short(&host, 18)))
                .font(font::sans(11.0))
                .color(c::MUTED),
        )
        .on_hover_text(format!("Push and pull wait until you sign in · {}", state.user_host));
    } else {
        let connected = state.git.repo().is_some_and(|r| r.remote.is_some());
        let mut job = egui::text::LayoutJob::default();
        job.append(
            if connected { "● " } else { "○ " },
            0.0,
            egui::TextFormat {
                font_id: font::mono(11.0),
                color: if connected { c::OK } else { c::SOFT },
                ..Default::default()
            },
        );
        job.append(
            &short(&state.user_host, 22),
            0.0,
            egui::TextFormat {
                font_id: font::mono(11.0),
                color: c::SOFT,
                ..Default::default()
            },
        );
        ui.label(job).on_hover_text(&state.user_host);
    }
}

/// `⎇ main · 3 changes · ↑1`, or `⎇ Connect Git…` (opens the Git section).
fn git_status(ui: &mut Ui, state: &AppState, out: &mut Vec<Action>) {
    let width = ui.available_width();
    let mut tip = state.workspace.path.display().to_string();
    let mut job = egui::text::LayoutJob::default();
    let mut add = |text: &str, color: egui::Color32, mono: bool| {
        job.append(
            text,
            0.0,
            egui::TextFormat {
                font_id: if mono { font::mono(11.0) } else { font::sans(11.0) },
                color,
                ..Default::default()
            },
        );
    };
    match (state.git.branch_label(), state.git.repo()) {
        (Some(branch), Some(repo)) => {
            // Room for what follows the name (about 300 px), 6.6 px per letter.
            let shown = short(&branch, ((width - 300.0) / 6.6).max(16.0) as usize);
            if shown != branch {
                tip = format!("{branch} · {tip}");
            }
            add(&format!("⎇ {shown}"), c::SOFT, true);
            let changes = state.git.changes().len();
            if let Some(m) = &state.git.merge {
                add(" · ", c::DIM, false);
                let left = m.unresolved();
                let text = if left == 0 {
                    "merging · ready to finish".to_string()
                } else if m.total() == left {
                    format!("merging · {}", crate::ui::kit::plural(left, "conflict"))
                } else {
                    format!("merging · {left} left")
                };
                add(&text, c::ERR, false);
            } else if repo.merging.is_some() {
                add(" · merging", c::ERR, false);
            }
            if changes > 0 {
                add(" · ", c::DIM, false);
                add(&crate::ui::kit::plural(changes, "change"), c::ACCENT, false);
            }
            let signed_out = repo.remote.is_some()
                && matches!(
                    state.git.auth(),
                    crate::state::RepoAuth::SignedOut | crate::state::RepoAuth::Expired
                );
            if signed_out {
                add(" · signed out", c::MUTED, false);
            } else if state.git.unpublished() {
                add(" · not published", c::MUTED, false);
            } else {
                if repo.ahead > 0 {
                    add(&format!(" · ↑{}", repo.ahead), c::SOFT, false);
                }
                if repo.behind > 0 {
                    add(&format!(" · ↓{}", repo.behind), c::SOFT, false);
                }
                let clean = changes == 0 && repo.ahead == 0 && repo.behind == 0 && repo.merging.is_none();
                if clean && repo.upstream.is_some() {
                    add(" · ", c::DIM, false);
                    add("✓ up to date", c::OK, false);
                }
            }
        }
        _ if state.git.version.is_none() => return,
        _ => add("⎇ Connect Git…", c::SOFT, false),
    }
    let galley = ui.fonts(|f| f.layout_job(job));
    let (rect, resp) = ui.allocate_exact_size(galley.size(), egui::Sense::click());
    let color = if resp.hovered() { c::TEXT } else { c::SOFT };
    ui.painter().galley(rect.min, galley, color);
    if resp
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tip)
        .clicked()
    {
        out.push(Action::Section(Section::Git));
    }
}

/// A cut status line, with the whole text on hover.
fn status_label(ui: &mut Ui, galley: std::sync::Arc<egui::Galley>, full: &str) {
    let cut = galley.elided;
    let resp = ui.add(egui::Label::new(galley).selectable(false));
    if cut {
        resp.on_hover_text(full);
    }
}

/// Thin vertical separator that takes its own slot, so it never overlaps text.
fn divider(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(1.0, 12.0), egui::Sense::hover());
    ui.painter()
        .vline(rect.center().x, rect.y_range(), stroke(1.0, c::LINE_STRONG));
}

/// `imamhdyx@imams-macbook-pro-4` → `imamhdyx@imams-macbook…`
fn short(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_owned()
    } else {
        let head: String = text.chars().take(max - 1).collect();
        format!("{head}…")
    }
}

/// 37.5a / 37.5: the update in the status bar, when there is something to
/// see: downloading (with a thin progress line), paused, failed or ready.
/// Clicking it opens Settings › About & updates.
fn update_chip(ui: &mut Ui, state: &AppState, out: &mut Vec<Action>) {
    use funnel_domain::update::UpdateState;
    let open = Action::OpenSettings(crate::state::SettingsPage::About);
    match &state.update.state {
        UpdateState::Downloading { .. } => {
            let pct = state.update.state.percent().unwrap_or(0);
            let resp =
                small_link(ui, &format!("Downloading update · {pct}%"), c::MUTED).on_hover_text("Open About & updates");
            let (bar, _) = ui.allocate_exact_size(egui::vec2(60.0, 3.0), egui::Sense::hover());
            ui.painter().rect_filled(bar, 1, c::LINE_STRONG);
            let filled = egui::Rect::from_min_size(bar.min, egui::vec2(60.0 * f32::from(pct) / 100.0, 3.0));
            ui.painter().rect_filled(filled, 1, c::ACCENT);
            if resp.clicked() {
                out.push(open);
            }
        }
        UpdateState::Paused { .. } => {
            if small_link(ui, "Update paused ·", c::MUTED).clicked() {
                out.push(open);
            }
            if small_link(ui, "Resume", c::ACCENT).clicked() {
                out.push(Action::ResumeUpdate);
            }
        }
        UpdateState::Failed { .. } => {
            if small_link(ui, "Update failed · Try again", c::ERR).clicked() {
                out.push(open);
            }
        }
        UpdateState::Ready { .. } => {
            let mut job = egui::text::LayoutJob::default();
            let fmt = |color, strong: bool| egui::TextFormat {
                font_id: if strong { font::strong(11.0) } else { font::sans(11.0) },
                color,
                ..Default::default()
            };
            job.append("● ", 0.0, fmt(c::ACCENT, false));
            job.append("Update ready · ", 0.0, fmt(c::SOFT, false));
            job.append("Restart", 0.0, fmt(c::ACCENT, true));
            let resp = ui
                .add(egui::Label::new(job).sense(egui::Sense::click()))
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text("Open About & updates");
            if resp.clicked() {
                out.push(open);
            }
        }
        _ => {}
    }
}
