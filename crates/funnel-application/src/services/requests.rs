use super::history::HistoryService;
use super::prepare::{prepare_grpc, prepare_http};
use crate::ports::{
    GrpcTransport, HttpTransport, PreparedBody, PreparedHttp, ProgressSink, ProtoRegistry, SchemaIssue, WsConnection,
    WsEventSink, WsTransport,
};
use chrono::Utc;
use funnel_domain::history::SentRequest;
use funnel_domain::{
    HistoryEntry, HistoryId, HistoryOutcome, Request, RequestError, RequestKind, Response, Settings, VariableScope,
    WsRequest,
};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Everything a send needs besides the request itself.
#[derive(Clone)]
pub struct SendContext {
    pub scope: VariableScope,
    pub settings: Settings,
    pub environment: Option<String>,
}

/// Use case: send a request, then remember it in History.
pub struct RequestService {
    http: Arc<dyn HttpTransport>,
    grpc: Arc<dyn GrpcTransport>,
    ws: Arc<dyn WsTransport>,
    protos: Arc<dyn ProtoRegistry>,
    history: Arc<HistoryService>,
}

impl RequestService {
    pub fn new(
        http: Arc<dyn HttpTransport>,
        grpc: Arc<dyn GrpcTransport>,
        ws: Arc<dyn WsTransport>,
        protos: Arc<dyn ProtoRegistry>,
        history: Arc<HistoryService>,
    ) -> Self {
        Self {
            http,
            grpc,
            ws,
            protos,
            history,
        }
    }

    pub fn protos(&self) -> &Arc<dyn ProtoRegistry> {
        &self.protos
    }

    /// Fetch a server's own descriptors through gRPC server reflection.
    pub async fn reflect(&self, address: &str, tls: bool, timeout: Duration) -> Result<Vec<u8>, RequestError> {
        self.grpc.reflect(address, tls, timeout).await
    }

    /// Validate a gRPC message against its schema (screen 03).
    pub fn check_schema(&self, request: &Request) -> Result<(), SchemaIssue> {
        match &request.kind {
            RequestKind::Grpc(g) if !g.proto_files.is_empty() => {
                self.protos.validate(&g.proto_files, &g.service, &g.method, &g.message)
            }
            _ => Ok(()),
        }
    }

    pub async fn send(
        &self,
        request: Request,
        ctx: SendContext,
        progress: ProgressSink,
    ) -> Result<Response, RequestError> {
        self.send_inner(request, ctx, progress, true).await
    }

    /// Same as [`send`](Self::send) but not written to History, so a test
    /// run with many iterations doesn't bury the user's own requests.
    pub async fn send_quietly(&self, request: Request, ctx: SendContext) -> Result<Response, RequestError> {
        self.send_inner(request, ctx, Arc::new(|_| {}), false).await
    }

