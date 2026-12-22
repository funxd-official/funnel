//! Right-click on a response line: Capture to variable… (once, or as a rule)
//! and Capture on every send.

use super::requests::apply_captures;
use crate::state::{AppState, Dialog, GrpcPane, HttpPane, RunState, SaveVariableDialog, Tab, TabId};
use funnel_domain::env_save::{suggested_name, value_of, EnvSave, SaveFrom, SaveOutcome};
use funnel_domain::RequestKind;

pub(super) fn ask_save_variable(state: &mut AppState, tab: TabId, path: String) {
    let name = suggested_name(&path);
    state.dialog = Some(Dialog::SaveVariable(SaveVariableDialog {
        tab,
        path,
        name,
        every_send: false,
    }));
}

pub(super) fn confirm_save_variable(state: &mut AppState) {
    let Some(Dialog::SaveVariable(d)) = state.dialog.take() else {
        return;
    };
    let name = d.name.trim().to_string();
    let Some(value) = current_value(state, d.tab, &d.path) else {
        state.toast_error("That value isn't in the response any more.");
        return;
    };
    if d.every_send && funnel_domain::env_save::valid_variable(&name) {
        add_rule(state, d.tab, &name, &d.path);
    }
    let env = state.envs.active_env().map(|e| e.id);
    let from = request_name(state, d.tab);
    apply_captures(state, vec![SaveOutcome::Saved { variable: name, value }], env, &from);
}

fn request_name(state: &AppState, tab: TabId) -> String {
    state
        .tabs
        .iter()
        .find(|t| t.id == tab)
        .map(|t| t.draft.name.clone())
        .unwrap_or_default()
}

/// Add `name ← body path` (the last key as the name) and save it now too.
pub(super) fn add_save_rule(state: &mut AppState, tab: TabId, path: &str) {
    let Some(t) = state.tab_mut(tab) else {
        return;
    };
    let existing = t
        .draft
        .captures
        .iter()
        .find(|r| r.from == SaveFrom::Body && r.path.trim() == path)
        .map(|r| r.variable.clone());
    let name = match existing {
        Some(name) => {
            show_rules(t);
            state.toast(format!("Already captured as {name} on every send."));
            return;
        }
        None => unused_name(t, &suggested_name(path)),
    };
    add_rule(state, tab, &name, path);
    if let Some(value) = current_value(state, tab, path) {
        let env = state.envs.active_env().map(|e| e.id);
        let from = request_name(state, tab);
        apply_captures(state, vec![SaveOutcome::Saved { variable: name, value }], env, &from);
    }
}

/// A rule for `name` is replaced (one source per variable), else added.
fn add_rule(state: &mut AppState, tab: TabId, name: &str, path: &str) {
    let Some(t) = state.tab_mut(tab) else {
        return;
    };
    let rule = EnvSave::new(name, path);
    match t.draft.captures.iter_mut().find(|r| r.variable.trim() == name) {
        Some(r) => *r = rule,
        None => t.draft.captures.push(rule),
    }
    show_rules(t);
}

fn show_rules(t: &mut Tab) {
    match t.draft.kind {
        RequestKind::Http(_) => t.view.http_pane = HttpPane::Capture,
        RequestKind::Grpc(_) => t.view.grpc_pane = GrpcPane::Capture,
        RequestKind::WebSocket(_) => {}
    }
}

/// `id`, or `id_2` when another rule already writes `id`.
fn unused_name(t: &Tab, base: &str) -> String {
    let taken = |n: &str| t.draft.captures.iter().any(|r| r.variable.trim() == n);
    if !taken(base) {
        return base.to_string();
    }
    (2..)
        .map(|i| format!("{base}_{i}"))
        .find(|n| !taken(n))
        .unwrap_or_else(|| base.to_string())
}

fn current_value(state: &AppState, tab: TabId, path: &str) -> Option<String> {
    let t = state.tabs.iter().find(|t| t.id == tab)?;
    match &t.view.run {
        RunState::Done(r) => value_of(SaveFrom::Body, path, r),
        _ => None,
    }
}
