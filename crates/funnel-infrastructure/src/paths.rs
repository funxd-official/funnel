use directories::{BaseDirs, ProjectDirs};
use std::path::{Path, PathBuf};

/// Where Funnel keeps its files, per OS conventions:
/// macOS `~/Library/Application Support/app.Funnel.Funnel` (workspace inside it),
/// Windows `%APPDATA%\Funnel` with the workspace in `%USERPROFILE%\funnel-workspace`,
/// Linux `~/.local/share/funnel`.
#[derive(Clone, Debug)]
pub struct AppPaths {
    pub data_dir: PathBuf,
    pub config_dir: PathBuf,
    /// Collections as YAML; safe to put under Git.
    pub workspace_dir: PathBuf,
    /// `FUNNEL_WORKSPACE` is set: it wins over the saved setting.
    pub workspace_from_env: bool,
    /// The built-in workspace folder (used when nothing else is chosen).
    default_workspace: PathBuf,
}

impl AppPaths {
    /// `FUNNEL_HOME` puts everything in one folder (portable / dev use);
    /// `FUNNEL_WORKSPACE` moves only the collections.
    pub fn resolve() -> Self {
        let home = std::env::var_os("FUNNEL_HOME").map(PathBuf::from);
        let (data_dir, config_dir, default_workspace) = match home {
            Some(h) => (h.clone(), h.clone(), h.join("workspace")),
            None => os_dirs(),
        };
        let env_workspace = std::env::var_os("FUNNEL_WORKSPACE").map(PathBuf::from);
        let workspace_from_env = env_workspace.is_some();
        let workspace_dir = env_workspace.unwrap_or_else(|| default_workspace.clone());
        Self {
            data_dir,
            config_dir,
            workspace_dir,
            workspace_from_env,
            default_workspace,
        }
    }

    /// The built-in workspace folder (used when nothing else is chosen).
    pub fn default_workspace(&self) -> PathBuf {
        self.default_workspace.clone()
    }

    /// Apply the folder chosen in Settings, unless `FUNNEL_WORKSPACE` overrides it.
    pub fn use_saved_workspace(&mut self, saved: Option<&Path>) {
        if let (false, Some(dir)) = (self.workspace_from_env, saved) {
            self.workspace_dir = dir.to_path_buf();
        }
    }
}

/// `(data, config, default workspace)` for this OS.
fn os_dirs() -> (PathBuf, PathBuf, PathBuf) {
    let project = ProjectDirs::from("app", "Funnel", "Funnel");
    if cfg!(target_os = "windows") {
        if let Some(base) = BaseDirs::new() {
            // Builds before 0.2 used %APPDATA%\Funnel\Funnel\data; keep using
            // that if it's there, so nobody loses their data.
            if let Some(old) = project.as_ref().filter(|p| p.data_dir().is_dir()) {
                let data = old.data_dir().to_path_buf();
                return (data.clone(), old.config_dir().to_path_buf(), data.join("workspace"));
            }
            let data = base.data_dir().join("Funnel");
            return (data.clone(), data, base.home_dir().join("funnel-workspace"));
        }
    }
    match project {
        Some(d) => {
            let data = d.data_dir().to_path_buf();
            (data.clone(), d.config_dir().to_path_buf(), data.join("workspace"))
        }
        None => {
            let fallback = std::env::current_dir().unwrap_or_default().join(".funnel");
            (fallback.clone(), fallback.clone(), fallback.join("workspace"))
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
