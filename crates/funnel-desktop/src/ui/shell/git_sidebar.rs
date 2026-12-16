//! Git sidebar (screens 22–24): branch, pull/push, the Changes or Commits
//! list, and the commit box. Before a repository exists it offers Connect.

use super::menu;
use crate::actions::Action;
use crate::state::{AppState, GitTab, RepoAuth};
use crate::ui::kit::{ago, caption, elided, input, link_within, muted, plural, segmented, sized_button, small_link};
use crate::ui::theme::{badge_color, c, font, shortcut, stroke, CONTROL_H};
use egui::{pos2, vec2, Align2, Frame, Margin, Rect, RichText, ScrollArea, Sense, StrokeKind, Ui};
use funnel_domain::changes::{ChangeKind, ItemKey};

const ROW_H: f32 = 46.0;

pub fn show(ui: &mut Ui, state: &mut AppState, out: &mut Vec<Action>) {
    if state.git.version.is_none() {
        not_installed(ui, out);
        return;
    }
    if state.git.snapshot.is_none() {
        not_connected(ui, state, out);
        return;
    }
    Frame::new().inner_margin(Margin::symmetric(10, 10)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        repo_card(ui, state, out);
        ui.add_space(10.0);
        let mut tab = state.git.tab;
        let count = state.git.changes().len();
        let changes_label = if count > 0 {
            format!("Changes {count}")
        } else {
            "Changes".into()
        };
        let w = ui.available_width();
        ui.allocate_ui_with_layout(
            vec2(w, CONTROL_H),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                if segmented(
                    ui,
                    &mut tab,
                    &[(GitTab::Changes, &changes_label), (GitTab::Commits, "Commits")],
                ) {
                    out.push(Action::GitTab(tab));
                }
            },
        );
    });

    if state.git.tab == GitTab::Changes {
        egui::TopBottomPanel::bottom("git_commit_box")
            .frame(
                Frame::new()
                    .fill(c::PANEL)
                    .stroke(stroke(1.0, c::LINE))
                    .inner_margin(Margin::symmetric(10, 10)),
            )
            .show_separator_line(false)
            .resizable(false)
            .show_inside(ui, |ui| commit_box(ui, state, out));
    }
    ScrollArea::vertical()
        .id_salt("git_list")
        .auto_shrink([false, false])
        // Little room over a tall commit box: scroll in it, don't run into the box.
        .min_scrolled_height(0.0)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            match state.git.tab {
                GitTab::Changes => changes_list(ui, state, out),
                GitTab::Commits => commits_list(ui, state, out),
            }
        });
}

fn not_installed(ui: &mut Ui, out: &mut Vec<Action>) {
    Frame::new().inner_margin(Margin::symmetric(12, 14)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 6.0;
        caption(ui, "Git");
        ui.add(
            egui::Label::new(
                RichText::new("Git isn't installed on this computer.")
                    .font(font::sans(12.5))
                    .color(c::TEXT),
            )
            .wrap(),
        );
        muted(ui, "Funnel uses it to share collections with your team.");
        if small_link(ui, "Get Git from git-scm.com ↗", c::ACCENT).clicked() {
            out.push(Action::OpenUrl("https://git-scm.com/downloads".into()));
        }
        muted(ui, "Restart Funnel after installing it.");
    });
}

fn not_connected(ui: &mut Ui, state: &AppState, out: &mut Vec<Action>) {
    Frame::new().inner_margin(Margin::symmetric(12, 14)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 6.0;
        caption(ui, "Workspace");
        let ws = &state.workspace;
        let name = ws
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| ws.path.display().to_string());
        ui.label(RichText::new(name).font(font::strong(13.0)).color(c::TEXT));
        ui.add(
            egui::Label::new(
                RichText::new(ws.path.display().to_string())
                    .font(font::mono(11.0))
                    .color(c::DIM),
            )
            .wrap(),
        );
        if !state.git.not_a_repo {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(12.0).color(c::MUTED));
                muted(ui, "Reading the repository…");
            });
            return;
        }
        ui.label(
            RichText::new("Not in a Git repository yet")
                .font(font::sans(12.0))
                .color(c::MUTED),
        );
        ui.add_space(6.0);
        // The work area holds the primary action (rule 1).
        if crate::ui::kit::secondary_button(ui, "Connect Git…").clicked() {
            out.push(Action::OpenGitConnect);
        }
        if let Some(d) = state.settings.disconnected(&ws.path) {
            let name = funnel_domain::accounts::RemoteRepo::parse(&d.last_remote).map_or_else(
                || d.last_remote.clone(),
                |r| {
                    funnel_domain::accounts::Provider::guess(&r.host)
                        .map_or_else(|| r.path.clone(), |p| r.display_path(p))
                },
            );
            ui.add_space(4.0);
            let (text, w) = (format!("Reconnect to {name}"), ui.available_width());
            if link_within(ui, &text, c::ACCENT, font::sans(font::SMALL + 0.5), w).clicked() {
                out.push(Action::GitReconnect);
            }
        }
        ui.add_space(6.0);
        if !ws.from_env && small_link(ui, "Use another workspace folder…", c::ACCENT).clicked() {
            out.push(Action::ChooseWorkspace);
        }
        if small_link(ui, crate::platform::open_folder_label(), c::ACCENT).clicked() {
            out.push(Action::OpenWorkspaceFolder);
        }
    });
}

