//! ⌘K command palette: every menu action plus every request, fuzzy-matched.

use crate::actions::Action;
use crate::state::{AppState, Dialog, Section, SettingsPage, Tool, ToolAction};
use crate::ui::theme::{badge_color, c, font, stroke};
use egui::{pos2, vec2, Align2, Frame, Margin, RichText, Sense};

struct Entry {
    badge: String,
    label: String,
    hint: String,
    action: Action,
}

fn entries(state: &AppState) -> Vec<Entry> {
    let cmd = |label: &str, action: Action| Entry {
        badge: String::new(),
        label: label.into(),
        hint: "Command".into(),
        action,
    };
    let mut list = vec![
        cmd("New HTTP request", Action::NewHttp),
        cmd("New WebSocket connection", Action::NewWebSocket),
        cmd("New gRPC request (server or .proto)…", Action::NewGrpc),
        cmd("New test", Action::NewTestSuite),
        cmd("New collection", Action::NewCollection),
        cmd("New folder", Action::NewFolder),
        cmd("New environment", Action::NewEnvironment),
        cmd("New variable", Action::NewVariable),
        cmd("Import…", Action::OpenImport(Vec::new())),
        cmd("Try a sample collection", Action::CreateSample),
        cmd("Switch environment", Action::CycleEnv),
        cmd("Go to Collections", Action::Section(Section::Collections)),
        cmd("Go to History", Action::Section(Section::History)),
        cmd("Go to Environments", Action::Section(Section::Env)),
        cmd("Go to Tests", Action::Section(Section::Tests)),
        cmd("Go to Git", Action::Section(Section::Git)),
        cmd("Go to Tools", Action::Section(Section::Tools)),
        cmd("Tools: Text Diff", Action::Tool(ToolAction::Show(Tool::TextDiff))),
        cmd(
            "Tools: Base64 text (encode, decode)",
            Action::Tool(ToolAction::Show(Tool::Codec)),
        ),
        cmd("Tools: Base64 to file", Action::Tool(ToolAction::Show(Tool::Decode))),
        cmd("Tools: File to Base64", Action::Tool(ToolAction::Show(Tool::Encode))),
        cmd("Settings", Action::OpenSettings(SettingsPage::Requests)),
        cmd("Keyboard shortcuts", Action::OpenShortcuts),
        if state.settings.response_below {
            cmd("Show the response on the right", Action::SetResponseBelow(false))
        } else {
            cmd("Show the response below", Action::SetResponseBelow(true))
        },
        cmd("Clear history", Action::ClearHistory),
        cmd("Open data folder", Action::OpenDataFolder),
        cmd("Open workspace folder", Action::OpenWorkspaceFolder),
        cmd("Change workspace folder…", Action::ChooseWorkspace),
        cmd("Reload workspace from disk", Action::ReloadWorkspace),
        cmd("Close all tabs", Action::CloseAllTabs),
        cmd("Reopen closed tab", Action::ReopenClosedTab),
        cmd("Save now", Action::SaveNow),
    ];
    if state.git.snapshot.is_some() {
        list.push(cmd(
            "Git: Commit changes…",
            Action::GitTab(crate::state::GitTab::Changes),
        ));
        if state.git.repo().is_some_and(|r| r.remote.is_some()) {
            list.push(cmd("Git: Pull", Action::GitPull));
            list.push(cmd("Git: Push", Action::GitPush));
            list.push(cmd("Git: Check the remote for new commits", Action::GitFetch));
        }
        list.push(cmd("Git: Show commits", Action::GitTab(crate::state::GitTab::Commits)));
        list.push(cmd("Git: Change remote…", Action::OpenGitConnect));
    } else {
        list.push(cmd("Connect Git repository…", Action::OpenGitConnect));
    }
    if let Some(run) = state.open_report() {
        use crate::actions::ReportFormat;
        list.insert(
            0,
            cmd("Export report (PDF)", Action::ExportReport(run, ReportFormat::Pdf)),
        );
        list.insert(
            1,
            cmd("Export report as HTML", Action::ExportReport(run, ReportFormat::Html)),
        );
        list.insert(
            2,
            cmd("Export report as JSON", Action::ExportReport(run, ReportFormat::Json)),
        );
        list.insert(
            3,
            cmd("Export report as CSV", Action::ExportReport(run, ReportFormat::Csv)),
        );
        list.insert(
            4,
            cmd("Copy report summary", Action::ExportReport(run, ReportFormat::Summary)),
        );
        if matches!(run, crate::actions::ReportRun::Load(_)) {
            list.insert(
                5,
                cmd(
                    "Copy terminal output",
                    Action::ExportReport(run, ReportFormat::Terminal),
                ),
            );
        }
    }
    // The first command matches the page the user is looking at.
    let on_tests = state.section == Section::Tests;
    if let Some(suite) = state
        .tests
        .selected
        .and_then(|id| state.tests.suite(id))
        .filter(|_| on_tests)
    {
        list.insert(
            0,
            cmd(&format!("Run test \"{}\"", suite.name), Action::RunSuite(suite.id)),
        );
    }
    if let Some(tab) = state.active_tab().filter(|t| t.example.is_none()) {
        if state.section == Section::Collections {
            list.insert(0, cmd("Send request", Action::Send(tab.id)));
        }
        // Each kind of request has its own; a WebSocket has none.
        match tab.draft.kind {
            funnel_domain::RequestKind::Http(_) => list.push(cmd("Copy as cURL", Action::CopyAsCurl(tab.id))),
            funnel_domain::RequestKind::Grpc(_) => list.push(cmd("Copy as grpcurl", Action::CopyAsGrpcurl(tab.id))),
            _ => {}
        }
        list.push(cmd(
            "Duplicate request",
            Action::Duplicate {
                collection: tab.collection,
                id: tab.request_id,
            },
        ));
        list.push(cmd(
            "Add request to a new test",
            Action::AddToSuite {
                collection: tab.collection,
                request: tab.request_id,
                suite: None,
            },
        ));
    }
    for suite in &state.tests.suites {
        list.push(Entry {
            badge: "TEST".into(),
            label: format!("Run test {}", suite.name),
            hint: "Tests".into(),
            action: Action::RunSuite(suite.id),
        });
    }
    for env in &state.envs.environments {
        list.push(Entry {
            badge: "ENV".into(),
            label: format!("Use environment {}", env.name),
            hint: "Environment".into(),
            action: Action::UseEnv(Some(env.id)),
        });
    }
    for col in &state.collections {
        for r in col.requests() {
            list.push(Entry {
                badge: r.badge().into(),
                label: r.name.clone(),
                hint: col.name.clone(),
                action: Action::OpenRequest {
                    collection: col.id,
                    request: r.id,
                    preview: false,
                },
            });
        }
    }
    list
}

