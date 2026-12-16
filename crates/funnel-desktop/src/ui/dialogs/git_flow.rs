//! Git dialogs: sign in (21.1–21.4), sign out / remove an account (21.6,
//! 21.8), fill environment values (21.11), sign in to push (22.2), discard
//! (22.4), new branch (24.1) and switching with changes (25).

use super::{footer, modal};
use crate::actions::Action;
use crate::state::{
    AfterSignIn, FillEnvDialog, GitState, NewBranchDialog, ServerStatus, SignInDialog, SignInStage, SwitchDialog,
};
use crate::ui::kit::{
    banner, checkbox, danger_button, elided, field_label, hline, input, link, muted, plural, primary_button_enabled,
    secondary_button, segmented, small_link, BannerKind,
};
use crate::ui::theme::{c, font, stroke, tint};
use crate::ui::views::accounts::{avatar, status_chip};
use crate::ui::views::common::elided_text;
use egui::{pos2, vec2, Align2, Frame, Margin, RichText, Sense, StrokeKind, Ui};
use funnel_application::services::git::{Change, SwitchMode};
use funnel_domain::accounts::{Account, AccountStatus, Provider, SignInMethod};
use funnel_domain::changes::{ItemKey, LineKind};
use funnel_domain::EnvironmentSet;

/// The dialog body, with the usual side padding.
fn body(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    hline(ui);
    Frame::new()
        .inner_margin(Margin {
            left: 20,
            right: 20,
            top: 14,
            bottom: 16,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            add(ui);
        });
}

fn wrapped(ui: &mut Ui, text: impl Into<String>, size: f32, color: egui::Color32) {
    ui.add(egui::Label::new(RichText::new(text).font(font::sans(size)).color(color)).wrap());
}

/// `✕` / `✓` line of "What happens".
fn outcome(ui: &mut Ui, good: bool, text: &str) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        let (mark, color) = if good { ("✓", c::OK) } else { ("✕", c::ERR) };
        ui.label(RichText::new(mark).font(font::sans(12.5)).color(color));
        wrapped(ui, text, 12.5, c::TEXT);
    });
}

/// A choice drawn as a bordered card with a radio (or check) mark.
fn option_card(
    ui: &mut Ui,
    selected: bool,
    enabled: bool,
    title: &str,
    title_color: egui::Color32,
    tag: Option<&str>,
    desc: &str,
) -> bool {
    let w = ui.available_width();
    let desc_g = ui.painter().layout(desc.into(), font::sans(11.5), c::MUTED, w - 54.0);
    let h = 38.0 + desc_g.size().y;
    let (rect, resp) = ui.allocate_exact_size(vec2(w, h), if enabled { Sense::click() } else { Sense::hover() });
    let (fill, border) = if selected {
        (tint(c::ACCENT, 16), c::ACCENT)
    } else if resp.hovered() && enabled {
        (c::INPUT, c::LINE_STRONG)
    } else {
        (c::PANEL, c::LINE)
    };
    ui.painter()
        .rect(rect, 5, fill, stroke(1.0, border), StrokeKind::Inside);
    let dot = pos2(rect.left() + 20.0, rect.top() + 18.0);
    ui.painter()
        .circle_stroke(dot, 6.5, stroke(1.2, if selected { c::ACCENT } else { c::MUTED }));
    if selected {
        ui.painter().circle_filled(dot, 3.5, c::ACCENT);
    }
    let alpha = if enabled { 1.0 } else { 0.5 };
    let title_w = w - 52.0 - if tag.is_some() { 110.0 } else { 0.0 };
    let t = elided(
        ui,
        title,
        font::strong(12.5),
        title_color.gamma_multiply(alpha),
        title_w,
    );
    let tw = t.size().x;
    ui.painter()
        .galley(pos2(rect.left() + 38.0, rect.top() + 10.0), t, c::TEXT);
    if let Some(tag) = tag {
        let g = ui.painter().layout_no_wrap(tag.into(), font::mono_strong(9.0), c::OK);
        let r = egui::Rect::from_min_size(
            pos2(rect.left() + 38.0 + tw + 8.0, rect.top() + 10.0),
            g.size() + vec2(10.0, 4.0),
        );
        ui.painter().rect_filled(r, 3, tint(c::OK, 30));
        ui.painter().galley(r.center() - g.size() / 2.0, g, c::OK);
    }
    ui.painter().galley(
        pos2(rect.left() + 38.0, rect.top() + 28.0),
        desc_g,
        c::MUTED.gamma_multiply(alpha),
    );
    enabled && resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

fn text_field(ui: &mut Ui, text: &mut String, width: f32, hint: &str, password: bool) -> egui::Response {
    ui.add(
        egui::TextEdit::singleline(text)
            .font(font::mono(font::BODY))
            .desired_width(width)
            .password(password)
            .margin(Margin::symmetric(10, 6))
            .hint_text(RichText::new(hint).color(c::DIM)),
    )
}

/// [`footer`] whose two sides can both add actions.
fn foot(
    ui: &mut Ui,
    out: &mut Vec<Action>,
    left: impl FnOnce(&mut Ui, &mut Vec<Action>),
    right: impl FnOnce(&mut Ui, &mut Vec<Action>),
) {
    let cell = std::cell::RefCell::new(out);
    footer(
        ui,
        |ui| left(ui, &mut cell.borrow_mut()),
        |ui| right(ui, &mut cell.borrow_mut()),
    );
}

// ------------------------------------------------------------------ sign in

pub fn sign_in(ctx: &egui::Context, d: &mut SignInDialog, out: &mut Vec<Action>) -> bool {
    let host = funnel_domain::accounts::host_of(&d.server_url());
    match d.stage.clone() {
        SignInStage::Choose | SignInStage::Checking => choose(ctx, d, &host, out),
        SignInStage::Waiting { code, until } => {
            let close = modal(
                ctx,
                "sign_in",
                560.0,
                "Continue in your browser",
                Some(&format!(
                    "Approve Funnel on {host}. This window updates by itself when you are done."
                )),
                |ui| {
                    body(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 10.0;
                        step(ui, None, "Browser opened", |ui| {
                            let uri = code
                                .verification_uri
                                .split("://")
                                .nth(1)
                                .unwrap_or(&code.verification_uri);
                            ui.label(RichText::new(uri).font(font::mono(12.0)).color(c::SOFT));
                        });
                        step(ui, Some(2), "Enter this code on the page", |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 10.0;
                                Frame::new()
                                    .fill(c::CHROME)
                                    .stroke(stroke(1.0, c::LINE))
                                    .corner_radius(5)
                                    .inner_margin(Margin::symmetric(16, 8))
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new(&code.user_code)
                                                .font(font::mono_strong(26.0))
                                                .color(c::TEXT),
                                        );
                                    });
                                if secondary_button(ui, "Copy code").clicked() {
                                    out.push(Action::Copy(code.user_code.clone()));
                                }
                            });
                            ui.label(
                                RichText::new("The code is already copied to your clipboard.")
                                    .font(font::sans(11.0))
                                    .color(c::DIM),
                            );
                        });
                        step(ui, Some(3), "Click “Authorize Funnel”", |_| {});
                        Frame::new()
                            .fill(c::MAIN)
                            .stroke(stroke(1.0, c::LINE))
                            .corner_radius(4)
                            .inner_margin(Margin::symmetric(12, 10))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.add(egui::Spinner::new().size(14.0).color(c::MUTED));
                                    ui.label(
                                        RichText::new("Waiting for approval…")
                                            .font(font::sans(12.5))
                                            .color(c::TEXT),
                                    );
                                    let left = until.saturating_duration_since(std::time::Instant::now()).as_secs();
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        ui.label(
                                            RichText::new(format!("code expires in {}:{:02}", left / 60, left % 60))
                                                .font(font::mono(11.5))
                                                .color(c::MUTED),
                                        );
                                    });
                                });
                            });
                        ctx.request_repaint_after(std::time::Duration::from_millis(500));
                    });
                    foot(
                        ui,
                        out,
                        |ui, out| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            muted(ui, "Browser didn't open?");
                            if small_link(ui, "Open again ↗", c::ACCENT).clicked() {
                                out.push(Action::OpenUrl(code.verification_uri.clone()));
                            }
                        },
                        |ui, out| {
                            if secondary_button(ui, "Cancel").clicked() {
                                out.push(Action::CloseDialog);
                            }
                        },
                    );
                },
            );
            close
        }
        SignInStage::Done(account) => done(ctx, d, &account, out),
        SignInStage::Failed(label, sentence) => {
            let provider = d.provider.name();
            modal(
                ctx,
                "sign_in",
                560.0,
                "Sign in didn't finish",
                Some("Nothing was changed. Your files and other accounts are not affected."),
                |ui| {
                    body(ui, |ui| {
                        banner(ui, BannerKind::Error, &label, &sentence, None, None, false);
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new("Other reasons this can happen")
                                .font(font::sans(11.5))
                                .color(c::MUTED),
                        );
                        for (title, text) in [
                            ("Access denied", format!("“Cancel” was clicked on the {provider} page.")),
                            (
                                "Can't reach server",
                                "check the URL or your VPN for self-hosted servers.".into(),
                            ),
                            ("Browser blocked", "use a personal access token instead.".into()),
                        ] {
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing.x = 0.0;
                                ui.label(RichText::new(title).font(font::strong(12.0)).color(c::TEXT));
                                ui.label(
                                    RichText::new(format!(" · {text}"))
                                        .font(font::sans(12.0))
                                        .color(c::SOFT),
                                );
                            });
                        }
                    });
                    foot(
                        ui,
                        out,
                        |ui, out| {
                            if small_link(ui, "Use a token instead", c::ACCENT).clicked() {
                                out.push(Action::SignInAgain { token: true });
                            }
                        },
                        |ui, out| {
                            if primary_button_enabled(ui, "Try again", true).clicked() {
                                out.push(Action::SignInAgain { token: false });
                            }
                            if secondary_button(ui, "Cancel").clicked() {
                                out.push(Action::CloseDialog);
                            }
                        },
                    );
                },
            )
        }
    }
}

