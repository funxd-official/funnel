use directories::ProjectDirs;
use std::path::PathBuf;

/// Where Funnel keeps its files, per OS conventions:
/// macOS `~/Library/Application Support/app.Funnel.Funnel`,
/// Windows `%APPDATA%\Funnel\Funnel`, Linux `~/.local/share/funnel`.
#[derive(Clone, Debug)]
pub struct AppPaths {
    pub data_dir: PathBuf,
    pub config_dir: PathBuf,
    /// Collections as YAML; safe to put under Git.
    pub workspace_dir: PathBuf,
}

impl AppPaths {
    /// `FUNNEL_HOME` puts everything in one folder (portable / dev use);
    /// `FUNNEL_WORKSPACE` moves only the collections.
    pub fn resolve() -> Self {
        let home = std::env::var_os("FUNNEL_HOME").map(PathBuf::from);
        let dirs = ProjectDirs::from("app", "Funnel", "Funnel");
        let (data_dir, config_dir) = match (home, dirs) {
            (Some(h), _) => (h.clone(), h),
            (None, Some(d)) => (d.data_dir().to_path_buf(), d.config_dir().to_path_buf()),
            (None, None) => {
                let fallback = std::env::current_dir().unwrap_or_default().join(".funnel");
                (fallback.clone(), fallback)
            }
        };
        let workspace_dir = std::env::var_os("FUNNEL_WORKSPACE")
            .map(PathBuf::from)
            .unwrap_or_else(|| data_dir.join("workspace"));
        Self {
            data_dir,
            config_dir,
            workspace_dir,
        }
    }
}
