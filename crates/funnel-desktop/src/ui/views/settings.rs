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
        SettingsPage::Appearance => ("Size of text and controls.", true),
        SettingsPage::DataPrivacy => ("What Funnel keeps, and for how long.", false),
        SettingsPage::Shortcuts => ("Everything in the menus is also in the command palette.", false),
        SettingsPage::About => ("", false),
    };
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
                    ui.spacing_mut().item_spacing.y = 4.0;
                    ui.label(RichText::new(page.title()).font(font::strong(18.0)).color(c::TEXT));
                    if !subtitle.is_empty() {
                        ui.label(RichText::new(subtitle).font(font::sans(12.5)).color(c::MUTED));
                    }
                });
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
    crate::ui::kit::hline(ui);

    let before = state.settings.clone();
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        Frame::new().inner_margin(Margin::symmetric(28, 18)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            match page {
                SettingsPage::Requests => requests(ui, &mut state.settings),
                SettingsPage::General => general(ui, &mut state.settings),
                SettingsPage::Appearance => appearance(ui, &mut state.settings),
                SettingsPage::DataPrivacy => data(ui, state, out),
                SettingsPage::Shortcuts => shortcuts_list(ui),
                SettingsPage::About => about(ui, state, out),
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
                "Turn off only for self-signed local servers",
                &mut s.verify_tls,
            );
            toggle_row(
                ui,
                "Send cookies",
                "Reuse cookies from earlier responses",
                &mut s.send_cookies,
            );
            ui.add_space(18.0);
            caption(ui, "WebSocket");
            ui.add_space(4.0);
            setting_row(ui, "Keep messages", "Older messages are dropped from the log", |ui| {
                let mut v = s.ws_keep_messages as u32;
                number(ui, &mut v, "msgs");
                s.ws_keep_messages = v as usize;
            });
        },
        |ui| {
            caption(ui, "gRPC");
            ui.add_space(4.0);
            setting_row(ui, "Max message size", "Larger responses are rejected", |ui| {
                number(ui, &mut s.grpc_max_message_mb, "MB")
            });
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
        },
    );
    ui.add_space(20.0);
    muted(ui, "Changes save automatically.");
}

fn general(ui: &mut Ui, s: &mut Settings) {
    toggle_row(
        ui,
        "Mask secrets on screen",
        "Secret variables show as ••••••3f1a",
        &mut s.mask_secrets,
    );
    ui.add_space(6.0);
    muted(ui, "On macOS the menu bar lives inside the window in this version.");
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
        "Theme",
        "Funnel uses one dark theme designed for long sessions",
        |ui| {
            ui.label(RichText::new("Dark").font(font::sans(12.5)).color(c::SOFT));
        },
    );
}

fn data(ui: &mut Ui, state: &mut AppState, out: &mut Vec<Action>) {
    setting_row(ui, "Keep history for", "Older entries are removed on start", |ui| {
        number(ui, &mut state.settings.history_days, "days")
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
            if small_link(ui, "Open folder", c::ACCENT).clicked() {
                out.push(Action::OpenDataFolder);
            }
        },
    );
    ui.add_space(8.0);
    muted(
        ui,
        "Secret variable values live in the OS keychain and are never written to collection files.",
    );
}

pub fn shortcut_rows() -> Vec<(String, &'static str)> {
    vec![
        (shortcut("↵"), "Send request / message"),
        ("Esc".into(), "Cancel request, close dialog"),
        (shortcut("K"), "Command palette"),
        (shortcut("E"), "Switch environment"),
        (shortcut("N"), "New HTTP request"),
        (shortcut("I"), "Import"),
        (shortcut("S"), "Save now"),
        (shortcut("W"), "Close tab"),
        (shortcut("D"), "Duplicate selected request"),
        ("F2".into(), "Rename selected request"),
        (crate::ui::theme::delete_key().into(), "Delete selected request"),
        (shortcut("Z"), "Undo delete"),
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

fn about(ui: &mut Ui, state: &AppState, out: &mut Vec<Action>) {
    ui.label(RichText::new("Funnel").font(font::strong(22.0)).color(c::TEXT));
    ui.label(
        RichText::new(format!("Version {}", env!("CARGO_PKG_VERSION")))
            .font(font::mono(12.0))
            .color(c::MUTED),
    );
    ui.add_space(10.0);
    ui.label(
        RichText::new("Desktop API client for gRPC, REST and WebSocket.")
            .font(font::sans(12.5))
            .color(c::SOFT),
    );
    ui.label(
        RichText::new("Made by Imam Hidayat · funnel.app")
            .font(font::sans(12.5))
            .color(c::SOFT),
    );
    ui.add_space(10.0);
    muted(ui, format!("Signed in as {}", state.user_host));
    ui.add_space(10.0);
    if small_link(ui, "Open data folder", c::ACCENT).clicked() {
        out.push(Action::OpenDataFolder);
    }
    ui.add_space(10.0);
    muted(ui, "Fonts: IBM Plex Sans and JetBrains Mono (SIL Open Font License).");
}

fn reset(s: &mut Settings, page: SettingsPage) {
    let d = Settings::default();
    match page {
        SettingsPage::Requests => {
            s.timeout_secs = d.timeout_secs;
            s.follow_redirects = d.follow_redirects;
            s.verify_tls = d.verify_tls;
            s.send_cookies = d.send_cookies;
            s.grpc_max_message_mb = d.grpc_max_message_mb;
            s.ws_keep_messages = d.ws_keep_messages;
            s.schema_check = d.schema_check;
            s.format_json_on_paste = d.format_json_on_paste;
            s.confirm_production = d.confirm_production;
        }
        SettingsPage::Appearance => s.ui_scale = d.ui_scale,
        _ => {}
    }
}
