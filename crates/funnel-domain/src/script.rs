//! Request scripts: code that runs before a request is sent (it can stop
//! it) and after its response (tests, saving values). The engine lives in
//! infrastructure; this is what goes in and what comes out.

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

#[derive(Clone, Debug, Default)]
pub struct ScriptResponse {
    /// HTTP status, or the gRPC code (0 = OK).
    pub status: i64,
    /// `OK`, `Not Found`, `UNAVAILABLE`…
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
