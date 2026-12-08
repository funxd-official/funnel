//! gRPC-Web against a local HTTP/1.1 server, as a proxy that doesn't pass
//! normal gRPC through answers.

use funnel_application::ports::{GrpcTransport, PreparedGrpc};
use funnel_domain::request::GrpcTransportKind;
use funnel_domain::ResponseStatus;
use funnel_infrastructure::{ProtoxRegistry, TonicGrpcTransport};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Answers gRPC-Web posts with `reply`; anything else (HTTP/2's opening
/// bytes) gets a plain 400. Counts the posts.
async fn server(reply: &'static [u8]) -> (String, Arc<AtomicUsize>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let posts = Arc::new(AtomicUsize::new(0));
    let counted = posts.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let posts = counted.clone();
            tokio::spawn(async move {
                let mut seen = Vec::new();
                let mut buf = [0u8; 4096];
                // The head, then the 5-byte frame and the message ("{}" is empty: 5 bytes in all).
                loop {
                    let Ok(n) = socket.read(&mut buf).await else { return };
                    if n == 0 {
                        return;
                    }
                    seen.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&seen).to_ascii_lowercase();
                    if !text.starts_with("post ") {
                        let _ = socket
                            .write_all(b"HTTP/1.1 400 Bad Request\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
                            .await;
                        return;
                    }
                    let Some(head) = text.find("\r\n\r\n") else { continue };
                    let length: usize = text
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:"))
                        .and_then(|v| v.trim().parse().ok())
                        .unwrap_or(0);
                    if seen.len() < head + 4 + length {
                        continue;
                    }
                    assert!(text.contains("application/grpc-web+proto"), "{text}");
                    assert!(text.contains("x-user: imam"), "metadata goes out as headers: {text}");
                    assert!(text.contains("grpc-timeout: 5s"), "the deadline, in seconds: {text}");
                    posts.fetch_add(1, Ordering::SeqCst);
                    let head = format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: application/grpc-web+proto\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                        reply.len()
                    );
                    let _ = socket.write_all(head.as_bytes()).await;
                    let _ = socket.write_all(reply).await;
                    return;
                }
            });
        }
    });
    (address, posts)
}

fn call(address: &str, transport: GrpcTransportKind) -> PreparedGrpc {
    let dir = std::env::temp_dir().join(format!("funnel-grpc-web-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let proto = dir.join("hello.proto");
    std::fs::write(&proto, funnel_application::sample::SAMPLE_PROTO).unwrap();
    PreparedGrpc {
        address: address.into(),
        tls: false,
        proto_files: vec![proto],
        service: "hello.HelloService".into(),
        method: "SayHello".into(),
        message_json: r#"{"greeting":"Funnel"}"#.into(),
        metadata: vec![("x-user".into(), "imam".into())],
        timeout: Duration::from_secs(5),
        max_message_bytes: 4 << 20,
        transport,
    }
}

// HelloResponse { reply: "hi" }, then the status frame.
const OK: &[u8] = b"\x00\x00\x00\x00\x04\x0a\x02hi\x80\x00\x00\x00\x10grpc-status: 0\r\n";
const DENIED: &[u8] = b"\x80\x00\x00\x00\x29grpc-status: 7\r\ngrpc-message: not%20you\r\n";

#[tokio::test]
async fn auto_switches_to_grpc_web_and_says_so() {
    let (address, posts) = server(OK).await;
    let grpc = TonicGrpcTransport::new(Arc::new(ProtoxRegistry::new()));
    let send = |kind| grpc.unary(call(&address, kind), Arc::new(|_| {}));

    let switched = send(GrpcTransportKind::Auto).await.expect("an answer over gRPC-Web");
    assert!(switched.status.is_success(), "{:?}", switched.status);
    assert!(switched.body.contains("\"hi\""), "{}", switched.body);
    assert!(switched.switched_to_grpc_web(), "{:?}", switched.timing);
    let web_ms = switched.timing.phases.last().unwrap().1;
    assert_eq!(switched.timing.total_ms, web_ms, "the refused try isn't in the total");
    assert_eq!(posts.load(Ordering::SeqCst), 1, "sent once over gRPC-Web");

    // Chosen (or remembered): no first try.
    let direct = send(GrpcTransportKind::GrpcWeb).await.unwrap();
    assert!(direct.grpc_web() && !direct.switched_to_grpc_web());

    // Normal gRPC only: the server's refusal is the answer.
    let refused = send(GrpcTransportKind::Grpc).await;
    assert!(!refused.is_ok_and(|r| r.status.is_success()));
    assert_eq!(posts.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn an_error_over_grpc_web_is_the_servers_status() {
    let (address, _) = server(DENIED).await;
    let grpc = TonicGrpcTransport::new(Arc::new(ProtoxRegistry::new()));
    let answer = grpc
        .unary(call(&address, GrpcTransportKind::Auto), Arc::new(|_| {}))
        .await
        .unwrap();
    assert_eq!(
        answer.status,
        ResponseStatus::Grpc {
            code: 7,
            name: "PERMISSION_DENIED".into(),
            message: "not you".into()
        }
    );
    assert!(answer.switched_to_grpc_web());
}

#[tokio::test]
async fn a_server_that_speaks_neither_keeps_the_first_error() {
    // Nothing listens here: both tries fail, and the first one is shown.
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = free.local_addr().unwrap().to_string();
    drop(free);
    let grpc = TonicGrpcTransport::new(Arc::new(ProtoxRegistry::new()));
    let auto = grpc
        .unary(call(&address, GrpcTransportKind::Auto), Arc::new(|_| {}))
        .await;
    let plain = grpc
        .unary(call(&address, GrpcTransportKind::Grpc), Arc::new(|_| {}))
        .await;
    assert_eq!(auto.unwrap_err(), plain.unwrap_err());
}

/// A normal gRPC server that takes gRPC-Web too, on one port. Its real
/// method fails (with a status, or by dropping the connection); a method it
/// doesn't have gets UNIMPLEMENTED. Counts the real calls and the posts.
async fn both(drop_the_call: bool) -> (String, Arc<AtomicUsize>, Arc<AtomicUsize>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let (calls, posts) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let counted = (calls.clone(), posts.clone());
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let (calls, posts) = counted.clone();
            tokio::spawn(async move {
                let mut start = [0u8; 4];
                if socket.peek(&mut start).await.unwrap_or(0) < 4 {
                    return;
                }
                if &start == b"POST" {
                    posts.fetch_add(1, Ordering::SeqCst);
                    let head = format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: application/grpc-web+proto\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                        OK.len()
                    );
                    let _ = socket.write_all(head.as_bytes()).await;
                    let _ = socket.write_all(OK).await;
                    return;
                }
                let Ok(mut connection) = h2::server::handshake(socket).await else {
                    return;
                };
                while let Some(Ok((request, mut respond))) = connection.accept().await {
                    let real = request.uri().path() == "/hello.HelloService/SayHello";
                    if real {
                        calls.fetch_add(1, Ordering::SeqCst);
                        if drop_the_call {
                            return;
                        }
                    }
                    let status = if real { "13" } else { "12" };
                    let answer = http::Response::builder()
                        .header("content-type", "application/grpc")
                        .header("grpc-status", status)
                        .body(())
                        .unwrap();
                    let _ = respond.send_response(answer, true);
                }
            });
        }
    });
    (address, calls, posts)
}

