//! Turn a saved request plus the active variables into a wire-ready request.
//! Pure functions: easy to test, shared by Send, Copy as cURL and history.

use crate::ports::{PreparedBody, PreparedGrpc, PreparedHttp, PreparedPart};
use funnel_domain::request::DerivedHeader;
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

    let mut headers: Vec<(String, String)> = Vec::new();
    for DerivedHeader { name, value, .. } in req.derived_headers() {
        if req.body.kind == BodyKind::Multipart && name.eq_ignore_ascii_case("content-type") {
            continue; // the transport sets it with the boundary
        }
        if name.eq_ignore_ascii_case("authorization") {
            if let Some(v) = auth_header_value(&req.auth, &mut r) {
                headers.push((name, v));
            }
            continue;
        }
        let value = r.resolve(&value);
        headers.push((name, value));
    }
    for h in req.headers.iter().filter(|h| h.enabled && !h.key.trim().is_empty()) {
        let key = r.resolve(h.key.trim());
        let value = r.resolve(&h.value);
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
        timeout: Duration::from_secs(req.options.timeout_secs.unwrap_or(settings.timeout_secs).max(1) as u64),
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
    let address = r.resolve(req.address.trim());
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
    if let Some(v) = auth_header_value(&req.auth, &mut r) {
        metadata.push(("authorization".into(), v));
    }
    if let Auth::ApiKey { key, value, .. } = &req.auth {
        metadata.push((r.resolve(key).to_ascii_lowercase(), r.resolve(value)));
    }
    let prepared = PreparedGrpc {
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
            Some(format!("Basic {}", base64(raw.as_bytes())))
        }
        _ => None,
    }
}

fn base64(input: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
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
    fn reports_missing_variables() {
        let req = HttpRequest {
            url: "{{nope}}/x".into(),
            ..Default::default()
        };
        let err = prepare_http(&req, &scope(), &Settings::default()).unwrap_err();
        assert_eq!(err, RequestError::UnresolvedVariables(vec!["nope".into()]));
    }

    #[test]
    fn encodes_basic_auth() {
        assert_eq!(base64(b"admin:pw"), "YWRtaW46cHc=");
        assert_eq!(base64(b"ab"), "YWI=");
        assert_eq!(base64(b"abc"), "YWJj");
    }
}