/// Server URL with its live check: `✓ Bitbucket Data Center 8.19`.
fn server_url_row(ui: &mut Ui, d: &mut SignInDialog, dc: bool, out: &mut Vec<Action>) {
    ui.horizontal(|ui| {
        let status_w = 210.0;
        let w = ui.available_width() - status_w - ui.spacing().item_spacing.x;
        let hint = if dc {
            "https://bitbucket.company.id"
        } else {
            "https://git.company.id"
        };
        if input(ui, &mut d.server, w, true, hint).changed() {
            d.server_edited = Some(std::time::Instant::now());
            d.server_status = ServerStatus::Unknown;
        }
        let (text, color) = match &d.server_status {
            ServerStatus::Unknown => (String::new(), c::DIM),
            ServerStatus::Checking => ("Checking…".to_string(), c::MUTED),
            ServerStatus::Ok(what) => (format!("✓ {what}"), c::OK),
            ServerStatus::Failed(why) => (why.clone(), c::ERR),
        };
        let g = elided(ui, &text, font::sans(11.5), color, status_w);
        let cut = g.elided;
        let resp = ui.label(g);
        if cut {
            resp.on_hover_text(text);
        }
    });
    // Check once typing pauses.
    if let Some(at) = d.server_edited {
        let quiet = at.elapsed() > std::time::Duration::from_millis(600);
        if quiet && !d.server.trim().is_empty() {
            d.server_edited = None;
            d.server_status = ServerStatus::Checking;
            out.push(Action::CheckSignInServer);
        } else {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
        }
    }
}

/// Numbered step of 21.2 (`None`: done, a check mark).
fn step(ui: &mut Ui, n: Option<u8>, title: &str, add: impl FnOnce(&mut Ui)) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        let (r, _) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::hover());
        match n {
            None => {
                ui.painter().circle_filled(r.center(), 10.0, tint(c::OK, 40));
                ui.painter()
                    .text(r.center(), Align2::CENTER_CENTER, "✓", font::sans(11.0), c::OK);
            }
            Some(2) => {
                ui.painter().circle_filled(r.center(), 10.0, c::ACCENT);
                ui.painter()
                    .text(r.center(), Align2::CENTER_CENTER, "2", font::strong(11.0), c::MAIN);
            }
            Some(k) => {
                ui.painter().circle_filled(r.center(), 10.0, c::INPUT);
                ui.painter().text(
                    r.center(),
                    Align2::CENTER_CENTER,
                    k.to_string(),
                    font::strong(11.0),
                    c::MUTED,
                );
            }
        }
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.label(RichText::new(title).font(font::strong(12.5)).color(c::TEXT));
            add(ui);
        });
    });
}

