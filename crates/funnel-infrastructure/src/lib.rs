//! Funnel infrastructure: concrete adapters behind the application's ports.

mod body;
pub mod git;
pub mod grpc;
pub mod http;
pub mod load;
pub mod paths;
pub mod proto;
pub mod reflection;
pub mod secrets;
pub mod storage;
pub mod ws;

pub use git::GitCli;
pub use grpc::TonicGrpcTransport;
pub use http::ReqwestHttpTransport;
pub use load::NativeLoadTransport;
pub use paths::AppPaths;
pub use proto::ProtoxRegistry;
pub use secrets::{KeyringSecretStore, MemorySecretStore};
pub use storage::{
    FileLoadRepository, FileTestRepository, JsonEnvironmentRepository, JsonSettingsRepository, JsonlHistoryRepository,
    YamlCollectionRepository, YamlFormat,
};
pub use ws::TungsteniteWsTransport;
