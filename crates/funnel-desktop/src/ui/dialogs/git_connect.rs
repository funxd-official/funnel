//! Connect a Git repository (screen 21) or open a team's collection from
//! Git (21.10): the folder, where the remote lives, and what Funnel will do
//! with them — before it does it.

use super::{footer, modal};
use crate::actions::Action;
use crate::state::{BranchList, ConnectMode, GitConnectDialog, GitState, RemoteChoice};
use crate::ui::kit::{
    ago, banner, elided, field_label, input, muted, primary_button_enabled, secondary_button, segmented, BannerKind,
};
use crate::ui::theme::{c, font, stroke, tint, CONTROL_H};
use crate::ui::views::common::elided_text;
use egui::{pos2, vec2, Align2, Frame, Margin, Rect, RichText, Sense, StrokeKind, Ui};
use funnel_domain::accounts::{Account, Provider};

/// Returns true when the dialog should close.
pub fn show(ctx: &egui::Context, d: &mut GitConnectDialog, git: &GitState, out: &mut Vec<Action>) -> bool {
    let busy = git.busy.is_some();
    let (title, subtitle) = match d.mode {
        ConnectMode::Connect => (
            "Connect a Git repository",
            "Your collection is saved as plain files. Git lets your team pull, review and push them.",
        ),
        ConnectMode::Clone => (
            "Open a collection from Git",
            "Download a collection your team already keeps in Git. You get every request, scenario and \
             environment name.",
        ),
    };
    let account = |p: Provider| git.accounts.iter().find(|a| a.provider == p && a.active());
    modal(ctx, "git_connect", 560.0, title, Some(subtitle), |ui| {
        crate::ui::kit::hline(ui);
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
                let mut mode = d.mode;
                if tabs(ui, &mut mode) {
                    d.mode = mode;
                    out.push(Action::LoadRepos);
                }
                ui.add_space(8.0);
                if let (ConnectMode::Connect, Some(name)) = (d.mode, &d.reconnect) {
                    Frame::new()
                        .fill(c::PANEL)
                        .stroke(stroke(1.0, c::LINE_STRONG))
                        .corner_radius(4)
                        .inner_margin(Margin::symmetric(12, 10))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    // A long address wraps beside the button.
                                    ui.set_max_width(ui.available_width() - 110.0);
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    ui.label(
                                        RichText::new(format!("Reconnect to {name}?"))
                                            .font(font::strong(12.5))
                                            .color(c::TEXT),
                                    );
                                    ui.label(
                                        RichText::new("This folder still has its Git history.")
                                            .font(font::sans(11.5))
                                            .color(c::MUTED),
                                    );
                                });
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if primary_button_enabled(ui, "Reconnect", true).clicked() {
                                        out.push(Action::GitReconnect);
                                    }
                                });
                            });
                        });
                    ui.add_space(8.0);
                }
                match d.mode {
                    ConnectMode::Connect => connect_tab(ui, d, &git.accounts, out),
                    ConnectMode::Clone => clone_tab(ui, d, &git.accounts, out),
                }
            });
        footer(
            ui,
            |ui| match d.mode {
                // Connect or clone running: say so where the eyes are.
                _ if busy => {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.add(egui::Spinner::new().size(13.0).color(c::ACCENT));
                    let label = git.busy.as_ref().map(|op| op.busy_label()).unwrap_or_default();
                    // Room for the seconds and the two buttons.
                    elided_text(ui, &label, font::sans(font::BODY), c::TEXT, 260.0);
                    if let Some(since) = git.busy_since {
                        let secs = since.elapsed().as_secs();
                        if secs >= 2 {
                            ui.label(
                                RichText::new(format!("{secs} s"))
                                    .font(font::mono(11.5))
                                    .color(c::MUTED),
                            );
                        }
                    }
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
                }
                ConnectMode::Connect => {
                    muted(ui, "Sign-in is only used for push & pull.");
                }
                ConnectMode::Clone => {
                    if let Some(a) = d.clone_from.and_then(account) {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        muted(ui, format!("Uses your {} account", a.provider.name()));
                        elided_text(ui, &format!("@{}", a.user), font::mono(11.5), c::SOFT, 230.0);
                    }
                }
            },
            |ui| {
                match d.mode {
                    ConnectMode::Connect => {
                        let url = d.remote_url(&git.accounts);
                        let init = d.repo_branch.is_none();
                        let label = match () {
                            _ if busy => "Connecting…",
                            _ if init => "Connect",
                            _ if !url.is_empty() && d.current_url.as_deref() != Some(url.as_str()) => "Save remote",
                            _ => "Done",
                        };
                        if primary_button_enabled(ui, label, !busy).clicked() {
                            out.push(Action::ConfirmGitConnect);
                        }
                    }
                    ConnectMode::Clone => {
                        let ready = !busy
                            && match d.clone_from {
                                Some(_) => d.clone_pick.is_some(),
                                None => !d.clone_url.trim().is_empty(),
                            };
                        let label = if busy { "Opening…" } else { "Open collection" };
                        if primary_button_enabled(ui, label, ready).clicked() && ready {
                            out.push(Action::ConfirmClone);
                        }
                    }
                }
                // While Git works, closing only hides the dialog: the status
                // bar keeps showing it, and the result comes as a toast.
                let close = if busy { "Hide" } else { "Cancel" };
                let resp = secondary_button(ui, close);
                if busy {
                    resp.clone()
                        .on_hover_text("Git keeps going in the background; the status bar shows it.");
                }
                if resp.clicked() {
                    out.push(Action::CloseDialog);
                }
            },
        );
    })
}

