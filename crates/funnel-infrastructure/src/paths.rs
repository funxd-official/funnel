use directories::ProjectDirs;
use std::path::{Path, PathBuf};

/// Where Funnel keeps its files, per OS conventions:
/// macOS `~/Library/Application Support/app.Funnel.Funnel`,
/// Windows `%APPDATA%\Funnel\Funnel`, Linux `~/.local/share/funnel`.
#[derive(Clone, Debug)]
pub struct AppPaths {
    pub data_dir: PathBuf,
    pub config_dir: PathBuf,
    /// Collections as YAML; safe to put under Git.
    pub workspace_dir: PathBuf,
    /// `FUNNEL_WORKSPACE` is set: it wins over the saved setting.
    pub workspace_from_env: bool,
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
        let env_workspace = std::env::var_os("FUNNEL_WORKSPACE").map(PathBuf::from);
        let workspace_from_env = env_workspace.is_some();
        let workspace_dir = env_workspace.unwrap_or_else(|| data_dir.join("workspace"));
        Self {
            data_dir,
            config_dir,
            workspace_dir,
            workspace_from_env,
        }
    }

    /// The built-in workspace folder (used when nothing else is chosen).
    pub fn default_workspace(&self) -> PathBuf {
        self.data_dir.join("workspace")
    }

    /// Apply the folder chosen in Settings, unless `FUNNEL_WORKSPACE` overrides it.
    pub fn use_saved_workspace(&mut self, saved: Option<&Path>) {
        if let (false, Some(dir)) = (self.workspace_from_env, saved) {
            self.workspace_dir = dir.to_path_buf();
        }
    }
}

/// The Git repository a folder belongs to, if any: `(repo root, branch)`.
/// Reads `.git/HEAD` directly; a detached HEAD shows its short commit.
pub fn git_info(dir: &Path) -> Option<(PathBuf, String)> {
    let root = dir.ancestors().find(|d| d.join(".git").exists())?.to_path_buf();
    let git = root.join(".git");
    // A worktree or submodule has a `.git` file pointing at the real git dir.
    let git_dir = if git.is_file() {
        let text = std::fs::read_to_string(&git).ok()?;
        let target = PathBuf::from(text.trim().strip_prefix("gitdir:")?.trim());
        if target.is_absolute() {
            target
        } else {
            root.join(target)
        }
    } else {
        git
    };
    let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
    let head = head.trim();
    let branch = match head.strip_prefix("ref: refs/heads/") {
        Some(b) => b.to_string(),
        None => head.chars().take(7).collect(),
    };
    Some((root, branch))
}
