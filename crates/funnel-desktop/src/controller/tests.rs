//! Tests (screen 17): create suites, run them on the tokio runtime and keep
//! the reports.

use super::Controller;
use crate::runtime::AppEvent;
use crate::state::{AppState, RenameTarget, RunningTest, Section, StatusKind};
use funnel_application::SendContext;
use funnel_domain::testing::{RunId, SuiteId};
use funnel_domain::{CollectionId, Request, RequestId, TestRun, TestStep, TestSuite};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

impl Controller {
    pub(super) fn new_test_suite(&mut self, state: &mut AppState) {
        let suite = TestSuite::new(unique_name(state, "New test"));
        let id = suite.id;
        state.tests.suites.push(suite);
        state.mark_suite_dirty(id);
        self.select_suite(state, id);
        self.ask_rename(state, RenameTarget::TestSuite(id));
    }

    /// From a request's menu: add it as a step, to `suite` or to a new one
    /// named after the request.
    pub(super) fn add_to_suite(
        &mut self,
        state: &mut AppState,
        collection: CollectionId,
        request: RequestId,
        suite: Option<SuiteId>,
    ) {
        let Some(name) = state
            .collection(collection)
            .and_then(|c| c.find_request(request))
            .map(|r| r.name.clone())
        else {
            return;
        };
        let id = match suite.filter(|id| state.tests.suite(*id).is_some()) {
            Some(id) => id,
            None => {
                let suite = TestSuite::new(unique_name(state, &format!("{name} test")));
                let id = suite.id;
                state.tests.suites.push(suite);
                id
            }
        };
        let Some(target) = state.tests.suite_mut(id) else {
            return;
        };
        target.steps.push(TestStep::new(collection, request));
        let suite_name = target.name.clone();
        state.mark_suite_dirty(id);
        self.select_suite(state, id);
        state.toast(format!("Added \"{name}\" to {suite_name}"));
    }

    pub(super) fn select_suite(&mut self, state: &mut AppState, id: SuiteId) {
        state.section = Section::Tests;
        state.tests.load.selected = None;
        state.tests.selected = Some(id);
        state.tests.report = None;
    }

    pub(super) fn open_run(&mut self, state: &mut AppState, id: RunId) {
        state.tests.load.selected = None;
        let Some(run) = state.tests.run(id) else {
            return;
        };
        // Failed cases open by default: that's what the report is for.
        let expanded = run
            .cases
            .iter()
            .filter(|c| c.outcome == funnel_domain::testing::CaseOutcome::Failed)
            .take(3)
            .map(|c| (c.step, c.iteration))
            .collect();
        state.section = Section::Tests;
        state.tests.selected = Some(run.suite);
        state.tests.report = Some(id);
        state.tests.filter = Default::default();
        state.tests.expanded = expanded;
    }