/// Branch switcher, refresh, Pull / Push and when the remote was checked.
fn repo_card(ui: &mut Ui, state: &mut AppState, out: &mut Vec<Action>) {
    let Some(repo) = state.git.repo().cloned() else {
        return;
    };
    let busy = state.git.busy.is_some();
    Frame::new()
        .fill(c::MAIN)
        .stroke(stroke(1.0, c::LINE))
        .corner_radius(6)
        .inner_margin(Margin::same(10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 8.0;
            let w = ui.available_width();
            // Bitbucket  psw/1-0old ▾                 ↗
            // There without a host too (no remote yet, a folder as the
            // remote): this menu is the way to another repository.
            let remote = state.git.remote_repo();
            let provider = state.git.provider();
            let page = remote
                .as_ref()
                .map(|r| provider.map_or_else(|| r.web_url(), |p| r.page_url(p)));
            ui.allocate_ui_with_layout(vec2(w, 18.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                repo_menu(ui, state, remote.as_ref(), provider, page.as_deref(), w - 30.0, out);
                if let Some(page) = &page {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let name = provider.map_or("the remote", |p| p.name());
                        if small_link(ui, "↗", c::MUTED)
                            .on_hover_text(format!("Open on {name}"))
                            .clicked()
                        {
                            out.push(Action::OpenUrl(page.clone()));
                        }
                    });
                }
            });
            ui.add_space(-2.0);
            crate::ui::kit::hline(ui);
            ui.allocate_ui_with_layout(vec2(w, 24.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                let label = format!("⎇ {} ▾", state.git.branch_label().unwrap_or_default());
                let g = elided(ui, &label, font::mono_strong(12.5), c::TEXT, w - 40.0);
                let (rect, resp) = ui.allocate_exact_size(vec2(g.size().x + 8.0, 24.0), Sense::click());
                if resp.hovered() {
                    ui.painter().rect_filled(rect, 3, c::INPUT);
                }
                ui.painter()
                    .galley(pos2(rect.left() + 4.0, rect.center().y - g.size().y / 2.0), g, c::TEXT);
                let resp = resp
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text("Switch branch");
                let popup = ui.make_persistent_id("branch_popup");
                if resp.clicked() {
                    ui.memory_mut(|m| m.toggle_popup(popup));
                    out.push(Action::GitLoadBranches);
                    state.git.branch_query.clear();
                    state.git.new_branch = None;
                }
                egui::popup_below_widget(ui, popup, &resp, egui::PopupCloseBehavior::CloseOnClickOutside, |ui| {
                    branch_popup(ui, state, popup, out)
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let (r, resp) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
                    let fetching = matches!(state.git.busy, Some(crate::state::GitOp::Fetch { .. }));
                    ui.painter().rect(
                        r,
                        3,
                        if resp.hovered() { c::INPUT } else { c::MAIN },
                        stroke(1.0, c::LINE_STRONG),
                        StrokeKind::Inside,
                    );
                    if fetching {
                        egui::Spinner::new()
                            .size(11.0)
                            .color(c::MUTED)
                            .paint_at(ui, r.shrink(6.0));
                    } else {
                        ui.painter()
                            .text(r.center(), Align2::CENTER_CENTER, "↻", font::sans(13.0), c::SOFT);
                    }
                    let tip = if state.git.can_sync() {
                        "Check the remote for new commits"
                    } else {
                        "Read the repository again"
                    };
                    if resp
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(tip)
                        .clicked()
                    {
                        out.push(if state.git.can_sync() {
                            Action::GitFetch
                        } else {
                            Action::GitRefresh
                        });
                    }
                });
            });

            let w = ui.available_width();
            let merging = state.git.merging();
            let unpublished = state.git.unpublished();
            match &repo.remote {
                Some(_) => {
                    let auth = state.git.auth();
                    let can_sync = state.git.can_sync();
                    let provider = state.git.provider().map_or("the remote", |p| p.name());
                    match &auth {
                        RepoAuth::SignedOut | RepoAuth::Expired => signed_out_banner(ui, state, &auth, provider, out),
                        _ if repo.ahead == 0 && repo.behind == 0 && repo.upstream.is_some() && !merging => {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                ui.label(RichText::new("✓").font(font::sans(12.5)).color(c::OK));
                                ui.label(
                                    RichText::new(format!("Up to date with {provider}"))
                                        .font(font::sans(12.0))
                                        .color(c::TEXT),
                                );
                            });
                        }
                        _ => {}
                    }
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let half = (w - 8.0) / 2.0;
                        // Counts only when there's something to move.
                        let pull = match repo.behind {
                            0 => "↓ Pull".to_string(),
                            n => format!("↓ Pull {n}"),
                        };
                        let enabled = !busy && !merging && can_sync;
                        let resp =
                            outlined_button(ui, &pull, half, repo.behind > 0 && state.git.push_rejected, enabled)
                                .on_hover_text(match (can_sync, repo.behind) {
                                    (false, _) => "Sign in to pull".to_string(),
                                    (_, 0) => "Nothing new on the remote (as of the last check)".to_string(),
                                    (_, n) => format!("{} on the remote you don't have yet", plural(n, "commit")),
                                });
                        if resp.clicked() {
                            out.push(Action::GitPull);
                        }
                        let (push, tip) = if unpublished {
                            (
                                "↑ Publish".to_string(),
                                "Put this branch on the remote so teammates see it".to_string(),
                            )
                        } else {
                            (
                                match repo.ahead {
                                    0 => "↑ Push".to_string(),
                                    n => format!("↑ Push {n}"),
                                },
                                match repo.ahead {
                                    0 => "Nothing to push".to_string(),
                                    n => format!("{} only on this computer", plural(n, "commit")),
                                },
                            )
                        };
                        let primary = (repo.ahead > 0 || unpublished) && !merging && can_sync;
                        let tip = if can_sync { tip } else { "Sign in to push".into() };
                        let resp = sized_button(ui, &push, half, primary, enabled).on_hover_text(tip);
                        if resp.clicked() {
                            out.push(Action::GitPush);
                        }
                    });
                    let upstream = repo.upstream.clone().unwrap_or_else(|| "the remote".into());
                    let when = state.git.fetched_at.map(|t| match t.elapsed().as_secs() {
                        0..=59 => "fetched just now".to_string(),
                        s => format!("fetched {} min ago", s / 60),
                    });
                    let (text, color) = match (&state.git.busy, &state.git.fetch_error) {
                        (Some(op), _) => (op.busy_label(), c::ACCENT),
                        _ if !can_sync => ("Auto-fetch paused · signed out".to_string(), c::DIM),
                        _ if merging => ("Merging… Pull and Push are paused until you finish".to_string(), c::ERR),
                        _ if unpublished => ("Only on this computer".to_string(), c::ACCENT),
                        _ if state.git.push_queued && repo.ahead > 0 => {
                            ("Push waits for sign-in or the network".to_string(), c::ACCENT)
                        }
                        _ if repo.behind > 0 => (
                            format!(
                                "{} new {} on {upstream}",
                                repo.behind,
                                if repo.behind == 1 { "commit" } else { "commits" }
                            ),
                            c::ACCENT,
                        ),
                        (None, Some(_)) => ("Couldn't reach the remote · retry with ↻".to_string(), c::ERR),
                        _ => (String::new(), c::DIM),
                    };
                    if !text.is_empty() {
                        let resp =
                            ui.add(egui::Label::new(RichText::new(text).font(font::sans(11.0)).color(color)).wrap());
                        if let Some(e) = &state.git.fetch_error {
                            resp.on_hover_text(e);
                        }
                    } else {
                        // ● imamhdyx · fetched just now
                        let mut job = egui::text::LayoutJob::default();
                        let mut add = |t: &str, color| {
                            job.append(
                                t,
                                0.0,
                                egui::TextFormat {
                                    font_id: font::sans(11.0),
                                    color,
                                    ..Default::default()
                                },
                            )
                        };
                        let https = state.git.remote_repo().is_some_and(|r| r.is_https());
                        match &auth {
                            RepoAuth::SignedIn(Some(user)) => {
                                add("● ", c::OK);
                                add(user, c::SOFT);
                            }
                            _ if https => add("This computer's Git sign-in", c::DIM),
                            _ => add("SSH key", c::DIM),
                        }
                        add(
                            &format!(" · {}", when.unwrap_or_else(|| "not checked yet".into())),
                            c::DIM,
                        );
                        ui.label(job);
                    }
                }
                None => {
                    if sized_button(ui, "+ Add a remote…", w, false, !busy).clicked() {
                        out.push(Action::OpenGitConnect);
                    }
                    ui.add(
                        egui::Label::new(
                            RichText::new("Only on this computer. Add GitHub, GitLab or Bitbucket to push and pull.")
                                .font(font::sans(11.0))
                                .color(c::DIM),
                        )
                        .wrap(),
                    );
                }
            }
        });
}