    async fn send_inner(
        &self,
        request: Request,
        ctx: SendContext,
        progress: ProgressSink,
        record: bool,
    ) -> Result<Response, RequestError> {
        let started = Instant::now();
        let (sent, result) = match &request.kind {
            RequestKind::Http(h) => match prepare_http(h, &ctx.scope, &ctx.settings) {
                Ok(p) => (sent_http(&p, &ctx.scope, &h.auth), self.http.send(p, progress).await),
                Err(e) => (SentRequest::default(), Err(e)),
            },
            RequestKind::Grpc(g) => {
                let prepared = prepare_grpc(g, &ctx.scope, &ctx.settings).and_then(|p| {
                    if ctx.settings.schema_check {
                        self.protos
                            .validate(&p.proto_files, &p.service, &p.method, &p.message_json)
                            .map_err(|i| RequestError::Schema {
                                line: i.line,
                                message: i.message,
                            })?;
                    }
                    Ok(p)
                });
                match prepared {
                    Ok(p) => {
                        let sent = SentRequest {
                            target: format!("{}/{}/{}", p.address, p.service, p.method),
                            headers: mask_pairs(&p.metadata, &ctx.scope, api_key(&g.auth, &ctx.scope).as_deref()),
                            body: ctx.scope.mask(&funnel_domain::masking::mask_json(&p.message_json)),
                        };
                        (sent, self.grpc.unary(p, progress).await)
                    }
                    Err(e) => (SentRequest::default(), Err(e)),
                }
            }
            RequestKind::WebSocket(_) => return Err(RequestError::Other("Use Connect for WebSocket requests.".into())),
        };

        let result = result.map_err(|e| masked(e, &ctx.scope));
        let reached_wire = !matches!(
            result,
            Err(RequestError::UnresolvedVariables(_)
                | RequestError::Schema { .. }
                | RequestError::InvalidTarget(_)
                | RequestError::Proto(_)
                | RequestError::Cancelled)
        );
        if record && reached_wire {
            let entry = HistoryEntry {
                id: HistoryId::new(),
                at: Utc::now(),
                request_id: Some(request.id),
                name: request.name.clone(),
                protocol: request.protocol(),
                badge: request.badge().to_string(),
                environment: ctx.environment.clone(),
                sent,
                outcome: match &result {
                    Ok(r) => {
                        let mut kept = r.clone();
                        funnel_domain::masking::mask_response(&mut kept, &ctx.scope);
                        HistoryOutcome::Response(kept)
                    }
                    Err(e) => HistoryOutcome::Failed(e.clone()),
                },
                duration_ms: started.elapsed().as_secs_f64() * 1000.0,
            };
            self.history.record(entry);
        }
        result
    }

    pub async fn connect_ws(
        &self,
        request: &WsRequest,
        scope: &VariableScope,
        events: WsEventSink,
    ) -> Result<Box<dyn WsConnection>, RequestError> {
        let (url, mut missing) = scope.interpolate(request.url.trim());
        let mut headers = Vec::new();
        for h in request.headers.iter().filter(|h| h.enabled && !h.key.trim().is_empty()) {
            let (k, m) = scope.interpolate(h.key.trim());
            missing.extend(m);
            let (v, m) = scope.interpolate(&h.value);
            missing.extend(m);
            headers.push((k, v));
        }
        if !missing.is_empty() {
            missing.dedup();
            return Err(RequestError::UnresolvedVariables(missing));
        }
        if url.is_empty() {
            return Err(RequestError::InvalidTarget("Enter a ws:// or wss:// URL.".into()));
        }
        self.ws
            .connect(url, headers, events)
            .await
            .map_err(|e| masked(e, scope))
    }
}

fn masked(e: RequestError, scope: &VariableScope) -> RequestError {
    match e {
        RequestError::InvalidTarget(text) => RequestError::InvalidTarget(scope.mask(&text)),
        e => e,
    }
}

fn sent_http(p: &PreparedHttp, scope: &VariableScope, auth: &funnel_domain::Auth) -> SentRequest {
    let key = api_key(auth, scope);
    let body = match &p.body {
        PreparedBody::None => String::new(),
        PreparedBody::Bytes(b) => funnel_domain::masking::mask_json(&String::from_utf8_lossy(b)),
        PreparedBody::Form(pairs) => pairs
            .iter()
            .map(|(k, v)| {
                let v = if funnel_domain::masking::is_sensitive_key(k) {
                    funnel_domain::masking::MASK
                } else {
                    v
                };
                format!("{k}={v}")
            })
            .collect::<Vec<_>>()
            .join("&"),
        PreparedBody::Multipart(parts) => format!("multipart/form-data · {} fields", parts.len()),
    };
    SentRequest {
        target: format!(
            "{} {}",
            p.method,
            scope.mask(&funnel_domain::masking::mask_url(&p.url, key.as_deref()))
        ),
        headers: mask_pairs(&p.headers, scope, key.as_deref()),
        body: scope.mask(&body),
    }
}

/// The name an API key is sent under, when that's the auth.
fn api_key(auth: &funnel_domain::Auth, scope: &VariableScope) -> Option<String> {
    match auth {
        funnel_domain::Auth::ApiKey { key, .. } => Some(scope.interpolate(key).0),
        _ => None,
    }
}

