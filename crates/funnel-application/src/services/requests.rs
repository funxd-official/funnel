use super::history::HistoryService;
use super::prepare::{prepare_grpc, prepare_http};
use crate::ports::{
    GrpcTransport, HttpTransport, Phase, PreparedBody, PreparedHttp, ProgressSink, ProtoRegistry, SchemaIssue,
    ScriptInput, ScriptOutput, ScriptRequest, ScriptRunner, WsConnection, WsEventSink, WsTransport,
};
use chrono::Utc;
use funnel_domain::history::SentRequest;
use funnel_domain::{
    BodyKind, HistoryEntry, HistoryId, HistoryOutcome, HttpMethod, KeyValue, Request, RequestError, RequestKind,
    Response, ScriptReport, ScriptStage, Settings, VariableScope, WsRequest,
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

/// The answer to a send, and what the request's scripts did.
pub struct Sent {
    pub result: Result<Response, RequestError>,
    pub scripts: ScriptReport,
}

/// Use case: send a request, then remember it in History.
pub struct RequestService {
    http: Arc<dyn HttpTransport>,
    grpc: Arc<dyn GrpcTransport>,
    ws: Arc<dyn WsTransport>,
    protos: Arc<dyn ProtoRegistry>,
    history: Arc<HistoryService>,
    scripts: Arc<dyn ScriptRunner>,
}

impl RequestService {
    pub fn new(
        http: Arc<dyn HttpTransport>,
        grpc: Arc<dyn GrpcTransport>,
        ws: Arc<dyn WsTransport>,
        protos: Arc<dyn ProtoRegistry>,
        history: Arc<HistoryService>,
        scripts: Arc<dyn ScriptRunner>,
    ) -> Self {
        Self {
            http,
            grpc,
            ws,
            protos,
            history,
            scripts,
        }
    }

    pub fn scripts(&self) -> &Arc<dyn ScriptRunner> {
        &self.scripts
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

    pub async fn send(&self, request: Request, ctx: SendContext, progress: ProgressSink) -> Sent {
        self.send_inner(request, ctx, progress, true).await
    }

    /// Same as [`send`](Self::send) but not written to History, so a test
    /// run with many iterations doesn't bury the user's own requests.
    pub async fn send_quietly(&self, request: Request, ctx: SendContext) -> Sent {
        self.send_inner(request, ctx, Arc::new(|_| {}), false).await
    }

    async fn send_inner(
        &self,
        mut request: Request,
        mut ctx: SendContext,
        progress: ProgressSink,
        record: bool,
    ) -> Sent {
        let mut scripts = ScriptReport::default();
        if let Err(e) = self.pre_request(&mut request, &mut ctx, &progress, &mut scripts).await {
            return Sent {
                result: Err(e),
                scripts,
            };
        }
        let (sent, result) = self.exchange(&request, &ctx, progress.clone(), record).await;
        if let (Ok(response), Some(code)) = (&result, request.scripts.active(ScriptStage::PostResponse)) {
            let input = ScriptInput {
                stage: ScriptStage::PostResponse,
                code: code.to_string(),
                request_name: request.name.clone(),
                variables: variables(&ctx.scope),
                request: sent,
                response: Some(response.clone()),
            };
            let out = self.run_script(input, &progress).await;
            scripts.environment.extend(out.environment);
            scripts.post_response = Some(out.run);
        }
        Sent { result, scripts }
    }

    /// Run the pre-request script, if any: it may change `request` and the
    /// variables `request` is about to be resolved with.
    async fn pre_request(
        &self,
        request: &mut Request,
        ctx: &mut SendContext,
        progress: &ProgressSink,
        report: &mut ScriptReport,
    ) -> Result<(), RequestError> {
        if matches!(request.kind, RequestKind::WebSocket(_)) {
            return Ok(());
        }
        // Both are checked up front: sending first and only then refusing
        // the post-response script would be half a send.
        for stage in ScriptStage::ALL {
            if request
                .scripts
                .active(stage)
                .is_some_and(|c| !self.scripts.is_trusted(c))
            {
                return Err(RequestError::Script(format!(
                    "The {} script isn't approved on this computer yet. Open the request, read it in the Scripts tab and press Send.",
                    stage.label().to_lowercase()
                )));
            }
        }
        let Some(code) = request.scripts.active(ScriptStage::PreRequest).map(str::to_string) else {
            return Ok(());
        };
        let before = script_request(&request.kind);
        let input = ScriptInput {
            stage: ScriptStage::PreRequest,
            code,
            request_name: request.name.clone(),
            variables: variables(&ctx.scope),
            request: before.clone(),
            response: None,
        };
        let mut out = self.run_script(input, progress).await;
        if out.run.error.is_none() {
            out.run.error = apply_script_request(&mut request.kind, &before, out.request).err();
        }
        for (name, value) in out.environment.iter().chain(&out.variables) {
            ctx.scope.set(name, value);
        }
        let error = out.run.error.clone();
        report.environment = out.environment;
        report.pre_request = Some(out.run);
        match error {
            Some(e) => Err(RequestError::Script(format!(
                "Not sent, the pre-request script failed: {e}"
            ))),
            None => Ok(()),
        }
    }

    async fn run_script(&self, input: ScriptInput, progress: &ProgressSink) -> ScriptOutput {
        let name = format!("{} script", input.stage.label());
        progress(Phase {
            name: name.clone(),
            done_ms: None,
        });
        let started = Instant::now();
        let mut out = self.scripts.run(input).await;
        out.run.duration_ms = started.elapsed().as_secs_f64() * 1000.0;
        progress(Phase {
            name,
            done_ms: Some(out.run.duration_ms),
        });
        out
    }

    /// Resolve, send and remember. Also returns the request as it was sent
    /// (secrets included), for the post-response script.
    async fn exchange(
        &self,
        request: &Request,
        ctx: &SendContext,
        progress: ProgressSink,
        record: bool,
    ) -> (ScriptRequest, Result<Response, RequestError>) {
        let started = Instant::now();
        let mut wire = ScriptRequest::default();
        let (sent, result) = match &request.kind {
            RequestKind::Http(h) => match prepare_http(h, &ctx.scope, &ctx.settings) {
                Ok(p) => {
                    wire = ScriptRequest {
                        method: p.method.clone(),
                        url: p.url.clone(),
                        headers: p.headers.clone(),
                        body: body_text(&p.body),
                    };
                    (sent_http(&p, &ctx.scope), self.http.send(p, progress).await)
                }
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
                        wire = ScriptRequest {
                            method: format!("{}/{}", p.service, p.method),
                            url: p.address.clone(),
                            headers: p.metadata.clone(),
                            body: p.message_json.clone(),
                        };
                        let sent = SentRequest {
                            target: format!("{}/{}/{}", p.address, p.service, p.method),
                            headers: mask_pairs(&p.metadata, &ctx.scope),
                            body: ctx.scope.mask(&p.message_json),
                        };
                        (sent, self.grpc.unary(p, progress).await)
                    }
                    Err(e) => (SentRequest::default(), Err(e)),
                }
            }
            RequestKind::WebSocket(_) => {
                return (
                    wire,
                    Err(RequestError::Other("Use Connect for WebSocket requests.".into())),
                )
            }
        };

        // Validation problems never reached the server; keep them out of History.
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
                    Ok(r) => HistoryOutcome::Response(r.clone()),
                    Err(e) => HistoryOutcome::Failed(e.clone()),
                },
                duration_ms: started.elapsed().as_secs_f64() * 1000.0,
            };
            self.history.record(entry);
        }
        (wire, result)
    }

    pub async fn connect_ws(
        &self,
        request: &WsRequest,
        scope: &VariableScope,
        events: WsEventSink,
    ) -> Result<Box<dyn WsConnection>, RequestError> {
        let (url, mut missing) = scope.interpolate(request.url.trim());
        let mut headers = Vec::new();
        for h in request.headers.iter().filter(|h| h.enabled && !h.key.is_empty()) {
            let (v, m) = scope.interpolate(&h.value);
            missing.extend(m);
            headers.push((h.key.clone(), v));
        }
        if !missing.is_empty() {
            missing.dedup();
            return Err(RequestError::UnresolvedVariables(missing));
        }
        if url.is_empty() {
            return Err(RequestError::InvalidTarget("Enter a ws:// or wss:// URL.".into()));
        }
        self.ws.connect(url, headers, events).await
    }
}