fn signed_in(accounts: &[Account], p: Provider) -> Option<&Account> {
    accounts.iter().find(|a| a.provider == p && a.active())
}

/// "Connect this folder" | "Open from Git (clone)", full width.
fn tabs(ui: &mut Ui, mode: &mut ConnectMode) -> bool {
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(w, 32.0), Sense::hover());
    ui.painter()
        .rect(rect, 4, c::MAIN, stroke(1.0, c::LINE), StrokeKind::Inside);
    let mut changed = false;
    let mut x = rect.left() + 3.0;
    for (value, label) in [
        (ConnectMode::Connect, "Connect this folder"),
        (ConnectMode::Clone, "Open from Git (clone)"),
    ] {
        let g = ui.painter().layout_no_wrap(label.into(), font::sans(12.5), c::TEXT);
        let r = Rect::from_min_size(pos2(x, rect.top() + 3.0), vec2(g.size().x + 24.0, 26.0));
        let resp = ui.interact(r, ui.id().with(label), Sense::click());
        let on = *mode == value;
        if on {
            ui.painter().rect_filled(r, 3, c::LINE_STRONG);
        } else if resp.hovered() {
            ui.painter().rect_filled(r, 3, c::INPUT);
        }
        ui.painter()
            .galley(r.center() - g.size() / 2.0, g, if on { c::TEXT } else { c::MUTED });
        if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() && !on {
            *mode = value;
            changed = true;
        }
        x = r.right() + 2.0;
    }
    changed
}

