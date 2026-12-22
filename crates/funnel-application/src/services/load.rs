use super::prepare::{prepare_grpc, prepare_http};
use crate::ports::{
    LoadRepository, LoadTarget, LoadTransport, PreparedGrpc, PreparedHttp, ProtoRegistry, StorageResult,
};
use crate::SendContext;
use chrono::Utc;
use funnel_domain::loadtest::{parse_csv, LoadRun, LoadRunId, LoadStats, LoadTest, LoadTestId, StopWhen};
use funnel_domain::report::thousands;
use funnel_domain::url::host_of;
use funnel_domain::variables::{is_dynamic, segments, Segment};
use funnel_domain::{Request, RequestError, RequestKind, VariableScope};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Reports kept on this computer.
pub const KEEP_RUNS: usize = 30;
/// Rows read from a data file at most.
const MAX_ROWS: usize = 10_000;
/// How often the live view gets new numbers.
const TICK: Duration = Duration::from_millis(500);

/// Use case: load tests (screens 19–20). Funnel's own engine: workers send
/// one prepared request over shared connections, with ramp-up, a rate
/// limit, and a stop after N calls or N seconds.
pub struct LoadService {
    transport: Arc<dyn LoadTransport>,
    protos: Arc<dyn ProtoRegistry>,
    repo: Arc<dyn LoadRepository>,
}

/// A request resolved for display: the URL (or address), its host, and
/// the headers / metadata with secrets masked.
pub struct Resolved {
    pub target: String,
    pub host: String,
    pub headers: Vec<(String, String)>,
    /// A gRPC call that goes over gRPC-Web (set, or a remembered server).
    pub grpc_web: bool,
}

/// The request resolved for every data row, ready to send.
enum Variants {
    Http(Vec<PreparedHttp>),
    Grpc(Vec<PreparedGrpc>),
}

impl LoadService {
    pub fn new(
        transport: Arc<dyn LoadTransport>,
        protos: Arc<dyn ProtoRegistry>,
        repo: Arc<dyn LoadRepository>,
    ) -> Self {
        Self {
            transport,
            protos,
            repo,
        }
    }

    /// Every load test that can be read, and what's wrong with the others.
    pub fn load_tests(&self) -> (Vec<LoadTest>, Vec<String>) {
        self.repo
            .load_tests()
            .unwrap_or_else(|e| (Vec::new(), vec![e.to_string()]))
    }

    pub fn save_test(&self, test: &LoadTest) -> StorageResult<()> {
        self.repo.save_test(test)
    }

    pub fn delete_test(&self, id: LoadTestId) -> StorageResult<()> {
        self.repo.delete_test(id)
    }

    /// Delete these reports and their call logs for good.
    pub fn delete_runs(&self, ids: &[funnel_domain::loadtest::LoadRunId]) -> StorageResult<()> {
        self.repo
            .delete_runs(&ids.iter().map(ToString::to_string).collect::<Vec<_>>())
    }

    /// Newest first.
    pub fn load_runs(&self) -> Vec<LoadRun> {
        let mut runs = self.repo.load_runs().unwrap_or_default();
        runs.reverse();
        runs
    }

    /// Where the load goes, resolved in the active environment. Not for
    /// printing as is: [`Self::command`] masks it.
    pub fn describe(&self, request: &Request, ctx: &SendContext) -> Result<Resolved, RequestError> {
        match &request.kind {
            RequestKind::Http(h) => {
                let p = prepare_http(h, &ctx.scope, &ctx.settings)?;
                Ok(Resolved {
                    target: p.url.clone(),
                    host: host_of(&p.url),
                    headers: p.headers.clone(),
                    grpc_web: false,
                })
            }
            RequestKind::Grpc(g) => {
                let p = prepare_grpc(g, &ctx.scope, &ctx.settings)?;
                Ok(Resolved {
                    grpc_web: p.transport == funnel_domain::request::GrpcTransportKind::GrpcWeb,
                    headers: p.metadata.clone(),
                    target: p.address.clone(),
                    host: p.address,
                })
            }
            RequestKind::WebSocket(_) => Err(not_for_websocket()),
        }
    }