/// SIGNED OUT: commits still work; Sign in to Bitbucket (22.7).
fn signed_out_banner(ui: &mut Ui, state: &AppState, auth: &RepoAuth, provider: &str, out: &mut Vec<Action>) {
    Frame::new()
        .fill(crate::ui::theme::tint(c::ACCENT, 14))
        .stroke(stroke(1.0, crate::ui::theme::tint(c::ACCENT, 110)))
        .corner_radius(4)
        .inner_margin(Margin::same(10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 8.0;
            let label = if *auth == RepoAuth::Expired {
                "TOKEN EXPIRED"
            } else {
                "SIGNED OUT"
            };
            ui.label(RichText::new(label).font(font::mono_strong(10.5)).color(c::ACCENT));
            ui.add(
                egui::Label::new(
                    RichText::new("You can still commit on this computer. Sign in to pull and push.")
                        .font(font::sans(12.0))
                        .color(c::TEXT),
                )
                .wrap(),
            );
            let w = ui.available_width();
            if sized_button(ui, &format!("Sign in to {provider}"), w, true, true).clicked() {
                out.push(sign_in_here(state));
            }
        });
}

/// `Bitbucket psw/1-0old ▾`: switch repository, open from Git, change or
/// copy the remote URL, open on the provider, disconnect (22.8).
fn repo_menu(
    ui: &mut Ui,
    state: &AppState,
    remote: Option<&funnel_domain::accounts::RemoteRepo>,
    provider: Option<funnel_domain::accounts::Provider>,
    page: Option<&str>,
    max_w: f32,
    out: &mut Vec<Action>,
) {
    let url = state
        .git
        .repo()
        .and_then(|r| r.remote.as_ref())
        .map(|r| r.url.clone())
        .unwrap_or_default();
    let (who, path) = match remote {
        Some(remote) => (
            provider.map_or(remote.host.clone(), |p| p.name().to_string()),
            provider.map_or_else(|| remote.path.clone(), |p| remote.display_path(p)),
        ),
        None if url.is_empty() => ("No remote yet".to_string(), String::new()),
        None => ("Remote".to_string(), url.clone()),
    };
    let mut job = egui::text::LayoutJob::default();
    let mut add = |t: &str, font: egui::FontId, color| {
        job.append(
            t,
            0.0,
            egui::TextFormat {
                font_id: font,
                color,
                ..Default::default()
            },
        )
    };
    add(&who, font::strong(12.0), c::TEXT);
    add("  ", font::sans(12.0), c::TEXT);
    add(&path, font::mono(11.5), c::SOFT);
    add("  ▾", font::sans(11.0), c::MUTED);
    let g = crate::ui::kit::elided_job(ui, job, max_w);
    let (rect, resp) = ui.allocate_exact_size(vec2(g.size().x + 8.0, 20.0), Sense::click());
    #[cfg(feature = "screenshot")]
    crate::debug::mark(ui.ctx(), "repo-menu", rect);
    if resp.hovered() {
        ui.painter().rect_filled(rect, 3, c::INPUT);
    }
    ui.painter()
        .galley(pos2(rect.left() + 4.0, rect.center().y - g.size().y / 2.0), g, c::TEXT);
    let resp = resp
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text("Repository");
    let popup = ui.make_persistent_id("repo_menu");
    if resp.clicked() {
        ui.memory_mut(|m| m.toggle_popup(popup));
    }
    let busy = state.git.working();
    egui::popup_below_widget(ui, popup, &resp, egui::PopupCloseBehavior::CloseOnClick, |ui| {
        const W: f32 = 320.0;
        ui.set_width(W);
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.add_space(12.0);
            caption(ui, "Switch repository");
        });
        ui.add_space(4.0);
        for r in &state.git.recent {
            let current = r.path == state.workspace.path;
            let (title, sub) = r.describe(current, &state.git.accounts);
            let (row, resp) = ui.allocate_exact_size(vec2(W, 44.0), Sense::click());
            #[cfg(feature = "screenshot")]
            crate::debug::mark(
                ui.ctx(),
                &format!("repo-row:{}", r.path.file_name().unwrap_or_default().to_string_lossy()),
                row,
            );
            if resp.hovered() && !current {
                ui.painter().rect_filled(row, 3, c::INPUT);
            }
            if current {
                ui.painter().text(
                    pos2(row.left() + 14.0, row.top() + 15.0),
                    Align2::LEFT_CENTER,
                    "✓",
                    font::sans(12.0),
                    c::OK,
                );
            }
            let x = row.left() + 34.0;
            let g = elided(ui, &title, font::sans(12.5), c::TEXT, W - 46.0);
            ui.painter().galley(pos2(x, row.top() + 6.0), g, c::TEXT);
            let g = elided(ui, &sub, font::sans(11.0), c::DIM, W - 46.0);
            ui.painter().galley(pos2(x, row.top() + 24.0), g, c::DIM);
            let resp = resp.on_hover_text(r.path.display().to_string());
            if resp.clicked() && !current && !busy {
                out.push(Action::SwitchRepository(r.path.clone()));
            }
        }
        menu::sep(ui);
        if menu::item(ui, "Open from Git (clone)…", &crate::ui::theme::shortcut("⇧O"), !busy) {
            out.push(Action::OpenFromGit);
        }
        let change = if url.is_empty() {
            "Add a remote…"
        } else {
            "Change remote URL…"
        };
        if menu::item(ui, change, "", !busy) {
            out.push(Action::ChangeRemoteUrl);
        }
        if !url.is_empty() {
            ui.horizontal(|ui| {
                ui.add_space(10.0);
                ui.label(
                    RichText::new("Same repo, new address (renamed or moved)")
                        .font(font::sans(11.0))
                        .color(c::DIM),
                );
            });
        }
        ui.add_space(4.0);
        if menu::item(ui, "Copy remote URL", "", !url.is_empty()) {
            out.push(Action::Copy(url.clone()));
        }
        if let Some(page) = page {
            let open = format!("Open on {} ↗", provider.map_or("the web", |p| p.name()));
            if menu::item(ui, &open, "", true) {
                out.push(Action::OpenUrl(page.to_string()));
            }
            menu::sep(ui);
            if menu::danger_item(ui, "Disconnect from this folder…", "") {
                out.push(Action::AskDisconnect);
            }
        }
        ui.add_space(4.0);
    });
}