fn connect_tab(ui: &mut Ui, d: &mut GitConnectDialog, accounts: &[Account], out: &mut Vec<Action>) {
    let clone =
        d.repo_branch.is_none() && d.folder_is_empty && !d.url.trim().is_empty() && d.remote == RemoteChoice::Url;
    let init = d.repo_branch.is_none() && !clone;
    field_label(ui, "1 · Folder");
    ui.horizontal(|ui| {
        let choose_w = 86.0;
        let w = ui.available_width() - choose_w - ui.spacing().item_spacing.x;
        folder_box(ui, &d.folder.display().to_string(), w);
        if secondary_button(ui, "Choose…").clicked() {
            out.push(Action::GitChooseConnectFolder);
        }
    });
    let (text, color) = match &d.repo_branch {
        Some(b) => (format!("✓ Already a Git repository · branch {b}"), c::OK),
        None if clone => (
            "No collections here yet — Funnel will get the repository into this folder.".into(),
            c::MUTED,
        ),
        None => ("Not a Git repository yet — Funnel will run git init.".into(), c::MUTED),
    };
    ui.label(RichText::new(text).font(font::sans(11.5)).color(color));

    ui.add_space(8.0);
    field_label(ui, "2 · Remote (optional)");
    let w = ui.available_width();
    let gap = 8.0;
    let card_w = (w - gap * 3.0) / 4.0;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        for p in Provider::ALL {
            let a = signed_in(accounts, p);
            let sub = match a {
                Some(a) => (format!("✓ {}", a.user), c::OK),
                None => ("Sign in →".to_string(), c::ACCENT),
            };
            let (clicked, sub_clicked) = card(ui, card_w, d.remote == RemoteChoice::Provider(p), p.name(), &sub);
            if sub_clicked && a.is_none() {
                out.push(Action::OpenSignIn {
                    provider: Some(p),
                    server: None,
                });
            } else if clicked && d.remote != RemoteChoice::Provider(p) {
                d.remote = RemoteChoice::Provider(p);
                d.repos = Default::default();
                out.push(Action::LoadRepos);
            }
        }
        let (clicked, _) = card(
            ui,
            card_w,
            d.remote == RemoteChoice::Url,
            "SSH / existing",
            &("Use your git config".to_string(), c::MUTED),
        );
        if clicked {
            d.remote = RemoteChoice::Url;
        }
    });
    ui.add_space(6.0);
    match d.remote {
        RemoteChoice::Provider(p) => {
            ui.horizontal(|ui| {
                let branch_w = if init { 120.0 } else { 0.0 };
                let gap = if init { ui.spacing().item_spacing.x } else { 0.0 };
                let w = ui.available_width() - branch_w - gap;
                ui.vertical(|ui| {
                    ui.set_width(w);
                    field_label(ui, "Repository");
                    repo_combo(ui, d, w, signed_in(accounts, p).is_some());
                });
                if init {
                    ui.vertical(|ui| {
                        ui.set_width(branch_w);
                        field_label(ui, "Branch");
                        input(ui, &mut d.branch, branch_w, true, "main").on_hover_text("Name of the first branch");
                    });
                }
            });
            if signed_in(accounts, p).is_none() {
                ui.label(
                    RichText::new(format!(
                        "Type owner/repository, or sign in to {} to pick from a list.",
                        p.name()
                    ))
                    .font(font::sans(11.5))
                    .color(c::DIM),
                );
            } else if let Some(e) = &d.repos.error {
                ui.label(RichText::new(e).font(font::sans(11.5)).color(c::ERR));
            }
        }
        RemoteChoice::Url => {
            ui.horizontal(|ui| {
                let branch_w = if init { 120.0 } else { 0.0 };
                let w = ui.available_width() - branch_w - if init { ui.spacing().item_spacing.x } else { 0.0 };
                input(
                    ui,
                    &mut d.url,
                    w,
                    true,
                    "git@github.com:team/api.git  or  https://github.com/team/api.git",
                );
                if init {
                    input(ui, &mut d.branch, branch_w, true, "main").on_hover_text("Name of the first branch");
                }
            });
            let url = d.url.trim().to_string();
            let help = match (&d.current_url, url.is_empty()) {
                (Some(cur), true) => format!("Remote now: {cur}. Leave it as it is, or paste a new URL."),
                (Some(cur), false) if *cur != url && d.unpushed > 0 => format!(
                    "Replaces the current remote ({cur}). {} only on this computer will go to the new one with \
                     the next push.",
                    crate::ui::kit::plural(d.unpushed, "commit")
                ),
                (Some(cur), false) if *cur != url => format!("Replaces the current remote ({cur})."),
                (_, true) => "Uses this computer's SSH keys or Git sign-in. Leave it empty to start on this \
                              computer and add one later."
                    .into(),
                _ => "Push and pull go to this repository.".into(),
            };
            ui.add(egui::Label::new(RichText::new(help).font(font::sans(11.5)).color(c::DIM)).wrap());
        }
    }

    ui.add_space(8.0);
    Frame::new()
        .fill(tint(c::OK, 18))
        .stroke(stroke(1.0, tint(c::OK, 90)))
        .corner_radius(4)
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.label(
                    RichText::new("✓ Secrets stay local. ")
                        .font(font::sans(12.0))
                        .color(c::OK),
                );
                ui.label(
                    RichText::new(format!(
                        "Secret values are stored in {} and only collections, tests and environment names go \
                         to Git.",
                        crate::platform::secret_store_short()
                    ))
                    .font(font::sans(12.0))
                    .color(c::SOFT),
                );
            });
        });
}

