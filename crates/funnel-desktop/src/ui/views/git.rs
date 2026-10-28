//! Git work area: one change in readable form (screen 22), or what a
//! commit changed (screen 23). Before a repository exists: Connect (21).

use crate::actions::Action;
use crate::state::{AppState, GitTab};
use crate::ui::kit::icons::Icon;
use crate::ui::kit::{
    ago, caption, dashed_rect, elided, empty_state, hline, link, muted, plural, secondary_button, segmented, small_link,
};
use crate::ui::shell::git_sidebar::{can_discard, open_label};
use crate::ui::theme::{badge_color, c, font, stroke, tint};
use egui::text::LayoutJob;
use egui::{pos2, vec2, Align2, Frame, Margin, RichText, ScrollArea, Sense, TextFormat, Ui};
use funnel_application::services::git::Change;
use funnel_domain::changes::{ChangeKind, ItemKey, Line, LineKind, Section};

const PAD: i8 = 20;

pub fn show(ui: &mut Ui, state: &AppState, out: &mut Vec<Action>) {
    if state.git.version.is_none() {
        ui.add_space(ui.available_height() * 0.28);
        let (primary, _) = empty_state(
            ui,
            Icon::Git,
            "Git isn't installed",
            "Funnel uses the Git on this computer to share collections with your team. Install it, then restart Funnel.",
            Some("Get Git…"),
            None,
        );
        if primary {
            out.push(Action::OpenUrl("https://git-scm.com/downloads".into()));
        }
        return;
    }
    if state.git.snapshot.is_none() {
        ui.add_space(ui.available_height() * 0.28);
        if !state.git.not_a_repo {
            ui.vertical_centered(|ui| {
                ui.add(egui::Spinner::new().size(18.0).color(c::MUTED));
            });
            return;
        }
        let (primary, link) = empty_state(
            ui,
            Icon::Git,
            "Connect a Git repository",
            "Save collections and tests as plain files in a repository and share them with your team. \
             Environment values and secrets are never committed.",
            Some("Connect…"),
            Some("Open workspace folder"),
        );
        if primary {
            out.push(Action::OpenGitConnect);
        }
        if link {
            out.push(Action::OpenWorkspaceFolder);
        }
        return;
    }
    match state.git.tab {
        GitTab::Changes => match state.git.selected_change() {
            Some(change) => change_detail(ui, state, change, out),
            None => all_committed(ui, state, out),
        },
        GitTab::Commits => commit_detail(ui, state, out),
    }
}

fn kind_color(kind: ChangeKind) -> egui::Color32 {
    match kind {
        ChangeKind::Added => c::OK,
        ChangeKind::Modified => c::ACCENT,
        ChangeKind::Deleted => c::ERR,
    }
}

/// `MODIFIED` chip in the change's colour.
fn kind_pill(ui: &mut Ui, kind: ChangeKind) {
    let color = kind_color(kind);
    let g = ui
        .painter()
        .layout_no_wrap(kind.label().into(), font::mono_strong(font::CAPTION), color);
    let (rect, _) = ui.allocate_exact_size(g.size() + vec2(12.0, 6.0), Sense::hover());
    ui.painter().rect_filled(rect, 3, tint(color, 34));
    ui.painter().galley(rect.center() - g.size() / 2.0, g, color);
}

