//! Sending requests, cancelling them and WebSocket sessions.

use super::Controller;
use crate::runtime::AppEvent;
use crate::state::{AppState, CommandDialog, Dialog, RunState, StatusKind, TabId, WsDir, WsStatus};
use funnel_application::import::curl;
use funnel_application::ports::{Phase, ProgressSink, WsConnection, WsEvent, WsEventSink};
use funnel_application::services::prepare::{prepare_grpc, prepare_http};
use funnel_application::{SendContext, Sent};
use funnel_domain::env_save::{self, SaveOutcome};
use funnel_domain::{RequestError, RequestKind, ScriptStage, VariableScope};
use std::sync::Arc;
use std::time::Instant;

impl Controller {
    pub(super) fn send(&mut self, state: &mut AppState, tab_id: TabId, confirmed: bool) {
        let Some(tab) = state.tabs.iter().find(|t| t.id == tab_id) else {
            return;
        };
        if tab.is_sending() {
            return;
        }
        if matches!(tab.draft.kind, RequestKind::WebSocket(_)) {
            return if tab.view.ws.conn.is_some() {
                self.ws_send(state, tab_id)
            } else {
                self.ws_connect(state, tab_id)
            };
        }
        self.trust_typed(tab);
        let unapproved = self.unapproved_scripts(tab);
        if !unapproved.is_empty() {
            state.dialog = Some(Dialog::ApproveScripts {
                tab: tab_id,
                scripts: unapproved,
            });
            return;
        }
        if !confirmed && state.settings.confirm_production && tab.draft.is_mutating() {
            if let Some(env) = state.envs.active_env().filter(|e| e.protected) {
                let method = match &tab.draft.kind {
                    RequestKind::Http(h) => h.method.as_str().to_string(),
                    _ => "this call".into(),
                };
                state.dialog = Some(Dialog::ConfirmProduction {
                    tab: tab_id,
                    method,
                    env: env.name.clone(),
                });
                return;
            }
        }

        let request = tab.draft.clone();
        let name = request.name.clone();
        let ctx = SendContext {
            scope: state.envs.scope(),
            settings: state.settings.clone(),
            environment: state.envs.active_env().map(|e| e.name.clone()),
        };
        let env = state.envs.active_env().map(|e| e.id);
        let job = state.next_job_id();
        let service = self.services.requests.clone();
        let emitter = self.runtime.emitter();
        let progress_emitter = emitter.clone();
        let progress: ProgressSink = Arc::new(move |phase| {
            progress_emitter.emit(AppEvent::Progress {
                tab: tab_id,
                job,
                phase,
            })
        });
        let handle = self.runtime.spawn(async move {
            let sent = Box::new(service.send(request, ctx, progress).await);
            emitter.emit(AppEvent::Finished { tab: tab_id, job, sent });
        });

        if let Some(tab) = state.tab_mut(tab_id) {
            tab.preview = false;
            tab.view.banner_closed = false;
            tab.view.show_full_body = false;
            tab.view.scripts = Default::default();
            tab.view.response_pane = crate::state::ResponsePane::Body;
            tab.view.run = RunState::Sending {
                job,
                started: Instant::now(),
                env,
                phases: Vec::new(),
                handle,
            };
        }
        state.set_status(format!("Sending {name}…"), StatusKind::Busy);
    }

    pub(super) fn cancel(&mut self, state: &mut AppState, tab_id: TabId) {
        let Some(tab) = state.tab_mut(tab_id) else {
            return;
        };
        if let RunState::Sending { handle, .. } = &tab.view.run {
            handle.abort();
            tab.view.run = RunState::Failed(RequestError::Cancelled);
            state.set_status("Request cancelled", StatusKind::Normal);
        }
    }

    pub(super) fn retry_with_timeout(&mut self, state: &mut AppState, tab_id: TabId, secs: u32) {
        if let Some(tab) = state.tab_mut(tab_id) {
            match &mut tab.draft.kind {
                RequestKind::Http(h) => h.options.timeout_secs = Some(secs),
                RequestKind::Grpc(g) => g.timeout_secs = Some(secs),
                RequestKind::WebSocket(_) => {}
            }
        }
        self.send(state, tab_id, false);
    }

