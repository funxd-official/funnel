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

    /// Everything in one folder.
    pub fn in_folder(home: &Path) -> Self {
        Self {
            data_dir: home.to_path_buf(),
            config_dir: home.to_path_buf(),
            workspace_dir: home.join("workspace"),
            workspace_from_env: false,
            default_workspace: home.join("workspace"),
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

/// A workspace's own name among this computer's files: `shop-1f2e3d4c5b6a7988`.
pub fn workspace_key(dir: &Path) -> String {
    use sha2::{Digest, Sha256};
    // `components`: the same with and without a slash at the end.
    let mut path = dir.components().collect::<PathBuf>().to_string_lossy().into_owned();
    if cfg!(windows) {
        path = path.to_lowercase();
    }
    let hash: String = Sha256::digest(path.as_bytes())[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let name = dir.file_name().unwrap_or_default().to_string_lossy();
    format!("{}-{hash}", funnel_domain::file_names::slug(&name, "workspace", 30))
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
/// The `origin` URL of the repository a folder is in (or its first
/// remote), read from `.git/config` without running Git.
pub fn remote_url(dir: &Path) -> Option<String> {
    let root = dir.ancestors().find(|d| d.join(".git").exists())?;
    let git = root.join(".git");
    let config = if git.is_file() {
        let text = std::fs::read_to_string(&git).ok()?;
        let target = PathBuf::from(text.trim().strip_prefix("gitdir:")?.trim());
        let gitdir = if target.is_absolute() {
            target
        } else {
            root.join(target)
        };
        // A worktree's config is the main repository's.
        let common = std::fs::read_to_string(gitdir.join("commondir"))
            .map(|c| gitdir.join(c.trim()))
            .unwrap_or(gitdir);
        common.join("config")
    } else {
        git.join("config")
    };
    let text = std::fs::read_to_string(config).ok()?;
    let mut section = String::new();
    let mut first = None;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            section = line.to_string();
            continue;
        }
        let Some(url) = line
            .strip_prefix("url")
            .map(str::trim_start)
            .and_then(|l| l.strip_prefix('='))
        else {
            continue;
        };
        if !section.starts_with("[remote ") {
            continue;
        }
        let url = url.trim().to_string();
        if section == "[remote \"origin\"]" {
            return Some(url);
        }
        first.get_or_insert(url);
    }
    first
}

pub fn git_info(dir: &Path) -> Option<(PathBuf, String)> {
    let root = dir.ancestors().find(|d| d.join(".git").exists())?.to_path_buf();
    let git_dir = git_dir(&root)?;
    let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
    let head = head.trim();
    let branch = match head.strip_prefix("ref: refs/heads/") {
        Some(b) => b.to_string(),
        None => head.chars().take(7).collect(),
    };
    Some((root, branch))
}

/// A worktree or submodule has a `.git` file pointing at the real git dir.
fn git_dir(root: &Path) -> Option<PathBuf> {
    let git = root.join(".git");
    if !git.is_file() {
        return Some(git);
    }
    let text = std::fs::read_to_string(&git).ok()?;
    let target = PathBuf::from(text.trim().strip_prefix("gitdir:")?.trim());
    Some(if target.is_absolute() {
        target
    } else {
        root.join(target)
    })
}

/// A merge is waiting to be finished in the repository `dir` is in.
pub fn merge_in_progress(dir: &Path) -> bool {
    dir.ancestors()
        .find(|d| d.join(".git").exists())
        .and_then(git_dir)
        .is_some_and(|git| git.join("MERGE_HEAD").exists())
}

/// The user's Downloads folder (where reports go by default).
pub fn downloads_dir() -> Option<PathBuf> {
    directories::UserDirs::new().and_then(|u| u.download_dir().map(Path::to_path_buf))
}

#[cfg(test)]
mod remote_url_tests {
    use super::*;

    #[test]
    fn origin_is_read_from_the_config() {
        let dir = std::env::temp_dir().join(format!("funnel-remote-{}", std::process::id()));
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        std::fs::write(
            dir.join(".git/config"),
            "[core]\n\tbare = false\n[remote \"upstream\"]\n\turl = https://x/up.git\n[remote \"origin\"]\n\turl = https://bitbucket.company.id/scm/psw/1-0old.git\n",
        )
        .unwrap();
        assert_eq!(
            remote_url(&dir).as_deref(),
            Some("https://bitbucket.company.id/scm/psw/1-0old.git")
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}
