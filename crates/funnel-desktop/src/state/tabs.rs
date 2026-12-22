use super::ws::WsSession;
use funnel_application::ports::{Phase, SchemaIssue};
use funnel_domain::{CollectionId, Request, RequestError, RequestId, Response};
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TabId(pub u64);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HttpPane {
    Params,
    #[default]
    Headers,
    Body,
    Auth,
    Options,
    Capture,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GrpcPane {
    #[default]
    Message,
    Metadata,
    Auth,
    Options,
    Capture,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ResponsePane {
    #[default]
    Body,
    Headers,
    Timing,
    /// What the scripts logged, set and tested on the last send.
    Console,
}

/// One line of the Console tab.
#[derive(Clone, Debug, PartialEq)]
pub struct ConsoleLine {
    /// `before`, `request` or `after`.
    pub phase: &'static str,
    pub kind: ConsoleKind,
    pub text: String,
    /// Shown dim after the text: where a value went, a test's reason, `before.js:4`.
    pub detail: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConsoleKind {
    Log,
    Set,
    /// The script changed the request for this send.
    Change,
    Pass,
    Fail,
    Skip,
    Error,
    NotSent,
    /// Sent without scripts.
    Note,
}

/// The Before request script threw: the request wasn't sent (S1).
#[derive(Clone, Debug, PartialEq)]
pub struct ScriptFailure {
    pub message: String,
    pub line: Option<u32>,
    /// A variable the script found empty: what to fill.
    pub fill: Option<String>,
    /// The environment it was run with.
    pub env: String,
}

pub enum RunState {
    Idle,
    Sending {
        job: u64,
        started: Instant,
        /// Active when it was sent: Capture saves there, even if another
        /// environment was chosen while waiting for the answer.
        env: Option<funnel_domain::EnvironmentId>,
        /// The server a gRPC call went to, as the variables gave it then.
        grpc_host: Option<String>,
        phases: Vec<Phase>,
        handle: tokio::task::JoinHandle<()>,
        /// Run the After response script when it answers.
        scripts: bool,
    },
    Done(Response),
    Failed(RequestError),
}

pub struct RequestView {
    pub http_pane: HttpPane,
    pub grpc_pane: GrpcPane,
    pub response_pane: ResponsePane,
    pub run: RunState,
    /// The request as written when it was last sent (the draft may have
    /// changed since), for Save as example.
    pub sent: Option<Request>,
    pub banner_closed: bool,
    /// When the status banner appeared; it folds away by itself after a while.
    pub banner_since: Option<Instant>,
    pub schema: Option<SchemaIssue>,
    pub schema_checked: Option<String>,
    pub schema_closed: bool,
    pub ws: WsSession,
    pub retry_timeout: String,
    pub show_full_body: bool,
    /// `(service, method)` pairs from the request's .proto files.
    pub methods: Vec<(String, String)>,
    /// The proto files `methods` was read from, to reload when they change.
    pub methods_from: Option<Vec<std::path::PathBuf>>,
    /// Headers / metadata shown as JSON instead of the table (`None`: table).
    pub kv_json: Option<KvJson>,
    /// The last send's script lines (Console tab); only the last run is kept.
    pub console: Vec<ConsoleLine>,
    pub script_failed: Option<ScriptFailure>,
}

/// Key–value rows being edited as a JSON object.
#[derive(Clone, Debug, Default)]
pub struct KvJson {
    pub text: String,
    /// Why the text isn't a usable object yet; the rows stay as they were.
    pub error: Option<String>,
}

impl Default for RequestView {
    fn default() -> Self {
        Self {
            http_pane: HttpPane::default(),
            grpc_pane: GrpcPane::default(),
            response_pane: ResponsePane::default(),
            run: RunState::Idle,
            sent: None,
            banner_closed: false,
            banner_since: None,
            schema: None,
            schema_checked: None,
            schema_closed: false,
            ws: WsSession::default(),
            retry_timeout: "60".into(),
            show_full_body: false,
            methods: Vec::new(),
            methods_from: None,
            kv_json: None,
            console: Vec::new(),
            script_failed: None,
        }
    }
}

/// An open request. `draft` is edited live and autosaved into the
/// collection; `saved` is the last persisted copy (● when they differ).
pub struct Tab {
    pub id: TabId,
    pub collection: CollectionId,
    pub request_id: RequestId,
    pub draft: Request,
    pub saved: Request,
    /// Opened with a single click; editing or double-click pins it.
    pub preview: bool,
    pub view: RequestView,
    /// Set for an example's tab: the left side edits `draft` (with an id of
    /// its own), the right side the example's response.
    pub example: Option<Box<ExampleTab>>,
}

pub struct ExampleTab {
    /// The request the example belongs to.
    pub request: RequestId,
    pub request_name: String,
    pub view: funnel_save_response::ui::ExampleView,
}

impl Tab {
    pub fn new(id: TabId, collection: CollectionId, request: Request, preview: bool) -> Self {
        Self {
            id,
            collection,
            request_id: request.id,
            draft: request.clone(),
            saved: request,
            preview,
            view: RequestView::default(),
            example: None,
        }
    }

    pub fn of_request(&self) -> RequestId {
        self.example.as_ref().map_or(self.request_id, |e| e.request)
    }

    pub fn is_dirty(&self) -> bool {
        // An example is only read.
        self.example.is_none() && self.draft != self.saved
    }

    /// Badge in the tab bar: `e.g.` for an example.
    pub fn badge(&self) -> &'static str {
        if self.example.is_some() {
            "e.g."
        } else {
            self.draft.badge()
        }
    }

    pub fn is_sending(&self) -> bool {
        matches!(self.view.run, RunState::Sending { .. })
    }
}