    pub(super) fn ws_connect(&mut self, state: &mut AppState, tab_id: TabId) {
        let scope = state.envs.scope();
        let keep = state.settings.ws_keep_messages;
        let Some(tab) = state.tab_mut(tab_id) else {
            return;
        };
        let RequestKind::WebSocket(ws) = &tab.draft.kind else {
            return;
        };
        if tab.view.ws.is_live() {
            return;
        }
        let request = ws.clone();
        let url = scope.mask(&scope.clone().preview().interpolate(&request.url).0);
        tab.preview = false;
        tab.view.ws.attempt += 1;
        let attempt = tab.view.ws.attempt;
        tab.view.ws.status = WsStatus::Connecting;
        tab.view
            .ws
            .push(WsDir::Info, format!("Connecting to {url}"), chrono::Local::now(), keep);

        let service = self.services.requests.clone();
        let emitter = self.runtime.emitter();
        let events_emitter = emitter.clone();
        self.runtime.spawn(async move {
            let events: WsEventSink = Arc::new(move |event| {
                events_emitter.emit(AppEvent::Ws {
                    tab: tab_id,
                    attempt,
                    event,
                })
            });
            let result = service.connect_ws(&request, &scope, events).await;
            emitter.emit(AppEvent::WsConnected {
                tab: tab_id,
                attempt,
                result,
            });
        });
    }

    pub(super) fn ws_disconnect(&mut self, state: &mut AppState, tab_id: TabId) {
        if let Some(tab) = state.tab_mut(tab_id) {
            if let Some(conn) = tab.view.ws.conn.take() {
                conn.close();
            }
            if matches!(tab.view.ws.status, WsStatus::Connecting) {
                tab.view.ws.status = WsStatus::Closed {
                    reason: "Cancelled".into(),
                };
                // Whatever that attempt still reports is ignored.
                tab.view.ws.attempt += 1;
            }
        }
    }

    pub(super) fn ws_send(&mut self, state: &mut AppState, tab_id: TabId) {
        let keep = state.settings.ws_keep_messages;
        let scope = state.envs.scope();
        let Some(tab) = state.tab_mut(tab_id) else {
            return;
        };
        let RequestKind::WebSocket(ws) = &tab.draft.kind else {
            return;
        };
        let (text, missing) = scope.interpolate(&ws.compose);
        if !missing.is_empty() {
            let err = RequestError::UnresolvedVariables(missing).sentence();
            tab.view.ws.push(WsDir::Error, err, chrono::Local::now(), keep);
            return;
        }
        let Some(conn) = &tab.view.ws.conn else {
            tab.view.ws.push(
                WsDir::Error,
                "Not connected. Click Connect first.".into(),
                chrono::Local::now(),
                keep,
            );
            return;
        };
        match conn.send_text(text.clone()) {
            Ok(()) => tab
                .view
                .ws
                .push(WsDir::Sent, compact_json(&text), chrono::Local::now(), keep),
            Err(e) => tab.view.ws.push(WsDir::Error, e, chrono::Local::now(), keep),
        }
    }

    /// The request as a `curl` (REST) or `grpcurl` command, with the active
    /// environment's values. A variable without one stays `{{name}}`.
    fn command(&self, state: &AppState, tab_id: TabId) -> Result<CommandDialog, RequestError> {
        let Some(tab) = state.tabs.iter().find(|t| t.id == tab_id) else {
            return Err(RequestError::Cancelled);
        };
        let build = |scope: &VariableScope| match &tab.draft.kind {
            RequestKind::Http(h) => prepare_http(h, scope, &state.settings).map(|p| ("cURL", curl::to_curl(&p))),
            RequestKind::Grpc(g) => prepare_grpc(g, scope, &state.settings).map(|p| ("grpcurl", curl::to_grpcurl(&p))),
            RequestKind::WebSocket(_) => Err(RequestError::InvalidTarget(
                "A WebSocket connection has no cURL command.".into(),
            )),
        };
        let mut scope = state.envs.scope();
        let mut missing = Vec::new();
        let (tool, command) = match build(&scope) {
            Err(RequestError::UnresolvedVariables(names)) => {
                for name in &names {
                    scope.insert(name.clone(), format!("{{{{{name}}}}}"), false);
                }
                missing = names;
                build(&scope)?
            }
            done => done?,
        };
        let mut notes = Vec::new();
        if !missing.is_empty() {
            let names: Vec<String> = missing.iter().map(|n| format!("{{{{{n}}}}}")).collect();
            notes.push(format!("No value in the active environment: {}", names.join(", ")));
        }
        if scope.secret_values().iter().any(|v| command.contains(v.as_str())) {
            notes.push("Contains secret values: take them out before sharing it.".into());
        }
        if tab.draft.scripts.active(ScriptStage::PreRequest).is_some() {
            notes.push("What the pre-request script changes isn't included.".into());
        }
        Ok(CommandDialog { tool, command, notes })
    }

