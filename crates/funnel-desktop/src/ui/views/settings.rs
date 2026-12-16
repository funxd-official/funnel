//! Settings (screens 36–37). Changes save automatically.

use super::common::toggle_row;
use crate::actions::Action;
use crate::state::{AppState, SettingsPage};
use crate::ui::kit::{caption, mono, muted, segmented, setting_row, small_link, unit_input};
use crate::ui::theme::{c, font, shortcut};
use egui::{Frame, Margin, RichText, Ui};
use funnel_domain::Settings;

pub fn show(ui: &mut Ui, state: &mut AppState, out: &mut Vec<Action>) {
    let page = state.settings_page;
    let (subtitle, resettable) = match page {
        SettingsPage::Requests => (
            "Defaults for every request. A single request can override them in its Options tab.",
            true,
        ),
        SettingsPage::General => ("How Funnel behaves on this computer.", false),
        SettingsPage::Accounts => ("", false),
        SettingsPage::Appearance => ("Size of text and controls.", true),
        SettingsPage::DataPrivacy => ("What Funnel keeps, and for how long.", false),
        SettingsPage::Shortcuts => ("Everything in the menus is also in the command palette.", false),
        SettingsPage::About => ("", false),
    };
    if page == SettingsPage::About {
        super::about::header(ui, out);
    } else {
        Frame::new()
            .inner_margin(Margin {
                left: 28,
                right: 28,
                top: 20,
                bottom: 14,
            })
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        // Room for the button on the right: in a small window the text wraps.
                        ui.set_max_width(ui.available_width() - 140.0);
                        ui.spacing_mut().item_spacing.y = 4.0;
                        ui.label(RichText::new(page.title()).font(font::strong(18.0)).color(c::TEXT));
                        let subtitle = match page {
                            SettingsPage::Accounts => format!(
                                "Git providers Funnel can push and pull with. Tokens are stored in {}, never in \
                             your workspace.",
                                crate::platform::keychain_name()
                            ),
                            _ => subtitle.to_string(),
                        };
                        if !subtitle.is_empty() {
                            ui.label(RichText::new(subtitle).font(font::sans(12.5)).color(c::MUTED));
                        }
                    });
                    if page == SettingsPage::Accounts {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            super::accounts::header_button(ui, out);
                        });
                    }
                    if resettable {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Max), |ui| {
                            if small_link(ui, "Reset section", c::ACCENT).clicked() {
                                reset(&mut state.settings, page);
                                state.mark_settings_dirty();
                            }
                        });
                    }
                });
            });
    }
    crate::ui::kit::hline(ui);

    let before = state.settings.clone();
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        Frame::new().inner_margin(Margin::symmetric(28, 18)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            match page {
                SettingsPage::Requests => requests(ui, &mut state.settings),
                SettingsPage::General => {
                    workspace(ui, &state.workspace, out);
                    ui.add_space(18.0);
                    proto_folders(ui, &state.settings.proto_folders, out);
                    ui.add_space(18.0);
                    caption(ui, "Privacy");
                    ui.add_space(4.0);
                    general(ui, &mut state.settings);
                }
                SettingsPage::Accounts => super::accounts::page(ui, state, out),
                SettingsPage::Appearance => appearance(ui, &mut state.settings),
                SettingsPage::DataPrivacy => data(ui, state, out),
                SettingsPage::Shortcuts => shortcuts_list(ui),
                SettingsPage::About => super::about::page(ui, state, out),
            }
        });
    });
    if state.settings != before {
        state.mark_settings_dirty();
    }
}

fn number(ui: &mut Ui, value: &mut u32, unit: &str) {
    let mut text = value.to_string();
    if unit_input(ui, &mut text, unit, "").changed() {
        if let Ok(v) = text.trim().parse::<u32>() {
            *value = v.max(1);
        }
    }
}

fn two_columns(ui: &mut Ui, left: impl FnOnce(&mut Ui), right: impl FnOnce(&mut Ui)) {
    let w = (ui.available_width() - 36.0) / 2.0;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 36.0;
        ui.vertical(|ui| {
            ui.set_width(w);
            left(ui);
        });
        ui.vertical(|ui| {
            ui.set_width(w);
            right(ui);
        });
    });
}