/// Sign in to the remote's server (provider and address filled in).
fn sign_in_here(state: &AppState) -> Action {
    let repo = state.git.remote_repo();
    Action::OpenSignIn {
        provider: state.git.provider(),
        server: repo.map(|r| format!("{}://{}", r.scheme.as_deref().unwrap_or("https"), r.host)),
    }
}

/// Screen 24: local and remote branches in one list.
fn branch_popup(ui: &mut Ui, state: &mut AppState, popup: egui::Id, out: &mut Vec<Action>) {
    const W: f32 = 320.0;
    ui.set_width(W);
    ui.spacing_mut().item_spacing.y = 0.0;
    Frame::new().inner_margin(Margin::same(6)).show(ui, |ui| {
        let resp = input(ui, &mut state.git.branch_query, W - 12.0, false, "Search branches…");
        if ui.memory(|m| m.focused().is_none()) && state.git.new_branch.is_none() {
            resp.request_focus();
        }
    });
    let query = state.git.branch_query.trim().to_lowercase();
    let current = state.git.branch_label().unwrap_or_default();
    let changes = state.git.changes().len();
    let mut close = false;
    ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let shown: Vec<_> = state
            .git
            .branches
            .iter()
            .filter(|b| query.is_empty() || b.name.to_lowercase().contains(&query))
            .cloned()
            .collect();
        if state.git.branches.is_empty() {
            Frame::new().inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
                muted(ui, "Reading branches…");
            });
        }
        let mut last_group: Option<Option<String>> = None;
        for b in shown {
            if last_group.as_ref() != Some(&b.remote) {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    match &b.remote {
                        None => caption(ui, "Local"),
                        Some(r) => caption(ui, &format!("Remote · {r}")),
                    };
                });
                ui.add_space(2.0);
                last_group = Some(b.remote.clone());
            }
            let (rect, resp) = ui.allocate_exact_size(vec2(W, 42.0), Sense::click());
            if resp.hovered() {
                ui.painter().rect_filled(rect, 3, c::INPUT);
            }
            if b.current {
                ui.painter().text(
                    pos2(rect.left() + 14.0, rect.top() + 14.0),
                    Align2::LEFT_CENTER,
                    "✓",
                    font::sans(12.0),
                    c::ACCENT,
                );
            }
            let button = match (&b.remote, b.current) {
                (_, true) => None,
                (None, false) => Some("Switch"),
                (Some(_), false) => Some("↓ Checkout"),
            };
            let button_w = button.map_or(0.0, |l| {
                ui.painter()
                    .layout_no_wrap(l.into(), font::sans(11.5), c::TEXT)
                    .size()
                    .x
                    + 18.0
            });
            let x = rect.left() + 32.0;
            let max = rect.right() - 12.0 - button_w - 8.0 - x;
            let name = elided(ui, &b.name, font::mono(12.5), c::TEXT, max);
            ui.painter().galley(pos2(x, rect.top() + 6.0), name, c::TEXT);
            let when = b.when.map(ago).unwrap_or_default();
            let sub = match (&b.remote, b.current) {
                (_, true) if b.commits > 0 => format!("current · ↑{} to push", b.commits),
                (_, true) => "current".into(),
                (None, false) => [when, b.author.clone()]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · "),
                (Some(_), false) => {
                    let mut parts = vec!["not on this computer".to_string()];
                    if b.commits > 0 {
                        parts.push(plural(b.commits, "commit"));
                    }
                    if !b.author.is_empty() {
                        parts.push(b.author.clone());
                    }
                    parts.join(" · ")
                }
            };
            let sub = elided(ui, &sub, font::sans(11.0), c::DIM, max);
            ui.painter().galley(pos2(x, rect.top() + 23.0), sub, c::DIM);
            let mut go = resp.clicked() && !b.current;
            if let Some(label) = button {
                let r = Rect::from_min_size(
                    pos2(rect.right() - 12.0 - button_w, rect.center().y - 11.0),
                    vec2(button_w, 22.0),
                );
                let hovered = ui.rect_contains_pointer(r);
                let color = if b.remote.is_some() && (hovered || resp.hovered()) {
                    c::ACCENT
                } else {
                    c::LINE_STRONG
                };
                ui.painter().rect(
                    r,
                    3,
                    if hovered { c::LINE } else { c::PANEL },
                    stroke(1.0, color),
                    StrokeKind::Inside,
                );
                ui.painter().text(
                    r.center(),
                    Align2::CENTER_CENTER,
                    label,
                    font::sans(11.5),
                    if color == c::ACCENT { c::ACCENT } else { c::TEXT },
                );
                go |= hovered && ui.input(|i| i.pointer.primary_clicked());
            }
            if go {
                out.push(Action::GitSwitch {
                    branch: b.name.clone(),
                    remote: b.remote.clone(),
                });
                close = true;
            }
        }
    });
    ui.add_space(4.0);
    ui.separator();
    Frame::new().inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
        ui.set_width(W - 24.0);
        ui.spacing_mut().item_spacing.y = 6.0;
        let (text, w) = (format!("+ New branch from {current}…"), ui.available_width());
        if link_within(ui, &text, c::TEXT, font::sans(font::SMALL + 0.5), w).clicked() {
            out.push(Action::OpenNewBranch);
            close = true;
        }
        if changes > 0 {
            let what = if changes == 1 {
                "You have 1 uncommitted change:".to_string()
            } else {
                format!("You have {changes} uncommitted changes:")
            };
            ui.add(
                egui::Label::new(
                    RichText::new(format!("{what} Funnel asks what to do with them when you switch."))
                        .font(font::sans(11.0))
                        .color(c::ACCENT),
                )
                .wrap(),
            );
        }
        for line in [
            "Pull updates the current branch.",
            "Switch or Checkout moves you to another one.",
        ] {
            ui.label(RichText::new(line).font(font::sans(11.0)).color(c::DIM));
        }
    });
    if close {
        ui.memory_mut(|m| m.close_popup());
        let _ = popup;
    }
}

