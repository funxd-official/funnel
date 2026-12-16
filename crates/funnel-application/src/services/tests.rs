//! Use case: functional tests (screen 17). Runs a suite's steps in order,
//! checks each response, carries captured values to later steps, and keeps
//! the reports.

use super::requests::{RequestService, SendContext};
use crate::ports::{ScriptRunner, StorageResult, TestRepository};
use chrono::Utc;
use funnel_domain::environment::looks_secret;
use funnel_domain::script::{Phase, ScriptInput, ScriptOutput, ScriptRequest, ScriptResponse};
use funnel_domain::testing::{AssertionResult, CaseOutcome, CaseResult, RunId, SuiteId};
use funnel_domain::{Request, RequestKind, Response, TestRun, TestSuite, VariableScope};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

/// Reports kept on disk.
pub const KEEP_RUNS: usize = 200;

pub struct TestService {
    repo: Arc<dyn TestRepository>,
    requests: Arc<RequestService>,
    scripts: Arc<dyn ScriptRunner>,
}

/// What the scripts of a run set with `funnel.env.set` and
/// `funnel.globals.set`, in order: saved when the run ends, as from the editor.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScriptWrites {
    pub env: Vec<(String, String)>,
    pub globals: Vec<(String, String)>,
}

impl ScriptWrites {
    /// Keep `out`'s values: later steps see them (`scope`), this step also
    /// its own `funnel.variables.set` ones (`step`).
    fn take(&mut self, out: &ScriptOutput, scope: &mut VariableScope, step: &mut VariableScope) {
        for (name, value) in out.sets.iter().chain(&out.global_sets) {
            scope.insert(name, value, looks_secret(name));
            step.insert(name, value, looks_secret(name));
        }
        for (name, value) in &out.local_sets {
            step.insert(name, value, looks_secret(name));
        }
        self.env.extend(out.sets.iter().cloned());
        self.globals.extend(out.global_sets.iter().cloned());
    }
}

impl TestService {
    pub fn new(repo: Arc<dyn TestRepository>, requests: Arc<RequestService>, scripts: Arc<dyn ScriptRunner>) -> Self {
        Self {
            repo,
            requests,
            scripts,
        }
    }

    /// Run `request`'s script for `phase`, if it has one.
    fn script(
        &self,
        phase: Phase,
        request: &Request,
        response: Option<&Response>,
        scope: &VariableScope,
        globals: &[(String, String)],
        environment: &str,
    ) -> Option<ScriptOutput> {
        let code = match phase {
            Phase::Before => &request.scripts.before,
            Phase::After => &request.scripts.after,
        };
        if code.trim().is_empty() {
            return None;
        }
        let input = ScriptInput {
            code: code.clone(),
            vars: scope.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            globals: globals.to_vec(),
            environment: environment.to_string(),
            request: ScriptRequest::of(request),
            response: response.map(ScriptResponse::of),
        };
        Some(self.scripts.run(phase, &input))
    }

    /// Every suite that can be read, and what's wrong with the others.
    pub fn load_suites(&self) -> (Vec<TestSuite>, Vec<String>) {
        self.repo
            .load_suites()
            .unwrap_or_else(|e| (Vec::new(), vec![e.to_string()]))
    }

    pub fn save_suite(&self, suite: &TestSuite) -> StorageResult<()> {
        self.repo.save_suite(suite)
    }

    pub fn delete_suite(&self, id: SuiteId) -> StorageResult<()> {
        self.repo.delete_suite(id)
    }

    /// Newest first.
    pub fn load_runs(&self) -> Vec<TestRun> {
        let mut runs = self.repo.load_runs().unwrap_or_default();
        runs.reverse();
        runs
    }

    /// Delete these reports for good.
    pub fn delete_runs(&self, ids: &[funnel_domain::testing::RunId]) -> StorageResult<()> {
        self.repo
            .delete_runs(&ids.iter().map(ToString::to_string).collect::<Vec<_>>())
    }

    pub fn save_run(&self, run: &TestRun) -> StorageResult<()> {
        self.repo.append_run(run, KEEP_RUNS)
    }