fn header(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    Frame::new()
        .inner_margin(Margin {
            left: PAD,
            right: PAD,
            top: 14,
            bottom: 14,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
    hline(ui);
}

fn change_detail(ui: &mut Ui, state: &AppState, change: &Change, out: &mut Vec<Action>) {
    let item = &change.item;
    header(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            kind_pill(ui, item.kind);
            let openable =
                matches!(item.key, ItemKey::Request { .. } | ItemKey::Suite(_)) && item.kind != ChangeKind::Deleted;
            let right_w = 300.0;
            let max = (ui.available_width() - right_w).max(120.0);
            let name = elided(ui, &item.name, font::strong(15.0), c::TEXT, max * 0.5);
            let name_cut = name.elided;
            let resp = ui.add(egui::Label::new(name).selectable(false));
            if name_cut {
                resp.on_hover_text(&item.name);
            }
            let path = elided(ui, &change.file, font::mono(11.0), c::DIM, max * 0.5);
            ui.add(egui::Label::new(path).selectable(false))
                .on_hover_text(format!("{}\n{}", item.place, change.file));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if can_discard(change)
                    && secondary_button(ui, "Discard")
                        .on_hover_text("Put it back as it is in the last commit (you can undo)")
                        .clicked()
                {
                    out.push(Action::GitDiscard(item.key.clone()));
                }
                let mut raw = state.git.raw;
                if segmented(ui, &mut raw, &[(false, "Readable"), (true, "Raw file")]) {
                    out.push(Action::GitRawView(raw));
                }
                if openable && link(ui, open_label(&item.key), c::ACCENT).clicked() {
                    out.push(Action::GitOpenItem(item.key.clone()));
                }
            });
        });
    });

    ScrollArea::vertical()
        .id_salt("git_change")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            Frame::new().inner_margin(Margin::same(PAD)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 0.0;
                compared_with(ui, state, change);
                ui.add_space(16.0);
                if state.git.raw {
                    match &state.git.raw_diff {
                        Some((file, None, text)) if *file == change.file => raw_diff(ui, text),
                        _ => {
                            ui.add(egui::Spinner::new().size(14.0).color(c::MUTED));
                        }
                    }
                    return;
                }
                sections(ui, &item.sections);
                if item.sections.is_empty() {
                    muted(ui, binary_note(item));
                }
                if !item.unchanged.is_empty() {
                    ui.add_space(14.0);
                    caption(ui, "Unchanged");
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(item.unchanged.join(", "))
                            .font(font::sans(12.0))
                            .color(c::SOFT),
                    );
                }
                if matches!(item.key, ItemKey::Request { .. } | ItemKey::Environments) {
                    ui.add_space(18.0);
                    secrets_note(ui);
                }
            });
        });
}

fn binary_note(item: &funnel_domain::changes::ItemChange) -> &'static str {
    if item.badge == "PROTO" {
        "Compiled from a .proto file, so there's nothing readable to show. Requests that use it are listed separately."
    } else {
        "Not a text file, so there's nothing readable to show."
    }
}

/// "2 changes compared with the last commit a91f3c2 by Imam · yesterday".
fn compared_with(ui: &mut Ui, state: &AppState, change: &Change) {
    let item = &change.item;
    let head = state.git.repo().and_then(|r| r.head.as_ref());
    let mut job = LayoutJob::default();
    let mut add = |text: &str, color: egui::Color32, mono: bool| {
        job.append(
            text,
            0.0,
            TextFormat {
                font_id: if mono { font::mono(12.0) } else { font::sans(12.5) },
                color,
                ..Default::default()
            },
        );
    };
    match (item.kind, head) {
        (_, None) => {
            add("Not committed yet", kind_color(item.kind), false);
            add(" — this will be the first commit.", c::MUTED, false);
        }
        (ChangeKind::Added, Some(_)) => {
            add("New", c::OK, false);
            add(" — not in the last commit yet.", c::MUTED, false);
        }
        (ChangeKind::Deleted, Some(_)) => {
            add("Deleted", c::ERR, false);
            add(" — committing removes it for everyone who pulls.", c::MUTED, false);
        }
        (ChangeKind::Modified, Some(h)) => {
            add(&plural(item.change_count(), "change"), c::ACCENT, false);
            add("  compared with the last commit ", c::MUTED, false);
            add(&h.short, c::TEXT, true);
            add(" by ", c::MUTED, false);
            add(&h.author, c::TEXT, false);
            add(&format!(" · {}", ago(h.when)), c::MUTED, false);
        }
    }
    Frame::new()
        .fill(c::PANEL)
        .stroke(stroke(1.0, c::LINE))
        .corner_radius(4)
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(egui::Label::new(job).wrap());
        });
}

/// Every changed section: caption, then its lines.
fn sections(ui: &mut Ui, sections: &[Section]) {
    for (i, s) in sections.iter().enumerate() {
        if i > 0 {
            ui.add_space(14.0);
        }
        caption(ui, &s.title);
        ui.add_space(6.0);
        diff_box(ui, &s.lines);
    }
}

