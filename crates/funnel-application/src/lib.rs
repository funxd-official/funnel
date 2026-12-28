//! Funnel application layer: use cases orchestrating the domain through ports.
//!
//! Dependency rule: this crate knows the domain and its own ports, never a
//! concrete transport, file format or UI toolkit.

pub mod import;
pub mod ports;
pub mod sample;
pub mod services;

pub use services::accounts::AccountService;
pub use services::environments::EnvironmentService;
pub use services::git::GitService;
pub use services::history::HistoryService;
pub use services::load::LoadService;
pub use services::requests::{RequestService, SendContext, Sent};
pub use services::settings::SettingsService;
pub use services::tests::TestService;
pub use services::workspace::WorkspaceService;