fn choose(ctx: &egui::Context, d: &mut SignInDialog, host: &str, out: &mut Vec<Action>) -> bool {
    let checking = d.stage == SignInStage::Checking;
    let title = format!("Sign in to {}", d.provider.name());
    modal(
        ctx,
        "sign_in",
        560.0,
        &title,
        Some("Funnel needs access to push and pull your collection. You can sign out at any time in Settings › Accounts."),
        |ui| {
            body(ui, |ui| {
                field_label(ui, "Provider");
                let mut provider = d.provider;
                ui.add_enabled_ui(!checking, |ui| {
                    if segmented(
                        ui,
                        &mut provider,
                        &[
                            (Provider::GitHub, "GitHub"),
                            (Provider::GitLab, "GitLab"),
                            (Provider::Bitbucket, "Bitbucket"),
                        ],
                    ) {
                        d.provider = provider;
                        d.method = if d.browser_ok() { SignInMethod::Browser } else { SignInMethod::Token };
                    }
                });
                ui.add_space(6.0);
                field_label(ui, "Server");
                let dc = d.provider == Provider::Bitbucket;
                let mut hosted = d.self_hosted;
                let cloud = d.provider.cloud_host();
                let cloud_label = if dc { "bitbucket.org (Cloud)".to_string() } else { cloud.to_string() };
                let hosted_label = if dc { "Bitbucket Server / Data Center" } else { "Self-hosted" };
                if segmented(ui, &mut hosted, &[(false, cloud_label.as_str()), (true, hosted_label)]) {
                    d.self_hosted = hosted;
                    d.method = if d.browser_ok() { SignInMethod::Browser } else { SignInMethod::Token };
                }
                if d.self_hosted {
                    ui.add_space(4.0);
                    field_label(ui, "Server URL");
                    server_url_row(ui, d, dc, out);
                    let hint = if dc {
                        "The address you open in the browser, without /projects/… Funnel checks it as you type."
                    } else {
                        "The address you open in the browser. Funnel checks it as you type."
                    };
                    ui.label(RichText::new(hint).font(font::sans(11.0)).color(c::DIM));
                } else {
                    ui.label(
                        RichText::new(format!(
                            "Using {} on your company server? Choose {hosted_label} and enter its URL.",
                            d.provider.name()
                        ))
                        .font(font::sans(11.0))
                        .color(c::DIM),
                    );
                }
                ui.add_space(6.0);
                field_label(ui, "How to sign in");
                let data_center = dc && d.self_hosted;
                let browser_ok = d.browser_ok();
                let browser_desc = if browser_ok {
                    format!("Opens {host}. You approve Funnel there, so your password is never typed into Funnel.")
                } else if data_center {
                    "Works when your admin has set up Funnel as an OAuth app on this server. Ask your admin.".to_string()
                } else if d.self_hosted {
                    "Self-hosted servers need their own OAuth app, so use a token for now.".to_string()
                } else {
                    format!(
                        "Not set up in this build yet: it needs Funnel's OAuth app for {host}. A token works the \
                         same for push and pull."
                    )
                };
                let (token_title, token_desc) = if data_center {
                    (
                        "HTTP access token",
                        "Create one in Bitbucket › Manage account › HTTP access tokens. Permissions: Repository write."
                            .to_string(),
                    )
                } else {
                    (
                        "Personal access token",
                        format!(
                            "Paste a token you created on {} (on Bitbucket this is called an API token). Use this \
                             when the browser is blocked. Required scopes: {}.",
                            d.provider.name(),
                            d.provider.token_scopes()
                        ),
                    )
                };
                let token_card = |ui: &mut Ui, d: &mut SignInDialog, out: &mut Vec<Action>| {
                    let tag = (data_center || !browser_ok).then_some("RECOMMENDED");
                    if option_card(ui, d.method == SignInMethod::Token, !checking, token_title, c::TEXT, tag, &token_desc) {
                        d.method = SignInMethod::Token;
                    }
                    if d.method == SignInMethod::Token {
                        ui.horizontal(|ui| {
                            ui.add_space(24.0);
                            let w = ui.available_width() - 150.0;
                            let hint = match (d.provider, data_center) {
                                (Provider::GitHub, _) => "ghp_…",
                                (Provider::GitLab, _) => "glpat-…",
                                (Provider::Bitbucket, true) => "Paste token…",
                                (Provider::Bitbucket, false) => "email:token or access token",
                            };
                            let resp = text_field(ui, &mut d.token, w, hint, true);
                            if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                                out.push(Action::StartSignIn);
                            }
                            let page = if data_center {
                                format!("{}/plugins/servlet/access-tokens/manage", d.server_url())
                            } else {
                                d.provider.token_page(&d.server_url())
                            };
                            let label = if data_center { "Create token ↗" } else { "Create one ↗" };
                            if secondary_button(ui, label).clicked() {
                                out.push(Action::OpenUrl(page));
                            }
                        });
                    }
                };
                let browser_card = |ui: &mut Ui, d: &mut SignInDialog| {
                    let tag = browser_ok.then_some("RECOMMENDED");
                    let enabled = browser_ok && !checking;
                    if option_card(ui, d.method == SignInMethod::Browser, enabled, "Sign in with browser", c::TEXT, tag, &browser_desc) {
                        d.method = SignInMethod::Browser;
                    }
                };
                // The recommended way goes first.
                if browser_ok {
                    browser_card(ui, d);
                    token_card(ui, d, out);
                } else {
                    token_card(ui, d, out);
                    browser_card(ui, d);
                }
                ui.add_space(4.0);
                if data_center {
                    Frame::new()
                        .fill(c::MAIN)
                        .stroke(stroke(1.0, c::LINE))
                        .corner_radius(4)
                        .inner_margin(Margin::symmetric(12, 10))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal_top(|ui| {
                                ui.label(
                                    RichText::new("Company certificate or VPN?").font(font::sans(11.5)).color(c::MUTED),
                                );
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(format!(
                                            "Funnel trusts the certificates installed on this computer ({}). \
                                             Connect to your VPN first if the server is internal.",
                                            crate::platform::keychain_name()
                                        ))
                                        .font(font::sans(11.5))
                                        .color(c::SOFT),
                                    )
                                    .wrap(),
                                );
                            });
                        });
                } else {
                    Frame::new()
                        .fill(c::MAIN)
                        .stroke(stroke(1.0, c::LINE))
                        .corner_radius(4)
                        .inner_margin(Margin::symmetric(12, 10))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.spacing_mut().item_spacing.y = 4.0;
                            ui.label(RichText::new("Funnel will ask for").font(font::sans(11.5)).color(c::MUTED));
                            for line in ["✓ Read and write your repositories", "✓ Read your username and avatar"] {
                                ui.label(RichText::new(line).font(font::sans(12.0)).color(c::TEXT));
                            }
                        });
                }
            });
            foot(
                ui,
                out,
                |ui, _| {
                    muted(ui, format!("Token is stored in {}.", crate::platform::keychain_name()));
                },
                |ui, out| {
                    let label = match (checking, d.method) {
                        (true, SignInMethod::Token) => "Checking…",
                        (true, SignInMethod::Browser) => "Opening…",
                        (false, SignInMethod::Browser) => "Continue in browser ↗",
                        (false, SignInMethod::Token) => "Sign in",
                    };
                    let server_bad = d.self_hosted
                        && (d.server.trim().is_empty() || matches!(d.server_status, ServerStatus::Failed(_)));
                    let ready = !checking
                        && !server_bad
                        && match d.method {
                            SignInMethod::Browser => d.browser_ok(),
                            SignInMethod::Token => !d.token.trim().is_empty(),
                        };
                    if primary_button_enabled(ui, label, ready).clicked() && ready {
                        out.push(Action::StartSignIn);
                    }
                    if secondary_button(ui, "Cancel").clicked() {
                        out.push(Action::CloseDialog);
                    }
                },
            );
        },
    )
}

