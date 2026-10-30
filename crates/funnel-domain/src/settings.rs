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
    /// Workspaces opened before, newest first (File › Open Recent).
    pub recent_workspaces: Vec<PathBuf>,
    /// Workspaces disconnected from Git: `.git` is kept, Funnel doesn't
    /// sync them, and Connect offers to reconnect to `last_remote`.
    pub git_disconnected: Vec<DisconnectedWorkspace>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DisconnectedWorkspace {
    pub workspace: PathBuf,
    pub last_remote: String,
}

impl Settings {
    /// The remote a disconnected workspace used, for "Reconnect to …?".
    pub fn disconnected(&self, workspace: &std::path::Path) -> Option<&DisconnectedWorkspace> {
        self.git_disconnected.iter().find(|d| d.workspace == workspace)
    }

    /// Put a workspace at the top of Open Recent (at most 8, no repeats).
    pub fn remember_workspace(&mut self, path: &std::path::Path) {
        self.recent_workspaces.retain(|p| p != path);
        self.recent_workspaces.insert(0, path.to_path_buf());
        self.recent_workspaces.truncate(8);
    }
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
            recent_workspaces: Vec::new(),
            git_disconnected: Vec::new(),
        }
    }
}

impl Settings {
    /// Response bodies above this are shown truncated (screen 42).
    pub const DISPLAY_LIMIT_BYTES: usize = 5 * 1024 * 1024;
}