/// Like [`sized_button`], with an accent outline when it's the next step
/// (Pull after a rejected push).
fn outlined_button(ui: &mut Ui, label: &str, w: f32, highlight: bool, enabled: bool) -> egui::Response {
    let resp = sized_button(ui, label, w, false, enabled);
    if highlight && enabled {
        ui.painter()
            .rect_stroke(resp.rect, 3, stroke(1.0, c::ACCENT), StrokeKind::Inside);
    }
    resp
}

fn kind_color(kind: ChangeKind) -> egui::Color32 {
    match kind {
        ChangeKind::Added => c::OK,
        ChangeKind::Modified => c::ACCENT,
        ChangeKind::Deleted => c::ERR,
    }
}

fn changes_list(ui: &mut Ui, state: &AppState, out: &mut Vec<Action>) {
    let changes = state.git.changes();
    if let Some(m) = &state.git.merge {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.add_space(12.0);
            ui.label(
                RichText::new(format!("CONFLICTS · {}", m.files.len()))
                    .font(font::strong(font::CAPTION))
                    .color(c::ERR),
            );
        });
        ui.add_space(4.0);
        for (i, f) in m.files.iter().enumerate() {
            let selected = state.git.selected.is_none() && m.selected == i;
            let (badge, name) = m.labels.get(i).cloned().unwrap_or_default();
            let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H + 6.0), Sense::click());
            if selected {
                ui.painter().rect_filled(rect, 0, c::INPUT);
                ui.painter()
                    .rect_filled(Rect::from_min_size(rect.min, vec2(2.0, rect.height())), 0, c::ERR);
            } else if resp.hovered() {
                ui.painter().rect_filled(rect, 0, c::INPUT.gamma_multiply(0.5));
            }
            let top = rect.top() + 15.0;
            ui.painter().text(
                pos2(rect.left() + 12.0, top),
                Align2::LEFT_CENTER,
                "!",
                font::mono_strong(11.0),
                c::ERR,
            );
            ui.painter().text(
                pos2(rect.left() + 28.0, top),
                Align2::LEFT_CENTER,
                &badge,
                font::mono_strong(font::CAPTION),
                badge_color(&badge),
            );
            let nx = rect.left() + 64.0;
            let g = elided(ui, &name, font::sans(font::BODY), c::TEXT, rect.right() - 12.0 - nx);
            ui.painter().galley(pos2(nx, top - g.size().y / 2.0), g, c::TEXT);
            let left = f.unresolved();
            let summary = if left == 0 {
                "Resolved · ready to finish".to_string()
            } else {
                f.summary()
            };
            let g = elided(
                ui,
                &summary,
                font::sans(11.0),
                if left == 0 { c::OK } else { c::ERR },
                rect.right() - 12.0 - nx,
            );
            ui.painter().galley(pos2(nx, rect.top() + 27.0), g, c::ERR);
            if resp.on_hover_text(&f.path).clicked() {
                out.push(Action::GitMergeSelect(i));
            }
        }
        if !changes.is_empty() {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.add_space(12.0);
                caption(ui, "Other changes");
            });
            ui.add_space(4.0);
        }
    }
    if changes.is_empty() && state.git.merge.is_some() {
        return;
    }
    if changes.is_empty() {
        Frame::new().inner_margin(Margin::symmetric(12, 10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(
                egui::Label::new(
                    RichText::new("No changes. Everything is in the last commit.")
                        .font(font::sans(12.0))
                        .color(c::MUTED),
                )
                .wrap(),
            );
        });
        return;
    }
    for change in changes {
        let item = &change.item;
        let selected = state.git.selected.as_ref() == Some(&item.key);
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
        if selected {
            ui.painter().rect_filled(rect, 0, c::INPUT);
            ui.painter()
                .rect_filled(Rect::from_min_size(rect.min, vec2(2.0, rect.height())), 0, c::ACCENT);
        } else if resp.hovered() || resp.context_menu_opened() {
            ui.painter().rect_filled(rect, 0, c::INPUT.gamma_multiply(0.5));
        }
        let top = rect.top() + 15.0;
        ui.painter().text(
            pos2(rect.left() + 12.0, top),
            Align2::LEFT_CENTER,
            item.kind.letter(),
            font::mono_strong(11.0),
            kind_color(item.kind),
        );
        let badge = ui.painter().layout_no_wrap(
            item.badge.clone(),
            font::mono_strong(font::CAPTION),
            badge_color(&item.badge),
        );
        let bx = rect.left() + 28.0;
        let bw = badge.size().x;
        ui.painter()
            .galley(pos2(bx, top - badge.size().y / 2.0), badge, c::TEXT);
        let nx = bx + bw.max(26.0) + 8.0;
        let name = elided(
            ui,
            &item.name,
            font::sans(font::BODY),
            if selected { c::TEXT } else { c::SOFT },
            rect.right() - 12.0 - nx,
        );
        let cut = name.elided;
        ui.painter().galley(pos2(nx, top - name.size().y / 2.0), name, c::TEXT);
        let summary = elided(ui, &item.summary, font::sans(11.0), c::DIM, rect.right() - 12.0 - bx);
        let cut = cut || summary.elided;
        ui.painter().galley(pos2(bx, rect.top() + 26.0), summary, c::DIM);
        let resp = if cut {
            resp.on_hover_text(format!("{}\n{}", item.name, item.summary))
        } else {
            resp
        };
        if resp.clicked() {
            out.push(Action::GitSelect(item.key.clone()));
        }
        resp.context_menu(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let can_open =
                matches!(item.key, ItemKey::Request { .. } | ItemKey::Suite(_)) && item.kind != ChangeKind::Deleted;
            if menu::item(ui, open_label(&item.key), "", can_open) {
                out.push(Action::GitOpenItem(item.key.clone()));
            }
            if can_discard(change) {
                menu::sep(ui);
                if menu::danger_item(ui, "Discard changes…", "") {
                    out.push(Action::GitAskDiscard(item.key.clone()));
                }
            }
        });
    }
}