    /// Run every step `suite.iterations` times. `requests[i]` is step `i`'s
    /// request as saved when the run started (`None` if it was deleted).
    /// When a step fails, the rest of that iteration is skipped, because
    /// later steps usually depend on it. `progress` gets the run so far
    /// after every step; `cancel` stops before the next step. Each request's
    /// scripts run as they do from the editor (`globals`: for
    /// `funnel.globals.get`); what they set comes back to be saved.
    #[allow(clippy::too_many_arguments)]
    pub async fn run(
        &self,
        suite: TestSuite,
        requests: Vec<Option<Request>>,
        ctx: SendContext,
        globals: Vec<(String, String)>,
        number: u32,
        progress: impl Fn(&TestRun),
        cancel: Arc<AtomicBool>,
    ) -> (TestRun, ScriptWrites) {
        let env_name = ctx.environment.clone().unwrap_or_default();
        let mut writes = ScriptWrites::default();
        let started = Instant::now();
        let iterations = suite.iterations.max(1);
        let mut run = TestRun {
            id: RunId::new(),
            suite: suite.id,
            suite_name: suite.name.clone(),
            number,
            started_at: Utc::now(),
            duration_ms: 0.0,
            environment: ctx.environment.clone(),
            iterations,
            cases: Vec::new(),
            cancelled: false,
        };
        'iterations: for iteration in 1..=iterations {
            // Captured values live for one iteration, on top of the environment.
            let mut scope = ctx.scope.clone();
            let mut broken = false;
            for (i, step) in suite.steps.iter().enumerate() {
                if cancel.load(Ordering::Relaxed) {
                    run.cancelled = true;
                    break 'iterations;
                }
                let request = requests.get(i).cloned().flatten();
                let (name, badge) = request
                    .as_ref()
                    .map(|r| (r.name.clone(), r.badge().to_string()))
                    .unwrap_or_else(|| ("Deleted request".into(), "?".into()));
                let mut case = match request {
                    _ if broken => CaseResult::skipped(i, iteration, &name, &badge, "Skipped: an earlier step failed."),
                    None => CaseResult::failed(
                        i,
                        iteration,
                        &name,
                        &badge,
                        "This step's request was deleted. Pick another one.".into(),
                    ),
                    Some(r) if matches!(r.kind, RequestKind::WebSocket(_)) => CaseResult::failed(
                        i,
                        iteration,
                        &name,
                        &badge,
                        "WebSocket requests can't be test steps yet.".into(),
                    ),
                    Some(r) => {
                        let mut step_scope = scope.clone();
                        let mut sent = r.clone();
                        let before = self.script(Phase::Before, &r, None, &scope, &globals, &env_name);
                        let stopped = before.as_ref().and_then(|out| {
                            writes.take(out, &mut scope, &mut step_scope);
                            if let Some(e) = &out.error {
                                let at = e.line.map(|n| format!(" (before.js:{n})")).unwrap_or_default();
                                return Some(CaseResult::failed(
                                    i,
                                    iteration,
                                    &name,
                                    &badge,
                                    format!("Before request script failed: {}{at}", e.message),
                                ));
                            }
                            if out.skip {
                                return Some(CaseResult::skipped(
                                    i,
                                    iteration,
                                    &name,
                                    &badge,
                                    "Skipped by its Before request script.",
                                ));
                            }
                            if let Some(to) = &out.request {
                                to.apply_to(&mut sent);
                            }
                            None
                        });
                        match stopped {
                            Some(case) => case,
                            None => {
                                let step_ctx = SendContext {
                                    scope: step_scope.clone(),
                                    ..ctx.clone()
                                };
                                let result = self.requests.send_quietly(sent, step_ctx).await;
                                // The request's own Capture rules feed later steps
                                // too, like captures (the environment itself is left alone).
                                if let Ok(response) = &result {
                                    for saved in funnel_domain::env_save::run(&r.captures, response) {
                                        if let funnel_domain::env_save::SaveOutcome::Saved { variable, value } = saved {
                                            scope.insert(&variable, value, false);
                                        }
                                    }
                                    for capture in &step.captures {
                                        if let Some(value) = capture.value(response) {
                                            scope.insert(capture.variable.trim(), value, false);
                                        }
                                    }
                                }
                                let mut case = CaseResult::from_response(
                                    i,
                                    iteration,
                                    &name,
                                    &badge,
                                    &step.assertions,
                                    &step_scope,
                                    &result,
                                );
                                if let Ok(response) = &result {
                                    if let Some(out) =
                                        self.script(Phase::After, &r, Some(response), &scope, &globals, &env_name)
                                    {
                                        writes.take(&out, &mut scope, &mut step_scope);
                                        add_script_checks(&mut case, &out, response);
                                    }
                                }
                                case
                            }
                        }
                    }
                };
                broken |= case.outcome == CaseOutcome::Failed;
                // The run is kept and exported: what a check found, an error
                // and the answer can each quote a secret.
                for a in &mut case.assertions {
                    a.actual = scope.mask(&a.actual);
                }
                case.error = case.error.map(|e| scope.mask(&e));
                case.body = case.body.map(|b| scope.mask(&b));
                run.cases.push(case);
                run.duration_ms = started.elapsed().as_secs_f64() * 1000.0;
                progress(&run);
            }
        }
        run.duration_ms = started.elapsed().as_secs_f64() * 1000.0;
        (run, writes)
    }
}