fn folder_box(ui: &mut Ui, path: &str, w: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(w, CONTROL_H), Sense::hover());
    ui.painter()
        .rect(rect, 3, c::INPUT, stroke(1.0, c::LINE), StrokeKind::Inside);
    let g = elided(ui, path, font::mono(12.0), c::TEXT, w - 20.0);
    let resp = ui.interact(rect, ui.id().with(path), Sense::hover());
    if g.elided {
        resp.on_hover_text(path);
    }
    ui.painter()
        .galley(rect.left_center() + vec2(10.0, -g.size().y / 2.0), g, c::TEXT);
}

/// A remote card: provider and its account (or "Sign in →"). Returns
/// `(card clicked, second line clicked)`.
fn card(ui: &mut Ui, w: f32, selected: bool, title: &str, sub: &(String, egui::Color32)) -> (bool, bool) {
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 52.0), Sense::click());
    let (fill, border) = if selected {
        (tint(c::ACCENT, 14), c::ACCENT)
    } else if resp.hovered() {
        (c::INPUT, c::LINE_STRONG)
    } else {
        (c::PANEL, c::LINE)
    };
    ui.painter()
        .rect(rect, 4, fill, stroke(1.0, border), StrokeKind::Inside);
    ui.painter().text(
        pos2(rect.left() + 12.0, rect.top() + 17.0),
        Align2::LEFT_CENTER,
        title,
        font::strong(12.5),
        c::TEXT,
    );
    let g = elided(ui, &sub.0, font::sans(11.0), sub.1, w - 20.0);
    let sub_rect = Rect::from_min_size(pos2(rect.left() + 12.0, rect.top() + 29.0), g.size());
    ui.painter().galley(sub_rect.min, g, sub.1);
    let clicked = resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked();
    let on_sub = clicked
        && ui
            .ctx()
            .pointer_interact_pos()
            .is_some_and(|p| sub_rect.expand(4.0).contains(p));
    (clicked, on_sub)
}

/// `acme/shop-backend-api ▾`: typed, or picked from the account's list.
fn repo_combo(ui: &mut Ui, d: &mut GitConnectDialog, w: f32, signed_in: bool) {
    let resp = input(ui, &mut d.repo, w, true, "owner/repository");
    if !signed_in {
        return;
    }
    let popup = ui.make_persistent_id("repo_combo");
    if resp.gained_focus() || resp.changed() {
        ui.memory_mut(|m| m.open_popup(popup));
    }
    let query = d.repo.trim().to_lowercase();
    let items: Vec<(String, Option<bool>)> = d
        .repos
        .items
        .iter()
        .filter(|r| query.is_empty() || r.path.to_lowercase().contains(&query))
        .take(30)
        .map(|r| (r.path.clone(), r.funnel))
        .collect();
    let mut picked = None;
    egui::popup_below_widget(ui, popup, &resp, egui::PopupCloseBehavior::CloseOnClickOutside, |ui| {
        ui.set_width(w - 12.0);
        ui.spacing_mut().item_spacing.y = 0.0;
        if d.repos.loading {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(12.0).color(c::MUTED));
                muted(ui, "Loading repositories…");
            });
        } else if items.is_empty() {
            muted(ui, "No matching repositories.");
        }
        egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
            for (path, funnel) in &items {
                let (r, resp) = ui.allocate_exact_size(vec2(w - 12.0, 26.0), Sense::click());
                if resp.hovered() {
                    ui.painter().rect_filled(r, 3, c::INPUT);
                }
                let mut right = r.right() - 8.0;
                if *funnel == Some(true) {
                    right = ui
                        .painter()
                        .text(
                            pos2(r.right() - 8.0, r.center().y),
                            Align2::RIGHT_CENTER,
                            "Funnel",
                            font::sans(10.5),
                            c::OK,
                        )
                        .min
                        .x
                        - 8.0;
                }
                let g = crate::ui::kit::elided(ui, path, font::mono(12.0), c::TEXT, right - (r.left() + 8.0));
                ui.painter()
                    .galley(pos2(r.left() + 8.0, r.center().y - g.size().y / 2.0), g, c::TEXT);
                if resp.clicked() {
                    picked = Some(path.clone());
                }
            }
        });
    });
    if let Some(p) = picked {
        d.repo = p;
        ui.memory_mut(|m| m.close_popup());
    }
}

