//! Turn a saved request plus the active variables into a wire-ready request.
//! Pure functions: easy to test, shared by Send, Copy as cURL and history.

use crate::ports::{PreparedBody, PreparedGrpc, PreparedHttp, PreparedPart};
use funnel_domain::request::{DerivedHeader, GrpcTransportKind};
use funnel_domain::url::encode;
use funnel_domain::{ApiKeyLocation, Auth, BodyKind, GrpcRequest, HttpRequest, RequestError, Settings, VariableScope};
use std::path::PathBuf;
use std::time::Duration;

/// Collects `{{variables}}` that had no value while resolving many fields.
struct Resolver<'a> {
    scope: &'a VariableScope,
    missing: Vec<String>,
}

impl<'a> Resolver<'a> {
    fn new(scope: &'a VariableScope) -> Self {
        Self {
            scope,
            missing: Vec::new(),
        }
    }

    fn resolve(&mut self, text: &str) -> String {
        let (out, missing) = self.scope.interpolate(text);
        for m in missing {
            if !self.missing.contains(&m) {
                self.missing.push(m);
            }
        }
        out
    }

    fn finish<T>(self, value: T) -> Result<T, RequestError> {
        if self.missing.is_empty() {
            Ok(value)
        } else {
            Err(RequestError::UnresolvedVariables(self.missing))
        }
    }
}

pub fn prepare_http(
    req: &HttpRequest,
    scope: &VariableScope,
    settings: &Settings,
) -> Result<PreparedHttp, RequestError> {
    let mut r = Resolver::new(scope);

    let mut url = r.resolve(req.url.trim());
    if url.is_empty() {
        return Err(RequestError::InvalidTarget("Enter a URL to send this request.".into()));
    }
    // A URL inside the query (`?next=https://…`) isn't this one's scheme.
    if !url.split_once("://").is_some_and(|(s, _)| !s.contains(['/', '?', '#'])) {
        url = format!("http://{url}");
    }

    if matches!(&req.auth, Auth::ApiKey { key, .. } if key.trim().is_empty()) {
        return Err(RequestError::InvalidTarget(
            "The API key in Auth has no name yet.".into(),
        ));
    }

    let mut headers: Vec<(String, String)> = Vec::new();
    for DerivedHeader { name, value, .. } in req.derived_headers() {
        if req.body.kind == BodyKind::Multipart && name.eq_ignore_ascii_case("content-type") {
            continue; // the transport sets it with the boundary
        }
        if name.eq_ignore_ascii_case("authorization") {
            if let Some(v) = auth_header_value(&req.auth, &mut r) {
                headers.push((name, v));
                continue;
            }
        }
        let value = r.resolve(&value);
        headers.push((name, value));
    }
    for h in req.headers.iter().filter(|h| h.enabled && !h.key.trim().is_empty()) {
        let key = r.resolve(h.key.trim());
        let value = r.resolve(&h.value);
        // The body is counted when it is sent. A Content-Length typed by
        // hand (or left in a pasted cURL) that doesn't match would cut the
        // body short for the server, the rest read as a second request.
        if key.eq_ignore_ascii_case("content-length") {
            continue;
        }
        headers.push((key, value));
    }

    if let Auth::ApiKey {
        key,
        value,
        location: ApiKeyLocation::Query,
    } = &req.auth
    {
        let (k, v) = (encode(&r.resolve(key)), encode(&r.resolve(value)));
        // Before any `#fragment`, which is never sent.
        let at = url.find('#').unwrap_or(url.len());
        let sep = if url[..at].contains('?') { '&' } else { '?' };
        url.insert_str(at, &format!("{sep}{k}={v}"));
    }

    let body = match req.body.kind {
        BodyKind::None => PreparedBody::None,
        BodyKind::Json => PreparedBody::Bytes(r.resolve(&req.body.json).into_bytes()),
        BodyKind::Raw => PreparedBody::Bytes(r.resolve(&req.body.raw).into_bytes()),
        BodyKind::Form => PreparedBody::Form(
            req.body
                .form
                .iter()
                .filter(|f| f.enabled && !f.key.is_empty())
                .map(|f| (r.resolve(&f.key), r.resolve(&f.value)))
                .collect(),
        ),
        BodyKind::Multipart => PreparedBody::Multipart(
            req.body
                .multipart
                .iter()
                .filter(|f| f.enabled && !f.key.is_empty())
                .map(|f| {
                    let name = r.resolve(&f.key);
                    if f.is_file {
                        PreparedPart::File {
                            name,
                            path: PathBuf::from(r.resolve(&f.value)),
                        }
                    } else {
                        PreparedPart::Text {
                            name,
                            value: r.resolve(&f.value),
                        }
                    }
                })
                .collect(),
        ),
    };

    let prepared = PreparedHttp {
        method: req.method.as_str().to_string(),
        url,
        headers,
        body,
        timeout: Duration::from_secs(match req.options.timeout_secs {
            // No limit, as curl's `--max-time 0`.
            Some(0) => u32::MAX,
            own => own.unwrap_or(settings.timeout_secs).max(1),
        } as u64),
        follow_redirects: req.options.follow_redirects && settings.follow_redirects,
        verify_tls: req.options.verify_tls && settings.verify_tls,
    };
    r.finish(prepared)
}

