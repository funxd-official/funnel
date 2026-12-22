//! A load test against a small HTTP server on this machine (no network).

use funnel_application::{LoadService, SendContext};
use funnel_domain::loadtest::{LoadTest, StopWhen};
use funnel_domain::{HttpRequest, Request, RequestKind, Settings, VariableScope};
use funnel_infrastructure::{FileLoadRepository, NativeLoadTransport, ProtoxRegistry};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Keep-alive HTTP/1.1 server: every 10th request gets a 503. Counts connections.
async fn server(connections: Arc<AtomicUsize>) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let served = Arc::new(AtomicUsize::new(0));
    tokio::spawn(async move {
        loop {
            let (mut sock, _) = listener.accept().await.unwrap();
            connections.fetch_add(1, Ordering::Relaxed);
            let served = served.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let mut pending = Vec::new();
                loop {
                    let n = match sock.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => n,
                    };
                    pending.extend_from_slice(&buf[..n]);
                    while let Some(end) = pending.windows(4).position(|w| w == b"\r\n\r\n") {
                        pending.drain(..end + 4);
                        let i = served.fetch_add(1, Ordering::Relaxed) + 1;
                        let reply: &[u8] = if i.is_multiple_of(10) {
                            b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 4\r\n\r\nbusy"
                        } else {
                            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok"
                        };
                        if sock.write_all(reply).await.is_err() {
                            return;
                        }
                    }
                }
            });
        }
    });
    format!("http://{addr}")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn http_load_test_counts_every_call_and_reuses_connections() {
    let connections = Arc::new(AtomicUsize::new(0));
    let base = server(connections.clone()).await;
    let dir = std::env::temp_dir().join(format!("funnel-load-{}", std::process::id()));
    let repo = Arc::new(FileLoadRepository::new(dir.join("ws"), dir.join("load_runs.jsonl")));
    let registry = Arc::new(ProtoxRegistry::new());
    let service = LoadService::new(
        Arc::new(NativeLoadTransport::new(registry.clone())),
        registry,
        repo.clone(),
    );

    let request = Request::new(
        "Health",
        RequestKind::Http(HttpRequest {
            url: format!("{base}/health"),
            ..Default::default()
        }),
    );
    let mut test = LoadTest::new("Health · load", Default::default(), request.id);
    test.stop = StopWhen::Requests(500);
    test.concurrency = 10;
    // No timeout: calls must still be sent and answered as usual.
    test.timeout_secs = 0;
    test.limits.error_pct = Some(15.0);
    test.limits.p95_ms = Some(2000);
    let ctx = SendContext {
        scope: VariableScope::new(),
        settings: Settings::default(),
        environment: None,
    };
    let run = service
        .run(test.clone(), request, ctx, 1, Arc::new(AtomicBool::new(false)), |_| {})
        .await;

    assert_eq!(run.error, None);
    assert_eq!(run.summary.count, 500);
    assert_eq!(run.summary.failed, 50);
    assert_eq!(run.summary.statuses[0].label, "200 OK");
    assert_eq!(run.summary.statuses[1].label, "503 Service Unavailable");
    assert!(run.passed(), "{}", run.headline());
    // Keep-alive: about one connection per worker, not one per call.
    assert!(connections.load(Ordering::Relaxed) <= 20, "{connections:?}");
    assert_eq!(service.load_runs().len(), 1);
    // What the server really sent, once per kind; a body can hold a token,
    // so the saved run has none.
    let sample = |status: &str, body: &str| (status.to_string(), body.to_string());
    assert_eq!(
        run.summary.samples,
        vec![sample("200 OK", "ok"), sample("503 Service Unavailable", "busy")]
    );
    assert!(service.load_runs()[0].summary.samples.is_empty());

    // Saved tests round-trip through the workspace.
    service.save_test(&test).unwrap();
    assert_eq!(service.load_tests(), (vec![test], vec![]));
    let _ = std::fs::remove_dir_all(dir);
}
