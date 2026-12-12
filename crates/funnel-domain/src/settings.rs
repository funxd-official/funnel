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
    // gRPC
    pub grpc_max_message_mb: u32,
    pub grpc_transport: crate::request::GrpcTransportKind,
    /// Servers (`host:port`) found to take only gRPC-Web: Auto goes straight
    /// to it for them (this computer only).
    pub grpc_web_hosts: Vec<String>,
    // WebSocket
    pub ws_keep_messages: usize,
    // Editor
    pub schema_check: bool,
    pub format_json_on_paste: bool,
    pub confirm_production: bool,
    /// One click in the tree opens a tab the next click replaces.
    pub preview_tabs: bool,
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
    /// Folders closed in the collections tree, per workspace (this
    /// computer only), so the tree opens the way it was left.
    pub tree_collapsed: Vec<CollapsedFolders>,
    /// Share of the request pane next to the response, as dragged
    /// (`None` = the default split).
    pub pane_split: Option<f32>,
    /// The response under the request instead of next to it (REST, gRPC).
    pub response_below: bool,
    /// Share of the request pane above the response, as dragged.
    pub pane_split_below: Option<f32>,
    /// The tabs open when Funnel quit come back when it starts.
    pub reopen_tabs: bool,
    /// Width of the sidebar as dragged (`None` = the default).
    pub sidebar_width: Option<f32>,
    /// Height of a load test's Terminal as dragged (`None` = the default).
    pub terminal_height: Option<f32>,
    /// Text size in that Terminal, as zoomed (`None` = the default).
    pub terminal_font: Option<f32>,
    // Updates (37.1)
    pub update_channel: crate::update::Channel,
    /// Check at launch and every 6 hours.
    pub update_auto_check: bool,
    /// Download a new version in the background (restarting is still a choice).
    pub update_auto_download: bool,
    /// "Skip this version".
    pub update_skipped: Option<String>,
    pub update_last_checked: Option<chrono::DateTime<chrono::Utc>>,
    /// Set just before restarting into an update; the next launch says
    /// "Updated to …" once (37.6) and clears it.
    pub update_installing: Option<String>,
    /// Where the last report was saved (the Save dialog opens there).
    pub report_folder: Option<PathBuf>,
    /// Keys this version doesn't know (written by a newer one), saved back as
    /// they were: going back to an older version and forward again keeps them.
    #[serde(flatten)]
    pub unknown: std::collections::BTreeMap<String, serde_json::Value>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DisconnectedWorkspace {
    pub workspace: PathBuf,
    pub last_remote: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CollapsedFolders {
    pub workspace: PathBuf,
    pub folders: Vec<String>,
}

impl Settings {
    /// Folders closed in the tree of this workspace.
    pub fn collapsed_in(&self, workspace: &std::path::Path) -> Vec<String> {
        self.tree_collapsed
            .iter()
            .find(|c| c.workspace == workspace)
            .map(|c| c.folders.clone())
            .unwrap_or_default()
    }

    /// Remember the closed folders of a workspace. Only workspaces in
    /// Open Recent are kept, so the list doesn't grow forever.
    pub fn set_collapsed(&mut self, workspace: &std::path::Path, mut folders: Vec<String>) {
        folders.sort();
        self.tree_collapsed.retain(|c| c.workspace != workspace);
        if !folders.is_empty() {
            self.tree_collapsed.push(CollapsedFolders {
                workspace: workspace.to_path_buf(),
                folders,
            });
        }
        let recent = &self.recent_workspaces;
        self.tree_collapsed
            .retain(|c| c.workspace == workspace || recent.contains(&c.workspace));
    }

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
            grpc_max_message_mb: 4,
            grpc_transport: Default::default(),
            grpc_web_hosts: Vec::new(),
            ws_keep_messages: 10_000,
            schema_check: true,
            format_json_on_paste: true,
            confirm_production: true,
            preview_tabs: true,
            history_days: 30,
            mask_secrets: true,
            ui_scale: 1.0,
            workspace_dir: None,
            proto_folders: Vec::new(),
            git_ssh: true,
            recent_workspaces: Vec::new(),
            git_disconnected: Vec::new(),
            tree_collapsed: Vec::new(),
            pane_split: None,
            response_below: false,
            pane_split_below: None,
            reopen_tabs: true,
            sidebar_width: None,
            terminal_height: None,
            terminal_font: None,
            update_channel: crate::update::Channel::Stable,
            update_auto_check: true,
            update_auto_download: true,
            update_skipped: None,
            update_last_checked: None,
            update_installing: None,
            report_folder: None,
            unknown: Default::default(),
        }
    }
}