/// History's copy of headers: secret values hidden, and `Authorization`,
/// `Cookie` and their kin hidden whole, typed in or not (as in reports).
fn mask_pairs(pairs: &[(String, String)], scope: &VariableScope, api_key: Option<&str>) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(k, v)| {
            let own = api_key.is_some_and(|a| a.eq_ignore_ascii_case(k));
            let v = if own || funnel_domain::masking::is_sensitive_header(k) {
                funnel_domain::masking::MASK.to_string()
            } else {
                scope.mask(v)
            };
            (k.clone(), v)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{mask_pairs, sent_http};
    use crate::ports::{PreparedBody, PreparedHttp};
    use funnel_domain::{Auth, VariableScope};

    #[test]
    fn an_invalid_url_is_quoted_without_the_secret_that_filled_it() {
        use funnel_domain::RequestError::{InvalidTarget, Other};
        let mut scope = VariableScope::new();
        scope.insert("token", "s3cret-value", true);
        let e = super::masked(
            InvalidTarget("http://x:99999/?k=s3cret-value is not a valid URL.".into()),
            &scope,
        );
        assert!(matches!(&e, InvalidTarget(t) if !t.contains("s3cret-value") && t.contains("http://x:99999")));
        assert_eq!(
            super::masked(Other("as it was".into()), &scope),
            Other("as it was".into())
        );
    }

    #[test]
    fn history_hides_a_typed_in_password_in_the_body() {
        let mut p = PreparedHttp {
            method: "POST".into(),
            url: "https://x/login".into(),
            headers: Vec::new(),
            body: PreparedBody::Bytes(br#"{"user":"ana","password":"hunter2","otp":{"token":"991"}}"#.to_vec()),
            timeout: std::time::Duration::from_secs(30),
            follow_redirects: true,
            verify_tls: true,
        };
        let sent = sent_http(&p, &VariableScope::new(), &Auth::None);
        assert!(
            !sent.body.contains("hunter2") && !sent.body.contains("991"),
            "{}",
            sent.body
        );
        assert!(sent.body.contains("ana"), "other fields stay: {}", sent.body);
        p.body = PreparedBody::Form(vec![
            ("user".into(), "ana".into()),
            ("client_secret".into(), "s3".into()),
        ]);
        let sent = sent_http(&p, &VariableScope::new(), &Auth::None);
        assert_eq!(
            sent.body,
            format!("user=ana&client_secret={}", funnel_domain::masking::MASK)
        );
        // Not JSON: left as it was.
        p.body = PreparedBody::Bytes(b"plain text, password=nope".to_vec());
        assert_eq!(
            sent_http(&p, &VariableScope::new(), &Auth::None).body,
            "plain text, password=nope"
        );
    }

    #[test]
    fn history_hides_a_typed_in_api_key() {
        let p = PreparedHttp {
            method: "GET".into(),
            url: "https://x/a?api_key=k-111&page=2&shop=k-222#top".into(),
            headers: vec![("X-Shop-Key".into(), "k-333".into()), ("Accept".into(), "*/*".into())],
            body: PreparedBody::None,
            timeout: std::time::Duration::from_secs(30),
            follow_redirects: true,
            verify_tls: true,
        };
        let auth = |key: &str| Auth::ApiKey {
            key: key.into(),
            value: "typed".into(),
            location: Default::default(),
        };
        let sent = sent_http(&p, &VariableScope::new(), &auth("x-shop-key"));
        assert!(
            !sent.target.contains("k-111") && sent.target.contains("page=2"),
            "{}",
            sent.target
        );
        assert_eq!(sent.headers[0].1, funnel_domain::masking::MASK);
        assert_eq!(sent.headers[1].1, "*/*");
        let sent = sent_http(&p, &VariableScope::new(), &auth("shop"));
        assert!(!sent.target.contains("k-222"), "{}", sent.target);
    }

    #[test]
    fn history_hides_a_typed_in_authorization_header() {
        let pairs = vec![
            ("Authorization".to_string(), "Bearer eyJhbGciOi".to_string()),
            ("Accept".to_string(), "application/json".to_string()),
        ];
        let masked = mask_pairs(&pairs, &VariableScope::new(), None);
        assert_eq!(masked[0].1, funnel_domain::masking::MASK);
        assert_eq!(masked[1].1, "application/json");
    }
}