pub fn open_label(key: &ItemKey) -> &'static str {
    match key {
        ItemKey::Suite(_) => "Open test",
        _ => "Open request",
    }
}

/// Folder changes and environment names are changed where they live.
pub fn can_discard(change: &funnel_application::services::git::Change) -> bool {
    match &change.item.key {
        ItemKey::Environments | ItemKey::Environment(_) => false,
        ItemKey::Collection(_) if change.item.kind == ChangeKind::Modified => {
            !change.item.sections.iter().any(|s| s.title == "Folders")
        }
        _ => true,
    }
}

fn commits_list(ui: &mut Ui, state: &AppState, out: &mut Vec<Action>) {
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.add_space(12.0);
        // A long branch name must not push the sidebar wider.
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
        caption(ui, &state.git.branch_label().unwrap_or_default());
    });
    ui.add_space(6.0);
    let rail_x = |rect: Rect| rect.left() + 20.0;
    let changes = state.git.changes().len();
    let total = state.git.commits.len() + usize::from(changes > 0);
    let mut index = 0;
    let mut row =
        |ui: &mut Ui, selected: bool, title: &str, sub: &[(String, egui::Color32)], dot: Dot| -> egui::Response {
            let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
            if selected {
                ui.painter().rect_filled(rect, 0, c::INPUT);
                ui.painter()
                    .rect_filled(Rect::from_min_size(rect.min, vec2(2.0, rect.height())), 0, c::ACCENT);
            } else if resp.hovered() {
                ui.painter().rect_filled(rect, 0, c::INPUT.gamma_multiply(0.5));
            }
            let x = rail_x(rect);
            let cy = rect.top() + 15.0;
            // The line joins the dots, from the first row to the last.
            let y0 = if index == 0 { cy } else { rect.top() };
            let y1 = if index + 1 == total { cy } else { rect.bottom() };
            ui.painter().vline(x, y0..=y1, stroke(1.5, c::LINE_STRONG));
            match dot {
                Dot::Open => {
                    ui.painter().circle_filled(pos2(x, cy), 5.0, c::PANEL);
                    ui.painter().circle_stroke(pos2(x, cy), 4.5, stroke(1.5, c::ACCENT));
                }
                Dot::Filled => {
                    ui.painter()
                        .circle_filled(pos2(x, cy), 4.5, if selected { c::ACCENT } else { c::MUTED });
                }
            }
            let tx = x + 18.0;
            let max = rect.right() - 12.0 - tx;
            let g = elided(ui, title, font::sans(font::BODY), c::TEXT, max);
            let cut = g.elided;
            ui.painter().galley(pos2(tx, cy - g.size().y / 2.0), g, c::TEXT);
            let mut job = egui::text::LayoutJob::default();
            for (text, color) in sub {
                job.append(
                    text,
                    0.0,
                    egui::TextFormat {
                        font_id: font::sans(11.0),
                        color: *color,
                        ..Default::default()
                    },
                );
            }
            let sub_g = crate::ui::kit::elided_job(ui, job, max);
            ui.painter().galley(pos2(tx, rect.top() + 26.0), sub_g, c::DIM);
            index += 1;
            if cut {
                resp.on_hover_text(title)
            } else {
                resp
            }
        };
    if changes > 0 {
        let title = format!("Uncommitted · {}", plural(changes, "change"));
        if row(ui, false, &title, &[("you · now".into(), c::DIM)], Dot::Open).clicked() {
            out.push(Action::GitTab(GitTab::Changes));
        }
    }
    if state.git.commits.is_empty() {
        Frame::new().inner_margin(Margin::symmetric(12, 10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(
                egui::Label::new(
                    RichText::new("No commits yet. Your first commit starts the history.")
                        .font(font::sans(12.0))
                        .color(c::MUTED),
                )
                .wrap(),
            );
        });
    }
    for commit in &state.git.commits {
        let selected = state.git.commit.as_deref() == Some(commit.hash.as_str());
        let mut sub = vec![(
            format!("{} · {} · {}", commit.short, commit.author, ago(commit.when)),
            c::DIM,
        )];
        if !commit.pushed {
            sub.push(("  ↑ not pushed".into(), c::ACCENT));
        }
        if row(ui, selected, &commit.subject, &sub, Dot::Filled).clicked() {
            out.push(Action::GitSelectCommit(commit.hash.clone()));
        }
    }
}

