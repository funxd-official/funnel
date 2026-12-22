//! Funnel domain layer.
//!
//! Holds the entities (requests, collections, environments, history) and the
//! pure rules that operate on them: variable interpolation, URL ↔ params sync,
//! auto-derived headers and history diffs. Nothing here performs IO.

pub mod accounts;
pub mod changes;
pub mod collection;
pub mod env_save;
pub mod environment;
pub mod file_names;
pub mod history;
pub mod ids;
pub mod json;
pub mod loadtest;
pub mod masking;
pub mod merge;
pub mod report;
pub mod report_html;
pub mod request;
pub mod response;
pub mod script;
pub mod settings;
pub mod testing;
pub mod tools;
pub mod update;
pub mod url;
pub mod variables;

pub use collection::{Collection, Folder, Node, NodeKey, NodePath};
pub use environment::{Environment, EnvironmentSet, EnvironmentTemplate, Variable};
pub use history::{HistoryEntry, HistoryOutcome, SentRequest};
pub use ids::{CollectionId, EnvironmentId, FolderId, HistoryId, RequestId};
pub use request::{
    kv_from_json, kv_to_json, ApiKeyLocation, Auth, Body, BodyKind, GrpcRequest, HttpMethod, HttpOptions, HttpRequest,
    KeyValue, MultipartField, Protocol, RawType, Request, RequestKind, WsRequest,
};
pub use response::{RequestError, Response, ResponseStatus, Timing};
pub use settings::Settings;
pub use testing::{TestRun, TestStep, TestSuite};
pub use variables::{Segment, VariableScope};

/// Text without the byte order mark Windows programs put first.
pub fn without_bom(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}