/// An After response script's `funnel.test`s are checks of the step; one that
/// throws is a failed check too.
fn add_script_checks(case: &mut CaseResult, out: &ScriptOutput, response: &Response) {
    case.assertions.extend(out.tests.iter().map(|t| AssertionResult {
        description: format!("Script: {}", t.name),
        passed: t.passed,
        actual: t.message.clone(),
    }));
    if let Some(e) = &out.error {
        let at = e.line.map(|n| format!(" (after.js:{n})")).unwrap_or_default();
        case.assertions.push(AssertionResult {
            description: "After response script".into(),
            passed: false,
            actual: funnel_domain::testing::found_text(format!("{}{at}", e.message)),
        });
    }
    if case.outcome == CaseOutcome::Passed && case.assertions.iter().any(|a| !a.passed) {
        case.outcome = CaseOutcome::Failed;
        case.body = Some(response.body.chars().take(4000).collect());
    }
}

#[cfg(test)]
mod runner_tests {
    use super::*;
    use crate::ports::{
        GrpcTransport, HistoryRepository, HttpTransport, PreparedGrpc, PreparedHttp, ProgressSink, ProtoRegistry,
        ProtoSchema, SchemaIssue, WsConnection, WsEventSink, WsTransport,
    };
    use crate::services::history::HistoryService;
    use async_trait::async_trait;
    use funnel_domain::testing::{Assertion, Capture, Op, Target, TestStep};
    use funnel_domain::{
        CollectionId, HistoryEntry, HttpRequest, RequestError, Response, ResponseStatus, Settings, Timing,
        VariableScope,
    };
    use std::path::PathBuf;
    use std::sync::Mutex;
    use std::time::Duration;

    /// `/login` returns a token; `/me` succeeds only with that token in the URL.
    struct FakeHttp;