    pub(super) fn show_command(&mut self, state: &mut AppState, tab_id: TabId) {
        match self.command(state, tab_id) {
            Ok(d) => state.dialog = Some(Dialog::Command(d)),
            Err(e) => state.toast_error(e.sentence()),
        }
    }

    pub(super) fn copy_command(&mut self, state: &mut AppState, tab_id: TabId, ctx: &egui::Context) {
        match self.command(state, tab_id) {
            Ok(d) => {
                ctx.copy_text(d.command);
                state.toast(format!("Copied as {}", d.tool));
            }
            Err(e) => state.toast_error(e.sentence()),
        }
    }

    pub(super) fn save_response(&mut self, state: &mut AppState, tab_id: TabId) {
        let Some(tab) = state.tabs.iter().find(|t| t.id == tab_id) else {
            return;
        };
        let RunState::Done(resp) = &tab.view.run else {
            return;
        };
        // The body as Funnel has it (JSON pretty-printed); the extension follows the content-type.
        let live = crate::examples::live(resp);
        if let Some(path) = funnel_save_response::ui::pick_save_path(&live) {
            match funnel_save_response::export::save_to(&path, &live) {
                Ok(()) => state.toast(format!("Saved to {}", path.display())),
                Err(e) => state.toast_error(format!("Couldn't save: {e}")),
            }
        }
    }

    pub(super) fn fill_example(&mut self, state: &mut AppState, tab_id: TabId) {
        let protos = self.services.requests.protos().clone();
        let Some(tab) = state.tab_mut(tab_id) else {
            return;
        };
        if let RequestKind::Grpc(g) = &mut tab.draft.kind {
            match protos.example_message(&g.proto_files, &g.service, &g.method) {
                Ok(example) => g.message = example,
                Err(e) => state.toast_error(e),
            }
        }
    }

    /// Switch the method; the message follows the new method's input type.
    /// Values of fields that exist in both messages are kept, and a request
    /// still named after the old method takes the new name.
    pub(super) fn select_grpc_method(&mut self, state: &mut AppState, tab_id: TabId, service: String, method: String) {
        let protos = self.services.requests.protos().clone();
        let Some(tab) = state.tab_mut(tab_id) else {
            return;
        };
        let RequestKind::Grpc(g) = &mut tab.draft.kind else {
            return;
        };
        if g.service == service && g.method == method {
            return;
        }
        if let Ok(example) = protos.example_message(&g.proto_files, &service, &method) {
            g.message = carry_over(&g.message, &example);
        }
        if tab.draft.name == g.method {
            tab.draft.name = method.clone();
        }
        g.service = service;
        g.method = method;
        tab.view.schema_checked = None;
        tab.preview = false;
    }

    /// Load the method list from the proto, and validate the active gRPC
    /// message whenever it changes (screen 03).
    pub(super) fn refresh_schema(&mut self, state: &mut AppState) {
        let check = state.settings.schema_check;
        let Some(tab) = state.active_tab_mut() else {
            return;
        };
        let RequestKind::Grpc(g) = &tab.draft.kind else {
            return;
        };
        // The method picker needs the proto whatever the schema setting says.
        if tab.view.methods_from.as_ref() != Some(&g.proto_files) {
            tab.view.methods_from = Some(g.proto_files.clone());
            tab.view.methods = match self.services.requests.protos().load(&g.proto_files) {
                Ok(schema) => schema
                    .services
                    .iter()
                    .flat_map(|s| s.methods.iter().map(move |m| (s.full_name.clone(), m.name.clone())))
                    .collect(),
                Err(_) => Vec::new(),
            };
        }
        if !check {
            tab.view.schema = None;
            return;
        }
        if tab.view.schema_checked.as_deref() == Some(g.message.as_str()) {
            return;
        }
        tab.view.schema_checked = Some(g.message.clone());
        tab.view.schema = self.services.requests.check_schema(&tab.draft).err();
        tab.view.schema_closed = false;
    }
}

