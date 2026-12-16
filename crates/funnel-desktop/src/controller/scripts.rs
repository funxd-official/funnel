//! Request scripts around a send: Before request (it can change the request,
//! skip it or stop it) and After response (tests, saved values). The Console
//! keeps the last run.

use super::Controller;
use crate::state::{AppState, ConsoleKind, ConsoleLine, ResponsePane, ScriptFailure, StatusKind, TabId};
use funnel_domain::script::{Phase, ScriptInput, ScriptOutput, ScriptRequest, ScriptResponse};
use funnel_domain::{EnvironmentId, Request, Response, Variable};

/// What the Before request script decided.
pub(super) enum Before {
    /// Send it, with these changes for this send only.
    Send {
        request: Option<ScriptRequest>,
        local: Vec<(String, String)>,
    },
    /// It threw or skipped: nothing is sent.
    Stop,
}

impl Controller {
    pub(super) fn run_before(&mut self, state: &mut AppState, tab_id: TabId) -> Before {
        let Some(request) = state.tabs.iter().find(|t| t.id == tab_id).map(|t| t.draft.clone()) else {
            return Before::Stop;
        };
        if request.scripts.before.trim().is_empty() {
            if let Some(t) = state.tab_mut(tab_id) {
                t.view.console.clear();
                t.view.script_failed = None;
            }
            return Before::Send {
                request: None,
                local: Vec::new(),
            };
        }
        let out = self.services.scripts.run(
            Phase::Before,
            &input(state, &request, None, Phase::Before, state.envs.active),
        );
        let mut lines = apply(state, Phase::Before, &out, &request.name, state.envs.active);
        // The message as the Console has it: secrets hidden.
        let shown = lines
            .iter()
            .rfind(|l| l.kind == ConsoleKind::Error)
            .map(|l| l.text.clone());
        let failed = out.error.as_ref().map(|e| ScriptFailure {
            message: shown.unwrap_or_else(|| e.message.clone()),
            line: e.line,
            fill: out.empty_reads.first().cloned(),
            env: state.envs.active_env().map_or("Globals".into(), |e| e.name.clone()),
        });
        let stop = failed.is_some() || out.skip;
        if stop {
            lines.push(ConsoleLine {
                phase: "request",
                kind: ConsoleKind::NotSent,
                text: if failed.is_some() {
                    "Not sent".into()
                } else {
                    "Skipped by the script".into()
                },
                detail: String::new(),
            });
        }
        let Some(tab) = state.tab_mut(tab_id) else {
            return Before::Stop;
        };
        tab.view.console = lines;
        tab.view.script_failed = failed.clone();
        if stop {
            tab.view.run = crate::state::RunState::Idle;
            tab.view.response_pane = ResponsePane::Console;
            if failed.is_some() {
                state.set_status("Last request not sent", StatusKind::Error);
            } else {
                state.set_status("Request skipped by its script", StatusKind::Normal);
            }
            return Before::Stop;
        }
        Before::Send {
            request: out.request,
            local: out.local_sets,
        }
    }
}

/// What a Before request script changed, onto the copy being sent (the
/// request in the tab stays as written).
/// After response: tests and saved values go to the Console (and the
/// environment); the response is shown either way.
pub(super) fn run_after(
    runner: &dyn funnel_application::ports::ScriptRunner,
    state: &mut AppState,
    tab_id: TabId,
    response: &Response,
    env: Option<EnvironmentId>,
) {
    let Some(request) = state.tabs.iter().find(|t| t.id == tab_id).map(|t| t.draft.clone()) else {
        return;
    };
    if request.scripts.after.trim().is_empty() {
        return;
    }
    let out = runner.run(Phase::After, &input(state, &request, Some(response), Phase::After, env));
    let lines = apply(state, Phase::After, &out, &request.name, env);
    let failed = out.error.is_some() || out.tests.iter().any(|t| !t.passed);
    if let Some(tab) = state.tab_mut(tab_id) {
        tab.view.console.extend(lines);
        // A failing test or script is worth a look; a clean run stays on the body.
        if failed {
            tab.view.response_pane = ResponsePane::Console;
        }
    }
}

fn input(
    state: &AppState,
    request: &Request,
    response: Option<&Response>,
    phase: Phase,
    env: Option<EnvironmentId>,
) -> ScriptInput {
    let active = env;
    let vars = state
        .envs
        .variables
        .iter()
        .map(|v| (v.name.clone(), v.effective(active).to_string()))
        .collect();
    let globals = state
        .envs
        .global_variables()
        .map(|v| (v.name.clone(), v.global.clone()))
        .collect();
    ScriptInput {
        code: match phase {
            Phase::Before => request.scripts.before.clone(),
            Phase::After => request.scripts.after.clone(),
        },
        vars,
        globals,
        environment: env
            .and_then(|id| state.envs.get(id))
            .map(|e| e.name.clone())
            .unwrap_or_default(),
        request: ScriptRequest::of(request),
        response: response.map(ScriptResponse::of),
    }
}