/// Lines with − / + marks on red / green, long unchanged runs folded.
fn diff_box(ui: &mut Ui, lines: &[Line]) {
    const CONTEXT: usize = 3;
    let changed: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| l.kind != LineKind::Same)
        .map(|(i, _)| i)
        .collect();
    let near = |i: usize| changed.iter().any(|&c| c.abs_diff(i) <= CONTEXT);
    Frame::new()
        .fill(c::CHROME)
        .stroke(stroke(1.0, c::LINE))
        .corner_radius(4)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut i = 0;
            while i < lines.len() {
                if lines[i].kind == LineKind::Same && !near(i) {
                    let start = i;
                    while i < lines.len() && lines[i].kind == LineKind::Same && !near(i) {
                        i += 1;
                    }
                    let n = i - start;
                    Frame::new().inner_margin(Margin::symmetric(12, 4)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new(format!("⋯ {}", plural(n, "unchanged line")))
                                .font(font::sans(11.0))
                                .color(c::DIM),
                        );
                    });
                    continue;
                }
                let l = &lines[i];
                let (sign, color, fill) = match l.kind {
                    LineKind::Removed => ("−", c::ERR, tint(c::ERR, 20)),
                    LineKind::Added => ("+", c::OK, tint(c::OK, 20)),
                    LineKind::Same => (" ", c::SOFT, egui::Color32::TRANSPARENT),
                };
                Frame::new()
                    .fill(fill)
                    .inner_margin(Margin::symmetric(12, 4))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            ui.label(RichText::new(sign).font(font::mono(12.0)).color(color));
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&l.text)
                                        .font(font::mono(12.0))
                                        .color(if l.kind == LineKind::Same { c::SOFT } else { c::TEXT }),
                                )
                                .wrap(),
                            );
                        });
                    });
                i += 1;
            }
        });
}

/// The file's unified diff, as Git shows it.
fn raw_diff(ui: &mut Ui, text: &str) {
    Frame::new()
        .fill(c::CHROME)
        .stroke(stroke(1.0, c::LINE))
        .corner_radius(4)
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ScrollArea::horizontal().id_salt("raw_diff").show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                if text.trim().is_empty() {
                    muted(ui, "Git shows no line changes for this file.");
                }
                for line in text.lines() {
                    let color = if line.starts_with("+++") || line.starts_with("---") {
                        c::MUTED
                    } else if line.starts_with('+') {
                        c::OK
                    } else if line.starts_with('-') {
                        c::ERR
                    } else if line.starts_with("@@") {
                        c::INFO
                    } else if line.starts_with("diff ") || line.starts_with("index ") || line.starts_with("new file") {
                        c::DIM
                    } else {
                        c::SOFT
                    };
                    ui.add(egui::Label::new(RichText::new(line).font(font::mono(12.0)).color(color)).extend());
                }
            });
        });
}

fn secrets_note(ui: &mut Ui) {
    let w = ui.available_width();
    let galley = ui.painter().layout(
        "Environment values and secrets are never committed. {{variables}} stay variables; their values live \
         only on this computer."
            .into(),
        font::sans(11.5),
        c::MUTED,
        w - 28.0,
    );
    let (rect, _) = ui.allocate_exact_size(vec2(w, galley.size().y + 20.0), Sense::hover());
    dashed_rect(ui, rect, c::LINE_STRONG);
    ui.painter().galley(rect.min + vec2(14.0, 10.0), galley, c::MUTED);
}

fn all_committed(ui: &mut Ui, state: &AppState, out: &mut Vec<Action>) {
    ui.add_space(ui.available_height() * 0.26);
    let repo = state.git.repo();
    let head = repo.and_then(|r| r.head.as_ref());
    let ahead = repo.map_or(0, |r| r.ahead);
    let has_remote = repo.is_some_and(|r| r.remote.is_some());
    let body = match head {
        Some(h) => {
            let mut s = format!(
                "Last commit {} · {} · by {}, {}.",
                h.short,
                h.subject,
                h.author,
                ago(h.when)
            );
            if ahead > 0 && has_remote {
                s.push_str(&format!(" {} not pushed yet.", plural(ahead, "commit")));
            }
            s
        }
        None => "Edit a request or a test and it shows up here, ready to commit.".into(),
    };
    let title = if head.is_some() {
        "Everything is committed"
    } else {
        "Nothing to commit yet"
    };
    let primary = (ahead > 0 && has_remote).then(|| format!("Push {}", plural(ahead, "commit")));
    let (push, commits) = empty_state(
        ui,
        Icon::Git,
        title,
        &body,
        primary.as_deref(),
        head.map(|_| "See commits"),
    );
    if push {
        out.push(Action::GitPush);
    }
    if commits {
        out.push(Action::GitTab(GitTab::Commits));
    }
}

