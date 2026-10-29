//! Settings › Accounts (screen 21.5): Git providers Funnel pushes and
//! pulls with. What a row offers follows its status.

use super::common::toggle_row;
use crate::actions::Action;
use crate::state::AppState;
use crate::ui::kit::{banner, caption, dashed_rect, elided, hline, primary_button, secondary_button, BannerKind};
use crate::ui::theme::{c, font, stroke, tint};
use egui::{pos2, vec2, Align2, Rect, RichText, Sense, Ui};
use funnel_domain::accounts::{Account, AccountStatus};

const ROW_H: f32 = 55.0;

/// `IH` in a dark circle.
pub fn avatar(ui: &mut Ui, initials: &str, size: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    paint_avatar(ui, rect.center(), initials, size);
}

pub fn paint_avatar(ui: &Ui, center: egui::Pos2, initials: &str, size: f32) {
    ui.painter().circle_filled(center, size / 2.0, c::LINE_STRONG);
    ui.painter().text(
        center,
        Align2::CENTER_CENTER,
        initials,
        font::mono_strong(size * 0.36),
        c::TEXT,
    );
}

/// `● Connected` / `● Token expired` / `● Signed out`.
pub fn status_chip(ui: &mut Ui, status: AccountStatus) -> Rect {
    let (text, color) = match status {
        AccountStatus::Connected => ("● Connected", c::OK),
        AccountStatus::Expired => ("● Token expired", c::ERR),
        AccountStatus::SignedOut => ("● Signed out", c::MUTED),
    };
    let g = ui.painter().layout_no_wrap(text.into(), font::sans(11.0), color);
    let (rect, _) = ui.allocate_exact_size(g.size() + vec2(16.0, 8.0), Sense::hover());
    ui.painter().rect_filled(rect, 9, tint(color, 30));
    ui.painter().galley(rect.center() - g.size() / 2.0, g, color);
    rect
}

/// Header button of the page.
pub fn header_button(ui: &mut Ui, out: &mut Vec<Action>) {
    if primary_button(ui, "+ Add account").clicked() {
        out.push(Action::OpenSignIn {
            provider: None,
            server: None,
        });
    }
}

pub fn page(ui: &mut Ui, state: &mut AppState, out: &mut Vec<Action>) {
    ui.spacing_mut().item_spacing.y = 0.0;
    let accounts = state.git.accounts.clone();
    if let Some(a) = accounts.iter().find(|a| a.status == AccountStatus::Expired) {
        let when = a.expired_on.as_deref().map(|d| format!(" on {d}")).unwrap_or_default();
        let sentence = format!(
            "The token for {} expired{when}. Push and pull to that server are paused.",
            a.host()
        );
        if banner(
            ui,
            BannerKind::Error,
            "EXPIRED",
            &sentence,
            None,
            Some("Reconnect"),
            false,
        )
        .action
        {
            out.push(reconnect(a));
        }
        ui.add_space(14.0);
    }

    if accounts.is_empty() {
        ui.add_space(8.0);
        ui.label(RichText::new("No accounts yet").font(font::strong(13.5)).color(c::TEXT));
        ui.add_space(4.0);
        ui.add(
            egui::Label::new(
                RichText::new(
                    "Add GitHub, GitLab or Bitbucket to push and pull over HTTPS, and to open your team's \
                     collections from Git. Remotes that start with git@ use your SSH keys and need no account.",
                )
                .font(font::sans(12.5))
                .color(c::MUTED),
            )
            .wrap(),
        );
        ui.add_space(16.0);
    } else {
        table(ui, &accounts, out);
        ui.add_space(12.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let part = |ui: &mut Ui, t: &str, strong: bool| {
                let f = if strong { font::strong(11.5) } else { font::sans(11.5) };
                ui.label(RichText::new(t).font(f).color(if strong { c::SOFT } else { c::DIM }));
            };
            part(ui, "Sign out", true);
            part(ui, " · stop push & pull, keep the account in this list", false);
            part(ui, "      ", false);
            part(ui, "Remove", true);
            part(ui, " · take a signed-out or expired account off the list", false);
        });
        ui.add_space(22.0);
    }

    let w = (ui.available_width() - 36.0) / 2.0;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 36.0;
        ui.vertical(|ui| {
            ui.set_width(w);
            caption(ui, "Commits");
            ui.add_space(4.0);
            let who = state
                .git
                .snapshot
                .as_ref()
                .and_then(|s| s.identity.clone())
                .map_or("Not set".to_string(), |(n, e)| format!("{n} <{e}>"));
            crate::ui::kit::setting_row(ui, "Author name & email", "Taken from your git config", |ui| {
                let g = elided(ui, &who, font::mono(12.0), c::SOFT, w * 0.45);
                ui.label(g).on_hover_text(&who);
            });
        });
        ui.vertical(|ui| {
            ui.set_width(w);
            caption(ui, "SSH");
            ui.add_space(4.0);
            toggle_row(
                ui,
                "Use SSH keys from your system",
                "For remotes that start with git@",
                &mut state.settings.git_ssh,
            );
        });
    });
    ui.add_space(14.0);
    let text = "Sign out and Remove only affect this computer. Your repositories, files and commits are never changed.";
    let width = ui.available_width();
    let g = ui
        .painter()
        .layout(text.into(), font::sans(11.5), c::MUTED, width - 28.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, g.size().y + 22.0), Sense::hover());
    dashed_rect(ui, rect, c::LINE_STRONG);
    ui.painter().galley(rect.min + vec2(14.0, 11.0), g, c::MUTED);
}