fn clone_tab(ui: &mut Ui, d: &mut GitConnectDialog, accounts: &[Account], out: &mut Vec<Action>) {
    list_branches_when_ready(ui, d, out);
    field_label(ui, "1 · Repository");
    ui.horizontal(|ui| {
        let labels: Vec<(Option<Provider>, String)> = Provider::ALL
            .iter()
            .map(|p| {
                let mark = if signed_in(accounts, *p).is_some() { " ✓" } else { "" };
                (Some(*p), format!("{}{mark}", p.name()))
            })
            .chain(std::iter::once((None, "URL".to_string())))
            .collect();
        let options: Vec<(Option<Provider>, &str)> = labels.iter().map(|(p, l)| (*p, l.as_str())).collect();
        let mut from = d.clone_from;
        if segmented(ui, &mut from, &options) {
            d.clone_from = from;
            d.clone_pick = None;
            d.repos = Default::default();
            out.push(Action::LoadRepos);
        }
        if let Some(a) = d.clone_from.and_then(|p| signed_in(accounts, p)) {
            let w = ui.available_width();
            input(
                ui,
                &mut d.clone_query,
                w,
                false,
                &format!("Search {}'s repositories…", a.user),
            );
        }
    });
    match d.clone_from {
        None => {
            let w = ui.available_width();
            if input(
                ui,
                &mut d.clone_url,
                w,
                true,
                "https://github.com/team/api.git  or  git@github.com:team/api.git",
            )
            .changed()
            {
                d.clone_url_edited = Some(std::time::Instant::now());
            }
            muted(ui, "HTTPS uses your signed-in account; SSH uses this computer's keys.");
        }
        Some(p) if signed_in(accounts, p).is_none() => {
            Frame::new()
                .fill(c::MAIN)
                .stroke(stroke(1.0, c::LINE))
                .corner_radius(4)
                .inner_margin(Margin::symmetric(14, 14))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        muted(ui, format!("Sign in to {} to see your repositories.", p.name()));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if primary_button_enabled(ui, "Sign in…", true).clicked() {
                                out.push(Action::OpenSignIn {
                                    provider: Some(p),
                                    server: None,
                                });
                            }
                        });
                    });
                });
        }
        Some(_) => repo_list(ui, d),
    }
    ui.label(
        RichText::new(
            "Repositories with Funnel files are listed first. Other repo? Choose URL and paste the HTTPS or SSH \
             address.",
        )
        .font(font::sans(11.0))
        .color(c::DIM),
    );

    ui.add_space(6.0);
    ui.horizontal(|ui| {
        let branch_w = 200.0;
        let w = ui.available_width() - branch_w - ui.spacing().item_spacing.x;
        ui.vertical(|ui| {
            ui.set_width(w);
            field_label(ui, "2 · Save to");
            ui.horizontal(|ui| {
                let fw = w - 86.0 - ui.spacing().item_spacing.x;
                folder_box(ui, &d.clone_folder.display().to_string(), fw);
                if secondary_button(ui, "Choose…").clicked() {
                    out.push(Action::ChooseCloneFolder);
                }
            });
        });
        ui.vertical(|ui| {
            ui.set_width(branch_w);
            field_label(ui, "Branch");
            branch_field(ui, d, branch_w);
        });
    });
    if let BranchList::Failed { error, .. } = &d.clone_branches {
        ui.label(
            RichText::new(format!(
                "Couldn’t list branches ({}). Type one, or leave it empty for the repository’s default.",
                short_error(error)
            ))
            .font(font::sans(11.0))
            .color(c::DIM),
        );
    }
    ui.add_space(6.0);
    banner(
        ui,
        BannerKind::Warning,
        "NOTE",
        "Environment values are never stored in Git. After opening, Funnel asks you to fill in the values you need.",
        None,
        None,
        false,
    );
}