fn commit_detail(ui: &mut Ui, state: &AppState, out: &mut Vec<Action>) {
    let Some(commit) = state.git.selected_commit() else {
        ui.add_space(ui.available_height() * 0.3);
        empty_state(
            ui,
            Icon::Git,
            "No commits yet",
            "Commit your changes and the history starts here.",
            None,
            None,
        );
        return;
    };
    header(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        ui.add(egui::Label::new(RichText::new(&commit.subject).font(font::strong(16.5)).color(c::TEXT)).wrap());
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            let initials: String = commit
                .author
                .split_whitespace()
                .filter_map(|w| w.chars().next())
                .take(2)
                .collect::<String>()
                .to_uppercase();
            crate::ui::kit::pill(ui, &initials, c::SOFT, true);
            ui.label(RichText::new(&commit.author).font(font::sans(12.5)).color(c::TEXT));
            ui.label(
                RichText::new(
                    commit
                        .when
                        .with_timezone(&chrono::Local)
                        .format("%-d %b %Y, %H:%M")
                        .to_string(),
                )
                .font(font::sans(12.0))
                .color(c::MUTED),
            );
            ui.label(RichText::new(&commit.short).font(font::mono(12.0)).color(c::MUTED));
            if small_link(ui, "Copy hash", c::ACCENT).clicked() {
                out.push(Action::Copy(commit.hash.clone()));
            }
            let upstream = state
                .git
                .repo()
                .and_then(|r| r.upstream.clone().or_else(|| r.remote.as_ref().map(|r| r.name.clone())));
            if commit.pushed {
                let to = upstream
                    .map(|u| format!("Pushed to {u} ✓"))
                    .unwrap_or_else(|| "Pushed ✓".into());
                ui.label(RichText::new(to).font(font::sans(12.0)).color(c::OK));
            } else {
                ui.label(RichText::new("Not pushed yet").font(font::sans(12.0)).color(c::ACCENT));
            }
        });
    });
    ScrollArea::vertical()
        .id_salt("git_commit")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            Frame::new().inner_margin(Margin::same(PAD)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 0.0;
                let changes = &state.git.commit_changes;
                if changes.is_empty() {
                    muted(ui, "This commit didn't change anything in the workspace.");
                    return;
                }
                caption(ui, &format!("{} changed", plural(changes.len(), "item")));
                ui.add_space(8.0);
                Frame::new()
                    .stroke(stroke(1.0, c::LINE))
                    .corner_radius(4)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for (i, change) in changes.iter().enumerate() {
                            if i > 0 {
                                hline(ui);
                            }
                            commit_row(ui, state, change, out);
                        }
                    });
            });
        });
}

fn commit_row(ui: &mut Ui, state: &AppState, change: &Change, out: &mut Vec<Action>) {
    let item = &change.item;
    let open = state.git.commit_open.contains(&item.key);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 50.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, 0, c::PANEL);
    }
    let top = rect.top() + 17.0;
    ui.painter().text(
        pos2(rect.left() + 14.0, rect.center().y),
        Align2::LEFT_CENTER,
        item.kind.letter(),
        font::mono_strong(11.0),
        kind_color(item.kind),
    );
    ui.painter().text(
        pos2(rect.left() + 40.0, rect.center().y),
        Align2::LEFT_CENTER,
        &item.badge,
        font::mono_strong(font::CAPTION),
        badge_color(&item.badge),
    );
    let x = rect.left() + 90.0;
    let right = rect.right() - 90.0;
    let name = elided(ui, &item.name, font::sans(12.5), c::TEXT, right - x);
    ui.painter().galley(pos2(x, top - name.size().y / 2.0), name, c::TEXT);
    let summary = elided(ui, &item.summary, font::sans(11.0), c::DIM, right - x);
    ui.painter().galley(pos2(x, rect.top() + 28.0), summary, c::DIM);
    ui.painter().text(
        pos2(rect.right() - 14.0, rect.center().y),
        Align2::RIGHT_CENTER,
        if open { "Hide diff" } else { "View diff" },
        font::sans(11.5),
        if resp.hovered() { c::ACCENT } else { c::MUTED },
    );
    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
        out.push(Action::GitToggleCommitItem(item.key.clone()));
    }
    if open {
        Frame::new()
            .inner_margin(Margin {
                left: 14,
                right: 14,
                top: 2,
                bottom: 14,
            })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 0.0;
                sections(ui, &item.sections);
                if item.sections.is_empty() {
                    muted(ui, binary_note(item));
                }
            });
    }
}
