//! The Scripts tab: which scripts may run, and what they set.

use super::Controller;
use crate::runtime::AppEvent;
use crate::state::{AppState, Dialog, GoStatus, Tab, TabId};
use funnel_domain::{EnvironmentId, ScriptStage};

fn slot(stage: ScriptStage) -> usize {
    match stage {
        ScriptStage::PreRequest => 0,
        ScriptStage::PostResponse => 1,
    }
}

impl Controller {
    /// What the user types is theirs. An edit of a script that still needs
    /// approval doesn't approve the rest of it.
    pub(super) fn script_typed(&mut self, state: &mut AppState, tab: TabId, stage: ScriptStage, before: &str) {
        let runner = self.services.requests.scripts();
        let Some(tab) = state.tab_mut(tab) else { return };
        let typed = &mut tab.view.typed_scripts[slot(stage)];
        let own = before.trim().is_empty() || typed.as_deref() == Some(before) || runner.is_trusted(before);
        *typed = own.then(|| tab.draft.scripts.get(stage).to_string());
    }

    /// Remember the scripts written in this tab as approved.
    pub(super) fn trust_typed(&self, tab: &Tab) {
        for stage in ScriptStage::ALL {
            let code = tab.draft.scripts.active(stage);
            if code.is_some() && tab.view.typed_scripts[slot(stage)].as_deref() == code {
                self.services.requests.scripts().trust(code.unwrap_or_default());
            }
        }
    }

    /// The scripts of a tab that can't run before the user has seen them.
    pub(super) fn unapproved_scripts(&self, tab: &Tab) -> Vec<(ScriptStage, String)> {
        ScriptStage::ALL
            .into_iter()
            .filter_map(|stage| Some((stage, tab.draft.scripts.active(stage)?.to_string())))
            .filter(|(_, code)| !self.services.requests.scripts().is_trusted(code))
            .collect()
    }

    pub(super) fn approve_scripts(&mut self, state: &mut AppState) {
        if let Some(Dialog::ApproveScripts { tab, scripts }) = state.dialog.take() {
            // Exactly the text that was shown.
            for (_, code) in &scripts {
                self.services.requests.scripts().trust(code);
            }
            self.send(state, tab, false);
        }
    }

    pub(super) fn check_go(&mut self, state: &mut AppState) {
        if state.go == GoStatus::Checking {
            return;
        }
        state.go = GoStatus::Checking;
        let runner = self.services.requests.scripts().clone();
        let emitter = self.runtime.emitter();
        self.runtime
            .spawn_blocking(move || emitter.emit(AppEvent::GoChecked(runner.toolchain())));
    }
}

/// Save what `pm.Environment` set into the environment the request was sent with.
pub(super) fn apply_environment(state: &mut AppState, values: &[(String, String)], env: Option<EnvironmentId>) {
    if values.is_empty() {
        return;
    }
    let Some(env) = env.filter(|id| state.envs.get(*id).is_some()) else {
        state.toast_error("No environment is active, so what the script set wasn't saved. Choose one in Env.");
        return;
    };
    let mut invalid = Vec::new();
    let mut changed = false;
    for (name, value) in values {
        if !funnel_domain::env_save::valid_variable(name) {
            invalid.push(format!("\"{name}\""));
            continue;
        }
        let old = state
            .envs
            .variables
            .iter()
            .find(|v| v.name == name.trim())
            .map(|v| v.value_in(env).to_string());
        // Unset of a variable that isn't there doesn't make one.
        if old.as_deref().unwrap_or_default() != value {
            state.envs.set_value(env, name, value);
            changed = true;
        }
    }
    if changed {
        state.mark_envs_dirty();
    }
    if !invalid.is_empty() {
        state.toast_error(format!("Not a valid variable name: {}", invalid.join(", ")));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use funnel_domain::{EnvironmentSet, Settings};

    #[test]
    fn values_land_in_the_environment_of_the_send() {
        let mut envs = EnvironmentSet::default();
        let qa = envs.add_environment("qa");
        let prod = envs.add_environment("prod");
        envs.active = Some(prod);
        let mut state = AppState::new(Vec::new(), envs, Settings::default(), String::new());
        let set = |n: &str, v: &str| (n.to_string(), v.to_string());
        let values = [set("id", "1"), set("id", "2"), set("gone", ""), set("bad name", "x")];
        apply_environment(&mut state, &values, Some(qa));
        assert_eq!(state.envs.variables.len(), 1);
        assert_eq!(state.envs.variables[0].value_in(qa), "2");
        assert_eq!(state.envs.variables[0].value_in(prod), "");
        assert!(state.dirty.envs);
        assert_eq!(state.toasts.len(), 1, "the invalid name is reported");
        apply_environment(&mut state, &values[..1], None);
        assert_eq!(state.envs.variables[0].value_in(qa), "2");
    }
}