/// The servers Auto found to take only gRPC-Web, each with Forget.
fn remembered_servers(ui: &mut Ui, hosts: &mut Vec<String>) {
    if hosts.is_empty() {
        return;
    }
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!("Remembered servers · {} (gRPC-Web)", hosts.len()))
                .font(font::sans(12.5))
                .color(c::TEXT),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if hosts.len() > 1 && small_link(ui, "Forget all", c::SOFT).clicked() {
                hosts.clear();
            }
        });
    });
    let mut forget = None;
    for (i, host) in hosts.iter().enumerate() {
        ui.horizontal(|ui| {
            mono(ui, host.clone(), c::SOFT);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if small_link(ui, "Forget", c::SOFT).clicked() {
                    forget = Some(i);
                }
            });
        });
    }
    if let Some(i) = forget {
        hosts.remove(i);
    }
    muted(
        ui,
        "Forget a server if its setup changed. Funnel checks it again on the next request.",
    );
}

fn requests(ui: &mut Ui, s: &mut Settings) {
    two_columns(
        ui,
        |ui| {
            caption(ui, "Network");
            ui.add_space(4.0);
            setting_row(ui, "Timeout", "Stop waiting after this long", |ui| {
                number(ui, &mut s.timeout_secs, "s")
            });
            toggle_row(
                ui,
                "Follow redirects",
                "Up to 5 redirects for HTTP requests",
                &mut s.follow_redirects,
            );
            toggle_row(
                ui,
                "Verify TLS certificates",
                "REST only. Turn off only for self-signed local servers",
                &mut s.verify_tls,
            );
            ui.add_space(18.0);
            caption(ui, "WebSocket");
            ui.add_space(4.0);
            setting_row(ui, "Keep messages", "Older messages are dropped from the log", |ui| {
                // A count past what the field holds shows as its most, and
                // stays as saved until it is typed over (`as u32` made it 0).
                let shown = u32::try_from(s.ws_keep_messages).unwrap_or(u32::MAX);
                let mut v = shown;
                number(ui, &mut v, "msgs");
                if v != shown {
                    s.ws_keep_messages = v as usize;
                }
            });
        },
        |ui| {
            caption(ui, "gRPC");
            ui.add_space(4.0);
            setting_row(ui, "Max message size", "Larger responses are rejected", |ui| {
                number(ui, &mut s.grpc_max_message_mb, "MB")
            });
            setting_row(ui, "Transport", "Auto tries gRPC, then gRPC-Web", |ui| {
                use funnel_domain::request::GrpcTransportKind::{Auto, Grpc, GrpcWeb};
                let options = [Auto, Grpc, GrpcWeb].map(|kind| (kind, kind.label()));
                segmented(ui, &mut s.grpc_transport, &options);
            });
            remembered_servers(ui, &mut s.grpc_web_hosts);
            ui.add_space(18.0);
            caption(ui, "Editor");
            ui.add_space(4.0);
            toggle_row(
                ui,
                "Check against schema before sending",
                "Field names and types must match the proto",
                &mut s.schema_check,
            );
            toggle_row(
                ui,
                "Format JSON on paste",
                "Pretty-prints pasted JSON",
                &mut s.format_json_on_paste,
            );
            toggle_row(
                ui,
                "Confirm before sending to Production",
                "POST, PUT and DELETE ask first",
                &mut s.confirm_production,
            );
            toggle_row(
                ui,
                "Open requests in a preview tab",
                "One click shows it in a tab the next click replaces; double-click keeps it",
                &mut s.preview_tabs,
            );
        },
    );
    ui.add_space(20.0);
    muted(ui, "Changes save automatically.");
}

