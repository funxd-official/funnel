use super::ws::WsSession;
use funnel_application::ports::{Phase, SchemaIssue};
use funnel_domain::{CollectionId, Request, RequestError, RequestId, Response, ScriptReport, ScriptStage};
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
    Scripts,
    Options,
    Capture,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GrpcPane {
    #[default]
    Message,
    Metadata,
    Auth,
    Scripts,
    Options,
    Capture,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ResponsePane {
    #[default]
    Body,
    Headers,
    Timing,
    /// What the request's scripts did; there when it has some.
    Tests,
}

/// The computer's Go, which scripts run with.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum GoStatus {
    #[default]
    Unknown,
    Checking,
    Missing,
    Found(String),
}

pub enum RunState {
    Idle,
    Sending {
        job: u64,
        started: Instant,
        /// Active when it was sent: Capture saves there, even if another
        /// environment was chosen while waiting for the answer.
        env: Option<funnel_domain::EnvironmentId>,
        phases: Vec<Phase>,
        handle: tokio::task::JoinHandle<()>,
    },
    Done(Response),
    Failed(RequestError),
}

pub struct RequestView {
    pub http_pane: HttpPane,
    pub grpc_pane: GrpcPane,
    pub response_pane: ResponsePane,
    pub run: RunState,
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
    /// The Auth tab's password is readable (this tab only, never saved).
    pub show_password: bool,
    pub script_stage: ScriptStage,
    /// Scripts written here rather than brought by Git or an import, by
    /// stage; they need no approval to run.
    pub typed_scripts: [Option<String>; 2],
    /// What the scripts of the last send did.
    pub scripts: ScriptReport,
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
            show_password: false,
            script_stage: ScriptStage::default(),
            typed_scripts: Default::default(),
            scripts: ScriptReport::default(),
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
    pub editor: funnel_save_response::ui::ExampleEditor,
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

    pub fn is_dirty(&self) -> bool {
        match &self.example {
            Some(e) => e.editor.is_dirty() || self.draft != self.saved,
            None => self.draft != self.saved,
        }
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
