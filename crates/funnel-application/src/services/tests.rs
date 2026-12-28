//! Use case: functional tests (screen 17). Runs a suite's steps in order,
//! checks each response, carries captured values to later steps, and keeps
//! the reports.

use super::requests::{RequestService, SendContext, Sent};
use crate::ports::{StorageResult, TestRepository};
use chrono::Utc;
use funnel_domain::testing::{CaseOutcome, CaseResult, RunId, SuiteId};
use funnel_domain::{Request, RequestKind, TestRun, TestSuite};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

/// Reports kept on disk.
pub const KEEP_RUNS: usize = 200;

pub struct TestService {
    repo: Arc<dyn TestRepository>,
    requests: Arc<RequestService>,
}

impl TestService {
    pub fn new(repo: Arc<dyn TestRepository>, requests: Arc<RequestService>) -> Self {
        Self { repo, requests }
    }

    pub fn load_suites(&self) -> Vec<TestSuite> {
        self.repo.load_suites().unwrap_or_default()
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

    pub fn save_run(&self, run: &TestRun) -> StorageResult<()> {
        self.repo.append_run(run, KEEP_RUNS)
    }

    /// Run every step `suite.iterations` times. `requests[i]` is step `i`'s
    /// request as saved when the run started (`None` if it was deleted).
    /// When a step fails, the rest of that iteration is skipped, because
    /// later steps usually depend on it. `progress` gets the run so far
    /// after every step; `cancel` stops before the next step.
    pub async fn run(
        &self,
        suite: TestSuite,
        requests: Vec<Option<Request>>,
        ctx: SendContext,
        number: u32,
        progress: impl Fn(&TestRun),
        cancel: Arc<AtomicBool>,
    ) -> TestRun {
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
                let case = match request {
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
                        let step_ctx = SendContext {
                            scope: scope.clone(),
                            ..ctx.clone()
                        };
                        // The request's own Capture rules feed later steps
                        // too, like captures (the environment itself is left alone).
                        let saves = r.captures.clone();
                        let Sent { result, scripts } = self.requests.send_quietly(r, step_ctx).await;
                        // So do the variables its scripts set.
                        for (name, value) in &scripts.environment {
                            scope.set(name, value);
                        }
                        if let Ok(response) = &result {
                            for saved in funnel_domain::env_save::run(&saves, response) {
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
                        let mut case =
                            CaseResult::from_response(i, iteration, &name, &badge, &step.assertions, &result);
                        case.add_scripts(&scripts, result.as_ref().ok());
                        case
                    }
                };
                broken |= case.outcome == CaseOutcome::Failed;
                run.cases.push(case);
                run.duration_ms = started.elapsed().as_secs_f64() * 1000.0;
                progress(&run);
            }
        }
        run.duration_ms = started.elapsed().as_secs_f64() * 1000.0;
        run
    }
}

