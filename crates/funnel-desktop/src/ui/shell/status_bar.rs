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
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                git_status(ui, state, out);
                let running = state.running_count();
                if running > 0 {
                    let resp = small_link(ui, &format!("● {running} running"), c::OK);
                    resp.on_hover_text("Requests in flight and open WebSocket connections");
                }
                // Long statuses are cut so they never run into the right side.
                let room = (ui.available_width() - 620.0).max(140.0);
                let fit =
                    |ui: &Ui, color| crate::ui::kit::elided(ui, &state.status.text, font::sans(11.0), color, room);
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
                    StatusKind::Normal => {
                        let g = fit(ui, c::DIM);
                        status_label(ui, g, &state.status.text);
                    }
                }
                if state.section == Section::Env {
                    ui.label(
                        RichText::new(format!("Secrets are stored in {}", crate::platform::secret_store()))
                            .font(font::sans(11.0))
                            .color(c::DIM),
                    );
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 14.0;
                    // ⌘↵ does what the page is for.
                    let enter = match state.section {
                        Section::Git if state.git.snapshot.is_some() => "commit",
                        Section::Tests => "run test",
                        _ => "send",
                    };
                    for (keys, label) in [
                        ("?".to_string(), "shortcuts"),
                        (shortcut("E"), "switch env"),
                        (shortcut("K"), "commands"),
                        (shortcut("↵"), enter),
                    ] {
                        ui.label(
                            RichText::new(format!("{keys} {label}"))
                                .font(font::sans(11.0))
                                .color(c::DIM),
                        );
                    }
                    divider(ui);
                    who(ui, state, out);
                });
            });
        });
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
            add(&format!("⎇ {branch}"), c::SOFT, true);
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
    let tip = state.workspace.path.display().to_string();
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
