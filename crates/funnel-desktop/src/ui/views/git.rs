//! Git work area: one change in readable form (screen 22), or what a
//! commit changed (screen 23). Before a repository exists: Connect (21).

use crate::actions::Action;
use crate::state::{AppState, GitTab};
use crate::ui::kit::icons::Icon;
use crate::ui::kit::{
    ago, banner, caption, dashed_rect, elided, empty_state, hline, link, muted, plural, secondary_button, segmented,
    small_link, BannerKind,
};
use crate::ui::shell::git_sidebar::{can_discard, open_label};
use crate::ui::theme::{badge_color, c, font, stroke, tint};
use egui::text::LayoutJob;
use egui::{pos2, vec2, Align2, Frame, Margin, RichText, ScrollArea, Sense, TextFormat, Ui};
use funnel_application::services::git::Change;
use funnel_domain::changes::{ChangeKind, ItemKey, Line, LineKind, Section};

const PAD: i8 = 20;

pub fn show(ui: &mut Ui, state: &mut AppState, out: &mut Vec<Action>) {
    let merge_view = state.git.tab == GitTab::Changes && state.git.selected_change().is_none();
    if merge_view && state.git.merge.is_some() {
        let who = super::merge::Sides::of(&state.git);
        if let Some(m) = state.git.merge.as_mut() {
            super::merge::show(ui, &who, m, out);
        }
        return;
    }
    let state: &AppState = state;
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
        GitTab::Changes => match (state.git.selected_change(), &state.git.merge) {
            (Some(change), _) => {
                top_banner(ui, state, out);
                change_detail(ui, state, change, out)
            }
            (None, _) => {
                top_banner(ui, state, out);
                all_committed(ui, state, out)
            }
        },
        GitTab::Commits => commit_detail(ui, state, out),
    }
}

/// PUSH REJECTED (22.1) or NOT PUBLISHED (24.2), above the work area.
fn top_banner(ui: &mut Ui, state: &AppState, out: &mut Vec<Action>) {
    if state.git.banner_closed || state.git.busy.is_some() {
        return;
    }
    let Some(repo) = state.git.repo() else { return };
    let branch = state.git.branch_label().unwrap_or_default();
    let (kind, label, sentence, action, act) = if state.git.push_rejected && repo.ahead > 0 {
        let who = match repo.incoming_by.as_slice() {
            [] => String::new(),
            [one] => format!(" by {one}"),
            [one, two] => format!(" by {one} and {two}"),
            [one, rest @ ..] => format!(" by {one} and {} others", rest.len()),
        };
        let what = match repo.behind {
            0 => String::new(),
            n => format!(" ({} {}{who})", n, if n == 1 { "new commit" } else { "new commits" }),
        };
        (
            BannerKind::Error,
            "PUSH REJECTED",
            format!(
                "Someone pushed to {branch} first{what}. Your commit is saved locally. Pull their changes, then \
                 push again."
            ),
            "Pull & push",
            Action::GitPullPush,
        )
    } else if state.git.unpublished() {
        let pr = state.git.provider().map_or("a pull request", |p| {
            if p == funnel_domain::accounts::Provider::GitLab {
                "a merge request"
            } else {
                "a pull request"
            }
        });
        (
            BannerKind::Warning,
            "NOT PUBLISHED",
            format!("{branch} exists only on this computer. Publish it so teammates can see it and you can open {pr}."),
            "Publish branch",
            Action::GitPush,
        )
    } else {
        return;
    };
    Frame::new()
        .inner_margin(Margin {
            left: PAD,
            right: PAD,
            top: 14,
            bottom: 0,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let o = banner(ui, kind, label, &sentence, None, Some(action), true);
            if o.action {
                out.push(act);
            }
            if o.closed {
                out.push(Action::GitCloseBanner);
            }
        });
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
    let g = ui.painter().layout_no_wrap(
        if kind == ChangeKind::Added { "NEW" } else { kind.label() }.into(),
        font::mono_strong(font::CAPTION),
        color,
    );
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
            let right_w = if openable { 400.0 } else { 300.0 };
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
                    out.push(Action::GitAskDiscard(item.key.clone()));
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
                if change.new_file {
                    new_file_banner(ui);
                } else {
                    compared_with(ui, state, change);
                }
                ui.add_space(16.0);
                if state.git.raw {
                    match &state.git.raw_diff {
                        Some((file, None, text)) if *file == change.file => {
                            raw_file(ui, text, change.new_file, &change.file, out)
                        }
                        _ => {
                            ui.add(egui::Spinner::new().size(14.0).color(c::MUTED));
                        }
                    }
                    return;
                }
                let env = matches!(item.key, ItemKey::Environments | ItemKey::Environment(_));
                if env {
                    env_sections(ui, &item.sections);
                } else {
                    sections(ui, &item.sections);
                }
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
                if env {
                    ui.add_space(18.0);
                    names_only_note(ui);
                } else if matches!(item.key, ItemKey::Request { .. }) {
                    ui.add_space(18.0);
                    secrets_note(ui);
                }
            });
        });
}

