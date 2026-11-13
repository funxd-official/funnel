//! The Environments page: view one environment or Globals, switch the active
//! one (with a toast to undo or fill in), create environments (B2) and
//! variables (B3).

use super::Controller;
use crate::actions::Action;
use crate::state::{AppState, Dialog, EnvView, NewEnvironmentDialog, NewVariable, Section, Toast};
use funnel_domain::environment::variable_name_problem;
use funnel_domain::{EnvironmentId, Variable};
use std::time::{Duration, Instant};

/// Title of the toast after switching, so Undo and Fill in can close it.
const NOW_USING: &str = "Now using ";

/// What the page shows: the chosen view while it still exists, else the
/// active environment, else Globals.
pub fn viewed(state: &AppState) -> EnvView {
    match state.env_view.viewing {
        Some(EnvView::Env(id)) if state.envs.get(id).is_some() => EnvView::Env(id),
        Some(EnvView::Globals) => EnvView::Globals,
        _ => state
            .envs
            .active
            .filter(|id| state.envs.get(*id).is_some())
            .map_or(EnvView::Globals, EnvView::Env),
    }
}

pub(super) fn view(state: &mut AppState, view: EnvView) {
    state.section = Section::Env;
    if state.env_view.viewing != Some(view) {
        state.env_view.new_var = None;
        state.env_view.selected = None;
    }
    state.env_view.viewing = Some(view);
}

pub(super) fn use_env(state: &mut AppState, id: Option<EnvironmentId>) {
    let before = state.envs.active;
    if before == id {
        return;
    }
    state.envs.active = id;
    state.mark_envs_dirty();
    state.toasts.retain(|t| !t.title.starts_with(NOW_USING));
    let Some(env) = id.and_then(|id| state.envs.get(id)).cloned() else {
        state.toast("No environment: requests use Globals only");
        return;
    };
    let empty = state.envs.to_fill(env.id).len();
    let mut links = Vec::new();
    let detail = if empty > 0 {
        links.push(("Fill in".to_string(), Action::FillIn(env.id)));
        Some(format!("{empty} to fill · Requests that use them will fail."))
    } else {
        None
    };
    links.push(("Undo".to_string(), Action::UndoEnvSwitch(before)));
    state.toasts.push(Toast {
        title: format!("{NOW_USING}{}", env.name),
        detail,
        undo: None,
        action: None,
        created: Instant::now(),
        ttl: Duration::from_secs(6),
        error: false,
        links,
    });
}

pub(super) fn undo_switch(state: &mut AppState, id: Option<EnvironmentId>) {
    state.toasts.retain(|t| !t.title.starts_with(NOW_USING));
    state.envs.active = id;
    state.mark_envs_dirty();
}

pub(super) fn fill_in(state: &mut AppState, id: EnvironmentId) {
    state.toasts.retain(|t| !t.title.starts_with(NOW_USING));
    view(state, EnvView::Env(id));
    state.env_view.banner_closed = None;
    if let Some(first) = state.envs.to_fill(id).first() {
        state.env_view.focus_variable = Some(format!("value:{first}"));
    }
}

/// Open the active environment (or Globals) with `name`'s value focused.
pub(super) fn fill_variable(state: &mut AppState, name: &str) {
    let target = state.envs.active.map_or(EnvView::Globals, EnvView::Env);
    view(state, target);
    state.env_view.banner_closed = None;
    state.env_view.focus_variable = Some(format!("value:{name}"));
}

pub(super) fn open_new_environment(state: &mut AppState) {
    state.section = Section::Env;
    state.dialog = Some(Dialog::NewEnvironment(NewEnvironmentDialog {
        name: String::new(),
        host: String::new(),
        color: "amber".into(),
        protected: false,
        use_now: true,
        error: None,
    }));
}

