//! Funnel infrastructure: concrete adapters behind the application's ports.

mod body;
pub mod grpc;
pub mod http;
pub mod paths;
pub mod proto;
pub mod reflection;
pub mod secrets;
pub mod storage;
pub mod ws;

pub use grpc::TonicGrpcTransport;
pub use http::ReqwestHttpTransport;
pub use paths::AppPaths;
pub use proto::ProtoxRegistry;
pub use secrets::{KeyringSecretStore, MemorySecretStore};
pub use storage::{
    FileTestRepository, JsonEnvironmentRepository, JsonSettingsRepository, JsonlHistoryRepository,
    YamlCollectionRepository,
};
pub use ws::TungsteniteWsTransport;