fn repo_list(ui: &mut Ui, d: &mut GitConnectDialog) {
    let query = d.clone_query.trim().to_lowercase();
    Frame::new()
        .fill(c::MAIN)
        .stroke(stroke(1.0, c::LINE))
        .corner_radius(4)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            if d.repos.loading {
                Frame::new().inner_margin(Margin::same(14)).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.add(egui::Spinner::new().size(13.0).color(c::MUTED));
                        muted(ui, "Loading repositories…");
                    });
                });
                return;
            }
            if let Some(e) = &d.repos.error {
                Frame::new().inner_margin(Margin::same(14)).show(ui, |ui| {
                    ui.label(RichText::new(e).font(font::sans(12.0)).color(c::ERR));
                });
                return;
            }
            let items: Vec<_> = d
                .repos
                .items
                .iter()
                .filter(|r| query.is_empty() || r.path.to_lowercase().contains(&query))
                .cloned()
                .collect();
            if items.is_empty() {
                Frame::new().inner_margin(Margin::same(14)).show(ui, |ui| {
                    muted(ui, "No repositories match.");
                });
                return;
            }
            egui::ScrollArea::vertical().max_height(150.0).show(ui, |ui| {
                let w = ui.available_width();
                for r in items {
                    let selected = d.clone_pick.as_ref().is_some_and(|(p, _, _)| *p == r.path);
                    let (rect, resp) = ui.allocate_exact_size(vec2(w, 49.0), Sense::click());
                    if selected {
                        ui.painter().rect_filled(rect, 0, c::INPUT);
                        ui.painter()
                            .rect_filled(Rect::from_min_size(rect.min, vec2(2.0, rect.height())), 0, c::ACCENT);
                    } else if resp.hovered() {
                        ui.painter().rect_filled(rect, 0, c::PANEL);
                    }
                    let when = r.updated.map_or("—".to_string(), |t| format!("updated {}", ago(t)));
                    let when_x = ui
                        .painter()
                        .text(
                            pos2(rect.right() - 12.0, rect.top() + 16.0),
                            Align2::RIGHT_CENTER,
                            when,
                            font::sans(11.0),
                            c::DIM,
                        )
                        .min
                        .x;
                    let g = crate::ui::kit::elided(
                        ui,
                        &r.path,
                        font::mono_strong(12.5),
                        c::TEXT,
                        when_x - 12.0 - (rect.left() + 12.0),
                    );
                    ui.painter().galley(
                        pos2(rect.left() + 12.0, rect.top() + 16.0 - g.size().y / 2.0),
                        g,
                        c::TEXT,
                    );
                    let sub = match r.funnel {
                        Some(true) => "Funnel collection",
                        Some(false) => "No Funnel files found",
                        None => "Not checked",
                    };
                    ui.painter().text(
                        pos2(rect.left() + 12.0, rect.top() + 34.0),
                        Align2::LEFT_CENTER,
                        sub,
                        font::sans(11.0),
                        if r.funnel == Some(true) { c::SOFT } else { c::DIM },
                    );
                    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        d.clone_branch = r.default_branch.clone();
                        if let Some(parent) = d.clone_folder.parent() {
                            d.clone_folder = parent.join(r.path.rsplit('/').next().unwrap_or("repository"));
                        }
                        d.clone_pick = Some((r.path.clone(), r.clone_url.clone(), r.default_branch.clone()));
                    }
                }
            });
        });
}