fn done(ctx: &egui::Context, d: &SignInDialog, a: &Account, out: &mut Vec<Action>) -> bool {
    let host = a.host();
    modal(
        ctx,
        "sign_in",
        560.0,
        &format!("Signed in to {}", a.provider.name()),
        Some(&format!("You can now push and pull collections stored on {host}.")),
        |ui| {
            body(ui, |ui| {
                account_card(ui, a, &format!("@{} · {host}", a.user), true);
                ui.add_space(6.0);
                ui.label(RichText::new("Access granted").font(font::sans(11.5)).color(c::MUTED));
                for line in ["✓ Read and write repositories", "✓ Username and avatar"] {
                    ui.label(RichText::new(line).font(font::sans(12.0)).color(c::TEXT));
                }
                ui.add_space(6.0);
                banner(
                    ui,
                    BannerKind::Ok,
                    "OK",
                    &format!(
                        "Token saved in {}. It is never written to your workspace or committed to Git.",
                        crate::platform::keychain_name()
                    ),
                    None,
                    None,
                    false,
                );
            });
            foot(
                ui,
                out,
                |ui, out| {
                    if small_link(ui, "Manage in Settings › Accounts", c::MUTED).clicked() {
                        out.push(Action::CloseDialog);
                        out.push(Action::OpenSettings(crate::state::SettingsPage::Accounts));
                    }
                },
                |ui, out| {
                    let label = match d.then {
                        AfterSignIn::Connect(_) => "Back to Connect repository",
                        _ => "Done",
                    };
                    if primary_button_enabled(ui, label, true).clicked() {
                        out.push(Action::SignInDone);
                    }
                },
            );
        },
    )
}

/// Avatar, name, `@user · host` and the status chip.
fn account_card(ui: &mut Ui, a: &Account, sub: &str, chip: bool) {
    Frame::new()
        .fill(c::MAIN)
        .stroke(stroke(1.0, c::LINE))
        .corner_radius(5)
        .inner_margin(Margin::symmetric(14, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                avatar(ui, &a.initials(), 34.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let name = if a.name.is_empty() { &a.user } else { &a.name };
                    // A long name is cut before the chip on the right.
                    let chip_w = if chip { 130.0 } else { 0.0 };
                    elided_text(ui, name, font::strong(13.0), c::TEXT, chip_w);
                    elided_text(ui, sub, font::mono(11.5), c::MUTED, chip_w);
                });
                if chip {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        status_chip(ui, a.status);
                    });
                }
            });
        });
}

// ------------------------------------------------------------------ accounts

pub fn account_confirm(ctx: &egui::Context, account: Option<&Account>, remove: bool, out: &mut Vec<Action>) -> bool {
    let Some(a) = account else { return true };
    let host = a.host();
    let title = if remove {
        "Remove this account from the list?".to_string()
    } else {
        format!("Sign out of {}?", a.provider.name())
    };
    modal(ctx, "account_confirm", 480.0, &title, None, |ui| {
        Frame::new()
            .inner_margin(Margin {
                left: 20,
                right: 20,
                top: 0,
                bottom: 12,
            })
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    avatar(ui, &a.initials(), 20.0);
                    ui.label(RichText::new(a.provider.name()).font(font::sans(12.5)).color(c::TEXT));
                    ui.label(
                        RichText::new(format!("@{} · {host}", a.user))
                            .font(font::mono(11.5))
                            .color(c::MUTED),
                    );
                });
            });
        body(ui, |ui| {
            let n = a.workspaces.len();
            ui.label(
                RichText::new(match n {
                    0 => "Not used by a workspace on this computer yet".to_string(),
                    1 => "Used by 1 workspace".to_string(),
                    n => format!("Used by {n} workspaces"),
                })
                .font(font::sans(11.5))
                .color(c::MUTED),
            );
            if n > 0 {
                Frame::new()
                    .stroke(stroke(1.0, c::LINE))
                    .corner_radius(4)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for (i, (name, remote)) in a.workspaces.iter().take(5).enumerate() {
                            if i > 0 {
                                hline(ui);
                            }
                            Frame::new().inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    elided_text(ui, name, font::sans(12.5), c::TEXT, 280.0);
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        let g = elided(ui, remote, font::mono(11.5), c::MUTED, 260.0);
                                        ui.label(g);
                                    });
                                });
                            });
                        }
                    });
            }
            ui.add_space(4.0);
            ui.label(RichText::new("What happens").font(font::sans(11.5)).color(c::MUTED));
            if remove {
                let token = if a.status == AccountStatus::Expired {
                    "expired token"
                } else {
                    "token"
                };
                outcome(
                    ui,
                    false,
                    &format!("The account and its {token} are deleted from this computer."),
                );
                outcome(
                    ui,
                    false,
                    &format!("These workspaces can't push or pull to {host} until you add an account again."),
                );
                outcome(
                    ui,
                    true,
                    "Your files, collections, commits and other accounts are not affected.",
                );
                if a.status == AccountStatus::Expired {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        muted(ui, "Only want to fix the expired token? Use ");
                        if small_link(ui, "Reconnect", c::ACCENT).clicked() {
                            out.push(Action::OpenSignIn {
                                provider: Some(a.provider),
                                server: Some(a.server.clone()),
                            });
                        }
                        muted(ui, " instead.");
                    });
                }
            } else {
                outcome(
                    ui,
                    false,
                    &format!("Push and pull to {host} stop until you sign in again."),
                );
                outcome(
                    ui,
                    true,
                    "The account stays in the list, so signing in again takes one click.",
                );
                outcome(ui, true, "Your files, collections and commits stay as they are.");
            }
        });
        foot(
            ui,
            out,
            |ui, _| {
                muted(ui, "You can undo for 10 seconds.");
            },
            |ui, out| {
                let confirm = if remove {
                    danger_button(ui, "Remove account")
                } else {
                    primary_button_enabled(ui, "Sign out", true)
                };
                if confirm.clicked() {
                    out.push(Action::ConfirmAccount);
                }
                if secondary_button(ui, "Cancel").clicked() {
                    out.push(Action::CloseDialog);
                }
            },
        );
    })
}