/// "NEW FILE · Not in Git yet…": neutral, because green means success.
fn new_file_banner(ui: &mut Ui) {
    Frame::new()
        .fill(c::PANEL)
        .stroke(stroke(1.0, c::LINE))
        .corner_radius(4)
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                ui.label(RichText::new("NEW FILE").font(font::mono_strong(12.0)).color(c::TEXT));
                ui.label(
                    RichText::new("Not in Git yet. It will be added with your next commit.")
                        .font(font::sans(12.5))
                        .color(c::MUTED),
                );
            });
        });
}

/// One row of an environment change: `+ ● Local dev   added by you`,
/// `+ token [SECRET]   value stays in your keychain`.
fn env_row(ui: &mut Ui, kind: LineKind, name: &str, secret: bool, right: &str, dot: bool) {
    let (sign, color, fill) = match kind {
        LineKind::Added => ("+", c::OK, tint(c::OK, 14)),
        LineKind::Removed => ("−", c::ERR, tint(c::ERR, 16)),
        LineKind::Same => (" ", c::DIM, egui::Color32::TRANSPARENT),
    };
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 34.0), Sense::hover());
    ui.painter().rect_filled(rect, 0, fill);
    let cy = rect.center().y;
    ui.painter().text(
        pos2(rect.left() + 14.0, cy),
        Align2::LEFT_CENTER,
        sign,
        font::mono(12.5),
        color,
    );
    let mut x = rect.left() + 36.0;
    if dot {
        ui.painter().circle_filled(pos2(x + 3.0, cy), 3.5, c::OK);
        x += 16.0;
    }
    let mono = !dot;
    let chip = secret.then(|| {
        ui.painter()
            .layout_no_wrap("SECRET".into(), font::mono_strong(9.5), c::MUTED)
    });
    // A long name gives way to the chip and the note after it.
    let note_w = ui
        .painter()
        .layout_no_wrap(right.to_string(), font::sans(11.0), c::DIM)
        .size()
        .x;
    let taken = note_w + 22.0 + chip.as_ref().map_or(0.0, |t| t.size().x + 20.0);
    let g = elided(
        ui,
        name,
        if mono { font::mono(12.5) } else { font::sans(12.5) },
        if kind == LineKind::Removed { c::SOFT } else { c::TEXT },
        rect.right() - x - taken,
    );
    let gw = g.size().x;
    if g.elided {
        resp.on_hover_text(name);
    }
    ui.painter().galley(pos2(x, cy - g.size().y / 2.0), g, c::TEXT);
    x += gw + 10.0;
    if let Some(t) = chip {
        let r = egui::Rect::from_min_size(pos2(x, cy - 8.0), t.size() + vec2(10.0, 4.0));
        ui.painter()
            .rect_stroke(r, 3, stroke(1.0, c::LINE_STRONG), egui::StrokeKind::Inside);
        ui.painter().galley(r.center() - t.size() / 2.0, t, c::MUTED);
        x = r.right() + 10.0;
    }
    if dot {
        ui.painter()
            .text(pos2(x, cy), Align2::LEFT_CENTER, right, font::sans(11.0), c::DIM);
    } else {
        ui.painter().text(
            pos2(rect.right() - 12.0, cy),
            Align2::RIGHT_CENTER,
            right,
            font::sans(11.0),
            c::DIM,
        );
    }
}

/// ENVIRONMENT and VARIABLES · N · NAMES ONLY as rows (22.5).
fn env_sections(ui: &mut Ui, sections: &[Section]) {
    use funnel_domain::changes::{ENV_SECTION, SECRET_MARK, VARIABLES_SECTION};
    for (i, s) in sections.iter().enumerate() {
        if i > 0 {
            ui.add_space(14.0);
        }
        caption(ui, &s.title);
        ui.add_space(6.0);
        let env = s.title == ENV_SECTION;
        let vars = s.title.starts_with(VARIABLES_SECTION);
        if !env && !vars {
            diff_box(ui, &s.lines);
            continue;
        }
        Frame::new()
            .stroke(stroke(1.0, c::LINE))
            .corner_radius(4)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 0.0;
                for (j, l) in s.lines.iter().enumerate() {
                    if j > 0 {
                        hline(ui);
                    }
                    let text = l.text.split("  # ").next().unwrap_or(&l.text);
                    let secret = text.ends_with(SECRET_MARK);
                    let name = text.trim_end_matches(SECRET_MARK).trim_end_matches("  (protected)");
                    if env {
                        let what = match l.kind {
                            LineKind::Added => "added by you",
                            LineKind::Removed => "removed",
                            LineKind::Same => "",
                        };
                        env_row(ui, l.kind, name, false, what, true);
                    } else {
                        let right = if secret {
                            format!("value stays in {}", crate::platform::secret_store_short())
                        } else {
                            "value stays on this computer".to_string()
                        };
                        env_row(ui, l.kind, name, secret, &right, false);
                    }
                }
            });
    }
}

