//! Request scripts: code that runs before a request is sent (it can stop
//! it) and after its response (tests, saving values). The engine lives in
//! infrastructure; this is what goes in and what comes out.

use crate::request::{BodyKind, HttpMethod, KeyValue, Request, RequestKind};
use crate::response::{Response, ResponseStatus};
use serde::{Deserialize, Serialize};

/// A request's own scripts, saved with it (and shared through Git).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Scripts {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub before: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub after: String,
}

impl Scripts {
    pub fn is_empty(&self) -> bool {
        self.before.trim().is_empty() && self.after.trim().is_empty()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Before,
    After,
}

impl Phase {
    /// The Console label and the file name in error lines.
    pub fn label(self) -> &'static str {
        match self {
            Phase::Before => "before",
            Phase::After => "after",
        }
    }
}

/// What a script sees.
#[derive(Clone, Debug, Default)]
pub struct ScriptInput {
    pub code: String,
    /// Variables of the active environment and Globals, resolved.
    pub vars: Vec<(String, String)>,
    /// Globals only (`funnel.globals.get`).
    pub globals: Vec<(String, String)>,
    /// The active environment's name (`funnel.info.environment`).
    pub environment: String,
    pub request: ScriptRequest,
    /// After response only.
    pub response: Option<ScriptResponse>,
}

/// The request as written (`{{variables}}` unresolved, as in Postman); a
/// Before request script may change it for this send.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScriptRequest {
    pub name: String,
    pub method: String,
    pub url: String,
    pub body: String,
    /// Enabled headers (gRPC: metadata).
    pub headers: Vec<(String, String)>,
}

impl ScriptRequest {
    /// `request` as a script sees it: as written, `{{variables}}` unresolved
    /// (`funnel.variables.replaceIn()` resolves them), enabled headers only.
    pub fn of(request: &Request) -> Self {
        let enabled = |list: &[KeyValue]| {
            list.iter()
                .filter(|h| h.enabled && !h.key.trim().is_empty())
                .map(|h| (h.key.clone(), h.value.clone()))
                .collect::<Vec<_>>()
        };
        let (method, url, body, headers) = match &request.kind {
            RequestKind::Http(h) => {
                let body = match h.body.kind {
                    BodyKind::Json => h.body.json.clone(),
                    BodyKind::Raw => h.body.raw.clone(),
                    _ => String::new(),
                };
                (h.method.as_str().to_string(), h.url.clone(), body, enabled(&h.headers))
            }
            RequestKind::Grpc(g) => (
                "RPC".to_string(),
                format!("{}/{}/{}", g.address, g.service, g.method),
                g.message.clone(),
                enabled(&g.metadata),
            ),
            RequestKind::WebSocket(w) => ("WS".to_string(), w.url.clone(), String::new(), enabled(&w.headers)),
        };
        Self {
            name: request.name.clone(),
            method,
            url,
            body,
            headers,
        }
    }

    /// What a Before request script changed, put into `request` (the copy
    /// being sent, never the saved one).
    pub fn apply_to(&self, request: &mut Request) {
        let headers = |list: &mut Vec<KeyValue>| {
            // Turned-off rows stay as they are; the enabled ones are what the script saw.
            list.retain(|h| !h.enabled);
            list.extend(self.headers.iter().map(|(k, v)| KeyValue::new(k, v)));
        };
        match &mut request.kind {
            RequestKind::Http(h) => {
                if let Some(m) = HttpMethod::ALL
                    .into_iter()
                    .find(|m| m.as_str().eq_ignore_ascii_case(&self.method))
                {
                    h.method = m;
                }
                h.url = self.url.clone();
                match h.body.kind {
                    BodyKind::Json => h.body.json = self.body.clone(),
                    BodyKind::Raw => h.body.raw = self.body.clone(),
                    BodyKind::None if !self.body.is_empty() => {
                        h.body.kind = BodyKind::Raw;
                        h.body.raw = self.body.clone();
                    }
                    _ => {}
                }
                headers(&mut h.headers);
            }
            RequestKind::Grpc(g) => {
                g.message = self.body.clone();
                headers(&mut g.metadata);
            }
            RequestKind::WebSocket(_) => {}
        }
    }
}

impl ScriptResponse {
    /// gRPC: the code and its name, trailers as headers.
    pub fn of(r: &Response) -> Self {
        let (status, status_text) = match &r.status {
            ResponseStatus::Http { code, reason } => (*code as i64, reason.clone()),
            ResponseStatus::Grpc { code, name, .. } => (*code as i64, name.clone()),
        };
        Self {
            status,
            status_text,
            body: if r.truncated && !r.raw.is_empty() {
                String::from_utf8_lossy(&r.raw).into_owned()
            } else {
                r.body.clone()
            },
            headers: if matches!(r.status, ResponseStatus::Grpc { .. }) {
                r.trailers.clone()
            } else {
                r.headers.clone()
            },
            time_ms: r.timing.total_ms,
            size: r.size_bytes,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct ScriptResponse {
    /// HTTP status, or the gRPC code (0 = OK).
    pub status: i64,
    pub status_text: String,
    pub body: String,
    pub headers: Vec<(String, String)>,
    pub time_ms: f64,
    pub size: usize,
}

/// What a script did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScriptOutput {
    /// `funnel.env.set(name, value)`, in order.
    pub sets: Vec<(String, String)>,
    /// `funnel.globals.set(name, value)`.
    pub global_sets: Vec<(String, String)>,
    /// `funnel.variables.set(name, value)`: for this send only, never saved.
    pub local_sets: Vec<(String, String)>,
    /// The request after a Before request script (method, URL, body,
    /// headers), when it changed anything.
    pub request: Option<ScriptRequest>,
    /// `funnel.execution.skipRequest()`: don't send, without an error.
    pub skip: bool,
    /// `console.log(...)` lines.
    pub logs: Vec<String>,
    pub tests: Vec<ScriptTest>,
    /// It threw (or ran too long): the message and the line in the script.
    pub error: Option<ScriptError>,
    /// Names `funnel.env.get` found empty: what to fill when it fails.
    pub empty_reads: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ScriptTest {
    pub name: String,
    pub passed: bool,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ScriptError {
    pub message: String,
    pub line: Option<u32>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::request::HttpRequest;

    #[test]
    fn script_changes_go_to_the_copy_being_sent() {
        let mut r = Request::new(
            "Login",
            RequestKind::Http(HttpRequest {
                url: "{{api}}/token".into(),
                headers: vec![KeyValue::new("Accept", "application/json"), {
                    let mut off = KeyValue::new("X-Debug", "1");
                    off.enabled = false;
                    off
                }],
                ..Default::default()
            }),
        );
        ScriptRequest {
            name: "Login".into(),
            method: "post".into(),
            url: "{{api}}/token?v=2".into(),
            body: "{\"a\":1}".into(),
            headers: vec![("X-Signature".into(), "abc".into())],
        }
        .apply_to(&mut r);
        let RequestKind::Http(h) = &r.kind else { unreachable!() };
        assert_eq!(h.method.as_str(), "POST");
        assert_eq!(h.url, "{{api}}/token?v=2");
        assert_eq!((h.body.kind, h.body.raw.as_str()), (BodyKind::Raw, "{\"a\":1}"));
        let keys: Vec<_> = h.headers.iter().map(|k| (k.key.as_str(), k.enabled)).collect();
        assert_eq!(
            keys,
            [("X-Debug", false), ("X-Signature", true)],
            "a turned-off row stays"
        );
    }
}