pub(super) fn on_progress(state: &mut AppState, tab: TabId, job: u64, phase: Phase) {
    let Some(t) = state.tab_mut(tab) else {
        return;
    };
    if let RunState::Sending { job: j, phases, .. } = &mut t.view.run {
        if *j != job {
            return;
        }
        match phases.iter_mut().find(|p| p.name == phase.name) {
            Some(existing) => *existing = phase,
            None => phases.push(phase),
        }
    }
}

pub(super) fn on_finished(state: &mut AppState, tab: TabId, job: u64, sent: Sent) {
    let Sent { result, scripts } = sent;
    let Some(t) = state.tab_mut(tab) else {
        return;
    };
    let env = match &t.view.run {
        RunState::Sending { job: j, env, .. } if *j == job => *env,
        _ => return,
    };
    let failed = match &result {
        Ok(r) => !r.status.is_success(),
        Err(_) => true,
    };
    let saves = match &result {
        Ok(r) => env_save::run(&t.draft.captures, r),
        Err(_) => Vec::new(),
    };
    t.view.run = match result {
        Ok(r) => RunState::Done(r),
        Err(e) => RunState::Failed(e),
    };
    // Nothing was sent: the script's error is all there is to see.
    t.view.response_pane = if matches!(t.view.run, RunState::Failed(RequestError::Script(_))) && !scripts.is_empty() {
        crate::state::ResponsePane::Tests
    } else {
        crate::state::ResponsePane::Body
    };
    let environment = scripts.environment.clone();
    let script_status = scripts.failed().then(|| match scripts.score() {
        (passed, all) if passed < all => format!("{} of {all} tests failed", all - passed),
        _ => "The request's script failed".to_string(),
    });
    t.view.scripts = scripts;
    t.view.banner_since = Some(Instant::now());
    if failed {
        state.set_status("Last request failed", StatusKind::Error);
    } else if let Some(text) = script_status {
        state.set_status(text, StatusKind::Error);
    } else {
        state.set_status("Ready", StatusKind::Normal);
    }
    apply_captures(state, saves, env);
    // After Capture: a script that sets the same variable has the last word.
    super::scripts::apply_environment(state, &environment, env);
}

/// Write what the request's Capture rules found into `env`, and say so.
pub(super) fn apply_captures(state: &mut AppState, saves: Vec<SaveOutcome>, env: Option<funnel_domain::EnvironmentId>) {
    if saves.is_empty() {
        return;
    }
    let Some(id) = env else {
        state.toast_error("No environment is active, so nothing was saved. Choose one in Env.");
        return;
    };
    let Some(env) = state
        .envs
        .environments
        .iter()
        .find(|e| e.id == id)
        .map(|e| (e.id, e.name.clone()))
    else {
        state.toast_error("The environment this request was sent with is gone, so nothing was saved.");
        return;
    };
    let mut saved = Vec::new();
    let mut missing = Vec::new();
    for outcome in saves {
        match outcome {
            SaveOutcome::Saved { variable, value } => {
                if !env_save::valid_variable(&variable) {
                    missing.push(format!("\"{variable}\" isn't a valid variable name"));
                    continue;
                }
                state.envs.set_value(env.0, &variable, &value);
                if !saved.contains(&variable) {
                    saved.push(variable);
                }
            }
            SaveOutcome::Missing { variable, source } => {
                missing.push(format!("{variable}: no {source} in the response"));
            }
        }
    }
    if !saved.is_empty() {
        state.mark_envs_dirty();
        state.toast(format!("Saved {} to {}", saved.join(", "), env.1));
    }
    if !missing.is_empty() {
        state.toast_error(format!("Not saved, kept the old value · {}", missing.join(" · ")));
    }
}

pub(super) fn on_ws_connected(
    state: &mut AppState,
    tab: TabId,
    attempt: u64,
    result: Result<Box<dyn WsConnection>, RequestError>,
) {
    let keep = state.settings.ws_keep_messages;
    let Some(t) = state.tab_mut(tab).filter(|t| t.view.ws.attempt == attempt) else {
        // The tab closed, or this attempt was cancelled / replaced.
        if let Ok(conn) = result {
            conn.close();
        }
        return;
    };
    match result {
        Ok(conn) => {
            if matches!(t.view.ws.status, WsStatus::Closed { .. }) {
                conn.close(); // cancelled while connecting
            } else {
                t.view.ws.conn = Some(conn);
            }
        }
        Err(e) => {
            t.view.ws.push(
                WsDir::Error,
                format!("{} {}", e.label(), e.sentence()),
                chrono::Local::now(),
                keep,
            );
            t.view.ws.status = WsStatus::Closed { reason: e.label() };
        }
    }
}