/// Subsequence match; lower is better, `None` means no match.
fn score(query: &str, text: &str) -> Option<usize> {
    if query.is_empty() {
        return Some(0);
    }
    let text = text.to_lowercase();
    if let Some(pos) = text.find(query) {
        return Some(pos);
    }
    let mut last = 0;
    let mut gaps = 0;
    let mut chars = text.char_indices();
    for q in query.chars() {
        let (i, _) = chars.find(|(_, ch)| *ch == q)?;
        gaps += i - last;
        last = i;
    }
    Some(100 + gaps)
}

pub fn show(ctx: &egui::Context, state: &mut AppState, out: &mut Vec<Action>) -> bool {
    let all = entries(state);
    let Some(Dialog::Palette(p)) = &mut state.dialog else {
        return true;
    };
    let query = p.query.trim().to_lowercase();
    let mut matches: Vec<(usize, &Entry)> = all
        .iter()
        .filter_map(|e| score(&query, &format!("{} {}", e.label, e.hint)).map(|s| (s, e)))
        .collect();
    matches.sort_by_key(|(s, _)| *s);
    matches.truncate(12);
    p.selected = p.selected.min(matches.len().saturating_sub(1));

    let (down, up, enter) = ctx.input(|i| {
        (
            i.key_pressed(egui::Key::ArrowDown),
            i.key_pressed(egui::Key::ArrowUp),
            i.key_pressed(egui::Key::Enter),
        )
    });
    if down {
        p.selected = (p.selected + 1).min(matches.len().saturating_sub(1));
    }
    if up {
        p.selected = p.selected.saturating_sub(1);
    }
    let mut chosen: Option<Action> = None;
    if enter {
        chosen = matches.get(p.selected).map(|(_, e)| e.action.clone());
    }

    let resp = egui::Modal::new(egui::Id::new("palette"))
        .backdrop_color(egui::Color32::from_black_alpha(120))
        .frame(
            Frame::new()
                .fill(c::PANEL)
                .stroke(stroke(1.0, c::LINE))
                .corner_radius(8),
        )
        .show(ctx, |ui| {
            ui.set_width(560.0);
            ui.spacing_mut().item_spacing.y = 0.0;
            Frame::new().inner_margin(Margin::same(10)).show(ui, |ui| {
                let r = ui.add(
                    egui::TextEdit::singleline(&mut p.query)
                        .font(font::sans(14.0))
                        .desired_width(ui.available_width())
                        .margin(Margin::symmetric(10, 8))
                        .hint_text(RichText::new("Type a command or request name…").color(c::DIM)),
                );
                r.request_focus();
                if r.changed() {
                    p.selected = 0;
                }
            });
            crate::ui::kit::hline(ui);
            Frame::new().inner_margin(Margin::same(6)).show(ui, |ui| {
                if matches.is_empty() {
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new("  Nothing matches")
                            .font(font::sans(12.5))
                            .color(c::MUTED),
                    );
                    ui.add_space(8.0);
                }
                for (i, (_, e)) in matches.iter().enumerate() {
                    let (rect, row) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
                    if i == p.selected || row.hovered() {
                        ui.painter().rect_filled(rect, 4, c::INPUT);
                    }
                    if !e.badge.is_empty() {
                        ui.painter().text(
                            rect.left_center() + vec2(12.0, 0.0),
                            Align2::LEFT_CENTER,
                            &e.badge,
                            font::mono_strong(10.0),
                            badge_color(&e.badge),
                        );
                    }
                    // Hint on the right (at most 40%), the label cut with "…" before it.
                    let hint = crate::ui::kit::elided(ui, &e.hint, font::sans(11.0), c::DIM, rect.width() * 0.4);
                    let hint_x = rect.max.x - 12.0 - hint.size().x;
                    ui.painter()
                        .galley(pos2(hint_x, rect.center().y - hint.size().y / 2.0), hint, c::DIM);
                    let label = crate::ui::kit::elided(
                        ui,
                        &e.label,
                        font::sans(13.0),
                        c::TEXT,
                        hint_x - 12.0 - (rect.min.x + 52.0),
                    );
                    ui.painter().galley(
                        pos2(rect.min.x + 52.0, rect.center().y - label.size().y / 2.0),
                        label,
                        c::TEXT,
                    );
                    if row.clicked() {
                        chosen = Some(e.action.clone());
                    }
                }
            });
        });
    match chosen {
        Some(a) => {
            out.push(a);
            true
        }
        None => resp.should_close(),
    }
}
