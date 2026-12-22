//! Menu bar (screens 34–35). Every item is also in the ⌘K palette.

use crate::actions::Action;
use crate::state::{AppState, Section, SettingsPage};
use crate::ui::theme::{c, font, shortcut};
use egui::{vec2, Align2, RichText, Sense, Ui};

/// One menu row: label left, shortcut right. Returns true when clicked.
pub fn item(ui: &mut Ui, label: &str, keys: &str, enabled: bool) -> bool {
    row(ui, label, keys, enabled, c::TEXT)
}

/// Destructive row (Delete…), in the danger colour so it never looks routine.
pub fn danger_item(ui: &mut Ui, label: &str, keys: &str) -> bool {
    row(ui, label, keys, true, c::ERR)
}

/// An environment's menu (the sidebar list and its ⋯ buttons).
pub fn env_menu(ui: &mut Ui, id: funnel_domain::EnvironmentId, active: bool, out: &mut Vec<Action>) {
    use crate::state::{DeleteTarget, RenameTarget};
    ui.spacing_mut().item_spacing.y = 0.0;
    if item(ui, "Use this environment", "", !active) {
        out.push(Action::UseEnv(Some(id)));
    }
    if item(ui, "Rename", "", true) {
        out.push(Action::AskRename(RenameTarget::Environment(id)));
    }
    if item(ui, "Import .env file…", "", true) {
        out.push(Action::ImportDotEnv(id));
    }
    if item(ui, "Export…", "", true) {
        out.push(Action::AskExportEnv(id));
    }
    sep(ui);
    if danger_item(ui, "Delete environment…", "") {
        out.push(Action::AskDelete(DeleteTarget::Environment(id)));
    }
}

/// A `⋯` button at `rect` that opens `menu` below it. `always`: shown even
/// when the pointer is elsewhere (otherwise only on hover of `row`).
pub fn more_button(
    ui: &mut Ui,
    row: egui::Rect,
    rect: egui::Rect,
    always: bool,
    id: egui::Id,
    menu: impl FnOnce(&mut Ui),
) {
    let open = ui.memory(|m| m.is_popup_open(id));
    if !always && !open && !ui.rect_contains_pointer(row) {
        return;
    }
    let resp = ui
        .interact(rect, id.with("btn"), Sense::click())
        .on_hover_text("More actions (or right-click)")
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.hovered() || open {
        ui.painter().rect_filled(rect, 3, c::LINE);
    }
    ui.painter()
        .text(rect.center(), Align2::CENTER_CENTER, "⋯", font::sans(13.0), c::SOFT);
    if resp.clicked() {
        ui.memory_mut(|m| m.toggle_popup(id));
    }
    egui::popup_below_widget(ui, id, &resp, egui::PopupCloseBehavior::CloseOnClick, menu);
}

/// Highlighted row (Restart to update), in the accent colour.
pub fn accent_item(ui: &mut Ui, label: &str) -> bool {
    row(ui, label, "", true, c::ACCENT)
}

/// Small dim heading that groups the rows under it.
pub fn heading(ui: &mut Ui, text: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(236.0, 22.0), Sense::hover());
    ui.painter().text(
        rect.left_center() + vec2(10.0, 1.0),
        Align2::LEFT_CENTER,
        text,
        font::sans(10.5),
        c::DIM,
    );
}

fn row(ui: &mut Ui, label: &str, keys: &str, enabled: bool, text: egui::Color32) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(236.0, 26.0), if enabled { Sense::click() } else { Sense::hover() });
    #[cfg(feature = "screenshot")]
    crate::debug::mark(ui.ctx(), label, rect);
    if enabled && resp.hovered() {
        ui.painter().rect_filled(rect, 3, c::INPUT);
    }
    let resp = if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    };
    let color = if enabled { text } else { c::DIM };
    let mut keys_w = 0.0;
    if !keys.is_empty() {
        let drawn = ui.painter().text(
            rect.right_center() - vec2(10.0, 0.0),
            Align2::RIGHT_CENTER,
            keys,
            font::sans(11.0),
            c::DIM,
        );
        keys_w = drawn.width() + 10.0;
    }
    let g = crate::ui::kit::elided(ui, label, font::sans(font::BODY), color, rect.width() - 20.0 - keys_w);
    let cut = g.elided;
    ui.painter()
        .galley(rect.left_center() + vec2(10.0, -g.size().y / 2.0), g, color);
    let resp = if cut { resp.on_hover_text(label) } else { resp };
    if resp.clicked() {
        ui.close_menu();
        return true;
    }
    false
}