/// Where collections and tests are stored. Pointing this at a Git
/// repository is how a team shares them.
fn workspace(ui: &mut Ui, ws: &crate::state::WorkspaceInfo, out: &mut Vec<Action>) {
    caption(ui, "Workspace");
    ui.add_space(4.0);
    let desc = match (&ws.git, ws.is_default) {
        (Some((_, branch)), _) => format!("Git repository · branch {branch}"),
        (None, true) => "Default folder on this computer".to_string(),
        (None, false) => "Not a Git repository".to_string(),
    };
    setting_row(ui, "Workspace folder", &desc, |ui| {
        ui.spacing_mut().item_spacing.x = 14.0;
        if ws.from_env {
            ui.label(
                RichText::new("Set by FUNNEL_WORKSPACE")
                    .font(font::sans(12.0))
                    .color(c::MUTED),
            );
        } else {
            if crate::ui::kit::secondary_button(ui, "Choose folder…").clicked() {
                out.push(Action::ChooseWorkspace);
            }
            if !ws.is_default && small_link(ui, "Use default", c::MUTED).clicked() {
                out.push(Action::SwitchWorkspaceTo(ws.default_path.clone()));
            }
        }
    });
    let path = ws.path.display().to_string();
    let g = crate::ui::kit::elided(ui, &path, font::mono(12.0), c::SOFT, ui.available_width() - 200.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 16.0;
        let (rect, resp) = ui.allocate_exact_size(g.size(), egui::Sense::hover());
        ui.painter().galley(rect.min, g, c::SOFT);
        resp.on_hover_text(&path);
        let open = if crate::platform::is_windows() {
            crate::platform::open_folder_label()
        } else {
            "Open"
        };
        if small_link(ui, open, c::ACCENT).clicked() {
            out.push(Action::OpenWorkspaceFolder);
        }
        if small_link(ui, "Reload", c::ACCENT)
            .on_hover_text("Read collections and tests again, e.g. after git pull")
            .clicked()
        {
            out.push(Action::ReloadWorkspace);
        }
    });
    ui.add_space(6.0);
    muted(
        ui,
        "Collections, tests and imported protos are saved here as YAML — put it in a Git repo to share them. Environments, secrets, history and test reports stay on this computer.",
    );
}

/// Folders imported .proto files are looked for in, besides the file's
/// own folder and the ones above it.
fn proto_folders(ui: &mut Ui, folders: &[std::path::PathBuf], out: &mut Vec<Action>) {
    caption(ui, "Proto imports");
    ui.add_space(4.0);
    setting_row(
        ui,
        "Also look for imports in",
        "Funnel finds imports next to a .proto and in the folders above it; add a folder for the rest",
        |ui| {
            if crate::ui::kit::secondary_button(ui, "Add folder…").clicked() {
                out.push(Action::ChooseProtoFolder);
            }
        },
    );
    for dir in folders {
        let path = dir.display().to_string();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;
            let g = crate::ui::kit::elided(ui, &path, font::mono(12.0), c::SOFT, ui.available_width() - 120.0);
            let (rect, resp) = ui.allocate_exact_size(g.size(), egui::Sense::hover());
            ui.painter().galley(rect.min, g, c::SOFT);
            resp.on_hover_text(&path);
            if small_link(ui, "Remove", c::MUTED).clicked() {
                out.push(Action::RemoveProtoFolder(dir.clone()));
            }
        });
    }
    if folders.is_empty() {
        muted(ui, "None yet. Kept on this computer only.");
    }
}

fn general(ui: &mut Ui, s: &mut Settings) {
    toggle_row(
        ui,
        "Reopen tabs from last time",
        "Tabs open when Funnel closed come back when it starts",
        &mut s.reopen_tabs,
    );
    toggle_row(
        ui,
        "Mask secrets on screen",
        "Secret variables show as ••••••3f1a",
        &mut s.mask_secrets,
    );
    ui.add_space(6.0);
    if crate::platform::is_mac() {
        muted(ui, "On macOS the menu bar lives inside the window in this version.");
    }
}

fn appearance(ui: &mut Ui, s: &mut Settings) {
    setting_row(ui, "Interface size", "Scales text and controls", |ui| {
        let mut pct = (s.ui_scale * 100.0).round() as u32;
        if segmented(
            ui,
            &mut pct,
            &[(90, "90%"), (100, "100%"), (110, "110%"), (125, "125%")],
        ) {
            s.ui_scale = pct as f32 / 100.0;
        }
    });
    setting_row(
        ui,
        "Response",
        "Next to the request, or under it for a narrow window",
        |ui| {
            segmented(ui, &mut s.response_below, &[(false, "Right"), (true, "Below")]);
        },
    );
    setting_row(
        ui,
        "Theme",
        "Funnel uses one dark theme designed for long sessions",
        |ui| {
            ui.label(RichText::new("Dark").font(font::sans(12.5)).color(c::SOFT));
        },
    );
}