/// Why `name` can't be a new environment, or `None`.
pub fn environment_name_problem(state: &AppState, name: &str) -> Option<String> {
    let name = name.trim();
    if name.is_empty() {
        return Some("Give the environment a name.".into());
    }
    state
        .envs
        .environments
        .iter()
        .find(|e| e.name.eq_ignore_ascii_case(name))
        .map(|e| format!("There's already an environment called {}.", e.name))
}

pub(super) fn create_environment(state: &mut AppState) {
    let Some(Dialog::NewEnvironment(d)) = &mut state.dialog else {
        return;
    };
    let name = d.name.trim().to_string();
    let (host, color, protected, use_now) = (d.host.trim().to_string(), d.color.clone(), d.protected, d.use_now);
    if let Some(problem) = environment_name_problem(state, &name) {
        if let Some(Dialog::NewEnvironment(d)) = &mut state.dialog {
            d.error = Some(problem);
        }
        return;
    }
    state.dialog = None;
    let before = state.envs.active;
    let id = state.envs.add_environment(&name);
    // `add_environment` makes the first one active; the dialog decides.
    state.envs.active = before;
    if let Some(e) = state.envs.environments.iter_mut().find(|e| e.id == id) {
        // Amber is the default: nothing to write to the shared file.
        e.color = if color == "amber" { String::new() } else { color };
        e.protected = protected;
    }
    if !host.is_empty() {
        if !state.envs.variables.iter().any(|v| v.name == "host") {
            let mut v = Variable::new("host");
            v.description = "Server address".into();
            state.envs.variables.push(v);
        }
        state.envs.type_value(Some(id), "host", &host);
    }
    state.mark_envs_dirty();
    view(state, EnvView::Env(id));
    if use_now {
        use_env(state, Some(id));
    } else {
        state.toast(format!("Created {name}"));
    }
}

pub(super) fn start_new_variable(state: &mut AppState) {
    state.section = Section::Env;
    if state.env_view.new_var.is_none() {
        state.env_view.new_var = Some(NewVariable::default());
    }
    state.env_view.focus_variable = Some("new:name".into());
}

pub(super) fn save_new_variable(state: &mut AppState) {
    let Some(draft) = &state.env_view.new_var else {
        return;
    };
    let view = viewed(state);
    let name = draft.name.trim().to_string();
    let taken = |n: &str| match view {
        // A Globals value for an environment variable is allowed: the
        // environment's own value wins.
        EnvView::Globals => state
            .envs
            .variables
            .iter()
            .any(|v| v.name == n && (v.in_globals || !v.global.is_empty())),
        EnvView::Env(_) => state.envs.variables.iter().any(|v| v.name == n),
    };
    if let Some(problem) = variable_name_problem(&name, taken) {
        if let Some(d) = &mut state.env_view.new_var {
            d.error = Some(problem);
        }
        state.env_view.focus_variable = Some("new:name".into());
        return;
    }
    let Some(draft) = state.env_view.new_var.take() else {
        return;
    };
    match view {
        EnvView::Env(id) => {
            let mut v = Variable::new(&name);
            v.secret = draft.secret;
            if !draft.value.is_empty() {
                v.values.insert(id, draft.value);
            }
            state.envs.variables.push(v);
        }
        EnvView::Globals => match state.envs.variables.iter_mut().find(|v| v.name == name) {
            Some(v) => {
                v.global = draft.value;
                v.secret |= draft.secret;
            }
            None => {
                let mut v = Variable::new(&name);
                v.secret = draft.secret;
                v.in_globals = true;
                v.global = draft.value;
                state.envs.variables.push(v);
            }
        },
    }
    state.env_view.selected = Some(name);
    state.mark_envs_dirty();
}

impl Controller {
    /// Import .env when there's no environment yet: one named after the
    /// file (`.env.uat` → `uat`), viewed and made active.
    pub(super) fn import_dotenv_new(&mut self, state: &mut AppState) {
        let Some(path) = rfd::FileDialog::new().pick_file() else {
            return;
        };
        let id = state.envs.add_environment(name_from_file(&path));
        view(state, EnvView::Env(id));
        self.import_dotenv_from(state, id, path);
    }
}