    pub(super) fn run_suite(&mut self, state: &mut AppState, id: SuiteId, confirmed: bool) {
        if state.tests.running.is_some() {
            state.toast_error("A test is already running. Stop it first.");
            return;
        }
        // Unsaved edits in open tabs are what the user expects to test.
        self.flush(state);
        let Some(suite) = state.tests.suite(id).cloned() else {
            return;
        };
        if suite.steps.is_empty() {
            state.toast_error("Add at least one step first.");
            return;
        }
        let requests: Vec<Option<Request>> = suite
            .steps
            .iter()
            .map(|s| {
                state
                    .collection(s.collection)
                    .and_then(|c| c.find_request(s.request))
                    .cloned()
            })
            .collect();
        if !confirmed && asks_first(state, &suite, &requests) {
            return;
        }
        let ctx = SendContext {
            scope: state.envs.scope(),
            settings: state.settings.clone(),
            environment: state.envs.active_env().map(|e| e.name.clone()),
        };
        let globals = state
            .envs
            .global_variables()
            .map(|v| (v.name.clone(), v.global.clone()))
            .collect();
        let number = state.tests.next_number(id);
        let job = state.next_job_id();
        let cancel = Arc::new(AtomicBool::new(false));
        state.tests.running = Some(RunningTest {
            suite: id,
            job,
            cancel: cancel.clone(),
            total: suite.steps.len() * suite.iterations.max(1) as usize,
            partial: None,
            env: state.envs.active,
        });
        state.tests.selected = Some(id);
        state.tests.report = None;
        state.set_status(format!("Running {}…", suite.name), StatusKind::Busy);

        let service = self.services.tests.clone();
        let emitter = self.runtime.emitter();
        self.runtime.spawn(async move {
            let progress_emitter = emitter.clone();
            // Each update is a copy of the run so far: ten a second are enough.
            let shown = std::sync::Mutex::new(None::<std::time::Instant>);
            let progress = move |run: &TestRun| {
                let mut shown = shown.lock().unwrap_or_else(|e| e.into_inner());
                if shown.is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(100)) {
                    return;
                }
                *shown = Some(std::time::Instant::now());
                progress_emitter.emit(AppEvent::TestProgress {
                    job,
                    run: run.clone(),
                    done: false,
                    writes: Default::default(),
                })
            };
            let (run, writes) = service
                .run(suite, requests, ctx, globals, number, progress, cancel)
                .await;
            emitter.emit(AppEvent::TestProgress {
                job,
                run,
                done: true,
                writes,
            });
        });
    }

    pub(super) fn stop_test_run(&mut self, state: &mut AppState) {
        if let Some(r) = &state.tests.running {
            r.cancel.store(true, Ordering::Relaxed);
            state.set_status("Stopping after the current step…", StatusKind::Busy);
        }
    }

    pub(super) fn on_test_progress(
        &mut self,
        state: &mut AppState,
        job: u64,
        run: TestRun,
        done: bool,
        writes: funnel_application::services::tests::ScriptWrites,
    ) {
        let Some(running) = state.tests.running.as_mut().filter(|r| r.job == job) else {
            return;
        };
        if !done {
            running.partial = Some(run);
            return;
        }
        let env = running.env;
        state.tests.running = None;
        // Saved like a send from the editor: into the run's environment, marked auto.
        if !writes.env.is_empty() || !writes.globals.is_empty() {
            let out = funnel_domain::script::ScriptOutput {
                sets: writes.env,
                global_sets: writes.globals,
                ..Default::default()
            };
            super::scripts::save_sets(state, &out, &run.suite_name, env);
        }
        if let Err(e) = self.services.tests.save_run(&run) {
            state.toast_error(format!("The report couldn't be saved: {e}"));
        }
        let summary = run.summary();
        let headline = format!("{} · {}", run.suite_name, run.headline());
        if summary.failed > 0 {
            state.set_status(headline.clone(), StatusKind::Error);
            state.toast_error(headline);
        } else {
            state.set_status(headline.clone(), StatusKind::Normal);
            state.toast(headline);
        }
        let id = run.id;
        state.tests.runs.insert(0, run);
        state
            .tests
            .runs
            .truncate(funnel_application::services::tests::KEEP_RUNS);
        self.open_run(state, id);
    }
}

/// A run that changes data on a protected environment asks first, as one
/// request does. A Before request script can turn a GET into a POST.
fn asks_first(state: &mut AppState, suite: &TestSuite, requests: &[Option<Request>]) -> bool {
    let changes = requests
        .iter()
        .flatten()
        .any(|r| r.is_mutating() || !r.scripts.before.trim().is_empty());
    let Some(env) = super::requests::protected_env(state).filter(|_| changes) else {
        return false;
    };
    state.dialog = Some(crate::state::Dialog::ConfirmRun {
        name: suite.name.clone(),
        env,
        what: "This test changes data on the real server.".into(),
        run: crate::actions::Action::ConfirmedRunSuite(suite.id),
    });
    true
}

/// "New test", "New test 2", …
fn unique_name(state: &AppState, base: &str) -> String {
    super::free_name(base, |n| state.tests.suites.iter().any(|s| s.name == n))
}

#[cfg(test)]
mod protected_tests {
    use super::*;
    use funnel_domain::{HttpMethod, HttpRequest, RequestKind};

    #[test]
    fn a_test_that_changes_data_on_a_protected_environment_asks() {
        let request = |method| {
            let http = HttpRequest {
                method,
                ..Default::default()
            };
            Some(Request::new("r", RequestKind::Http(http)))
        };
        let mut state = AppState::new(Vec::new(), Default::default(), Default::default(), "me@host".into());
        state.envs.add_environment("Production");
        let suite = TestSuite::new("s");
        let delete = [request(HttpMethod::Delete), None];
        assert!(!asks_first(&mut state, &suite, &delete), "not protected");
        state.envs.environments[0].protected = true;
        assert!(asks_first(&mut state, &suite, &delete));
        assert!(state.dialog.is_some());
        assert!(!asks_first(&mut state, &suite, &[request(HttpMethod::Get)]));
        state.settings.confirm_production = false;
        assert!(!asks_first(&mut state, &suite, &delete), "turned off in Settings");
    }
}