enum Dot {
    /// Uncommitted work: a hollow accent ring.
    Open,
    Filled,
}

/// Commit message, the identity Git needs, and Commit (▾ Commit & Push).
fn commit_box(ui: &mut Ui, state: &mut AppState, out: &mut Vec<Action>) {
    ui.spacing_mut().item_spacing.y = 6.0;
    let count = state.git.changes().len();
    let busy = state.git.busy.is_some();
    let has_remote = state.git.repo().is_some_and(|r| r.remote.is_some());
    if state.git.snapshot.as_ref().is_some_and(|s| s.identity.is_none()) {
        Frame::new()
            .fill(crate::ui::theme::tint(c::ACCENT, 14))
            .stroke(stroke(1.0, crate::ui::theme::tint(c::ACCENT, 90)))
            .corner_radius(4)
            .inner_margin(Margin::same(8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 6.0;
                ui.add(
                    egui::Label::new(
                        RichText::new("Git needs your name and email for commits.")
                            .font(font::sans(11.5))
                            .color(c::TEXT),
                    )
                    .wrap(),
                );
                let w = ui.available_width();
                input(ui, &mut state.git.identity_name, w, false, "Your name");
                input(ui, &mut state.git.identity_email, w, false, "you@example.com");
                if small_link(ui, "Save", c::ACCENT).clicked() {
                    out.push(Action::GitSaveIdentity);
                }
            });
    }
    ui.horizontal(|ui| {
        ui.label(RichText::new("Commit message").font(font::sans(11.0)).color(c::DIM));
        let suggested = state
            .git
            .suggested
            .as_deref()
            .is_some_and(|s| s == state.git.message && !s.is_empty());
        if suggested {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new("Suggested · edit if you like")
                        .font(font::sans(11.0))
                        .color(c::DIM),
                );
            });
        }
    });
    let w = ui.available_width();
    ui.add(
        egui::TextEdit::multiline(&mut state.git.message)
            .id_salt("git_commit_message")
            .font(font::sans(12.5))
            .desired_width(w)
            .desired_rows(3)
            .margin(Margin::symmetric(8, 6))
            .hint_text(RichText::new("What changed, e.g. Add Local dev environment").color(c::DIM)),
    );
    let merging = state.git.merging();
    let ready = count > 0 && !busy && !merging && !state.git.message.trim().is_empty();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let label = match &state.git.busy {
            Some(crate::state::GitOp::Commit { .. }) => "Committing…".to_string(),
            _ if merging => "Finish merge first".to_string(),
            _ if count == 0 => "Nothing to commit".to_string(),
            _ => format!("Commit {}", plural(count, "change")),
        };
        let resp = sized_button(ui, &label, w - CONTROL_H - 6.0, true, ready);
        let resp = if count > 0 && state.git.message.trim().is_empty() {
            resp.on_hover_text("Write a commit message first")
        } else {
            resp
        };
        if resp.clicked() {
            out.push(Action::GitCommit { push: false });
        }
        let (r, more) = ui.allocate_exact_size(vec2(CONTROL_H, CONTROL_H), Sense::click());
        ui.painter().rect(
            r,
            3,
            if more.hovered() { c::INPUT } else { c::PANEL },
            stroke(1.0, c::LINE_STRONG),
            StrokeKind::Inside,
        );
        ui.painter()
            .text(r.center(), Align2::CENTER_CENTER, "▾", font::sans(13.0), c::SOFT);
        let popup = ui.make_persistent_id("commit_more");
        if more.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            ui.memory_mut(|m| m.toggle_popup(popup));
        }
        let anchor = ui.interact(r, popup.with("anchor"), Sense::hover());
        egui::popup_above_or_below_widget(
            ui,
            popup,
            &anchor,
            egui::AboveOrBelow::Above,
            egui::PopupCloseBehavior::CloseOnClick,
            |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                if menu::item(ui, "Commit", &shortcut("↵"), ready) {
                    out.push(Action::GitCommit { push: false });
                }
                if menu::item(ui, "Commit & Push", "", ready && has_remote) {
                    out.push(Action::GitCommit { push: true });
                }
            },
        );
    });
    if count > 0 && state.git.message.trim().is_empty() {
        ui.label(
            RichText::new("Write a message to commit.")
                .font(font::sans(11.0))
                .color(c::ACCENT),
        );
    } else {
        ui.label(
            RichText::new(format!("{} to commit · Commit & Push is in the ▾ menu", shortcut("↵")))
                .font(font::sans(11.0))
                .color(c::DIM),
        );
    }
}