#[tokio::test]
async fn a_call_a_grpc_server_got_is_never_sent_again() {
    for drop_the_call in [false, true] {
        let (address, calls, posts) = both(drop_the_call).await;
        let grpc = TonicGrpcTransport::new(Arc::new(ProtoxRegistry::new()));
        let answer = grpc
            .unary(call(&address, GrpcTransportKind::Auto), Arc::new(|_| {}))
            .await;
        assert!(
            !answer.is_ok_and(|r| r.status.is_success()),
            "the failure is shown (dropped: {drop_the_call})"
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1, "dropped: {drop_the_call}");
        assert_eq!(posts.load(Ordering::SeqCst), 0, "not over gRPC-Web either");
    }
}

#[tokio::test]
async fn a_redirect_is_not_followed() {
    // Another host: it must never see the call (or its metadata).
    let (elsewhere, posts) = server(OK).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut buf = [0u8; 4096];
            let _ = socket.read(&mut buf).await;
            let moved = format!(
                "HTTP/1.1 307 Temporary Redirect\r\nlocation: http://{elsewhere}/hello.HelloService/SayHello\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
            );
            let _ = socket.write_all(moved.as_bytes()).await;
        }
    });
    let grpc = TonicGrpcTransport::new(Arc::new(ProtoxRegistry::new()));
    let error = grpc
        .unary(call(&address, GrpcTransportKind::GrpcWeb), Arc::new(|_| {}))
        .await
        .unwrap_err();
    assert!(error.sentence().contains("HTTP 307"), "{}", error.sentence());
    assert_eq!(posts.load(Ordering::SeqCst), 0, "the redirect wasn't followed");
}

#[tokio::test]
async fn a_load_test_keeps_the_answer_and_the_error_as_sent() {
    use funnel_application::ports::LoadTransport;
    use funnel_infrastructure::NativeLoadTransport;
    let load = NativeLoadTransport::new(Arc::new(ProtoxRegistry::new()));
    for (reply, status, said) in [
        (OK, "OK", "\"reply\": \"hi\""),
        (DENIED, "PERMISSION_DENIED", "not you"),
    ] {
        let (address, _) = server(reply).await;
        let target = load
            .grpc(vec![call(&address, GrpcTransportKind::GrpcWeb)], 1)
            .await
            .unwrap();
        for i in 0..3 {
            target.hit(i).await;
        }
        let samples = target.samples();
        assert_eq!(samples.len(), 1, "{samples:?}");
        assert_eq!(samples[0].0, status);
        assert!(samples[0].1.contains(said), "{samples:?}");
    }
}