fn top(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui)) {
    ui.menu_button(RichText::new(title).font(font::sans(font::BODY)).color(c::SOFT), |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        add(ui);
    });
}

pub fn sep(ui: &mut Ui) {
    ui.add_space(4.0);
    ui.separator();
    ui.add_space(4.0);
}

pub fn bar(ui: &mut Ui, state: &AppState, out: &mut Vec<Action>) {
    let tab = state.active_tab().map(|t| t.id);
    let has_undo = state.toasts.iter().any(|t| t.undo.is_some());
    egui::menu::bar(ui, |ui| {
        ui.spacing_mut().button_padding = vec2(7.0, 4.0);
        top(ui, "File", |ui| {
            if item(ui, "New request", &shortcut("N"), true) {
                out.push(Action::NewHttp);
            }
            if item(ui, "New WebSocket", "", true) {
                out.push(Action::NewWebSocket);
            }
            if item(ui, "New gRPC request…", "", true) {
                out.push(Action::NewGrpc);
            }
            if item(ui, "New test", "", true) {
                out.push(Action::NewTestSuite);
            }
            if item(ui, "New collection", "", true) {
                out.push(Action::NewCollection);
            }
            if item(ui, "New folder", "", true) {
                out.push(Action::NewFolder);
            }
            let reopen = crate::platform::shift_shortcut("T");
            if item(ui, "Reopen closed tab", &reopen, !state.closed_tabs.is_empty()) {
                out.push(Action::ReopenClosedTab);
            }
            sep(ui);
            if item(ui, "Import…", &shortcut("I"), true) {
                out.push(Action::OpenImport(Vec::new()));
            }
            if item(ui, "Choose workspace folder…", "", true) {
                out.push(Action::ChooseWorkspace);
            }
            let recent: Vec<_> = state
                .settings
                .recent_workspaces
                .iter()
                .filter(|p| **p != state.workspace.path)
                .cloned()
                .collect();
            ui.add_enabled_ui(!recent.is_empty() && !state.workspace.from_env, |ui| {
                ui.menu_button(
                    RichText::new("Open Recent").font(font::sans(font::BODY)).color(c::TEXT),
                    |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for path in recent {
                            let name = path
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_else(|| path.display().to_string());
                            let gone = !path.is_dir();
                            let label = if gone {
                                format!("{name} (moved or deleted)")
                            } else {
                                name
                            };
                            if item(ui, &label, "", !gone) {
                                out.push(Action::SwitchWorkspaceTo(path.clone()));
                            }
                        }
                    },
                );
            });
            if item(ui, "Reload workspace", "", true) {
                out.push(Action::ReloadWorkspace);
            }
            if item(ui, "Open from Git (clone)…", &shortcut("⇧O"), true) {
                out.push(Action::OpenFromGit);
            }
            if state.git.snapshot.is_some() {
                if item(ui, "Change remote URL…", "", true) {
                    out.push(Action::ChangeRemoteUrl);
                }
            } else if item(ui, "Connect Git repository…", "", true) {
                out.push(Action::OpenGitConnect);
            }
            sep(ui);
            if item(ui, "Save", &shortcut("S"), true) {
                out.push(Action::SaveNow);
            }
            sep(ui);
            if item(ui, crate::platform::settings_item(), &shortcut(","), true) {
                out.push(Action::OpenSettings(SettingsPage::Requests));
            }
            let (quit, quit_keys) = crate::platform::quit_item();
            if item(ui, quit, &quit_keys, true) {
                out.push(Action::Quit);
            }
        });
        top(ui, "Edit", |ui| {
            if item(ui, "Undo delete", &shortcut("Z"), has_undo) {
                out.push(Action::Undo);
            }
            sep(ui);
            // An example's tab isn't a request: nothing to duplicate, rename or send.
            let active = (state.active_tab().filter(|t| t.example.is_none())).map(|t| (t.collection, t.request_id));
            if item(ui, "Duplicate request", &shortcut("D"), active.is_some()) {
                if let Some((collection, id)) = active {
                    out.push(Action::Duplicate { collection, id });
                }
            }
            if item(ui, "Rename request…", "F2", active.is_some()) {
                if let Some((collection, id)) = active {
                    out.push(Action::AskRename(crate::state::RenameTarget::Request {
                        collection,
                        id,
                    }));
                }
            }
            if item(ui, "Copy as cURL", "", tab.is_some()) {
                if let Some(t) = tab {
                    out.push(Action::CopyAsCurl(t));
                }
            }
            if item(ui, "Find anything…", &shortcut("K"), true) {
                out.push(Action::OpenPalette);
            }
        });
        top(ui, "View", |ui| {
            for (label, section) in [
                ("Collections", Section::Collections),
                ("Tests", Section::Tests),
                ("History", Section::History),
                ("Environments", Section::Env),
                ("Git", Section::Git),
                ("Tools", Section::Tools),
            ] {
                if item(ui, label, "", true) {
                    out.push(Action::Section(section));
                }
            }
            sep(ui);
            if item(ui, "Command palette", &shortcut("K"), true) {
                out.push(Action::OpenPalette);
            }
            let below = state.settings.response_below;
            let label = if below {
                "Response on the right"
            } else {
                "Response below"
            };
            if item(ui, label, "", true) {
                out.push(Action::SetResponseBelow(!below));
            }
            if item(ui, "Appearance…", "", true) {
                out.push(Action::OpenSettings(SettingsPage::Appearance));
            }
        });
        top(ui, "Run", |ui| {
            let sending = state
                .active_tab()
                .is_some_and(|t| t.is_sending() || t.example.is_some());
            if item(ui, "Send", &shortcut("↵"), tab.is_some() && !sending) {
                if let Some(t) = tab {
                    out.push(Action::Send(t));
                }
            }
            if item(ui, "Cancel", "Esc", sending) {
                if let Some(t) = tab {
                    out.push(Action::Cancel(t));
                }
            }
            sep(ui);
            let suite = state.tests.selected.filter(|_| state.tests.running.is_none());
            if item(ui, "Run selected test", "", suite.is_some()) {
                if let Some(id) = suite {
                    out.push(Action::RunSuite(id));
                }
            }
            if item(ui, "Stop test run", "", state.tests.running.is_some()) {
                out.push(Action::StopTestRun);
            }
            sep(ui);
            if item(ui, "Switch environment", &shortcut("E"), true) {
                out.push(Action::CycleEnv);
            }
        });
        top(ui, "Help", |ui| {
            // 37.5a / 37.5: the update comes first while there is one.
            use funnel_domain::update::UpdateState;
            match &state.update.state {
                UpdateState::Downloading { .. } => {
                    let pct = state.update.state.percent().unwrap_or(0);
                    item(ui, &format!("Downloading update… {pct}%"), "", false);
                }
                UpdateState::Ready { version } if accent_item(ui, &format!("Restart to update to {version}")) => {
                    if crate::controller::update_jobs(state).is_empty() {
                        out.push(Action::RestartToUpdate);
                    } else {
                        out.push(Action::OpenSettings(SettingsPage::About));
                    }
                }
                _ => {}
            }
            if item(ui, "Check for updates…", "", !state.update.checking()) {
                out.push(Action::CheckForUpdates);
                out.push(Action::OpenSettings(SettingsPage::About));
            }
            sep(ui);
            if item(ui, "Keyboard shortcuts", "?", true) {
                out.push(Action::OpenShortcuts);
            }
            if item(ui, "Open data folder", "", true) {
                out.push(Action::OpenDataFolder);
            }
            if item(ui, "Documentation ↗", "", true) {
                out.push(Action::OpenUrl(crate::ui::views::about::DOCS.into()));
            }
            if item(ui, "Report an issue ↗", "", true) {
                out.push(Action::OpenUrl(crate::ui::views::about::ISSUES.into()));
            }
            sep(ui);
            if item(ui, "About Funnel", "", true) {
                out.push(Action::OpenSettings(SettingsPage::About));
            }
        });
    });
}