fn names_only_note(ui: &mut Ui) {
    let w = ui.available_width();
    let mut job = LayoutJob::default();
    for (t, color) in [
        ("Only names go to Git. After pulling, teammates see ", c::MUTED),
        ("Fill in env values", c::TEXT),
        (" and add their own.", c::MUTED),
    ] {
        job.append(
            t,
            0.0,
            TextFormat {
                font_id: font::sans(11.5),
                color,
                ..Default::default()
            },
        );
    }
    job.wrap.max_width = w - 28.0;
    let galley = ui.fonts(|f| f.layout_job(job));
    let (rect, _) = ui.allocate_exact_size(vec2(w, galley.size().y + 20.0), Sense::hover());
    dashed_rect(ui, rect, c::LINE_STRONG);
    ui.painter().galley(rect.min + vec2(14.0, 10.0), galley, c::MUTED);
}

/// One line of the raw file: (old number, new number, sign, text).
type RawLine<'a> = (Option<usize>, Option<usize>, char, &'a str);

/// The unified diff without Git's headers: numbered lines only.
fn raw_lines(text: &str) -> Vec<RawLine<'_>> {
    let (mut old, mut new) = (0usize, 0usize);
    let mut out = Vec::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("@@") {
            // @@ -a,b +c,d @@
            let nums: Vec<usize> = rest
                .split_whitespace()
                .take(2)
                .map(|p| {
                    p.trim_start_matches(['-', '+'])
                        .split(',')
                        .next()
                        .unwrap_or("0")
                        .parse()
                        .unwrap_or(0)
                })
                .collect();
            old = nums.first().copied().unwrap_or(1).max(1);
            new = nums.get(1).copied().unwrap_or(1).max(1);
            if !out.is_empty() {
                out.push((None, None, '⋯', ""));
            }
            continue;
        }
        if old == 0 && new == 0 {
            continue; // diff --git, index, ---, +++, new file mode…
        }
        if line.starts_with('\\') {
            continue; // \ No newline at end of file
        }
        match line.chars().next() {
            Some('+') => {
                out.push((None, Some(new), '+', &line[1..]));
                new += 1;
            }
            Some('-') => {
                out.push((Some(old), None, '-', &line[1..]));
                old += 1;
            }
            _ => {
                out.push((Some(old), Some(new), ' ', line.get(1..).unwrap_or("")));
                old += 1;
                new += 1;
            }
        }
    }
    out
}

/// YAML colours: comments dim, keys teal, values by kind.
fn yaml_job(text: &str, removed: bool) -> LayoutJob {
    let mut job = LayoutJob::default();
    let fmt = |color| TextFormat {
        font_id: font::mono(12.5),
        color,
        strikethrough: if removed {
            stroke(1.0, c::DIM)
        } else {
            egui::Stroke::NONE
        },
        ..Default::default()
    };
    let trimmed = text.trim_start();
    let indent = &text[..text.len() - trimmed.len()];
    job.append(indent, 0.0, fmt(c::TEXT));
    if trimmed.starts_with('#') {
        job.append(trimmed, 0.0, fmt(c::DIM));
        return job;
    }
    let (dash, rest) = match trimmed.strip_prefix("- ") {
        Some(r) => ("- ", r),
        None => ("", trimmed),
    };
    job.append(dash, 0.0, fmt(c::SOFT));
    match rest.split_once(':') {
        Some((key, value)) if !key.contains(' ') || key.starts_with('"') => {
            job.append(key, 0.0, fmt(c::INFO));
            job.append(":", 0.0, fmt(c::SOFT));
            let v = value.trim();
            let color = match v {
                "true" | "false" | "null" => c::ACCENT,
                _ if v.parse::<f64>().is_ok() => c::ACCENT,
                _ => c::OK,
            };
            job.append(value, 0.0, fmt(color));
        }
        _ => job.append(rest, 0.0, fmt(c::TEXT)),
    }
    job
}