fn variables(scope: &VariableScope) -> Vec<(String, String)> {
    scope.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

/// The request as written (`{{variables}}` included), for a pre-request script.
fn script_request(kind: &RequestKind) -> ScriptRequest {
    let pairs = |rows: &[KeyValue]| {
        rows.iter()
            .filter(|h| h.enabled && !h.key.trim().is_empty())
            .map(|h| (h.key.clone(), h.value.clone()))
            .collect()
    };
    match kind {
        RequestKind::Http(h) => ScriptRequest {
            method: h.method.as_str().to_string(),
            url: h.url.clone(),
            headers: pairs(&h.headers),
            body: match h.body.kind {
                BodyKind::Json => h.body.json.clone(),
                BodyKind::Raw => h.body.raw.clone(),
                BodyKind::None | BodyKind::Form | BodyKind::Multipart => String::new(),
            },
        },
        RequestKind::Grpc(g) => ScriptRequest {
            method: format!("{}/{}", g.service, g.method),
            url: g.address.clone(),
            headers: pairs(&g.metadata),
            body: g.message.clone(),
        },
        RequestKind::WebSocket(_) => ScriptRequest::default(),
    }
}

/// Put what the script changed into the request being sent.
fn apply_script_request(kind: &mut RequestKind, before: &ScriptRequest, after: ScriptRequest) -> Result<(), String> {
    let rows = |pairs: Vec<(String, String)>| pairs.into_iter().map(|(k, v)| KeyValue::new(k, v)).collect();
    match kind {
        RequestKind::Http(h) => {
            if after.method != before.method {
                h.method = HttpMethod::parse(&after.method)
                    .ok_or_else(|| format!("pm.Request.Method: {:?} isn't a method Funnel can send.", after.method))?;
            }
            h.url = after.url;
            if after.headers != before.headers {
                h.headers = rows(after.headers);
            }
            if after.body != before.body {
                match h.body.kind {
                    BodyKind::Json => h.body.json = after.body,
                    BodyKind::Raw => h.body.raw = after.body,
                    BodyKind::None if serde_json::from_str::<serde_json::Value>(&after.body).is_ok() => {
                        h.body.kind = BodyKind::Json;
                        h.body.json = after.body;
                    }
                    BodyKind::None => {
                        h.body.kind = BodyKind::Raw;
                        h.body.raw = after.body;
                    }
                    BodyKind::Form | BodyKind::Multipart => {
                        return Err(format!(
                            "pm.Request.Body can't replace a {} body. Use JSON or Raw, or put {{{{variables}}}} in the fields.",
                            h.body.kind.label()
                        ));
                    }
                }
            }
        }
        RequestKind::Grpc(g) => {
            if after.method != before.method {
                return Err("pm.Request.Method can't be changed for gRPC.".into());
            }
            g.address = after.url;
            g.message = after.body;
            if after.headers != before.headers {
                g.metadata = rows(after.headers);
            }
        }
        RequestKind::WebSocket(_) => {}
    }
    Ok(())
}

fn body_text(body: &PreparedBody) -> String {
    match body {
        PreparedBody::None => String::new(),
        PreparedBody::Bytes(b) => String::from_utf8_lossy(b).into_owned(),
        PreparedBody::Form(pairs) => pairs
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("&"),
        PreparedBody::Multipart(parts) => format!("multipart/form-data · {} fields", parts.len()),
    }
}

fn sent_http(p: &PreparedHttp, scope: &VariableScope) -> SentRequest {
    let body = body_text(&p.body);
    SentRequest {
        target: format!("{} {}", p.method, scope.mask(&p.url)),
        headers: mask_pairs(&p.headers, scope),
        body: scope.mask(&body),
    }
}

/// History's copy: secret values hidden, and `Authorization`, `Cookie` and
/// their kin hidden whole, typed in or not (the same rule as reports).
fn mask_pairs(pairs: &[(String, String)], scope: &VariableScope) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(k, v)| {
            let v = if funnel_domain::masking::is_sensitive_header(k) {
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
    use super::mask_pairs;
    use funnel_domain::VariableScope;

    #[test]
    fn history_hides_a_typed_in_authorization_header() {
        let pairs = vec![
            ("Authorization".to_string(), "Bearer eyJhbGciOi".to_string()),
            ("Accept".to_string(), "application/json".to_string()),
        ];
        let masked = mask_pairs(&pairs, &VariableScope::new());
        assert_eq!(masked[0].1, funnel_domain::masking::MASK);
        assert_eq!(masked[1].1, "application/json");
    }
}