    #[async_trait]
    impl HttpTransport for FakeHttp {
        async fn send(&self, r: PreparedHttp, _: ProgressSink) -> Result<Response, RequestError> {
            let (code, body) = if r.url.ends_with("/login") {
                (200, r#"{"token":"abc"}"#)
            } else if r.url.ends_with("/me?t=abc") {
                (200, r#"{"name":"Imam"}"#)
            } else {
                (401, "{}")
            };
            Ok(Response {
                status: ResponseStatus::Http {
                    code,
                    reason: String::new(),
                },
                headers: Vec::new(),
                trailers: Vec::new(),
                body: body.into(),
                raw: Default::default(),
                size_bytes: body.len(),
                truncated: false,
                timing: Timing {
                    total_ms: 10.0,
                    phases: Vec::new(),
                },
            })
        }
    }

    struct Unused;

    #[async_trait]
    impl GrpcTransport for Unused {
        async fn unary(&self, _: PreparedGrpc, _: ProgressSink) -> Result<Response, RequestError> {
            unreachable!()
        }
        async fn reflect(&self, _: &str, _: bool, _: Duration) -> Result<Vec<u8>, RequestError> {
            unreachable!()
        }
    }

    #[async_trait]
    impl WsTransport for Unused {
        async fn connect(
            &self,
            _: String,
            _: Vec<(String, String)>,
            _: WsEventSink,
        ) -> Result<Box<dyn WsConnection>, RequestError> {
            unreachable!()
        }
    }

    impl ProtoRegistry for Unused {
        fn load(&self, _: &[PathBuf]) -> Result<ProtoSchema, String> {
            unreachable!()
        }
        fn validate(&self, _: &[PathBuf], _: &str, _: &str, _: &str) -> Result<(), SchemaIssue> {
            Ok(())
        }
        fn example_message(&self, _: &[PathBuf], _: &str, _: &str) -> Result<String, String> {
            unreachable!()
        }
        fn descriptor_set(&self, _: &[PathBuf]) -> Result<Vec<u8>, String> {
            unreachable!()
        }
    }

    #[derive(Default)]
    struct MemoryHistory(Mutex<Vec<HistoryEntry>>);

    impl HistoryRepository for MemoryHistory {
        fn load(&self) -> StorageResult<Vec<HistoryEntry>> {
            Ok(Vec::new())
        }
        fn append(&self, e: &HistoryEntry) -> StorageResult<()> {
            self.0.lock().unwrap().push(e.clone());
            Ok(())
        }
        fn replace_all(&self, _: &[HistoryEntry]) -> StorageResult<()> {
            Ok(())
        }
    }

    struct NoRepo;

    impl TestRepository for NoRepo {
        fn load_suites(&self) -> StorageResult<(Vec<TestSuite>, Vec<String>)> {
            Ok(Default::default())
        }
        fn save_suite(&self, _: &TestSuite) -> StorageResult<()> {
            Ok(())
        }
        fn delete_suite(&self, _: SuiteId) -> StorageResult<()> {
            Ok(())
        }
        fn load_runs(&self) -> StorageResult<Vec<TestRun>> {
            Ok(Vec::new())
        }
        fn append_run(&self, _: &TestRun, _: usize) -> StorageResult<()> {
            Ok(())
        }
    }

    fn get(name: &str, url: &str) -> Request {
        Request::new(
            name,
            RequestKind::Http(HttpRequest {
                url: url.into(),
                ..Default::default()
            }),
        )
    }

    #[tokio::test]
    async fn captures_flow_to_later_steps_and_failures_skip_the_rest() {
        let history = Arc::new(MemoryHistory::default());
        let requests = Arc::new(RequestService::new(
            Arc::new(FakeHttp),
            Arc::new(Unused),
            Arc::new(Unused),
            Arc::new(Unused),
            Arc::new(HistoryService::new(history.clone(), 30)),
        ));
        let service = TestService::new(Arc::new(NoRepo), requests, Arc::new(FakeScripts));

        let c = CollectionId::new();
        let login = get("Login", "http://api/login");
        let me = get("Me", "http://api/me?t={{token}}");
        let broken = get("Broken", "http://api/nope");
        let after = get("After", "http://api/login");

        let mut suite = TestSuite::new("Smoke");
        suite.iterations = 2;
        let mut first = TestStep::new(c, login.id);
        first.captures.push(Capture {
            variable: "token".into(),
            path: "token".into(),
        });
        let mut second = TestStep::new(c, me.id);
        second.assertions.push(Assertion {
            target: Target::Body("name".into()),
            op: Op::Equals,
            expected: "Imam".into(),
            enabled: true,
        });
        suite.steps = vec![first, second, TestStep::new(c, broken.id), TestStep::new(c, after.id)];

        let ctx = SendContext {
            scope: VariableScope::new(),
            settings: Settings::default(),
            environment: None,
        };
        let progress_calls = Mutex::new(0);
        let (run, _) = service
            .run(
                suite,
                vec![Some(login), Some(me), Some(broken), Some(after)],
                ctx,
                Vec::new(),
                1,
                |_| *progress_calls.lock().unwrap() += 1,
                Arc::new(AtomicBool::new(false)),
            )
            .await;

        let outcomes: Vec<_> = run.cases.iter().map(|c| c.outcome).collect();
        use CaseOutcome::*;
        assert_eq!(
            outcomes,
            [Passed, Passed, Failed, Skipped, Passed, Passed, Failed, Skipped],
            "{:#?}",
            run.cases
        );
        assert_eq!(run.cases[2].status, "401");
        assert_eq!(*progress_calls.lock().unwrap(), 8);
        assert!(history.0.lock().unwrap().is_empty(), "test runs stay out of History");
    }

    #[tokio::test]
    async fn a_requests_captures_rules_feed_later_steps() {
        let requests = Arc::new(RequestService::new(
            Arc::new(FakeHttp),
            Arc::new(Unused),
            Arc::new(Unused),
            Arc::new(Unused),
            Arc::new(HistoryService::new(Arc::new(MemoryHistory::default()), 30)),
        ));
        let service = TestService::new(Arc::new(NoRepo), requests, Arc::new(FakeScripts));
        let c = CollectionId::new();
        let mut login = get("Login", "http://api/login");
        login
            .captures
            .push(funnel_domain::env_save::EnvSave::new("token", "token"));
        let me = get("Me", "http://api/me?t={{token}}");
        let mut suite = TestSuite::new("Saved");
        suite.steps = vec![TestStep::new(c, login.id), TestStep::new(c, me.id)];
        let ctx = SendContext {
            scope: VariableScope::new(),
            settings: Settings::default(),
            environment: None,
        };
        let (run, _) = service
            .run(
                suite,
                vec![Some(login), Some(me)],
                ctx,
                Vec::new(),
                1,
                |_| {},
                Arc::new(AtomicBool::new(false)),
            )
            .await;
        let statuses: Vec<_> = run.cases.iter().map(|c| c.status.as_str()).collect();
        assert_eq!(statuses, ["200", "200"], "{:#?}", run.cases);
    }

    #[tokio::test]
    async fn a_secret_a_failed_check_found_is_masked_in_the_run() {
        let requests = Arc::new(RequestService::new(
            Arc::new(FakeHttp),
            Arc::new(Unused),
            Arc::new(Unused),
            Arc::new(Unused),
            Arc::new(HistoryService::new(Arc::new(MemoryHistory::default()), 30)),
        ));
        let service = TestService::new(Arc::new(NoRepo), requests, Arc::new(FakeScripts));
        let login = get("Login", "http://api/login");
        let mut step = TestStep::new(CollectionId::new(), login.id);
        step.assertions.push(Assertion {
            target: Target::Body("token".into()),
            op: Op::Equals,
            expected: "nope".into(),
            enabled: true,
        });
        let mut suite = TestSuite::new("Secret");
        suite.steps = vec![step];
        let mut scope = VariableScope::new();
        scope.insert("token", "abc", true);
        let ctx = SendContext {
            scope,
            settings: Settings::default(),
            environment: None,
        };
        let (run, _) = service
            .run(
                suite,
                vec![Some(login)],
                ctx,
                Vec::new(),
                1,
                |_| {},
                Arc::new(AtomicBool::new(false)),
            )
            .await;
        let kept = serde_json::to_string(&run).unwrap();
        assert_eq!(run.cases[0].outcome, CaseOutcome::Failed);
        assert!(!kept.contains("abc"), "{kept}");
    }

    /// Stands in for QuickJS: each script's code names what it does.
    struct FakeScripts;

    impl ScriptRunner for FakeScripts {
        fn run(&self, phase: Phase, input: &ScriptInput) -> ScriptOutput {
            let mut out = ScriptOutput::default();
            match input.code.as_str() {
                "set token" => out.sets.push(("token".into(), "abc".into())),
                "global region" => out.global_sets.push(("region".into(), "eu".into())),
                "skip" => out.skip = true,
                "throw" => {
                    out.error = Some(funnel_domain::script::ScriptError {
                        message: "Error: no secret".into(),
                        line: Some(2),
                    })
                }
                "expect 200" => {
                    let code = input.response.as_ref().map_or(0, |r| r.status);
                    assert_eq!(phase, Phase::After);
                    out.tests.push(funnel_domain::script::ScriptTest {
                        name: "status is 200".into(),
                        passed: code == 200,
                        message: format!("got {code}"),
                    });
                }
                other => panic!("unexpected script {other:?}"),
            }
            out
        }
    }

    fn scripted(name: &str, url: &str, before: &str, after: &str) -> Request {
        let mut r = get(name, url);
        r.scripts.before = before.into();
        r.scripts.after = after.into();
        r
    }

    async fn run_steps(requests: Vec<Request>) -> (TestRun, ScriptWrites) {
        let service = TestService::new(
            Arc::new(NoRepo),
            Arc::new(RequestService::new(
                Arc::new(FakeHttp),
                Arc::new(Unused),
                Arc::new(Unused),
                Arc::new(Unused),
                Arc::new(HistoryService::new(Arc::new(MemoryHistory::default()), 30)),
            )),
            Arc::new(FakeScripts),
        );
        let c = CollectionId::new();
        let mut suite = TestSuite::new("Scripted");
        suite.steps = requests.iter().map(|r| TestStep::new(c, r.id)).collect();
        let ctx = SendContext {
            scope: VariableScope::new(),
            settings: Settings::default(),
            environment: Some("Staging".into()),
        };
        service
            .run(
                suite,
                requests.into_iter().map(Some).collect(),
                ctx,
                Vec::new(),
                1,
                |_| {},
                Arc::new(AtomicBool::new(false)),
            )
            .await
    }

    #[tokio::test]
    async fn scripts_run_in_steps_like_from_the_editor() {
        // Before request sets {{token}} for its own step and the next; After
        // response tests are checks of the step.
        let me = scripted("Me", "http://api/me?t={{token}}", "set token", "expect 200");
        let again = get("Again", "http://api/me?t={{token}}");
        let login = scripted("Login", "http://api/nope", "global region", "expect 200");
        let (run, writes) = run_steps(vec![me, again, login]).await;
        let outcomes: Vec<_> = run.cases.iter().map(|c| c.outcome).collect();
        use CaseOutcome::*;
        assert_eq!(outcomes, [Passed, Passed, Failed], "{:#?}", run.cases);
        // After the step's own checks ("status succeeds" by default).
        let check = run.cases[2].assertions.last().unwrap();
        assert_eq!(
            (check.description.as_str(), check.passed, check.actual.as_str()),
            ("Script: status is 200", false, "got 401")
        );
        assert_eq!(writes.env, [("token".to_string(), "abc".to_string())]);
        assert_eq!(writes.globals, [("region".to_string(), "eu".to_string())]);
    }

    #[tokio::test]
    async fn a_before_script_can_stop_or_skip_a_step() {
        let thrown = scripted("Login", "http://api/login", "throw", "");
        let (run, _) = run_steps(vec![thrown]).await;
        assert_eq!(run.cases[0].outcome, CaseOutcome::Failed);
        assert_eq!(
            run.cases[0].error.as_deref(),
            Some("Before request script failed: Error: no secret (before.js:2)")
        );

        // A skipped step doesn't skip the rest; nothing was sent for it.
        let skipped = scripted("Login", "http://api/login", "skip", "");
        let next = get("Login again", "http://api/login");
        let (run, _) = run_steps(vec![skipped, next]).await;
        let outcomes: Vec<_> = run.cases.iter().map(|c| c.outcome).collect();
        assert_eq!(outcomes, [CaseOutcome::Skipped, CaseOutcome::Passed]);
    }
}