// ------------------------------------------------------------------ 22.2

pub fn push_sign_in(ctx: &egui::Context, git: &GitState, out: &mut Vec<Action>) -> bool {
    let repo = git.remote_repo();
    let host = repo.as_ref().map_or("the remote".into(), |r| r.host.clone());
    let provider = git.provider().map_or("Git", Provider::name);
    let account = git.remote_account();
    let subtitle = match account.map(|a| a.status) {
        Some(AccountStatus::Expired) => format!(
            "Your {provider} sign-in for {host} expired. Your commit is saved; it will be pushed right after you sign in."
        ),
        Some(AccountStatus::SignedOut) => format!(
            "You signed out of {provider} on {host}. Your commit is saved; it will be pushed right after you sign in."
        ),
        _ => format!(
            "{host} asked for a sign-in. Your commit is saved; it will be pushed right after you sign in."
        ),
    };
    modal(ctx, "push_sign_in", 500.0, "Sign in to push", Some(&subtitle), |ui| {
        body(ui, |ui| {
            if let Some(a) = account {
                let when = match (a.status, &a.expired_on) {
                    (AccountStatus::Expired, Some(d)) => format!(" · expired {d}"),
                    (AccountStatus::Expired, None) => " · expired".into(),
                    (AccountStatus::SignedOut, _) => " · signed out".into(),
                    _ => String::new(),
                };
                let path = repo.as_ref().map(|r| format!(" · {}", r.path)).unwrap_or_default();
                Frame::new()
                    .fill(c::MAIN)
                    .stroke(stroke(1.0, c::LINE))
                    .corner_radius(5)
                    .inner_margin(Margin::symmetric(14, 10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 12.0;
                            avatar(ui, &a.initials(), 30.0);
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 0.0;
                                    ui.label(
                                        RichText::new(format!("{} · ", a.provider.name()))
                                            .font(font::sans(12.5))
                                            .color(c::TEXT),
                                    );
                                    ui.label(
                                        RichText::new(format!("@{}", a.user))
                                            .font(font::mono(12.0))
                                            .color(c::SOFT),
                                    );
                                });
                                ui.label(
                                    RichText::new(format!("{host}{path}{when}"))
                                        .font(font::sans(11.5))
                                        .color(c::MUTED),
                                );
                            });
                        });
                    });
            }
            ui.add_space(4.0);
            ui.label(RichText::new("Waiting to push").font(font::sans(11.5)).color(c::MUTED));
            let to = git
                .repo()
                .and_then(|r| r.upstream.clone())
                .unwrap_or_else(|| format!("origin/{}", git.branch_label().unwrap_or_default()));
            let waiting: Vec<_> = git.commits.iter().filter(|c| !c.pushed).take(4).collect();
            let ahead = git.repo().map_or(0, |r| r.ahead).max(waiting.len());
            Frame::new()
                .stroke(stroke(1.0, c::LINE))
                .corner_radius(4)
                .inner_margin(Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        ui.label(
                            RichText::new(format!("↑ {ahead}"))
                                .font(font::mono(12.0))
                                .color(c::ACCENT),
                        );
                        let subject = waiting
                            .first()
                            .map_or_else(|| plural(ahead, "commit"), |c| c.subject.clone());
                        let g = elided(ui, &subject, font::sans(12.5), c::TEXT, ui.available_width() - 140.0);
                        ui.label(g);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(RichText::new(format!("→ {to}")).font(font::mono(11.5)).color(c::MUTED));
                        });
                    });
                });
        });
        foot(
            ui,
            out,
            |ui, out| {
                if small_link(ui, "Use another account", c::ACCENT).clicked() {
                    out.push(Action::GitSignInToPush(true));
                }
            },
            |ui, out| {
                if primary_button_enabled(ui, "Sign in & push", true).clicked() {
                    out.push(Action::GitSignInToPush(false));
                }
                if secondary_button(ui, "Push later").clicked() {
                    out.push(Action::GitPushLater);
                }
            },
        );
    })
}

// ------------------------------------------------------------------ 22.4

pub fn discard(ctx: &egui::Context, git: &GitState, key: &ItemKey, out: &mut Vec<Action>) -> bool {
    let Some(change) = git.changes().iter().find(|c| &c.item.key == key) else {
        return true;
    };
    let item = &change.item;
    let head = git.repo().and_then(|r| r.head.as_ref()).map(|h| h.short.clone());
    let subtitle = match (item.kind, &head) {
        (funnel_domain::changes::ChangeKind::Added, _) => "It's new, so discarding removes it.".to_string(),
        (_, Some(h)) => format!("It goes back to how it was in the last commit {h}."),
        (_, None) => "It goes back to how it was in the last commit.".to_string(),
    };
    let others = git.changes().len().saturating_sub(1);
    let provider = git.provider().map_or("the remote", Provider::name);
    modal(
        ctx,
        "git_discard",
        480.0,
        &format!("Discard changes to {}?", item.name),
        Some(&subtitle),
        |ui| {
            body(ui, |ui| {
                let rows = discard_rows(change);
                if !rows.is_empty() {
                    ui.label(
                        RichText::new(format!("{} will be removed", plural(item.change_count(), "change")))
                            .font(font::sans(11.5))
                            .color(c::MUTED),
                    );
                    Frame::new()
                        .stroke(stroke(1.0, c::LINE))
                        .corner_radius(4)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.spacing_mut().item_spacing.y = 0.0;
                            for (i, (section, text)) in rows.iter().enumerate() {
                                if i > 0 {
                                    hline(ui);
                                }
                                Frame::new().inner_margin(Margin::symmetric(12, 7)).show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        let half = ui.available_width() * 0.5;
                                        let g = elided(
                                            ui,
                                            &section.to_uppercase(),
                                            font::strong(font::CAPTION),
                                            c::DIM,
                                            half,
                                        );
                                        let (r, _) =
                                            ui.allocate_exact_size(vec2(g.size().x.max(64.0), 16.0), Sense::hover());
                                        ui.painter()
                                            .galley(r.left_center() - vec2(0.0, g.size().y / 2.0), g, c::DIM);
                                        let g = elided(ui, text, font::mono(12.0), c::TEXT, ui.available_width());
                                        ui.label(g);
                                    });
                                });
                            }
                        });
                    ui.add_space(4.0);
                }
                let what = match key {
                    ItemKey::Suite(_) => "test",
                    ItemKey::Request { .. } => "request",
                    _ => "item",
                };
                let rest = match others {
                    0 => format!("Only this {what} changes."),
                    n => format!("Only this {what} changes. The other {} stay.", plural(n, "change")),
                };
                outcome(ui, true, &rest);
                outcome(ui, true, &format!("Nothing is sent to {provider}."));
            });
            foot(
                ui,
                out,
                |ui, _| {
                    muted(ui, "You can undo for 10 seconds.");
                },
                |ui, out| {
                    if danger_button(ui, "Discard changes").clicked() {
                        out.push(Action::GitDiscard(key.clone()));
                    }
                    if secondary_button(ui, "Cancel").clicked() {
                        out.push(Action::CloseDialog);
                    }
                },
            );
        },
    )
}