    /// Run `test` against `request`. `progress` gets the numbers twice a
    /// second; the finished (or stopped) run is saved and returned.
    /// The `oha` / `ghz` command that repeats this test, complete and with
    /// every secret masked (the panel on screen 19, the PDF and the JSON).
    pub fn command(&self, test: &LoadTest, request: &Request, ctx: &SendContext) -> Result<String, RequestError> {
        let r = self.describe(request, ctx)?;
        Ok(repeat_command(test, request, &r, &ctx.scope))
    }

    pub async fn run(
        &self,
        test: LoadTest,
        request: Request,
        ctx: SendContext,
        number: u32,
        cancel: Arc<AtomicBool>,
        progress: impl Fn(&LoadRun) + Send + Sync + 'static,
    ) -> LoadRun {
        let mut run = LoadRun {
            id: LoadRunId::new(),
            test: test.id,
            name: test.name.clone(),
            number,
            started_at: Utc::now(),
            environment: ctx.environment.clone(),
            target: target_label(&request),
            host: String::new(),
            scheme: String::new(),
            command: String::new(),
            config: test.clone(),
            summary: Default::default(),
            cancelled: false,
            error: None,
            not_saved: None,
        };
        run.command = self.command(&test, &request, &ctx).unwrap_or_default();
        // Stop works while connecting too: a server that never answers can take as long as the timeout.
        let connected = tokio::select! {
            c = self.connect(&test, &request, &ctx) => c,
            _ = stopped(&cancel, None) => {
                run.cancelled = true;
                Err("Stopped before the first call.".into())
            }
        };
        let target = match connected {
            Ok((target, host)) => {
                match host.split_once("://") {
                    Some((scheme, h)) => {
                        run.scheme = scheme.to_string();
                        run.host = h.to_string();
                    }
                    None => run.host = host,
                }
                target
            }
            Err(e) => {
                run.error = Some(e);
                let _ = self.repo.append_run(&run, KEEP_RUNS);
                return run;
            }
        };

        let started = Instant::now();
        let stats = Arc::new(Mutex::new(LoadStats::default()));
        let sent = Arc::new(AtomicU64::new(0));
        let slots = Arc::new(AtomicU64::new(0));
        let done = Arc::new(AtomicBool::new(false));
        let test = Arc::new(test);

        // No more workers than calls to make, or than one computer has ports
        // for: `-c 4000000000` from a slip of the hand would start that many
        // tasks before the first call.
        let most = match test.stop {
            StopWhen::Requests(n) => n.clamp(1, MAX_WORKERS as u64) as u32,
            StopWhen::Seconds(_) => MAX_WORKERS,
        };
        let mut workers = Vec::new();
        for k in 0..test.concurrency.clamp(1, most) {
            let (target, stats, sent, slots, cancel, done, test) = (
                target.clone(),
                stats.clone(),
                sent.clone(),
                slots.clone(),
                cancel.clone(),
                done.clone(),
                test.clone(),
            );
            workers.push(tokio::spawn(async move {
                // Ramp-up: worker k joins once the ramp reaches k + 1 workers.
                while test.workers_at(started.elapsed().as_secs_f64()) <= k {
                    if cancel.load(Ordering::Relaxed) || done.load(Ordering::Relaxed) {
                        return;
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                loop {
                    if cancel.load(Ordering::Relaxed) || done.load(Ordering::Relaxed) {
                        return;
                    }
                    let i = match test.stop {
                        StopWhen::Requests(n) => {
                            let i = sent.fetch_add(1, Ordering::Relaxed);
                            if i >= n {
                                done.store(true, Ordering::Relaxed);
                                return;
                            }
                            i
                        }
                        StopWhen::Seconds(s) => {
                            if started.elapsed().as_secs() >= s {
                                done.store(true, Ordering::Relaxed);
                                return;
                            }
                            sent.fetch_add(1, Ordering::Relaxed)
                        }
                    };
                    // Stop and the end of a timed run cut a wait or a slow call
                    // short instead of waiting for its timeout.
                    let end = match test.stop {
                        // A time too far away to be a moment has no end to wait for.
                        StopWhen::Seconds(s) => started.checked_add(Duration::from_secs(s)),
                        StopWhen::Requests(_) => None,
                    };
                    // Rate limit: call number N may start at N / rps seconds.
                    if let Some(rate) = test.rate.filter(|r| *r > 0) {
                        let slot = slots.fetch_add(1, Ordering::Relaxed);
                        let due = started + Duration::from_secs_f64(slot as f64 / rate as f64);
                        tokio::select! {
                            _ = tokio::time::sleep_until(due.into()) => {}
                            _ = stopped(&cancel, end) => return,
                        }
                    }
                    let t = Instant::now();
                    let result = tokio::select! {
                        r = target.hit(i as usize) => Some(r),
                        _ = stopped(&cancel, end) => None,
                    };
                    let latency = t.elapsed().as_secs_f64() * 1000.0;
                    let at = t.duration_since(started).as_secs_f64();
                    let Some(result) = result else {
                        if !cancel.load(Ordering::Relaxed) {
                            let no_timeout = test.timeout_secs == 0;
                            stats.lock().expect("load stats").record_cut(at, latency, no_timeout);
                        }
                        return;
                    };
                    stats.lock().expect("load stats").record(at, latency, result);
                }
            }));
        }

        // Live numbers until every worker is done.
        let live = {
            let (stats, run, workers_done) = (stats.clone(), run.clone(), Arc::new(AtomicBool::new(false)));
            let flag = workers_done.clone();
            let handle = tokio::spawn(async move {
                let mut tick = tokio::time::interval(TICK);
                tick.tick().await;
                while !flag.load(Ordering::Relaxed) {
                    tick.tick().await;
                    // A short copy under the lock, sorted outside it and off the
                    // threads that make the calls.
                    let copy = stats.lock().expect("load stats").live_copy();
                    let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
                    let Ok(summary) = tokio::task::spawn_blocking(move || copy.summary(elapsed_ms)).await else {
                        continue;
                    };
                    let mut snapshot = run.clone();
                    snapshot.summary = summary;
                    progress(&snapshot);
                }
            });
            (handle, workers_done)
        };
        for w in workers {
            let _ = w.await;
        }
        // Before the live view's last tick, which takes up to half a second.
        let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        live.1.store(true, Ordering::Relaxed);
        let _ = live.0.await;

        run.summary = stats.lock().expect("load stats").summary(elapsed_ms);
        run.summary.samples = target.samples();
        for (message, _) in &mut run.summary.errors {
            *message = ctx.scope.mask(message);
        }
        run.cancelled = cancel.load(Ordering::Relaxed);
        let csv = funnel_domain::report::to_csv(&stats.lock().expect("load stats").csv_rows(&run.name));
        let saved = self
            .repo
            .append_run(&run, KEEP_RUNS)
            .and_then(|()| self.repo.save_calls(run.id, &csv));
        run.not_saved = saved.err().map(|e| e.0);
        run
    }

    /// The CSV of every call of a run, when it was kept.
    pub fn calls_csv(&self, run: funnel_domain::loadtest::LoadRunId) -> Option<String> {
        self.repo.load_calls(run).ok().flatten()
    }

    /// Resolve the request for every data row and open the connections.
    async fn connect(
        &self,
        test: &LoadTest,
        request: &Request,
        ctx: &SendContext,
    ) -> Result<(Arc<dyn LoadTarget>, String), String> {
        let scopes = fresh_copies(self.scopes(test, &ctx.scope)?, request);
        // No timeout is the longest wait a u32 of seconds can say (136 years).
        let timeout = Duration::from_secs(match test.timeout_secs {
            0 => u32::MAX,
            secs => secs,
        } as u64);
        let variants = match &request.kind {
            RequestKind::Http(h) => Variants::Http(
                scopes
                    .iter()
                    .map(|scope| prepare_http(h, scope, &ctx.settings).map(|p| PreparedHttp { timeout, ..p }))
                    .collect::<Result<_, _>>()
                    .map_err(|e| e.sentence())?,
            ),
            RequestKind::Grpc(g) => {
                let prepared: Vec<PreparedGrpc> = scopes
                    .iter()
                    .map(|scope| prepare_grpc(g, scope, &ctx.settings).map(|p| PreparedGrpc { timeout, ..p }))
                    .collect::<Result<_, _>>()
                    .map_err(|e| e.sentence())?;
                if let Some(p) = prepared.first() {
                    self.protos
                        .validate(&p.proto_files, &p.service, &p.method, &p.message_json)
                        .map_err(|i| format!("Line {}: {}", i.line, i.message))?;
                }
                Variants::Grpc(prepared)
            }
            RequestKind::WebSocket(_) => return Err(not_for_websocket().sentence()),
        };
        let (host, target) = match variants {
            Variants::Http(v) => {
                // Keep the scheme with the host (`https://staging…`) for the report.
                let host = match v[0].url.split_once("://") {
                    Some((scheme, _)) => format!("{scheme}://{}", host_of(&v[0].url)),
                    None => host_of(&v[0].url),
                };
                (host, self.transport.http(v).await)
            }
            Variants::Grpc(v) => {
                let host = v[0].address.clone();
                (host, self.transport.grpc(v, test.connection_count() as usize).await)
            }
        };
        target.map(|t| (t, host)).map_err(|e| e.sentence())
    }

    /// One variable scope per data row (or just the environment's).
    fn scopes(&self, test: &LoadTest, base: &VariableScope) -> Result<Vec<VariableScope>, String> {
        let Some(file) = test.data_file.as_deref().filter(|f| !f.trim().is_empty()) else {
            return Ok(vec![base.clone()]);
        };
        let text = self.repo.read_data_file(file).map_err(|e| match e.0.as_str() {
            "not found" => format!("Data file {file} isn't in the workspace. Choose it again under Data."),
            reason => format!("Can't read the data file {file}: {reason}."),
        })?;
        let rows = parse_csv(&text).map_err(|e| format!("{file}: {e}"))?;
        if rows.len() > MAX_ROWS {
            return Err(format!(
                "Data file {file} has {} rows. A load test reads up to {}: take rows out or split the file.",
                thousands(rows.len() as u64),
                thousands(MAX_ROWS as u64)
            ));
        }
        Ok(rows
            .into_iter()
            .map(|row| {
                let mut scope = base.clone();
                for (k, v) in row {
                    scope.insert(k, v, false);
                }
                scope
            })
            .collect())
    }
}

/// Calls prepared for a request that makes up values (`{{$randomInt 2 99}}`):
/// every copy draws its own, and the calls go round them.
/// shortcut: values repeat after `POOL` calls rather than being new on every
/// call; resolve per call if a test ever needs every value to be unique.
const POOL: usize = 1000;
/// The most workers a run starts, whatever Concurrency says.
const MAX_WORKERS: u32 = 65_535;
/// The copies together stay under this, for a request with a big body.
const POOL_BYTES: usize = 64 << 20;

/// The data rows (or the one environment scope) repeated so that each
/// prepared call draws its own made-up values; rows keep their order.
fn fresh_copies(scopes: Vec<VariableScope>, request: &Request) -> Vec<VariableScope> {
    let text = serde_json::to_string(&request.kind).unwrap_or_default();
    let makes_up = segments(&text)
        .iter()
        .any(|s| matches!(s, Segment::Var { name, .. } if is_dynamic(name)));
    if !makes_up || scopes.is_empty() {
        return scopes;
    }
    let rows = scopes.len();
    let copies = (POOL / rows).min(POOL_BYTES / text.len().max(1)).max(1);
    scopes.into_iter().cycle().take(rows * copies).collect()
}

/// Resolves once Stop is pressed or a timed run reaches its end.
async fn stopped(cancel: &AtomicBool, end: Option<Instant>) {
    while !cancel.load(Ordering::Relaxed) && end.is_none_or(|e| Instant::now() < e) {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn not_for_websocket() -> RequestError {
    RequestError::Other("Load tests work with REST and gRPC requests, not WebSocket.".into())
}

/// `POST /v1/sessions`, `RPC orders.v1.OrderService/CreateOrder`.
pub fn target_label(request: &Request) -> String {
    match &request.kind {
        RequestKind::Http(h) => {
            let (base, _) = funnel_domain::url::split_query(&h.url);
            let path = base
                .split_once("://")
                .map(|(_, rest)| rest)
                .unwrap_or(base)
                .split_once('/')
                .map(|(_, p)| format!("/{p}"))
                .unwrap_or_else(|| funnel_domain::masking::mask_url(base, None));
            format!("{} {path}", h.method.as_str())
        }
        RequestKind::Grpc(g) => format!("RPC {}/{}", g.service, g.method),
        RequestKind::WebSocket(w) => format!("WS {}", w.url),
    }
}

#[cfg(test)]
mod load_tests {
    use super::*;
    use crate::ports::LoadTransport;
    use async_trait::async_trait;
    use funnel_domain::loadtest::CallResult;
    use funnel_domain::{HttpRequest, Settings};
    use std::sync::atomic::AtomicUsize;

    /// Answers instantly; every 10th call is a 503.
    struct Fake(AtomicUsize);

    #[async_trait]
    impl LoadTarget for Fake {
        async fn hit(&self, variant: usize) -> CallResult {
            let n = self.0.fetch_add(1, Ordering::Relaxed);
            tokio::time::sleep(Duration::from_millis(2)).await;
            let _ = variant;
            if n % 10 == 9 {
                CallResult::Answered {
                    status: "503 Service Unavailable".into(),
                    ok: false,
                }
            } else {
                CallResult::Answered {
                    status: "200 OK".into(),
                    ok: true,
                }
            }
        }
    }

    struct FakeTransport;

    #[async_trait]
    impl LoadTransport for FakeTransport {
        async fn http(&self, variants: Vec<PreparedHttp>) -> Result<Arc<dyn LoadTarget>, RequestError> {
            assert_eq!(variants.len(), 2, "one variant per data row");
            assert!(variants[1].url.ends_with("/users/bo"));
            Ok(Arc::new(Fake(AtomicUsize::new(0))))
        }
        async fn grpc(&self, _: Vec<PreparedGrpc>, _: usize) -> Result<Arc<dyn LoadTarget>, RequestError> {
            unreachable!()
        }
    }

    struct Repo;
    impl LoadRepository for Repo {
        fn load_tests(&self) -> StorageResult<(Vec<LoadTest>, Vec<String>)> {
            Ok(Default::default())
        }
        fn save_test(&self, _: &LoadTest) -> StorageResult<()> {
            Ok(())
        }
        fn delete_test(&self, _: LoadTestId) -> StorageResult<()> {
            Ok(())
        }
        fn load_runs(&self) -> StorageResult<Vec<LoadRun>> {
            Ok(vec![])
        }
        fn append_run(&self, _: &LoadRun, _: usize) -> StorageResult<()> {
            Ok(())
        }
        fn read_data_file(&self, file: &str) -> StorageResult<String> {
            Ok(match file {
                "big.csv" => format!("user\n{}", "x\n".repeat(MAX_ROWS + 1)),
                _ => "user\nana\nbo\n".into(),
            })
        }
    }

    #[test]
    fn a_data_file_past_the_row_limit_is_refused_not_cut_off() {
        let service = LoadService::new(Arc::new(FakeTransport), Arc::new(NoProtos), Arc::new(Repo));
        let mut test = LoadTest::new("x", Default::default(), funnel_domain::RequestId::new());
        test.data_file = Some("big.csv".into());
        let said = service.scopes(&test, &VariableScope::new()).err().unwrap();
        assert!(said.contains("10,001 rows") && said.contains("up to 10,000"), "{said}");
        test.data_file = Some("users.csv".into());
        assert_eq!(service.scopes(&test, &VariableScope::new()).unwrap().len(), 2);
    }

    /// Every write fails, as on a full disk.
    struct FullDisk;
    impl LoadRepository for FullDisk {
        fn load_tests(&self) -> StorageResult<(Vec<LoadTest>, Vec<String>)> {
            Ok(Default::default())
        }
        fn save_test(&self, _: &LoadTest) -> StorageResult<()> {
            Ok(())
        }
        fn delete_test(&self, _: LoadTestId) -> StorageResult<()> {
            Ok(())
        }
        fn load_runs(&self) -> StorageResult<Vec<LoadRun>> {
            Ok(vec![])
        }
        fn append_run(&self, _: &LoadRun, _: usize) -> StorageResult<()> {
            Err(crate::ports::StorageError("disk full".into()))
        }
        fn read_data_file(&self, _: &str) -> StorageResult<String> {
            Ok("user\nana\nbo\n".into())
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_report_that_cant_be_saved_says_so() {
        let service = LoadService::new(Arc::new(FakeTransport), Arc::new(NoProtos), Arc::new(FullDisk));
        let request = Request::new(
            "Get user",
            RequestKind::Http(HttpRequest {
                url: "https://api.test/users/{{user}}".into(),
                ..Default::default()
            }),
        );
        let mut test = LoadTest::new("Get user · load", Default::default(), request.id);
        test.stop = StopWhen::Requests(5);
        test.data_file = Some("users.csv".into());
        let ctx = SendContext {
            scope: VariableScope::new(),
            settings: Settings::default(),
            environment: None,
        };
        let run = service
            .run(test, request, ctx, 1, Arc::new(AtomicBool::new(false)), |_| {})
            .await;
        assert_eq!(run.summary.count, 5);
        assert_eq!(run.not_saved.as_deref(), Some("disk full"));
    }

    struct NoProtos;
    impl ProtoRegistry for NoProtos {
        fn load(&self, _: &[std::path::PathBuf]) -> Result<crate::ports::ProtoSchema, String> {
            unreachable!()
        }
        fn validate(
            &self,
            _: &[std::path::PathBuf],
            _: &str,
            _: &str,
            _: &str,
        ) -> Result<(), crate::ports::SchemaIssue> {
            Ok(())
        }
        fn example_message(&self, _: &[std::path::PathBuf], _: &str, _: &str) -> Result<String, String> {
            unreachable!()
        }
        fn descriptor_set(&self, _: &[std::path::PathBuf]) -> Result<Vec<u8>, String> {
            unreachable!()
        }
    }

    #[test]
    fn made_up_values_get_a_pool_of_calls_and_rows_keep_their_order() {
        let http = HttpRequest {
            url: "https://api.test/b/{{$randomInt 1 1000000}}/{{user}}".into(),
            ..Default::default()
        };
        let request = Request::new("Batch", RequestKind::Http(http.clone()));
        let rows: Vec<VariableScope> = ["ana", "bo"]
            .iter()
            .map(|u| {
                let mut s = VariableScope::new();
                s.insert("user", *u, false);
                s
            })
            .collect();
        let pool = fresh_copies(rows.clone(), &request);
        assert_eq!(pool.len(), POOL);
        let urls: Vec<String> = pool
            .iter()
            .map(|s| prepare_http(&http, s, &Settings::default()).unwrap().url)
            .collect();
        assert!(urls[0].ends_with("/ana") && urls[1].ends_with("/bo") && urls[2].ends_with("/ana"));
        let different: std::collections::HashSet<_> = urls.iter().collect();
        assert!(different.len() > 900, "every call draws its own value");
        // Without a made-up value a test keeps one call per row.
        let plain = Request::new(
            "User",
            RequestKind::Http(HttpRequest {
                url: "https://api.test/{{user}}".into(),
                ..Default::default()
            }),
        );
        assert_eq!(fresh_copies(rows, &plain).len(), 2);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn sends_exactly_n_calls_and_reports_them() {
        let service = LoadService::new(Arc::new(FakeTransport), Arc::new(NoProtos), Arc::new(Repo));
        let request = Request::new(
            "Get user",
            RequestKind::Http(HttpRequest {
                url: "https://api.test/users/{{user}}".into(),
                ..Default::default()
            }),
        );
        let mut test = LoadTest::new("Get user · load", Default::default(), request.id);
        test.stop = StopWhen::Requests(200);
        test.concurrency = 8;
        test.data_file = Some("users.csv".into());
        test.limits.error_pct = Some(5.0);
        let ctx = SendContext {
            scope: VariableScope::new(),
            settings: Settings::default(),
            environment: Some("Staging".into()),
        };
        let ticks = Arc::new(AtomicUsize::new(0));
        let t = ticks.clone();
        let run = service
            .run(test, request, ctx, 1, Arc::new(AtomicBool::new(false)), move |_| {
                t.fetch_add(1, Ordering::Relaxed);
            })
            .await;
        assert_eq!(run.error, None);
        assert_eq!(run.summary.count, 200);
        // 8 busy workers, without the wait for the live view's last tick.
        let busy_ms = run.summary.avg_ms * 200.0 / 8.0;
        assert!(run.summary.duration_ms < busy_ms + 200.0, "{:?}", run.summary);
        assert_eq!(run.summary.failed, 20);
        assert_eq!(run.host, "api.test");
        assert_eq!(run.target, "GET /users/{{user}}");
        assert_eq!(run.headline(), "Failed · errors 10% > 5%");
    }

    /// A server that never answers within the test.
    struct Hangs;
    #[async_trait]
    impl LoadTarget for Hangs {
        async fn hit(&self, _: usize) -> CallResult {
            tokio::time::sleep(Duration::from_secs(60)).await;
            CallResult::Failed("timed out".into())
        }
    }
    struct HangsTransport;
    #[async_trait]
    impl LoadTransport for HangsTransport {
        async fn http(&self, _: Vec<PreparedHttp>) -> Result<Arc<dyn LoadTarget>, RequestError> {
            Ok(Arc::new(Hangs))
        }
        async fn grpc(&self, _: Vec<PreparedGrpc>, _: usize) -> Result<Arc<dyn LoadTarget>, RequestError> {
            unreachable!()
        }
    }

    fn hanging_run(stop: StopWhen) -> (LoadService, LoadTest, Request, SendContext) {
        let service = LoadService::new(Arc::new(HangsTransport), Arc::new(NoProtos), Arc::new(Repo));
        let request = Request::new(
            "Slow",
            RequestKind::Http(HttpRequest {
                url: "https://api.test/slow".into(),
                ..Default::default()
            }),
        );
        let mut test = LoadTest::new("Slow · load", Default::default(), request.id);
        test.stop = stop;
        test.concurrency = 4;
        test.rate = Some(1);
        let ctx = SendContext {
            scope: VariableScope::new(),
            settings: Settings::default(),
            environment: None,
        };
        (service, test, request, ctx)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stop_doesnt_wait_for_calls_in_flight() {
        let (service, test, request, ctx) = hanging_run(StopWhen::Requests(1000));
        let cancel = Arc::new(AtomicBool::new(false));
        let c = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            c.store(true, Ordering::Relaxed);
        });
        let t = Instant::now();
        let run = service.run(test, request, ctx, 1, cancel, |_| {}).await;
        assert!(t.elapsed() < Duration::from_secs(2), "took {:?}", t.elapsed());
        assert!(run.cancelled);
    }

    /// Connecting never ends, as with a server that drops every packet.
    struct ConnectHangs;
    #[async_trait]
    impl LoadTransport for ConnectHangs {
        async fn http(&self, _: Vec<PreparedHttp>) -> Result<Arc<dyn LoadTarget>, RequestError> {
            tokio::time::sleep(Duration::from_secs(60)).await;
            Ok(Arc::new(Hangs))
        }
        async fn grpc(&self, _: Vec<PreparedGrpc>, _: usize) -> Result<Arc<dyn LoadTarget>, RequestError> {
            unreachable!()
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stop_works_while_connecting() {
        let (_, test, request, ctx) = hanging_run(StopWhen::Requests(10));
        let service = LoadService::new(Arc::new(ConnectHangs), Arc::new(NoProtos), Arc::new(Repo));
        let cancel = Arc::new(AtomicBool::new(false));
        let c = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(200)).await;
            c.store(true, Ordering::Relaxed);
        });
        let t = Instant::now();
        let run = service.run(test, request, ctx, 1, cancel, |_| {}).await;
        assert!(t.elapsed() < Duration::from_secs(2), "took {:?}", t.elapsed());
        assert!(run.cancelled && run.summary.count == 0, "{run:?}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_timed_run_ends_on_time_with_slow_calls() {
        let (service, test, request, ctx) = hanging_run(StopWhen::Seconds(1));
        let t = Instant::now();
        let run = service
            .run(test, request, ctx, 1, Arc::new(AtomicBool::new(false)), |_| {})
            .await;
        assert!(t.elapsed() < Duration::from_secs(3), "took {:?}", t.elapsed());
        assert!(!run.cancelled);
    }

    /// Answers in 5 ms; after a while it takes as long as it is told.
    struct Stalls(Instant, Option<Duration>);

    #[async_trait]
    impl LoadTarget for Stalls {
        async fn hit(&self, _: usize) -> CallResult {
            let late = self.0.elapsed() > Duration::from_millis(400);
            let wait = self.1.filter(|_| late).unwrap_or(Duration::from_millis(5));
            tokio::time::sleep(wait).await;
            CallResult::Answered {
                status: "200 OK".into(),
                ok: true,
            }
        }
    }

    struct StallsTransport(Option<Duration>);

    #[async_trait]
    impl LoadTransport for StallsTransport {
        async fn http(&self, _: Vec<PreparedHttp>) -> Result<Arc<dyn LoadTarget>, RequestError> {
            Ok(Arc::new(Stalls(Instant::now(), self.0)))
        }
        async fn grpc(&self, _: Vec<PreparedGrpc>, _: usize) -> Result<Arc<dyn LoadTarget>, RequestError> {
            unreachable!()
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_server_that_hangs_until_the_end_fails_the_test() {
        // Hangs, always quick: only the first has stuck calls to report.
        for (stall, stuck) in [(Some(Duration::from_secs(60)), 4), (None, 0)] {
            let (_, mut test, request, ctx) = hanging_run(StopWhen::Seconds(2));
            test.rate = None;
            test.limits.error_pct = Some(0.0);
            let service = LoadService::new(Arc::new(StallsTransport(stall)), Arc::new(NoProtos), Arc::new(Repo));
            let run = service.run(test, request, ctx, 1, Default::default(), |_| {}).await;
            assert_eq!(
                (run.summary.failed, run.passed()),
                (stuck, stuck == 0),
                "{}",
                run.headline()
            );
        }
    }
}

/// The command for `r`, as resolved. Over gRPC-Web it says first that ghz
/// can't do that (a shell skips the line), in the form and in every report.
pub fn repeat_command(test: &LoadTest, request: &Request, r: &Resolved, scope: &VariableScope) -> String {
    let command = funnel_domain::masking::repeat_command(test, request, &r.target, &r.headers, scope);
    if r.grpc_web {
        format!("# ghz cannot send gRPC-Web: this needs a server that takes normal gRPC.\n{command}")
    } else {
        command
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_grpc_web_test_says_ghz_cant_repeat_it() {
        let request = Request::new(
            "Say hello",
            RequestKind::Grpc(funnel_domain::GrpcRequest {
                address: "api.test:443".into(),
                service: "s.S".into(),
                method: "M".into(),
                ..Default::default()
            }),
        );
        let mut r = Resolved {
            target: "api.test:443".into(),
            host: "api.test:443".into(),
            headers: Vec::new(),
            grpc_web: false,
        };
        let test = LoadTest::new("Load", Default::default(), request.id);
        let scope = VariableScope::new();
        assert!(repeat_command(&test, &request, &r, &scope).starts_with("ghz"));
        r.grpc_web = true;
        let command = repeat_command(&test, &request, &r, &scope);
        assert!(command.starts_with("# ghz cannot send gRPC-Web"), "{command}");
        assert!(
            command.lines().nth(1).is_some_and(|l| l.starts_with("ghz")),
            "{command}"
        );
    }
}