impl Settings {
    /// Response bodies above this are shown truncated (screen 42).
    pub const DISPLAY_LIMIT_BYTES: usize = 5 * 1024 * 1024;

    /// The interface size to draw with: `ui_scale` held to what a screen can
    /// show. Settings offers 90–125%, but a settings file edited by hand (or
    /// a damaged one) can say −1, 1000 or nothing a number is, and the UI
    /// library stops the app on a size it can't draw: Funnel would never
    /// open again until the file was mended by hand.
    pub fn zoom(&self) -> f32 {
        if self.ui_scale.is_finite() && self.ui_scale > 0.0 {
            self.ui_scale.clamp(0.5, 3.0)
        } else {
            1.0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn an_interface_size_out_of_range_is_held_to_one_a_screen_can_show() {
        let zoom = |ui_scale: f32| {
            Settings {
                ui_scale,
                ..Default::default()
            }
            .zoom()
        };
        for (typed, drawn) in [(1.0, 1.0), (0.9, 0.9), (1.25, 1.25), (0.5, 0.5), (3.0, 3.0)] {
            assert_eq!(zoom(typed), drawn);
        }
        assert_eq!(zoom(1000.0), 3.0);
        assert_eq!(zoom(1e-9), 0.5);
        for broken in [0.0, -1.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(zoom(broken), 1.0, "{broken}");
        }
    }

    #[test]
    fn keys_from_a_newer_version_are_saved_back() {
        let s: Settings = serde_json::from_str(r#"{"timeout_secs": 5, "from_the_future": {"a": [1]}}"#).unwrap();
        assert_eq!(s.timeout_secs, 5);
        let saved: serde_json::Value = serde_json::to_value(&s).unwrap();
        assert_eq!(saved["from_the_future"], serde_json::json!({"a": [1]}));
        // A known key is not kept twice.
        assert!(!s.unknown.contains_key("timeout_secs"));
    }

    #[test]
    fn collapsed_folders_are_kept_per_workspace() {
        let mut s = Settings::default();
        let (a, b, old) = (Path::new("/a"), Path::new("/b"), Path::new("/old"));
        s.remember_workspace(a);
        s.remember_workspace(b);
        s.set_collapsed(a, vec!["f2".into(), "f1".into()]);
        s.set_collapsed(b, vec!["f3".into()]);
        assert_eq!(s.collapsed_in(a), ["f1", "f2"]);
        assert_eq!(s.collapsed_in(b), ["f3"]);
        // Opening everything forgets the workspace.
        s.set_collapsed(b, Vec::new());
        assert!(s.collapsed_in(b).is_empty());
        assert_eq!(s.tree_collapsed.len(), 1);
        // A workspace no longer in Open Recent is dropped.
        s.tree_collapsed.push(CollapsedFolders {
            workspace: old.into(),
            folders: vec!["x".into()],
        });
        s.set_collapsed(a, vec!["f1".into()]);
        assert!(s.collapsed_in(old).is_empty());
    }

    #[test]
    fn older_settings_without_the_tree_still_load() {
        let s: Settings = serde_json::from_str(r#"{"timeout_secs": 5}"#).unwrap();
        assert!(s.tree_collapsed.is_empty());
        assert_eq!(s.timeout_secs, 5);
        assert!(s.preview_tabs, "older settings keep preview tabs on");
    }
}