/// `(section, what goes away)`: `X-Client: funnel/0.4 → funnel/0.3`.
fn discard_rows(change: &Change) -> Vec<(String, String)> {
    let mut rows = Vec::new();
    for s in &change.item.sections {
        let added: Vec<&str> = s
            .lines
            .iter()
            .filter(|l| l.kind == LineKind::Added)
            .map(|l| l.text.trim())
            .collect();
        let removed: Vec<&str> = s
            .lines
            .iter()
            .filter(|l| l.kind == LineKind::Removed)
            .map(|l| l.text.trim())
            .collect();
        let title = s.title.split(" · ").next().unwrap_or(&s.title).to_string();
        if let ([new], [old]) = (added.as_slice(), removed.as_slice()) {
            let old_value = old.split_once(": ").map_or(*old, |(_, v)| v);
            rows.push((title, format!("{new} → {old_value}")));
            continue;
        }
        for l in &added {
            rows.push((title.clone(), format!("- {l}")));
        }
        for l in &removed {
            rows.push((title.clone(), format!("+ {l}")));
        }
    }
    rows.truncate(6);
    rows
}

// ------------------------------------------------------------------ 24.1

pub fn new_branch(ctx: &egui::Context, d: &mut NewBranchDialog, git: &GitState, out: &mut Vec<Action>) -> bool {
    let current = git.branch_label().unwrap_or_default();
    let changes = git.changes().len();
    let has_remote = git.repo().is_some_and(|r| r.remote.is_some());
    let provider = git.provider().map_or("the remote", Provider::name);
    let mut submit = false;
    let close = modal(
        ctx,
        "new_branch",
        480.0,
        "New branch",
        Some(&format!(
            "Work on changes without affecting {current}. Your teammates see it after you publish."
        )),
        |ui| {
            body(ui, |ui| {
                field_label(ui, "Branch name");
                let w = ui.available_width();
                let resp = input(ui, &mut d.name, w, true, "feature/order-retry");
                if !resp.has_focus() && !resp.lost_focus() && d.name.is_empty() {
                    resp.request_focus();
                }
                submit |= resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                ui.label(
                    RichText::new("Spaces become \"-\". Common prefixes: feature/, fix/")
                        .font(font::sans(11.0))
                        .color(c::DIM),
                );
                ui.add_space(4.0);
                field_label(ui, "Start from");
                let label = d.starts.get(d.start).map(|(l, _)| l.clone()).unwrap_or_default();
                egui::ComboBox::from_id_salt("branch_start")
                    .width(w)
                    .truncate()
                    .selected_text(RichText::new(label).font(font::mono(12.0)))
                    .show_ui(ui, |ui| {
                        for (i, (l, _)) in d.starts.iter().enumerate() {
                            ui.selectable_value(&mut d.start, i, RichText::new(l).font(font::mono(12.0)));
                        }
                    });
                if changes > 0 {
                    ui.add_space(4.0);
                    field_label(ui, &format!("Your {}", plural(changes, "uncommitted change")));
                    if option_card(
                        ui,
                        !d.leave,
                        true,
                        "Bring them to the new branch",
                        c::TEXT,
                        None,
                        "Recommended. Nothing is lost.",
                    ) {
                        d.leave = false;
                    }
                    if option_card(
                        ui,
                        d.leave,
                        true,
                        &format!("Leave them on {current}"),
                        c::TEXT,
                        None,
                        &format!("They stay on {current} for later and come back when you switch to it."),
                    ) {
                        d.leave = true;
                    }
                }
                if has_remote {
                    ui.add_space(4.0);
                    Frame::new()
                        .fill(c::PANEL)
                        .stroke(stroke(1.0, c::LINE))
                        .corner_radius(5)
                        .inner_margin(Margin::symmetric(14, 10))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal_top(|ui| {
                                ui.spacing_mut().item_spacing.x = 12.0;
                                checkbox(ui, &mut d.publish);
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    ui.label(
                                        RichText::new(format!("Publish to {provider} now"))
                                            .font(font::strong(12.5))
                                            .color(c::TEXT),
                                    );
                                    let name = d.name.trim().replace(' ', "-");
                                    let name = if name.is_empty() { "<name>".to_string() } else { name };
                                    ui.label(
                                        RichText::new(format!("Creates origin/{name}. You can also publish later."))
                                            .font(font::sans(11.5))
                                            .color(c::MUTED),
                                    );
                                });
                            });
                        });
                }
            });
            foot(
                ui,
                out,
                |_, _| {},
                |ui, out| {
                    let ready = !d.name.trim().is_empty();
                    if primary_button_enabled(ui, "Create branch", ready).clicked() && ready {
                        submit = true;
                    }
                    if secondary_button(ui, "Cancel").clicked() {
                        out.push(Action::CloseDialog);
                    }
                },
            );
        },
    );
    if submit && !d.name.trim().is_empty() {
        out.push(Action::ConfirmNewBranch);
    }
    close
}

// ------------------------------------------------------------------ 25

