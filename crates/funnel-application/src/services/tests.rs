//! Use case: functional tests (screen 17). Runs a suite's steps in order,
//! checks each response, carries captured values to later steps, and keeps
//! the reports.

use super::requests::{RequestService, SendContext};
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
                        let result = self.requests.send_quietly(r, step_ctx).await;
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
                        CaseResult::from_response(i, iteration, &name, &badge, &step.assertions, &result)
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