/// Save what a script set: env values (marked auto, from `from`) into
/// `env`, Globals. Returns `env` unless it was deleted meanwhile.
pub(super) fn save_sets(
    state: &mut AppState,
    out: &ScriptOutput,
    from: &str,
    env: Option<EnvironmentId>,
) -> Option<EnvironmentId> {
    // A deleted environment gets nothing.
    let env = env.filter(|id| state.envs.get(*id).is_some());
    if let Some(env) = env {
        for (name, value) in &out.sets {
            state.envs.set_value(env, name, value);
            if let Some(v) = state.envs.variables.iter_mut().find(|v| &v.name == name) {
                v.auto.insert(
                    env,
                    funnel_domain::environment::AutoSource {
                        from: from.to_string(),
                        at: chrono::Utc::now(),
                    },
                );
            }
        }
    }
    for (name, value) in &out.global_sets {
        match state.envs.variables.iter_mut().find(|v| &v.name == name) {
            Some(v) => v.global = value.clone(),
            None => {
                let mut v = Variable::new(name);
                // The same rule as an environment set: a token stays in the keychain.
                v.secret = funnel_domain::environment::looks_secret(name);
                v.in_globals = true;
                v.global = value.clone();
                state.envs.variables.push(v);
            }
        }
    }
    if (!out.sets.is_empty() && env.is_some()) || !out.global_sets.is_empty() {
        state.mark_envs_dirty();
    }
    env
}

/// Save what the script set (env values marked auto, from this request;
/// Globals) and turn the output into Console lines, with secrets as ••••.
fn apply(
    state: &mut AppState,
    phase: Phase,
    out: &ScriptOutput,
    from: &str,
    env: Option<EnvironmentId>,
) -> Vec<ConsoleLine> {
    // Secrets as they were when the script read them, and (below) as it left
    // them: one it replaced and then logged is still a secret.
    let before = state.envs.scope();
    let env = save_sets(state, out, from, env);
    let label = phase.label();
    let line = |kind, text: String, detail: String| ConsoleLine {
        phase: label,
        kind,
        text,
        detail,
    };
    let mut lines = Vec::new();
    let scope = state.envs.scope();
    let mask = |text: &str| scope.mask(&before.mask(text));
    let shown = |state: &AppState, name: &str, value: &str| {
        if state.envs.variables.iter().any(|v| v.name == name && v.secret) {
            "••••".to_string()
        } else {
            mask(value)
        }
    };
    let env = env
        .and_then(|id| state.envs.get(id))
        .map_or("no environment".into(), |e| e.name.clone());
    for (sets, to) in [
        (&out.sets, env.as_str()),
        (&out.global_sets, "Globals"),
        (&out.local_sets, "this send only"),
    ] {
        for (name, value) in sets {
            let v = shown(state, name, value);
            lines.push(line(
                ConsoleKind::Set,
                format!("{{{{{name}}}}} = {v}"),
                format!("→ {to}"),
            ));
        }
    }
    if let Some(r) = &out.request {
        lines.push(line(
            ConsoleKind::Change,
            format!("{} {}", r.method, mask(&r.url)),
            format!("{} headers · this send only", r.headers.len()),
        ));
    }
    for log in &out.logs {
        lines.push(line(ConsoleKind::Log, mask(log), String::new()));
    }
    for t in &out.tests {
        match (t.passed, t.message.as_str()) {
            (true, "skipped") => lines.push(line(ConsoleKind::Skip, t.name.clone(), "skipped".into())),
            (true, _) => lines.push(line(ConsoleKind::Pass, t.name.clone(), String::new())),
            (false, _) => lines.push(line(ConsoleKind::Fail, t.name.clone(), mask(&t.message))),
        }
    }
    if let Some(e) = &out.error {
        let at = e.line.map(|n| format!("{label}.js:{n}")).unwrap_or_default();
        lines.push(line(ConsoleKind::Error, mask(&e.message), at));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_global_named_like_a_token_is_a_secret() {
        let mut state = AppState::new(Vec::new(), Default::default(), Default::default(), String::new());
        let out = ScriptOutput {
            global_sets: vec![("access_token".into(), "t-1".into()), ("region".into(), "eu".into())],
            ..Default::default()
        };
        let active = state.envs.active;
        apply(&mut state, Phase::After, &out, "Login", active);
        let secret = |n: &str| state.envs.variables.iter().find(|v| v.name == n).unwrap().secret;
        assert!(secret("access_token"));
        assert!(!secret("region"));
    }

    #[test]
    fn a_secret_the_script_replaced_is_still_hidden_in_what_it_says() {
        let mut state = AppState::new(Vec::new(), Default::default(), Default::default(), String::new());
        let env = state.envs.add_environment("Staging");
        state.envs.set_value(env, "token", "old-secret-value");
        let out = ScriptOutput {
            sets: vec![("token".into(), "new-secret-value".into())],
            logs: vec!["old=old-secret-value new=new-secret-value".into()],
            error: Some(funnel_domain::script::ScriptError {
                message: "token was old-secret-value".into(),
                line: None,
            }),
            ..Default::default()
        };
        let lines = apply(&mut state, Phase::Before, &out, "Login", Some(env));
        let shown: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
        assert!(shown.iter().all(|t| !t.contains("secret-value")), "{shown:?}");
        assert!(shown.iter().any(|t| t.starts_with("token was ")), "{shown:?}");
    }

    #[test]
    fn an_after_script_saves_into_the_environment_it_was_sent_with() {
        let mut state = AppState::new(Vec::new(), Default::default(), Default::default(), String::new());
        let staging = state.envs.add_environment("Staging");
        let prod = state.envs.add_environment("Production");
        // Sent with Staging; Production was chosen while the response was on its way.
        state.envs.active = Some(prod);
        let out = ScriptOutput {
            sets: vec![("token".into(), "t-1".into())],
            ..Default::default()
        };
        let lines = apply(&mut state, Phase::After, &out, "Login", Some(staging));
        let token = state.envs.variables.iter().find(|v| v.name == "token").unwrap();
        assert_eq!(token.value_in(staging), "t-1");
        assert_eq!(token.value_in(prod), "");
        assert!(
            lines.iter().any(|l| l.detail.contains("Staging")),
            "{:?}",
            lines.iter().map(|l| &l.detail).collect::<Vec<_>>()
        );
    }
}
