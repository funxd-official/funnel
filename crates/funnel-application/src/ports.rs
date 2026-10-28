//! Ports: the boundaries the application needs from the outside world.
//! Infrastructure implements them; the desktop crate wires them together.

use async_trait::async_trait;
use funnel_domain::testing::SuiteId;
use funnel_domain::{
    Collection, CollectionId, EnvironmentSet, HistoryEntry, RequestError, Response, Settings, TestRun, TestSuite,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct StorageError(pub String);

pub type StorageResult<T> = Result<T, StorageError>;

// ---------------------------------------------------------------- progress

/// One step of an in-flight request (screen 38). Emitted once when the
/// phase starts (`done_ms: None`) and once when it ends.
#[derive(Clone, Debug, PartialEq)]
pub struct Phase {
    pub name: String,
    pub done_ms: Option<f64>,
}

pub type ProgressSink = Arc<dyn Fn(Phase) + Send + Sync>;

// ---------------------------------------------------------------- HTTP

#[derive(Clone, Debug, PartialEq)]
pub enum PreparedBody {
    None,
    Bytes(Vec<u8>),
    Form(Vec<(String, String)>),
    Multipart(Vec<PreparedPart>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum PreparedPart {
    Text { name: String, value: String },
    File { name: String, path: PathBuf },
}

/// An HTTP request with every variable resolved, ready for the wire.
#[derive(Clone, Debug, PartialEq)]
pub struct PreparedHttp {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: PreparedBody,
    pub timeout: Duration,
    pub follow_redirects: bool,
    pub verify_tls: bool,
}

#[async_trait]
pub trait HttpTransport: Send + Sync {
    async fn send(&self, request: PreparedHttp, progress: ProgressSink) -> Result<Response, RequestError>;
}

// ---------------------------------------------------------------- gRPC

#[derive(Clone, Debug, PartialEq)]
pub struct PreparedGrpc {
    pub address: String,
    pub tls: bool,
    pub proto_files: Vec<PathBuf>,
    pub service: String,
    pub method: String,
    pub message_json: String,
    pub metadata: Vec<(String, String)>,
    pub timeout: Duration,
    pub max_message_bytes: usize,
}

#[async_trait]
pub trait GrpcTransport: Send + Sync {
    async fn unary(&self, call: PreparedGrpc, progress: ProgressSink) -> Result<Response, RequestError>;

    /// Ask a running server for its services (gRPC server reflection).
    /// Returns an encoded `FileDescriptorSet`.
    async fn reflect(&self, address: &str, tls: bool, timeout: Duration) -> Result<Vec<u8>, RequestError>;
}

#[derive(Clone, Debug, PartialEq)]
pub struct MethodInfo {
    pub name: String,
    pub client_streaming: bool,
    pub server_streaming: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ServiceInfo {
    /// File the service is declared in, e.g. `orders.proto`.
    pub file: String,
    /// Fully qualified, e.g. `orders.v1.OrderService`.
    pub full_name: String,
    pub name: String,
    pub methods: Vec<MethodInfo>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProtoSchema {
    pub services: Vec<ServiceInfo>,
}

/// A JSON message that does not match the proto schema.
#[derive(Clone, Debug, PartialEq)]
pub struct SchemaIssue {
    pub line: usize,
    pub message: String,
    /// The whole message with this issue corrected, when Funnel knows how.
    pub fix: Option<String>,
}

/// Reads .proto files and answers schema questions about them.
pub trait ProtoRegistry: Send + Sync {
    fn load(&self, files: &[PathBuf]) -> Result<ProtoSchema, String>;
    fn validate(&self, files: &[PathBuf], service: &str, method: &str, json: &str) -> Result<(), SchemaIssue>;
    fn example_message(&self, files: &[PathBuf], service: &str, method: &str) -> Result<String, String>;
}

// ---------------------------------------------------------------- WebSocket

#[derive(Clone, Debug, PartialEq)]
pub enum WsEvent {
    Opened,
    Received {
        text: String,
        binary: bool,
        at: chrono::DateTime<chrono::Local>,
    },
    Pong {
        rtt_ms: f64,
    },
    Error(String),
    Closed {
        reason: String,
    },
}

pub type WsEventSink = Arc<dyn Fn(WsEvent) + Send + Sync>;

/// A live connection. Dropping it does not close it; call `close`.
pub trait WsConnection: Send + Sync {
    fn send_text(&self, text: String) -> Result<(), String>;
    fn close(&self);
}

#[async_trait]
pub trait WsTransport: Send + Sync {
    async fn connect(
        &self,
        url: String,
        headers: Vec<(String, String)>,
        events: WsEventSink,
    ) -> Result<Box<dyn WsConnection>, RequestError>;
}

// ---------------------------------------------------------------- storage

/// Collections as YAML files in the workspace folder (Git-friendly).
pub trait CollectionRepository: Send + Sync {
    fn load_all(&self) -> StorageResult<Vec<Collection>>;
    fn save(&self, collection: &Collection) -> StorageResult<()>;
    fn delete(&self, id: CollectionId) -> StorageResult<()>;
    /// Copy a .proto (or a descriptor set) into the workspace so the collection stays portable.
    fn store_proto(&self, file_name: &str, contents: &[u8]) -> StorageResult<PathBuf>;
    fn root(&self) -> &Path;
}

/// Test suites (YAML in the workspace, next to collections) and their runs.
pub trait TestRepository: Send + Sync {
    fn load_suites(&self) -> StorageResult<Vec<TestSuite>>;
    fn save_suite(&self, suite: &TestSuite) -> StorageResult<()>;
    fn delete_suite(&self, id: SuiteId) -> StorageResult<()>;
    /// Oldest first.
    fn load_runs(&self) -> StorageResult<Vec<TestRun>>;
    /// Keeps at most `keep` runs.
    fn append_run(&self, run: &TestRun, keep: usize) -> StorageResult<()>;
}

/// Environment names and non-secret values. Secret values never land here.
pub trait EnvironmentRepository: Send + Sync {
    fn load(&self) -> StorageResult<EnvironmentSet>;
    fn save(&self, set: &EnvironmentSet) -> StorageResult<()>;
}

/// OS keychain (or equivalent) for secret variable values.
pub trait SecretStore: Send + Sync {
    fn get(&self, key: &str) -> Option<String>;
    fn set(&self, key: &str, value: &str) -> StorageResult<()>;
    fn delete(&self, key: &str);
}

pub trait HistoryRepository: Send + Sync {
    fn load(&self) -> StorageResult<Vec<HistoryEntry>>;
    fn append(&self, entry: &HistoryEntry) -> StorageResult<()>;
    fn replace_all(&self, entries: &[HistoryEntry]) -> StorageResult<()>;
}

pub trait SettingsRepository: Send + Sync {
    fn load(&self) -> StorageResult<Settings>;
    fn save(&self, settings: &Settings) -> StorageResult<()>;
}
