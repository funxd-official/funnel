//! Live network checks against public echo services.
//! Run with `cargo test -p funnel-infrastructure -- --ignored`.

use funnel_application::ports::{WsEvent, WsTransport};
use funnel_infrastructure::TungsteniteWsTransport;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[tokio::test]
#[ignore = "needs internet"]
async fn websocket_echo_round_trip() {
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let conn = TungsteniteWsTransport
        .connect(
            "wss://ws.postman-echo.com/raw".into(),
            Vec::new(),
            Arc::new(move |e| sink.lock().unwrap().push(e)),
        )
        .await
        .expect("connects");
    conn.send_text("hello funnel".into()).unwrap();
    for _ in 0..50 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let got = events
            .lock()
            .unwrap()
            .iter()
            .any(|e| matches!(e, WsEvent::Received { text, .. } if text == "hello funnel"));
        if got {
            conn.close();
            return;
        }
    }
    panic!("no echo: {:?}", events.lock().unwrap());
}

#[tokio::test]
#[ignore = "needs internet"]
async fn http_post_json() {
    use funnel_application::ports::{HttpTransport, PreparedBody, PreparedHttp};
    use funnel_infrastructure::ReqwestHttpTransport;
    let resp = ReqwestHttpTransport::default()
        .send(
            PreparedHttp {
                method: "POST".into(),
                url: "https://httpbin.org/post?x=1".into(),
                headers: vec![("Content-Type".into(), "application/json".into())],
                body: PreparedBody::Bytes(br#"{"a":1}"#.to_vec()),
                timeout: Duration::from_secs(20),
                follow_redirects: true,
                verify_tls: true,
            },
            Arc::new(|_| {}),
        )
        .await
        .expect("response");
    assert!(resp.status.is_success(), "{:?}", resp.status);
    assert!(resp.body.contains("\"a\": 1"));
}

#[tokio::test]
#[ignore = "needs internet"]
async fn grpc_unary_with_tls() {
    use funnel_application::ports::{GrpcTransport, PreparedGrpc};
    use funnel_infrastructure::{ProtoxRegistry, TonicGrpcTransport};
    let dir = std::env::temp_dir().join(format!("funnel-net-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let proto = dir.join("hello.proto");
    std::fs::write(&proto, funnel_application::sample::SAMPLE_PROTO).unwrap();
    let resp = TonicGrpcTransport::new(Arc::new(ProtoxRegistry::new()))
        .unary(
            PreparedGrpc {
                address: "grpcb.in:9001".into(),
                tls: true,
                proto_files: vec![proto],
                service: "hello.HelloService".into(),
                method: "SayHello".into(),
                message_json: r#"{"greeting":"Funnel"}"#.into(),
                metadata: Vec::new(),
                timeout: Duration::from_secs(20),
                max_message_bytes: 4 << 20,
                transport: Default::default(),
            },
            Arc::new(|_| {}),
        )
        .await
        .expect("response");
    assert!(resp.status.is_success(), "{:?}", resp.status);
    assert!(resp.body.contains("hello Funnel"), "{}", resp.body);
}

/// `FUNNEL_REFLECT=localhost:8081 cargo test -p funnel-infrastructure reflection -- --ignored`
#[tokio::test]
#[ignore = "needs a gRPC server with reflection"]
async fn reflection_lists_services() {
    use funnel_application::ports::{GrpcTransport, ProtoRegistry};
    let (address, tls) = match std::env::var("FUNNEL_REFLECT") {
        Ok(a) => (a, false),
        Err(_) => ("grpcb.in:9001".to_string(), true),
    };
    let registry = std::sync::Arc::new(funnel_infrastructure::ProtoxRegistry::new());
    let transport = funnel_infrastructure::TonicGrpcTransport::new(registry.clone());
    let bytes = transport
        .reflect(&address, tls, std::time::Duration::from_secs(10))
        .await
        .expect("reflection");
    let path = std::env::temp_dir().join(format!("funnel-reflect-{}.binpb", std::process::id()));
    std::fs::write(&path, bytes).unwrap();
    let schema = registry
        .load(std::slice::from_ref(&path))
        .expect("descriptor set loads");
    assert!(!schema.services.is_empty());
    for s in &schema.services {
        let methods: Vec<_> = s.methods.iter().map(|m| m.name.as_str()).collect();
        println!("{} ({}) → {methods:?}", s.full_name, s.file);
        let first = &s.methods[0].name;
        println!(
            "  example {first}: {}",
            registry
                .example_message(std::slice::from_ref(&path), &s.full_name, first)
                .unwrap()
                .replace('\n', " ")
        );
    }
}