/// `.env.uat` → `uat`, `staging.env` → `staging`, `.env` → `Imported`.
fn name_from_file(path: &std::path::Path) -> String {
    let file = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = file
        .trim_start_matches(".env")
        .trim_end_matches(".env")
        .trim_matches('.');
    if name.is_empty() {
        "Imported".into()
    } else {
        name.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_imported_file_names_its_environment() {
        assert_eq!(name_from_file(std::path::Path::new("/x/.env.uat")), "uat");
        assert_eq!(name_from_file(std::path::Path::new("/x/staging.env")), "staging");
        assert_eq!(name_from_file(std::path::Path::new("/x/.env")), "Imported");
    }

    #[test]
    fn switching_says_what_to_fill_and_undo_goes_back_quietly() {
        let mut state = AppState::new(Vec::new(), Default::default(), Default::default(), String::new());
        let testing = state.envs.add_environment("Testing");
        let bl = state.envs.add_environment("Business-Logic-v2");
        state.envs.variables.push(Variable::new("token"));
        state.envs.type_value(Some(testing), "token", "t");
        use_env(&mut state, Some(bl));
        let t = state.toasts.last().unwrap();
        assert_eq!(t.title, "Now using Business-Logic-v2");
        assert_eq!(
            t.detail.as_deref(),
            Some("1 to fill · Requests that use them will fail.")
        );
        assert_eq!(
            t.links.iter().map(|l| l.0.as_str()).collect::<Vec<_>>(),
            ["Fill in", "Undo"]
        );
        undo_switch(&mut state, Some(testing));
        assert_eq!(state.envs.active, Some(testing));
        assert!(
            state.toasts.iter().all(|t| !t.title.starts_with(NOW_USING)),
            "no second toast"
        );
        use_env(&mut state, Some(testing));
        assert!(state.toasts.is_empty(), "already active: nothing to say");
    }

    #[test]
    fn viewing_an_environment_leaves_the_active_one() {
        let mut state = AppState::new(Vec::new(), Default::default(), Default::default(), String::new());
        let testing = state.envs.add_environment("Testing");
        let bl = state.envs.add_environment("Business-Logic-v2");
        view(&mut state, EnvView::Env(bl));
        assert_eq!(viewed(&state), EnvView::Env(bl));
        assert_eq!(state.envs.active, Some(testing));
        state.envs.remove_environment(bl);
        assert_eq!(
            viewed(&state),
            EnvView::Env(testing),
            "a deleted view falls back to the active one"
        );
    }

    #[test]
    fn used_in_reads_spaces_like_sending_and_counts_unsaved_edits() {
        use funnel_domain::{Collection, HttpRequest, Node, Request, RequestKind};
        let http = |url: &str| {
            RequestKind::Http(HttpRequest {
                url: url.into(),
                ..Default::default()
            })
        };
        let mut c = Collection::new("Shop");
        let spaced = Request::new("Spaced", http("{{ TokenAuth }}/a"));
        let plain = Request::new("Plain", http("https://x/b"));
        c.nodes.push(Node::Request(spaced));
        c.nodes.push(Node::Request(plain.clone()));
        let cid = c.id;
        let mut state = AppState::new(vec![c], Default::default(), Default::default(), String::new());
        assert_eq!(crate::controller::variable_users(&state, "TokenAuth"), ["Spaced"]);
        // An open tab's unsaved edit counts too.
        let mut draft = plain;
        draft.kind = http("{{TokenAuth}}/b");
        state
            .tabs
            .push(crate::state::Tab::new(crate::state::TabId(1), cid, draft, false));
        assert_eq!(
            crate::controller::variable_users(&state, "TokenAuth"),
            ["Spaced", "Plain"]
        );
        assert!(
            crate::controller::variable_users(&state, "Token").is_empty(),
            "whole names only"
        );
    }
}