/// Raw file (22.6): Git's headers hidden, line numbers, a +/− gutter and
/// YAML colours, with "+9 lines · new file" and Copy file.
fn raw_file(ui: &mut Ui, text: &str, new_file: bool, file: &str, out: &mut Vec<Action>) {
    let lines = raw_lines(text);
    let plus = lines.iter().filter(|l| l.2 == '+').count();
    let minus = lines.iter().filter(|l| l.2 == '-').count();
    ui.horizontal(|ui| {
        let mut job = LayoutJob::default();
        let part = |job: &mut LayoutJob, t: &str, color| {
            job.append(
                t,
                0.0,
                TextFormat {
                    font_id: font::sans(11.5),
                    color,
                    ..Default::default()
                },
            )
        };
        if plus > 0 {
            part(&mut job, &format!("+{plus} lines"), c::OK);
        }
        if minus > 0 {
            if plus > 0 {
                part(&mut job, " ", c::MUTED);
            }
            part(&mut job, &format!("−{minus} lines"), c::ERR);
        }
        if new_file {
            part(&mut job, " · new file", c::MUTED);
        }
        ui.label(job);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            if small_link(ui, "Copy file", c::ACCENT).clicked() {
                out.push(Action::GitCopyFile(file.to_string()));
            }
            ui.label(RichText::new("Git headers hidden").font(font::sans(11.5)).color(c::DIM));
        });
    });
    ui.add_space(8.0);
    if lines.is_empty() {
        muted(ui, "Git shows no line changes for this file.");
        return;
    }
    Frame::new()
        .fill(c::CHROME)
        .stroke(stroke(1.0, c::LINE))
        .corner_radius(4)
        .inner_margin(Margin::symmetric(0, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            let numbers_w = 44.0;
            for (old, new, sign, text) in lines {
                let w = ui.available_width();
                let (rect, _) = ui.allocate_exact_size(vec2(w, 22.0), Sense::hover());
                let (fill, sign_color) = match sign {
                    '+' => (tint(c::OK, 12), c::OK),
                    '-' => (tint(c::ERR, 14), c::ERR),
                    _ => (egui::Color32::TRANSPARENT, c::DIM),
                };
                ui.painter().rect_filled(rect, 0, fill);
                let cy = rect.center().y;
                if sign == '⋯' {
                    ui.painter().text(
                        pos2(rect.left() + numbers_w + 28.0, cy),
                        Align2::LEFT_CENTER,
                        "⋯",
                        font::sans(11.0),
                        c::DIM,
                    );
                    continue;
                }
                if let Some(n) = new.or(old) {
                    ui.painter().text(
                        pos2(rect.left() + numbers_w - 8.0, cy),
                        Align2::RIGHT_CENTER,
                        n.to_string(),
                        font::mono(11.5),
                        c::DIM,
                    );
                }
                let shown = match sign {
                    '-' => "−",
                    '+' => "+",
                    _ => " ",
                };
                ui.painter().text(
                    pos2(rect.left() + numbers_w + 4.0, cy),
                    Align2::LEFT_CENTER,
                    shown,
                    font::mono(12.5),
                    sign_color,
                );
                let job = yaml_job(text, sign == '-');
                let g = ui.fonts(|f| f.layout_job(job));
                ui.painter()
                    .galley(pos2(rect.left() + numbers_w + 22.0, cy - g.size().y / 2.0), g, c::TEXT);
            }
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
    let repo = state.git.repo();
    let up_to_date = repo.is_some_and(|r| r.upstream.is_some() && r.ahead == 0 && r.merging.is_none());
    if up_to_date {
        everything_pushed(ui, state, out);
        return;
    }
    ui.add_space(ui.available_height() * 0.26);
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

/// 22.3: the branch matches the remote; what went last, and the next steps.
fn everything_pushed(ui: &mut Ui, state: &AppState, out: &mut Vec<Action>) {
    let Some(repo) = state.git.repo() else { return };
    let branch = state.git.branch_label().unwrap_or_default();
    let upstream = repo.upstream.clone().unwrap_or_default();
    let provider = state.git.provider();
    let last = state.git.last_push.as_ref();
    let head = last.map(|l| &l.commit).or(repo.head.as_ref());
    ui.add_space(ui.available_height() * 0.24);
    ui.vertical_centered(|ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        ui.label(
            RichText::new("Everything is pushed")
                .font(font::strong(17.0))
                .color(c::TEXT),
        );
        let mut job = LayoutJob::default();
        let mut add = |t: &str, color: egui::Color32, mono: bool| {
            job.append(
                t,
                0.0,
                TextFormat {
                    font_id: if mono {
                        font::mono_strong(12.5)
                    } else {
                        font::sans(12.5)
                    },
                    color,
                    ..Default::default()
                },
            );
        };
        add("Your branch ", c::MUTED, false);
        add(&branch, c::TEXT, true);
        add(" matches ", c::MUTED, false);
        add(&upstream, c::TEXT, true);
        if let Some(p) = provider {
            add(&format!(" on {}.", p.name()), c::MUTED, false);
        } else {
            add(".", c::MUTED, false);
        }
        ui.label(job);
        ui.add_space(6.0);
        if let Some(h) = head {
            let w = 470.0_f32.min(ui.available_width() - 40.0).max(0.0);
            Frame::new()
                .fill(c::PANEL)
                .stroke(stroke(1.0, c::LINE))
                .corner_radius(5)
                .inner_margin(Margin::symmetric(14, 10))
                .show(ui, |ui| {
                    ui.set_width(w);
                    ui.spacing_mut().item_spacing.y = 4.0;
                    ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                        caption(ui, if last.is_some() { "Just pushed" } else { "Last commit" });
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            ui.label(RichText::new(&h.short).font(font::mono(12.5)).color(c::ACCENT));
                            let g = elided(ui, &h.subject, font::sans(12.5), c::TEXT, w - 140.0);
                            ui.label(g);
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(RichText::new(ago(h.when)).font(font::sans(11.0)).color(c::DIM));
                            });
                        });
                        let items = last.map(|l| l.items).unwrap_or(0);
                        let sub = if items > 0 {
                            format!("{} changed · by {}", plural(items, "item"), h.author)
                        } else {
                            format!("by {}", h.author)
                        };
                        ui.label(RichText::new(sub).font(font::sans(11.5)).color(c::MUTED));
                    });
                });
            ui.add_space(6.0);
            let pr = provider.map(|p| format!("Create {} ↗", p.pr_label().to_lowercase()));
            let hash = h.hash.clone();
            let bw = 130.0 + if pr.is_some() { 170.0 } else { 0.0 };
            ui.allocate_ui_with_layout(vec2(bw, 30.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if secondary_button(ui, "View commit").clicked() {
                    out.push(Action::GitSelectCommit(hash));
                }
                if let Some(pr) = pr {
                    if secondary_button(ui, &pr).clicked() {
                        out.push(Action::GitOpenPullRequest);
                    }
                }
            });
        }
    });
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
    let comparing = state.git.compare.as_ref().filter(|(h, _)| *h == commit.hash);
    header(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        ui.horizontal_top(|ui| {
            let w = ui.available_width() - 290.0;
            ui.allocate_ui_with_layout(
                vec2(w.max(160.0), 0.0),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.add(
                        egui::Label::new(RichText::new(&commit.subject).font(font::strong(16.5)).color(c::TEXT)).wrap(),
                    );
                },
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if secondary_button(ui, "Restore this version")
                    .on_hover_text("Bring these items back as uncommitted changes (you can undo)")
                    .clicked()
                {
                    out.push(Action::GitRestoreVersion(commit.hash.clone()));
                }
                let (label, action) = match comparing {
                    Some(_) => ("Back to commit", Action::GitCompare(None)),
                    None => ("Compare with now", Action::GitCompare(Some(commit.hash.clone()))),
                };
                if secondary_button(ui, label).clicked() {
                    out.push(action);
                }
            });
        });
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
                let (changes, title) = match comparing {
                    Some((_, now)) => (now, format!("{} differ from now", plural(now.len(), "item"))),
                    None => (
                        &state.git.commit_changes,
                        format!("{} changed", plural(state.git.commit_changes.len(), "item")),
                    ),
                };
                if changes.is_empty() {
                    muted(
                        ui,
                        if comparing.is_some() {
                            "Nothing differs: the workspace is as it was in this commit."
                        } else {
                            "This commit didn't change anything in the workspace."
                        },
                    );
                    return;
                }
                caption(ui, &title);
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
                if comparing.is_none() {
                    ui.add_space(14.0);
                    let text = "Restore this version brings these items back to how they were in this commit as \
                                new, uncommitted changes. Nothing is lost — you can review before committing.";
                    let w = ui.available_width();
                    let g = ui.painter().layout(text.into(), font::sans(11.5), c::MUTED, w - 28.0);
                    let (rect, _) = ui.allocate_exact_size(vec2(w, g.size().y + 20.0), Sense::hover());
                    dashed_rect(ui, rect, c::LINE_STRONG);
                    ui.painter().galley(rect.min + vec2(14.0, 10.0), g, c::MUTED);
                }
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