pub fn switch(ctx: &egui::Context, d: &mut SwitchDialog, git: &GitState, out: &mut Vec<Action>) -> bool {
    let current = git.branch_label().unwrap_or_default();
    let n = git.changes().len();
    let changes = plural(n, "uncommitted change");
    let target = d.branch.clone();
    modal(ctx, "git_switch", 480.0, &format!("Switch to {target}?"), None, |ui| {
        Frame::new()
            .inner_margin(Margin {
                left: 20,
                right: 20,
                top: 0,
                bottom: 12,
            })
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    let t = |s: &str| RichText::new(s).font(font::sans(12.5)).color(c::MUTED);
                    ui.label(t("You have "));
                    ui.label(RichText::new(&changes).font(font::strong(12.5)).color(c::TEXT));
                    ui.label(t(" on "));
                    ui.label(RichText::new(&current).font(font::mono(12.0)).color(c::TEXT));
                    ui.label(t(". What should happen to them?"));
                });
            });
        body(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            let can_bring = d.conflicts.is_empty();
            let bring_desc = if can_bring {
                format!("Carry them over to {target}. Funnel checked: no conflicts.")
            } else {
                let files = d.conflicts.iter().take(2).cloned().collect::<Vec<_>>().join(", ");
                format!("Can't bring them: {files} also changed on {target}.")
            };
            if option_card(
                ui,
                d.mode == SwitchMode::Bring,
                can_bring,
                "Bring my changes",
                c::TEXT,
                can_bring.then_some("RECOMMENDED"),
                &bring_desc,
            ) {
                d.mode = SwitchMode::Bring;
            }
            if option_card(
                ui,
                d.mode == SwitchMode::Stash,
                true,
                "Stash them",
                c::TEXT,
                (!can_bring).then_some("RECOMMENDED"),
                &format!("Put them aside on {current}. They come back when you switch to {current} again."),
            ) {
                d.mode = SwitchMode::Stash;
            }
            if option_card(
                ui,
                d.mode == SwitchMode::Discard,
                true,
                "Discard them",
                c::ERR,
                None,
                &format!("Undo all {}. This can't be undone.", plural(n, "change")),
            ) {
                d.mode = SwitchMode::Discard;
            }
        });
        foot(
            ui,
            out,
            |ui, out| {
                if small_link(ui, "View changes", c::MUTED).clicked() {
                    out.push(Action::CloseDialog);
                    out.push(Action::GitTab(crate::state::GitTab::Changes));
                }
            },
            |ui, out| {
                let confirm = if d.mode == SwitchMode::Discard {
                    danger_button(ui, "Discard & switch")
                } else {
                    primary_button_enabled(ui, "Switch branch", true)
                };
                if confirm.clicked() {
                    out.push(Action::ConfirmGitSwitch);
                }
                if secondary_button(ui, "Cancel").clicked() {
                    out.push(Action::CloseDialog);
                }
            },
        );
    })
}

// ------------------------------------------------------------------ 21.11

pub fn fill_env(ctx: &egui::Context, d: &mut FillEnvDialog, envs: &EnvironmentSet, out: &mut Vec<Action>) -> bool {
    let missing = |id| envs.empty_in(id);
    modal(ctx, "fill_env", 600.0, "Fill in environment values", None, |ui| {
        Frame::new()
            .inner_margin(Margin {
                left: 20,
                right: 20,
                top: 0,
                bottom: 12,
            })
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.label(RichText::new(&d.repo).font(font::strong(12.5)).color(c::TEXT));
                    ui.label(
                        RichText::new(
                            " is open. Its environments have names and keys only, because values never go to Git.",
                        )
                        .font(font::sans(12.5))
                        .color(c::MUTED),
                    );
                });
            });
        body(ui, |ui| {
            if envs.environments.is_empty() {
                muted(ui, "This collection has no environments yet.");
                return;
            }
            field_label(ui, "Environment");
            let labels: Vec<(funnel_domain::EnvironmentId, String)> = envs
                .environments
                .iter()
                .map(|e| {
                    let typed = d.values.keys().filter(|(id, _)| *id == e.id).count();
                    let n = missing(e.id).saturating_sub(typed);
                    let state = if n == 0 {
                        "ready".to_string()
                    } else {
                        format!("{n} missing")
                    };
                    (e.id, format!("{} · {state}", e.name))
                })
                .collect();
            let options: Vec<(funnel_domain::EnvironmentId, &str)> =
                labels.iter().map(|(id, l)| (*id, l.as_str())).collect();
            let mut env = d.env.unwrap_or(options[0].0);
            segmented(ui, &mut env, &options);
            d.env = Some(env);
            ui.add_space(4.0);
            Frame::new()
                .stroke(stroke(1.0, c::LINE))
                .corner_radius(4)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 0.0;
                    egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                        for (i, v) in envs.variables.iter().enumerate() {
                            if i > 0 {
                                hline(ui);
                            }
                            Frame::new().inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    let w = ui.available_width();
                                    ui.vertical(|ui| {
                                        ui.set_width(w * 0.34);
                                        ui.spacing_mut().item_spacing.y = 2.0;
                                        ui.label(
                                            RichText::new(format!("{{{{{}}}}}", v.name))
                                                .font(font::mono(12.0))
                                                .color(c::ACCENT),
                                        );
                                        let n = d.users.get(&v.name).copied().unwrap_or(0);
                                        let hint = match (v.secret, v.description.is_empty(), n) {
                                            (true, false, _) => format!("secret · {}", v.description),
                                            (true, true, _) => "secret".to_string(),
                                            (false, false, _) => v.description.clone(),
                                            (false, true, 0) => String::new(),
                                            (false, true, n) => format!("used by {}", plural(n, "request")),
                                        };
                                        if !hint.is_empty() {
                                            let g = elided(ui, &hint, font::sans(11.0), c::DIM, w * 0.34);
                                            ui.label(g);
                                        }
                                    });
                                    let current = v.effective(Some(env)).to_string();
                                    let key = (env, v.name.clone());
                                    let shown = d.shown.contains(&v.name);
                                    let field_w = w * 0.44;
                                    if current.is_empty() || d.values.contains_key(&key) {
                                        let value = d.values.entry(key.clone()).or_default();
                                        let resp =
                                            text_field(ui, value, field_w - 50.0, "Paste value…", v.secret && !shown);
                                        let _ = resp;
                                        if v.secret {
                                            let label = if shown { "Hide" } else { "Show" };
                                            if small_link(ui, label, c::MUTED).clicked() {
                                                if shown {
                                                    d.shown.remove(&v.name);
                                                } else {
                                                    d.shown.insert(v.name.clone());
                                                }
                                            }
                                        }
                                        if d.values.get(&key).is_some_and(|v| v.is_empty()) && current.is_empty() {
                                            d.values.remove(&key);
                                        }
                                    } else {
                                        let mut shown_value = if v.secret {
                                            "••••••••".to_string()
                                        } else {
                                            current.clone()
                                        };
                                        ui.add_enabled(
                                            false,
                                            egui::TextEdit::singleline(&mut shown_value)
                                                .font(font::mono(font::BODY))
                                                .desired_width(field_w - 50.0)
                                                .margin(Margin::symmetric(10, 6)),
                                        );
                                    }
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        let typed = d
                                            .values
                                            .get(&(env, v.name.clone()))
                                            .is_some_and(|x| !x.trim().is_empty());
                                        let (text, color) = if !current.is_empty() {
                                            ("✓ set", c::OK)
                                        } else if typed {
                                            ("✓ ready", c::OK)
                                        } else {
                                            ("Missing", c::ACCENT)
                                        };
                                        ui.label(RichText::new(text).font(font::sans(11.5)).color(color));
                                    });
                                });
                            });
                        }
                    });
                });
            ui.add_space(4.0);
            ui.label(
                RichText::new(format!(
                    "Secrets are saved in {} on this computer only.",
                    crate::platform::keychain_name()
                ))
                .font(font::sans(11.5))
                .color(c::MUTED),
            );
            ui.label(
                RichText::new(
                    "You can skip for now. A request that needs a missing value says which one before sending.",
                )
                .font(font::sans(11.5))
                .color(c::MUTED),
            );
        });
        foot(
            ui,
            out,
            |ui, out| {
                ui.spacing_mut().item_spacing.x = 6.0;
                muted(ui, "Got a .env file from your team?");
                if let Some(env) = d.env {
                    if small_link(ui, "Import values…", c::ACCENT).clicked() {
                        out.push(Action::ImportDotEnv(env));
                    }
                }
            },
            |ui, out| {
                if primary_button_enabled(ui, "Save values", true).clicked() {
                    out.push(Action::SaveEnvValues);
                }
                if link(ui, "Skip for now", c::SOFT).clicked() {
                    out.push(Action::CloseDialog);
                }
            },
        );
    })
}