pub fn prepare_grpc(
    req: &GrpcRequest,
    scope: &VariableScope,
    settings: &Settings,
) -> Result<PreparedGrpc, RequestError> {
    if req.proto_files.is_empty() || req.service.is_empty() || req.method.is_empty() {
        return Err(RequestError::Proto(
            "Pick a method from an imported .proto file first.".into(),
        ));
    }
    let mut r = Resolver::new(scope);
    let address = funnel_domain::url::grpc_authority(&r.resolve(req.address.trim())).to_string();
    if address.is_empty() {
        return Err(RequestError::InvalidTarget(
            "Enter the server address (host:port).".into(),
        ));
    }
    let mut metadata: Vec<(String, String)> = req
        .metadata
        .iter()
        .filter(|m| m.enabled && !m.key.trim().is_empty())
        .map(|m| (r.resolve(m.key.trim()).to_ascii_lowercase(), r.resolve(&m.value)))
        .collect();
    // Auth replaces a row of the same name: two rows would both be sent.
    if let Some(v) = auth_header_value(&req.auth, &mut r) {
        metadata.retain(|(k, _)| k != "authorization");
        metadata.push(("authorization".into(), v));
    }
    if let Auth::ApiKey { key, value, .. } = &req.auth {
        let key = r.resolve(key).to_ascii_lowercase();
        metadata.retain(|(k, _)| *k != key);
        metadata.push((key, r.resolve(value)));
    }
    let transport = match req.transport {
        Some(own) => own,
        None if settings.grpc_web_hosts.contains(&address) => GrpcTransportKind::GrpcWeb,
        None => settings.grpc_transport,
    };
    let prepared = PreparedGrpc {
        transport,
        address,
        tls: req.tls,
        proto_files: req.proto_files.clone(),
        service: req.service.clone(),
        method: req.method.clone(),
        message_json: r.resolve(&req.message),
        metadata,
        timeout: Duration::from_secs(req.timeout_secs.unwrap_or(settings.timeout_secs).max(1) as u64),
        max_message_bytes: settings.grpc_max_message_mb as usize * 1024 * 1024,
    };
    r.finish(prepared)
}