fn reconnect(a: &Account) -> Action {
    Action::OpenSignIn {
        provider: Some(a.provider),
        server: Some(a.server.clone()),
    }
}

/// Column x offsets as fractions of the width: provider, account, server,
/// sign-in, status; actions are right-aligned.
const COLS: [f32; 5] = [0.0, 0.13, 0.35, 0.53, 0.63];

fn table(ui: &mut Ui, accounts: &[Account], out: &mut Vec<Action>) {
    let w = ui.available_width();
    let (head, _) = ui.allocate_exact_size(vec2(w, 26.0), Sense::hover());
    for (i, title) in ["Provider", "Account", "Server", "Sign-in", "Status"]
        .iter()
        .enumerate()
    {
        ui.painter().text(
            pos2(head.left() + w * COLS[i], head.center().y),
            Align2::LEFT_CENTER,
            title.to_uppercase(),
            font::strong(font::CAPTION),
            c::DIM,
        );
    }
    hline(ui);
    for a in accounts {
        let (rect, _) = ui.allocate_exact_size(vec2(w, ROW_H), Sense::hover());
        let cy = rect.center().y;
        let x = |i: usize| rect.left() + w * COLS[i];
        ui.painter().text(
            pos2(x(0), cy),
            Align2::LEFT_CENTER,
            a.provider.name(),
            font::strong(12.5),
            c::TEXT,
        );
        paint_avatar(ui, pos2(x(1) + 11.0, cy), &a.initials(), 22.0);
        let name = if a.name.is_empty() { &a.user } else { &a.name };
        let max = x(2) - x(1) - 40.0;
        let g = elided(ui, name, font::sans(12.5), c::TEXT, max);
        ui.painter().galley(pos2(x(1) + 32.0, cy - 15.0), g, c::TEXT);
        let g = elided(ui, &format!("@{}", a.user), font::mono(11.0), c::MUTED, max);
        ui.painter().galley(pos2(x(1) + 32.0, cy + 1.0), g, c::MUTED);
        let g = elided(ui, &a.host(), font::mono(12.0), c::SOFT, x(3) - x(2) - 16.0);
        let host_h = g.size().y;
        ui.painter().galley(
            pos2(x(2), cy - if a.self_hosted() { host_h } else { host_h / 2.0 }),
            g,
            c::SOFT,
        );
        if a.self_hosted() {
            ui.painter().text(
                pos2(x(2), cy + 1.0),
                Align2::LEFT_TOP,
                "self-hosted",
                font::sans(11.0),
                c::DIM,
            );
        }
        ui.painter().text(
            pos2(x(3), cy),
            Align2::LEFT_CENTER,
            a.method.label(),
            font::sans(12.0),
            c::SOFT,
        );
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(Rect::from_min_max(pos2(x(4), rect.top()), rect.max))
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        status_chip(&mut child, a.status);
        child.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let key = a.key();
            match a.status {
                AccountStatus::Connected => {
                    if secondary_button(ui, "Sign out").clicked() {
                        out.push(Action::AskSignOut(key));
                    }
                }
                AccountStatus::Expired | AccountStatus::SignedOut => {
                    if secondary_button(ui, "Remove").clicked() {
                        out.push(Action::AskRemoveAccount(key));
                    }
                    let label = if a.status == AccountStatus::Expired {
                        "Reconnect"
                    } else {
                        "Sign in"
                    };
                    if primary_button(ui, label).clicked() {
                        out.push(reconnect(a));
                    }
                }
            }
        });
        let _ = stroke;
        hline(ui);
    }
}