// ------------------------------------------------------------------ change repository

/// Switching repository with uncommitted changes (22.8): Commit · Stash · Cancel.
pub fn switch_repo(ctx: &egui::Context, path: &std::path::Path, git: &GitState, out: &mut Vec<Action>) -> bool {
    let target = git
        .recent
        .iter()
        .find(|r| r.path == path)
        .map(|r| r.describe(false, &git.accounts).0)
        .unwrap_or_else(|| path.display().to_string());
    let n = git.changes().len();
    let message = if git.message.trim().is_empty() {
        crate::controller::suggest_message(git.changes())
    } else {
        git.message.trim().lines().next().unwrap_or_default().to_string()
    };
    modal(
        ctx,
        "switch_repo",
        480.0,
        &format!("Switch to {target}?"),
        Some(&format!(
            "You have {} here. What should happen to {}?",
            plural(n, "uncommitted change"),
            if n == 1 { "it" } else { "them" }
        )),
        |ui| {
            body(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                let row = |ui: &mut Ui, title: &str, text: &str| {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        ui.label(RichText::new(title).font(font::strong(12.5)).color(c::TEXT));
                        ui.label(RichText::new(text).font(font::sans(12.5)).color(c::SOFT));
                    });
                };
                row(ui, "Commit", &format!(" · saved in Git as “{message}”, then switch."));
                row(
                    ui,
                    "Stash",
                    " · set aside; they come back when you open this workspace again.",
                );
                row(ui, "Cancel", " · stay here.");
            });
            foot(
                ui,
                out,
                |_, _| {},
                |ui, out| {
                    if primary_button_enabled(ui, "Commit", true).clicked() {
                        out.push(Action::SwitchRepoCommit);
                    }
                    if secondary_button(ui, "Stash").clicked() {
                        out.push(Action::SwitchRepoStash);
                    }
                    if secondary_button(ui, "Cancel").clicked() {
                        out.push(Action::CloseDialog);
                    }
                },
            );
        },
    )
}

/// Disconnect (22.9).
pub fn disconnect(ctx: &egui::Context, git: &GitState, workspace: &str, out: &mut Vec<Action>) -> bool {
    let (repo, provider) = match (git.remote_repo(), git.provider()) {
        (Some(r), Some(p)) => (r.display_path(p), p.name().to_string()),
        (Some(r), None) => (r.path.clone(), r.host.clone()),
        _ => ("the remote".to_string(), "the server".to_string()),
    };
    let n = git.changes().len();
    let mut close = false;
    let closed = modal(
        ctx,
        "disconnect",
        500.0,
        &format!("Disconnect {workspace} from Git?"),
        None,
        |ui| {
            Frame::new()
                .inner_margin(Margin {
                    left: 20,
                    right: 20,
                    top: 0,
                    bottom: 12,
                })
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        let t = |s: &str| RichText::new(s).font(font::sans(12.5)).color(c::MUTED);
                        ui.label(t("Funnel stops syncing this folder with "));
                        ui.label(RichText::new(&repo).font(font::mono_strong(12.0)).color(c::TEXT));
                        ui.label(t(&format!(" on {provider}.")));
                    });
                });
            body(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                outcome(
                    ui,
                    true,
                    "Collections, requests, environments and scenarios stay on this computer.",
                );
                outcome(ui, true, &format!("Nothing is deleted on {provider}."));
                outcome(
                    ui,
                    true,
                    "Git history is kept, so you can reconnect later from the Git tab.",
                );
                if n > 0 {
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        ui.label(RichText::new("!").font(font::strong(12.5)).color(c::ACCENT));
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            ui.label(
                                RichText::new(plural(n, "change"))
                                    .font(font::strong(12.5))
                                    .color(c::TEXT),
                            );
                            ui.label(
                                RichText::new(" is not committed. It stays as a normal local edit.")
                                    .font(font::sans(12.5))
                                    .color(c::TEXT),
                            );
                        });
                    });
                }
            });
            foot(
                ui,
                out,
                |ui, _| {
                    muted(ui, "Want to keep syncing? Commit first.");
                },
                |ui, out| {
                    if danger_button(ui, "Disconnect").clicked() {
                        out.push(Action::ConfirmDisconnect);
                    }
                    if secondary_button(ui, "Cancel").clicked() {
                        close = true;
                    }
                },
            );
        },
    );
    closed || close
}