fn auth_header_value(auth: &Auth, r: &mut Resolver<'_>) -> Option<String> {
    match auth {
        Auth::Bearer { token, prefix } => Some(format!("{} {}", prefix.trim(), r.resolve(token)).trim().to_string()),
        Auth::Basic { username, password } => {
            let raw = format!("{}:{}", r.resolve(username), r.resolve(password));
            Some(format!("Basic {}", funnel_domain::tools::encode(raw.as_bytes())))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_grpc_calls_transport_is_its_own_then_the_remembered_server_then_the_default() {
        use funnel_domain::request::GrpcTransportKind::{Auto, Grpc, GrpcWeb};
        let mut request = GrpcRequest {
            address: "{{host}}".into(),
            proto_files: vec!["a.proto".into()],
            service: "s.S".into(),
            method: "M".into(),
            ..Default::default()
        };
        let mut scope = VariableScope::new();
        scope.insert("host", "api.test:443", false);
        let mut settings = Settings::default();
        let transport = |r: &GrpcRequest, s: &Settings| prepare_grpc(r, &scope, s).unwrap().transport;
        assert_eq!(transport(&request, &settings), Auto);
        settings.grpc_transport = Grpc;
        assert_eq!(transport(&request, &settings), Grpc, "the default from Settings");
        // Remembered by the address the variables give, not as it is written.
        settings.grpc_web_hosts = vec!["api.test:443".into()];
        assert_eq!(transport(&request, &settings), GrpcWeb);
        request.transport = Some(Grpc);
        assert_eq!(transport(&request, &settings), Grpc, "the request's own choice wins");
    }
    use funnel_domain::{Body, HttpMethod, KeyValue};

    fn scope() -> VariableScope {
        let mut s = VariableScope::new();
        s.insert("api", "https://api.shop.com", false);
        s.insert("token", "secret-token", true);
        s
    }

    #[test]
    fn resolves_url_headers_and_body() {
        let req = HttpRequest {
            method: HttpMethod::Post,
            url: "{{api}}/v2/sessions?remember=true".into(),
            headers: vec![KeyValue::new("X-Client", "funnel/0.1")],
            body: Body {
                kind: BodyKind::Json,
                json: r#"{"t":"{{token}}"}"#.into(),
                ..Default::default()
            },
            auth: Auth::Bearer {
                token: "{{token}}".into(),
                prefix: "Bearer".into(),
            },
            ..Default::default()
        };
        let p = prepare_http(&req, &scope(), &Settings::default()).unwrap();
        assert_eq!(p.url, "https://api.shop.com/v2/sessions?remember=true");
        assert!(p.headers.contains(&("Content-Type".into(), "application/json".into())));
        assert!(p
            .headers
            .contains(&("Authorization".into(), "Bearer secret-token".into())));
        assert_eq!(p.body, PreparedBody::Bytes(br#"{"t":"secret-token"}"#.to_vec()));
        assert_eq!(p.timeout, Duration::from_secs(20));
    }

    #[test]
    fn a_url_without_a_scheme_gets_one_whatever_its_query_holds() {
        let url = |u: &str| {
            let req = HttpRequest {
                url: u.into(),
                ..Default::default()
            };
            prepare_http(&req, &scope(), &Settings::default()).unwrap().url
        };
        let next = "localhost:8080/login?next=https://a.com";
        assert_eq!(url(next), format!("http://{next}"));
        assert_eq!(url("a.dev?u=http://b"), "http://a.dev?u=http://b");
        assert_eq!(url("https://a.dev/x"), "https://a.dev/x");
    }

    #[test]
    fn an_api_key_in_the_query_is_one_parameter_and_is_sent() {
        let req = HttpRequest {
            url: "http://x/a?p=1#top".into(),
            auth: Auth::ApiKey {
                key: "k".into(),
                value: "a+b&c=d".into(),
                location: ApiKeyLocation::Query,
            },
            ..Default::default()
        };
        let p = prepare_http(&req, &scope(), &Settings::default()).unwrap();
        assert_eq!(p.url, "http://x/a?p=1&k=a%2Bb%26c%3Dd#top");
    }

    #[test]
    fn an_api_key_named_authorization_is_sent_and_a_nameless_one_is_refused() {
        let key = |name: &str| HttpRequest {
            url: "http://x/a".into(),
            auth: Auth::ApiKey {
                key: name.into(),
                value: "Token k".into(),
                location: ApiKeyLocation::Header,
            },
            ..Default::default()
        };
        let p = prepare_http(&key("Authorization"), &scope(), &Settings::default()).unwrap();
        assert_eq!(p.headers, [("Authorization".to_string(), "Token k".to_string())]);
        let refused = prepare_http(&key(" "), &scope(), &Settings::default());
        assert!(matches!(refused, Err(RequestError::InvalidTarget(_))));
    }

    #[test]
    fn a_timeout_of_zero_is_no_limit() {
        let mut req = HttpRequest {
            url: "http://x/a".into(),
            ..Default::default()
        };
        req.options.timeout_secs = Some(0);
        let p = prepare_http(&req, &scope(), &Settings::default()).unwrap();
        assert_eq!(p.timeout.as_secs(), u32::MAX as u64);
    }

    #[test]
    fn a_typed_content_length_is_left_to_the_transport() {
        let req = HttpRequest {
            url: "http://x/a".into(),
            headers: vec![KeyValue::new("content-LENGTH", "5"), KeyValue::new("X-Keep", "1")],
            ..Default::default()
        };
        let p = prepare_http(&req, &scope(), &Settings::default()).unwrap();
        assert!(p.headers.contains(&("X-Keep".into(), "1".into())));
        assert!(!p.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-length")));
    }

    #[test]
    fn a_grpc_address_pasted_with_a_scheme_is_dialled_without_it() {
        let mut scope = VariableScope::new();
        scope.insert("host", "https://api.test:443", false);
        let address = |typed: &str| {
            let request = GrpcRequest {
                address: typed.into(),
                proto_files: vec!["a.proto".into()],
                service: "s.S".into(),
                method: "M".into(),
                ..Default::default()
            };
            prepare_grpc(&request, &scope, &Settings::default()).unwrap().address
        };
        assert_eq!(address("https://localhost:50051"), "localhost:50051");
        assert_eq!(address(" grpc://localhost:50051 "), "localhost:50051");
        assert_eq!(address("{{host}}"), "api.test:443", "also when a variable brings it");
        assert_eq!(address("localhost:50051"), "localhost:50051");
    }

    #[test]
    fn reports_missing_variables() {
        let req = HttpRequest {
            url: "{{nope}}/x".into(),
            ..Default::default()
        };
        let err = prepare_http(&req, &scope(), &Settings::default()).unwrap_err();
        assert_eq!(err, RequestError::UnresolvedVariables(vec!["nope".into()]));
    }
}
