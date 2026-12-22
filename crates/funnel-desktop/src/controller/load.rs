//! Load tests (screens 19–20): create them from a request, run them on the
//! tokio runtime with live numbers, and keep the reports.

use super::Controller;
use crate::runtime::AppEvent;
use crate::state::{AppState, LoadPreview, RenameTarget, RunningLoad, Section, StatusKind};
use funnel_application::services::load::{target_label, KEEP_RUNS};
use funnel_application::SendContext;
use funnel_domain::loadtest::{LoadRunId, LoadTest, LoadTestId};
use funnel_domain::{CollectionId, Request, RequestId, RequestKind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

impl Controller {
    /// A new load test for `target`, or for the open / first REST or gRPC request.
    pub(super) fn new_load_test(&mut self, state: &mut AppState, target: Option<(CollectionId, RequestId)>) {
        let target = target.or_else(|| {
            state
                .active_tab()
                .filter(|t| !matches!(t.draft.kind, RequestKind::WebSocket(_)))
                .map(|t| (t.collection, t.request_id))
                .or_else(|| {
                    state.collections.iter().find_map(|c| {
                        c.requests()
                            .into_iter()
                            .find(|r| !matches!(r.kind, RequestKind::WebSocket(_)))
                            .map(|r| (c.id, r.id))
                    })
                })
        });
        let Some((collection, request)) = target else {
            state.toast_error("Load tests send a REST or gRPC request. Create or import one first.");
            return;
        };
        let Some(req) = state.collection(collection).and_then(|c| c.find_request(request)) else {
            return;
        };
        if matches!(req.kind, RequestKind::WebSocket(_)) {
            state.toast_error("Load tests work with REST and gRPC requests, not WebSocket.");
            return;
        }
        let name = unique_name(state, &format!("{} · load", req.name));
        let test = LoadTest::new(name, collection, request);
        let id = test.id;
        state.tests.load.tests.push(test);
        state.mark_load_dirty(id);
        self.select_load_test(state, id);
        self.ask_rename(state, RenameTarget::LoadTest(id));
    }

    pub(super) fn select_load_test(&mut self, state: &mut AppState, id: LoadTestId) {
        state.section = Section::Tests;
        state.tests.load.selected = Some(id);
        state.tests.load.report = None;
        state.tests.report = None;
    }

    pub(super) fn open_load_run(&mut self, state: &mut AppState, id: LoadRunId) {
        let Some(run) = state.tests.load.run(id) else {
            return;
        };
        state.section = Section::Tests;
        state.tests.load.selected = Some(run.test);
        state.tests.load.report = Some(id);
        state.tests.report = None;
    }

    pub(super) fn run_load_test(&mut self, state: &mut AppState, id: LoadTestId, confirmed: bool) {
        if state.tests.load.running.is_some() {
            state.toast("A load test is already running. Stop it first.");
            return;
        }
        self.flush(state);
        let Some(test) = state.tests.load.test(id).cloned() else {
            return;
        };
        let Some(request) = request_of(state, &test) else {
            state.toast_error("The request this load test uses isn't in your collections any more. Pick another.");
            return;
        };
        if let Some(env) = super::requests::protected_env(state).filter(|_| !confirmed) {
            state.dialog = Some(crate::state::Dialog::ConfirmRun {
                name: test.name,
                env,
                what: "This sends real load to it.".into(),
                run: crate::actions::Action::ConfirmedRunLoadTest(id),
            });
            return;
        }
        let ctx = send_context(state);
        let number = state.tests.load.next_number(id);
        let job = state.next_job_id();
        let cancel = Arc::new(AtomicBool::new(false));
        state.tests.load.running = Some(RunningLoad {
            test: id,
            job,
            cancel: cancel.clone(),
            live: None,
        });
        state.tests.load.selected = Some(id);
        state.tests.load.report = None;
        state.set_status(format!("Load test {}…", test.name), StatusKind::Busy);

        let service = self.services.load.clone();
        let emitter = self.runtime.emitter();
        self.runtime.spawn(async move {
            let live = emitter.clone();
            let progress = move |run: &funnel_domain::loadtest::LoadRun| {
                live.emit(AppEvent::LoadProgress {
                    job,
                    run: Box::new(run.clone()),
                    done: false,
                })
            };
            let run = service.run(test, request, ctx, number, cancel, progress).await;
            emitter.emit(AppEvent::LoadProgress {
                job,
                run: Box::new(run),
                done: true,
            });
        });
    }

    pub(super) fn stop_load_test(&mut self, state: &mut AppState) {
        if let Some(r) = &state.tests.load.running {
            r.cancel.store(true, Ordering::Relaxed);
            state.set_status("Stopping the load test…", StatusKind::Busy);
        }
    }

    pub(super) fn on_load_progress(
        &mut self,
        state: &mut AppState,
        job: u64,
        run: Box<funnel_domain::loadtest::LoadRun>,
        done: bool,
    ) {
        let run = *run;
        let Some(running) = state.tests.load.running.as_mut().filter(|r| r.job == job) else {
            return;
        };
        if !done {
            running.live = Some(run);
            return;
        }
        state.tests.load.running = None;
        let headline = format!("{} #{} · {}", run.name, run.number, run.headline());
        if run.passed() || run.cancelled {
            state.set_status(headline.clone(), StatusKind::Normal);
            state.toast(headline);
        } else {
            state.set_status(headline.clone(), StatusKind::Error);
            state.toast_error(headline);
        }
        if let Some(e) = &run.not_saved {
            state.toast_error(format!(
                "This report couldn't be saved and will be gone after a restart: {e}"
            ));
        }
        let id = run.id;
        state.tests.load.runs.insert(0, run);
        state.tests.load.runs.truncate(KEEP_RUNS);
        self.open_load_run(state, id);
    }

    pub(super) fn apply_load_command(&mut self, state: &mut AppState, id: LoadTestId) {
        let command = std::mem::take(&mut state.tests.load.paste);
        let Some(test) = state.tests.load.test_mut(id) else {
            return;
        };
        let (found, unread) = funnel_domain::loadtest::apply_command(test, &command);
        let unread = match unread.as_slice() {
            [] => None,
            list => Some(format!("Couldn't read {}: left as it was.", list.join(", "))),
        };
        if found == 0 {
            state.tests.load.paste = command;
            state.toast_error(
                unread.unwrap_or("No ghz, oha or hey settings found in that command (-n, -c, -z, --rps…).".into()),
            );
            return;
        }
        state.mark_load_dirty(id);
        let filled = format!("Filled {} from the command", crate::ui::kit::plural(found, "setting"));
        match unread {
            Some(unread) => state.toast_error(format!("{filled}. {unread}")),
            None => state.toast(filled),
        }
    }

    pub(super) fn choose_load_data_file(&mut self, state: &mut AppState, id: LoadTestId) {
        let workspace = self.services.paths.workspace_dir.clone();
        let Some(path) = rfd::FileDialog::new()
            .set_title("Choose a CSV data file")
            .add_filter("CSV", &["csv"])
            .set_directory(&workspace)
            .pick_file()
        else {
            return;
        };
        // Inside the workspace it's stored relative, so it works for the team too.
        let stored = path
            .strip_prefix(&workspace)
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|_| path.display().to_string());
        if let Some(t) = state.tests.load.test_mut(id) {
            t.data_file = Some(stored);
            state.mark_load_dirty(id);
        }
        if path.strip_prefix(&workspace).is_err() {
            state.toast("That file is outside the workspace, so teammates won't have it. Copy it into the workspace to share it.");
        }
    }

    /// Every frame on the load config page: resolve the request in the
    /// active environment for the header line and the ghz / oha command.
    pub(super) fn refresh_load_preview(&mut self, state: &mut AppState) {
        let load = &state.tests.load;
        let id = match load.selected {
            Some(id) if state.section == Section::Tests && load.report.is_none() && !load.is_running(id) => id,
            _ => {
                state.tests.load.preview = None;
                return;
            }
        };
        let Some(test) = load.test(id).cloned() else {
            return;
        };
        let preview = match request_of(state, &test) {
            None => LoadPreview {
                test: Some(id),
                problem: Some("The request this load test uses was deleted. Pick another.".into()),
                ..Default::default()
            },
            Some(request) => {
                let ctx = send_context(state);
                let grpc = matches!(request.kind, RequestKind::Grpc(_));
                match self.services.load.describe(&request, &ctx) {
                    Ok(r) => LoadPreview {
                        test: Some(id),
                        target: target_label(&request),
                        command: funnel_application::services::load::repeat_command(&test, &request, &r, &ctx.scope),
                        headers: r.headers.len(),
                        host: r.host,
                        problem: None,
                        grpc,
                    },
                    Err(e) => LoadPreview {
                        test: Some(id),
                        target: target_label(&request),
                        problem: Some(e.sentence()),
                        grpc,
                        ..Default::default()
                    },
                }
            }
        };
        state.tests.load.preview = Some(preview);
    }
}

pub(super) fn request_of(state: &AppState, test: &LoadTest) -> Option<Request> {
    // The open tab's draft wins, so unsaved edits are what gets tested.
    if let Some(tab) = state.tabs.iter().find(|t| t.request_id == test.request) {
        return Some(tab.draft.clone());
    }
    state
        .collections
        .iter()
        .find_map(|c| c.find_request(test.request))
        .cloned()
}

fn send_context(state: &AppState) -> SendContext {
    SendContext {
        scope: state.envs.scope(),
        settings: state.settings.clone(),
        environment: state.envs.active_env().map(|e| e.name.clone()),
    }
}

/// "Create session · load", "Create session · load 2", …
fn unique_name(state: &AppState, base: &str) -> String {
    super::free_name(base, |n| state.tests.load.tests.iter().any(|t| t.name == n))
}
