//! Funnel infrastructure: concrete adapters behind the application's ports.

mod body;
pub mod git;
pub mod git_hosts;
pub mod grpc;
mod grpc_web;
pub mod http;
pub mod load;
pub mod oauth_apps;
pub mod paths;
pub mod proto;
pub mod reflection;
pub mod report_pdf;
pub mod scripts;
pub mod sealer;
pub mod secrets;
pub mod storage;
mod tls;
pub mod updater;
pub mod ws;

pub use git::{stop_quiet_git_on_exit, GitCli};
pub use git_hosts::HttpGitHosts;
pub use grpc::TonicGrpcTransport;
pub use http::ReqwestHttpTransport;
pub use load::NativeLoadTransport;
pub use paths::AppPaths;
pub use proto::ProtoxRegistry;
pub use scripts::QuickJsRunner;
pub use sealer::PasswordSealer;
pub use secrets::{KeyringSecretStore, MemorySecretStore};
pub use storage::{
    FileLoadRepository, FileTestRepository, JsonAccountRepository, JsonEnvironmentRepository, JsonSettingsRepository,
    JsonlHistoryRepository, YamlCollectionRepository, YamlFormat,
};
pub use updater::HttpUpdates;
pub use ws::TungsteniteWsTransport;