/// Ask for the repository's branches once it is chosen: right away for a
/// repository from the list, after a short pause while a URL is typed.
fn list_branches_when_ready(ui: &Ui, d: &mut GitConnectDialog, out: &mut Vec<Action>) {
    let Some(url) = d.clone_source() else {
        if d.clone_branches != BranchList::Idle {
            d.clone_branches = BranchList::Idle;
        }
        return;
    };
    if d.clone_branches.url() == Some(url.as_str()) {
        return;
    }
    const REST: std::time::Duration = std::time::Duration::from_millis(600);
    let typed = d.clone_from.is_none();
    match d.clone_url_edited {
        Some(t) if typed && t.elapsed() < REST => ui.ctx().request_repaint_after(REST.saturating_sub(t.elapsed())),
        _ => {
            d.clone_branches = BranchList::Loading { url: url.clone() };
            out.push(Action::ListCloneBranches(url));
        }
    }
}

/// The Branch field: a dropdown of the repository's branches (the default
/// one marked and chosen), a spinner while they load, or a text field when
/// they can't be listed.
fn branch_field(ui: &mut Ui, d: &mut GitConnectDialog, width: f32) {
    match d.clone_branches.clone() {
        BranchList::Idle if d.clone_source().is_none() && d.clone_url.trim().is_empty() && d.clone_pick.is_none() => {
            disabled_box(ui, width, "Choose a repository first");
        }
        BranchList::Idle => {
            input(ui, &mut d.clone_branch, width, true, "main");
        }
        BranchList::Loading { .. } => {
            ui.horizontal(|ui| {
                ui.set_min_height(30.0);
                ui.add(egui::Spinner::new().size(12.0).color(c::MUTED));
                muted(ui, "Loading branches…");
            });
        }
        BranchList::Failed { .. } => {
            input(ui, &mut d.clone_branch, width, true, "main")
                .on_hover_text("Leave empty to get the repository’s default branch (usually main).");
        }
        BranchList::Loaded { branches, .. } if branches.is_empty() => {
            disabled_box(ui, width, "No branches yet");
        }
        BranchList::Loaded { branches, default, .. } => {
            let label = |b: &str| {
                if default.as_deref() == Some(b) {
                    format!("{b}  · default")
                } else {
                    b.to_string()
                }
            };
            let selected = if d.clone_branch.is_empty() {
                default.clone().unwrap_or_default()
            } else {
                d.clone_branch.clone()
            };
            egui::ComboBox::from_id_salt("clone_branch")
                .icon(crate::ui::kit::caret)
                .width(width)
                .truncate()
                .selected_text(RichText::new(label(&selected)).font(font::mono(font::BODY)))
                .show_ui(ui, |ui| {
                    ui.set_min_width(width);
                    if branches.len() > 8 {
                        input(ui, &mut d.clone_branch_query, width - 8.0, false, "Find a branch…");
                        ui.add_space(4.0);
                    }
                    let shown = crate::state::filter_branches(&branches, &d.clone_branch_query);
                    if shown.is_empty() {
                        muted(ui, "No branch matches.");
                    }
                    egui::ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
                        for b in shown {
                            let text = RichText::new(label(b)).font(font::mono(font::BODY));
                            if ui.selectable_label(*b == selected, text).clicked() {
                                d.clone_branch = b.clone();
                            }
                        }
                    });
                });
        }
    }
}

fn disabled_box(ui: &mut Ui, width: f32, text: &str) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 30.0), egui::Sense::hover());
    ui.painter()
        .rect(rect, 4, c::MAIN, stroke(1.0, c::LINE), egui::StrokeKind::Inside);
    ui.painter().text(
        rect.left_center() + egui::vec2(10.0, 0.0),
        egui::Align2::LEFT_CENTER,
        text,
        font::sans(12.0),
        c::DIM,
    );
}

/// The first line of Git's message, short enough for a hint.
fn short_error(error: &str) -> String {
    let line = error.lines().next().unwrap_or(error).trim().trim_end_matches('.');
    if line.chars().count() > 70 {
        format!("{}…", line.chars().take(70).collect::<String>())
    } else {
        line.to_string()
    }
}
