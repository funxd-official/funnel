//! "Try a sample collection" (screen 01): a small workspace that talks to
//! public echo services, so every protocol can be tried right away.

use crate::services::workspace::WorkspaceService;
use funnel_domain::{
    Auth, Body, BodyKind, Collection, EnvironmentSet, Folder, GrpcRequest, HttpMethod, HttpRequest, KeyValue, Node,
    Request, RequestKind, Variable, WsRequest,
};

pub const SAMPLE_PROTO_NAME: &str = "hello.proto";

/// Matches the HelloService exposed by grpcb.in.
pub const SAMPLE_PROTO: &str = r#"syntax = "proto3";

package hello;

service HelloService {
  rpc SayHello(HelloRequest) returns (HelloResponse);
}

message HelloRequest {
  string greeting = 1;
}

message HelloResponse {
  string reply = 1;
}
"#;

pub fn create(workspace: &WorkspaceService) -> (Collection, EnvironmentSet) {
    let mut envs = EnvironmentSet::default();
    let local = envs.add_environment("Local");
    let staging = envs.add_environment("Staging");
    let production = envs.add_environment("Production");
    envs.active = Some(staging);
    if let Some(p) = envs.environments.iter_mut().find(|e| e.id == production) {
        p.protected = true;
    }
    let var = |name: &str, desc: &str, values: [&str; 3], secret: bool| {
        let mut v = Variable::new(name);
        v.description = desc.into();
        v.secret = secret;
        for (env, value) in [local, staging, production].into_iter().zip(values) {
            v.values.insert(env, value.into());
        }
        v
    };
    envs.variables = vec![
        var(
            "host",
            "gRPC server",
            ["localhost:50051", "grpcb.in:9001", "grpcb.in:9001"],
            false,
        ),
        var(
            "api",
            "REST base URL",
            ["http://localhost:8080", "https://httpbin.org", "https://httpbin.org"],
            false,
        ),
        var(
            "ws_host",
            "WebSocket server",
            ["localhost:9001", "ws.postman-echo.com", "ws.postman-echo.com"],
            false,
        ),
        var("token", "API token", ["dev-token", "staging-token-3f1a", ""], true),
    ];

    let mut c = Collection::new("Shop Backend");

    let proto_path = workspace.store_proto(SAMPLE_PROTO_NAME, SAMPLE_PROTO.as_bytes()).ok();
    if let Some(path) = proto_path {
        let mut service = Folder::new("HelloService");
        service.children.push(Node::Request(Request::new(
            "SayHello",
            RequestKind::Grpc(GrpcRequest {
                address: "{{host}}".into(),
                proto_files: vec![path],
                service: "hello.HelloService".into(),
                method: "SayHello".into(),
                message: "{\n  \"greeting\": \"Funnel\"\n}".into(),
                tls: true,
                ..Default::default()
            }),
        )));
        c.folder_mut(SAMPLE_PROTO_NAME).children.push(Node::Folder(service));
    }

    let http = |name: &str, method: HttpMethod, url: &str, body: Option<&str>| {
        let mut h = HttpRequest {
            method,
            url: url.into(),
            headers: vec![KeyValue::new("X-Client", "funnel/0.1")],
            ..Default::default()
        };
        if let Some(json) = body {
            h.body = Body {
                kind: BodyKind::Json,
                json: json.into(),
                ..Default::default()
            };
            h.auth = Auth::Bearer {
                token: "{{token}}".into(),
                prefix: "Bearer".into(),
            };
        }
        h.sync_params_from_url();
        Node::Request(Request::new(name, RequestKind::Http(h)))
    };
    let rest = c.folder_mut("Public API");
    rest.children = vec![
        http("Get user", HttpMethod::Get, "{{api}}/get?user=usr_4410", None),
        http(
            "Create session",
            HttpMethod::Post,
            "{{api}}/post?remember=true",
            Some("{\n  \"email\": \"dev@funnel.local\",\n  \"remember\": true\n}"),
        ),
        http("Logout", HttpMethod::Delete, "{{api}}/delete", None),
    ];

    c.folder_mut("Realtime").children = vec![Node::Request(Request::new(
        "Echo feed",
        RequestKind::WebSocket(WsRequest {
            url: "wss://{{ws_host}}/raw".into(),
            compose: "{ \"op\": \"subscribe\", \"symbols\": [\"BTC-EUR\"] }".into(),
            ..Default::default()
        }),
    ))];

    (c, envs)
}