pub(super) fn on_ws_event(state: &mut AppState, tab: TabId, attempt: u64, event: WsEvent) {
    let keep = state.settings.ws_keep_messages;
    let Some(t) = state.tab_mut(tab).filter(|t| t.view.ws.attempt == attempt) else {
        return;
    };
    let ws = &mut t.view.ws;
    match event {
        WsEvent::Opened => {
            ws.status = WsStatus::Open { since: Instant::now() };
            ws.push(WsDir::Info, "Connected".into(), chrono::Local::now(), keep);
        }
        WsEvent::Received { text, at, .. } => ws.push(WsDir::Received, text, at, keep),
        WsEvent::Pong { rtt_ms } => ws.push(
            WsDir::Ping,
            format!("ping / pong · {} ms", rtt_ms.round()),
            chrono::Local::now(),
            keep,
        ),
        WsEvent::Error(e) => ws.push(WsDir::Error, e, chrono::Local::now(), keep),
        WsEvent::Closed { reason } => {
            ws.conn = None;
            ws.push(WsDir::Info, reason.clone(), chrono::Local::now(), keep);
            ws.status = WsStatus::Closed { reason };
        }
    }
}

fn compact_json(text: &str) -> String {
    serde_json::from_str::<serde_json::Value>(text)
        .map(|v| v.to_string())
        .unwrap_or_else(|_| text.to_string())
}

/// The new method's example with values copied from the old message for
/// top-level fields both share (`{"id": 7}` + `{"id": 0, "q": ""}` → `{"id": 7, "q": ""}`).
fn carry_over(old: &str, example: &str) -> String {
    let (Ok(serde_json::Value::Object(old)), Ok(serde_json::Value::Object(mut new))) =
        (serde_json::from_str(old), serde_json::from_str(example))
    else {
        return example.to_string();
    };
    for (key, value) in new.iter_mut() {
        if let Some(v) = old.get(key) {
            *value = v.clone();
        }
    }
    serde_json::to_string_pretty(&serde_json::Value::Object(new)).unwrap_or_else(|_| example.to_string())
}

#[cfg(test)]
mod ws_attempts {
    use super::*;
    use crate::state::{Tab, TabId};
    use funnel_domain::{Collection, EnvironmentSet, Request, RequestKind, Settings, WsRequest};

    fn state_with_ws_tab() -> (AppState, TabId) {
        let mut state = AppState::new(
            Vec::new(),
            EnvironmentSet::default(),
            Settings::default(),
            String::new(),
        );
        let request = Request::new("Feed", RequestKind::WebSocket(WsRequest::default()));
        let id = state.next_tab_id();
        state.tabs.push(Tab::new(id, Collection::new("C").id, request, false));
        (state, id)
    }

    #[test]
    fn a_cancelled_attempt_cant_reopen_the_tab() {
        let (mut state, tab) = state_with_ws_tab();
        let t = state.tab_mut(tab).unwrap();
        t.view.ws.attempt = 1;
        t.view.ws.status = WsStatus::Connecting;
        // Disconnect while connecting: the attempt is cancelled.
        t.view.ws.status = WsStatus::Closed {
            reason: "Cancelled".into(),
        };
        t.view.ws.attempt = 2;
        on_ws_event(&mut state, tab, 1, WsEvent::Opened);
        assert!(matches!(
            state.tab_mut(tab).unwrap().view.ws.status,
            WsStatus::Closed { .. }
        ));
    }

    #[test]
    fn the_old_connection_closing_late_doesnt_close_the_new_one() {
        let (mut state, tab) = state_with_ws_tab();
        let t = state.tab_mut(tab).unwrap();
        t.view.ws.attempt = 3;
        t.view.ws.status = WsStatus::Open {
            since: std::time::Instant::now(),
        };
        on_ws_event(
            &mut state,
            tab,
            2,
            WsEvent::Closed {
                reason: "Closed by you".into(),
            },
        );
        assert!(matches!(
            state.tab_mut(tab).unwrap().view.ws.status,
            WsStatus::Open { .. }
        ));
        on_ws_event(
            &mut state,
            tab,
            3,
            WsEvent::Closed {
                reason: "Server closed".into(),
            },
        );
        assert!(matches!(
            state.tab_mut(tab).unwrap().view.ws.status,
            WsStatus::Closed { .. }
        ));
    }
}