#[cfg(test)]
mod runner_tests {
    use super::*;
    use crate::ports::{
        GrpcTransport, HistoryRepository, HttpTransport, PreparedGrpc, PreparedHttp, ProgressSink, ProtoRegistry,
        ProtoSchema, SchemaIssue, ScriptInput, ScriptOutput, ScriptRunner, WsConnection, WsEventSink, WsTransport,
    };
    use crate::services::history::HistoryService;
    use async_trait::async_trait;
    use funnel_domain::testing::{Assertion, Capture, Op, Target, TestStep};
    use funnel_domain::{
        CollectionId, HistoryEntry, HttpRequest, RequestError, Response, ResponseStatus, ScriptTest, Settings, Timing,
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

    /// "Runs" `set NAME VALUE`, `url URL`, `test NAME` / `test! NAME` and
    /// `fail` lines; `untrusted` is never approved.
    struct FakeScripts;

    #[async_trait]
    impl ScriptRunner for FakeScripts {
        async fn run(&self, input: ScriptInput) -> ScriptOutput {
            let mut out = ScriptOutput {
                request: input.request,
                ..Default::default()
            };
            for line in input.code.lines() {
                let words: Vec<&str> = line.split(' ').collect();
                match words.as_slice() {
                    ["set", name, value] => out.environment.push((name.to_string(), value.to_string())),
                    ["url", url] => out.request.url = url.to_string(),
                    ["body", body] => out.request.body = body.to_string(),
                    ["test", name] => out.run.tests.push(ScriptTest {
                        name: name.to_string(),
                        error: None,
                    }),
                    ["test!", name] => out.run.tests.push(ScriptTest {
                        name: name.to_string(),
                        error: Some("no".into()),
                    }),
                    _ => out.run.error = Some(format!("can't {line}")),
                }
            }
            out
        }
        fn is_trusted(&self, code: &str) -> bool {
            code != "untrusted"
        }
        fn trust(&self, _: &str) {}
        fn toolchain(&self) -> Option<String> {
            None
        }
    }

    fn service() -> Arc<RequestService> {
        Arc::new(RequestService::new(
            Arc::new(FakeHttp),
            Arc::new(Unused),
            Arc::new(Unused),
            Arc::new(Unused),
            Arc::new(HistoryService::new(Arc::new(MemoryHistory::default()), 30)),
            Arc::new(FakeScripts),
        ))
    }

    fn context() -> SendContext {
        SendContext {
            scope: VariableScope::new(),
            settings: Settings::default(),
            environment: None,
        }
    }

    #[tokio::test]
    async fn a_pre_request_script_feeds_the_send_it_belongs_to() {
        let mut me = get("Me", "http://api/{{path}}");
        me.scripts.pre_request = "set path nope\nset t abc\nurl http://api/me?t={{t}}".into();
        me.scripts.post_response = "test named".into();
        let sent = service().send_quietly(me, context()).await;
        assert!(sent.result.unwrap().status.is_success());
        assert_eq!(sent.scripts.environment.len(), 2);
        assert_eq!(sent.scripts.score(), (1, 1));
    }

    #[tokio::test]
    async fn nothing_is_sent_when_a_script_fails_or_is_not_approved() {
        for (pre, post, why) in [
            ("explode", "", "can't explode"),
            ("untrusted", "", "pre-request script isn't approved"),
            ("", "untrusted", "post-response script isn't approved"),
        ] {
            let mut login = get("Login", "http://api/login");
            login.scripts.pre_request = pre.into();
            login.scripts.post_response = post.into();
            let error = service().send_quietly(login, context()).await.result.unwrap_err();
            assert!(matches!(error, RequestError::Script(_)));
            assert!(error.sentence().contains(why), "{}", error.sentence());
        }
    }

    #[tokio::test]
    async fn a_body_a_script_sets_is_sent_as_json_and_a_form_is_refused() {
        let mut login = get("Login", "http://api/login");
        login.scripts.pre_request = "body {\"a\":1}".into();
        assert!(service().send_quietly(login.clone(), context()).await.result.is_ok());
        let RequestKind::Http(h) = &mut login.kind else {
            panic!()
        };
        h.body.kind = funnel_domain::BodyKind::Form;
        let error = service().send_quietly(login, context()).await.result.unwrap_err();
        assert!(error.sentence().contains("can't replace a Form body"));
    }

    #[tokio::test]
    async fn script_variables_and_tests_count_in_a_suite() {
        let mut login = get("Login", "http://api/login");
        login.scripts.post_response = "set token abc\ntest ok".into();
        let me = get("Me", "http://api/me?t={{token}}");
        let mut bad = get("Again", "http://api/login");
        bad.scripts.post_response = "test! shape".into();
        let mut broken = get("Broken script", "http://api/login");
        broken.scripts.post_response = "explode".into();
        let c = CollectionId::new();
        let run_one = |requests: Vec<Request>| async move {
            let mut suite = TestSuite::new("S");
            suite.steps = requests.iter().map(|r| TestStep::new(c, r.id)).collect();
            TestService::new(Arc::new(NoRepo), service())
                .run(
                    suite,
                    requests.into_iter().map(Some).collect(),
                    context(),
                    1,
                    |_| {},
                    Arc::new(AtomicBool::new(false)),
                )
                .await
                .cases
        };
        let cases = run_one(vec![login, me, bad]).await;
        use CaseOutcome::*;
        assert_eq!(
            cases.iter().map(|c| c.outcome).collect::<Vec<_>>(),
            [Passed, Passed, Failed]
        );
        let last = cases[2].assertions.last().unwrap();
        assert_eq!((last.description.as_str(), last.actual.as_str()), ("shape", "no"));
        let cases = run_one(vec![broken]).await;
        assert_eq!(cases[0].outcome, Failed);
        assert_eq!(cases[0].error.as_deref(), Some("Post-response script: can't explode"));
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
        fn load_suites(&self) -> StorageResult<Vec<TestSuite>> {
            Ok(Vec::new())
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
            Arc::new(FakeScripts),
        ));
        let service = TestService::new(Arc::new(NoRepo), requests);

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
        let run = service
            .run(
                suite,
                vec![Some(login), Some(me), Some(broken), Some(after)],
                ctx,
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
            Arc::new(FakeScripts),
        ));
        let service = TestService::new(Arc::new(NoRepo), requests);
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
        let run = service
            .run(
                suite,
                vec![Some(login), Some(me)],
                ctx,
                1,
                |_| {},
                Arc::new(AtomicBool::new(false)),
            )
            .await;
        let statuses: Vec<_> = run.cases.iter().map(|c| c.status.as_str()).collect();
        assert_eq!(statuses, ["200", "200"], "{:#?}", run.cases);
    }
}