fn data(ui: &mut Ui, state: &mut AppState, out: &mut Vec<Action>) {
    setting_row(ui, "Keep history for", "Older entries are removed on start", |ui| {
        number(ui, &mut state.settings.history_days, "days");
        state.settings.history_days = state
            .settings
            .history_days
            .min(funnel_domain::settings::MAX_HISTORY_DAYS);
    });
    setting_row(
        ui,
        "History",
        &format!(
            "{} stored",
            crate::ui::kit::plural(state.history.entries.len(), "request")
        ),
        |ui| {
            if small_link(ui, "Clear history", c::ERR).clicked() {
                out.push(Action::ClearHistory);
            }
        },
    );
    setting_row(
        ui,
        "Data folder",
        "Collections (YAML), environments and history",
        |ui| {
            if small_link(ui, crate::platform::open_folder_label(), c::ACCENT).clicked() {
                out.push(Action::OpenDataFolder);
            }
        },
    );
    ui.add_space(8.0);
    muted(
        ui,
        format!(
            "Secret variable values live in {} and are never written to collection files.",
            crate::platform::secret_store()
        ),
    );
}

pub fn shortcut_rows() -> Vec<(String, &'static str)> {
    vec![
        (shortcut("↵"), "Send request / message"),
        ("Esc".into(), "Cancel request, close dialog"),
        (shortcut("K"), "Command palette"),
        (shortcut("P"), "Search the sidebar"),
        (shortcut("E"), "Switch environment"),
        (shortcut("N"), "New HTTP request"),
        (shortcut("I"), "Import"),
        (shortcut("S"), "Save now"),
        (shortcut("W"), "Close tab"),
        (shortcut("scroll"), "Load test Terminal: text size"),
        (crate::platform::shift_shortcut("T"), "Reopen closed tab"),
        (shortcut("D"), "Duplicate selected request"),
        ("F2".into(), "Rename selected request"),
        (crate::ui::theme::delete_key().into(), "Delete selected request"),
        (shortcut("Z"), "Undo delete"),
        (shortcut("↵"), "Tools: compare, or back to editing"),
        ("F7".into(), "Tools: next difference (Shift: previous)"),
        ("F6".into(), "Tools: swap"),
        (crate::platform::shift_shortcut("F"), "Tools: format both sides"),
        (crate::platform::shift_shortcut("R"), "Tools: copy the result"),
        (shortcut(","), "Settings"),
        ("?".into(), "Show shortcuts"),
    ]
}

fn shortcuts_list(ui: &mut Ui) {
    egui::Grid::new("shortcuts")
        .num_columns(2)
        .spacing([40.0, 10.0])
        .show(ui, |ui| {
            for (keys, label) in shortcut_rows() {
                mono(ui, keys, c::ACCENT);
                ui.label(RichText::new(label).font(font::sans(12.5)).color(c::TEXT));
                ui.end_row();
            }
        });
}

fn reset(s: &mut Settings, page: SettingsPage) {
    let d = Settings::default();
    match page {
        SettingsPage::Requests => {
            s.timeout_secs = d.timeout_secs;
            s.follow_redirects = d.follow_redirects;
            s.verify_tls = d.verify_tls;
            s.grpc_max_message_mb = d.grpc_max_message_mb;
            s.grpc_transport = d.grpc_transport;
            s.ws_keep_messages = d.ws_keep_messages;
            s.schema_check = d.schema_check;
            s.format_json_on_paste = d.format_json_on_paste;
            s.confirm_production = d.confirm_production;
            s.preview_tabs = d.preview_tabs;
        }
        SettingsPage::Appearance => {
            s.ui_scale = d.ui_scale;
            s.terminal_font = d.terminal_font;
            s.response_below = d.response_below;
        }
        _ => {}
    }
}
