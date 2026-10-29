use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// App-wide defaults (Settings screen). A request's Options tab can
/// override the request-level ones.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    // Network
    pub timeout_secs: u32,
    pub follow_redirects: bool,
    pub verify_tls: bool,
    pub send_cookies: bool,
    // gRPC
    pub grpc_max_message_mb: u32,
    // WebSocket
    pub ws_keep_messages: usize,
    // Editor
    pub schema_check: bool,
    pub format_json_on_paste: bool,
    pub confirm_production: bool,
    // Data & privacy
    pub history_days: u32,
    pub mask_secrets: bool,
    // Appearance
    pub ui_scale: f32,
    // Workspace: where collections and tests live (e.g. a Git repo).
    // `None` = the default folder in the app's data directory.
    pub workspace_dir: Option<PathBuf>,
    /// Extra folders to find imported .proto files in (this computer only).
    pub proto_folders: Vec<PathBuf>,
    /// Remotes that start with `git@` use this computer's SSH keys.
    pub git_ssh: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            timeout_secs: 20,
            follow_redirects: true,
            verify_tls: true,
            send_cookies: true,
            grpc_max_message_mb: 4,
            ws_keep_messages: 10_000,
            schema_check: true,
            format_json_on_paste: true,
            confirm_production: true,
            history_days: 30,
            mask_secrets: true,
            ui_scale: 1.0,
            workspace_dir: None,
            proto_folders: Vec::new(),
            git_ssh: true,
        }
    }
}

impl Settings {
    /// Response bodies above this are shown truncated (screen 42).
    pub const DISPLAY_LIMIT_BYTES: usize = 5 * 1024 * 1024;
}
