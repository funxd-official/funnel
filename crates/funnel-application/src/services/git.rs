use crate::ports::{
    BranchInfo, ChangedFile, CommitInfo, FileState, GitError, GitPort, GitResult, MergeInfo, Merged, PullOutcome,
    RepoState, Version, WorkspaceFormat,
};
use funnel_domain::changes::{self, ChangeKind, ItemChange, ItemKey, LineKind, Section};
use funnel_domain::merge::{Choice, MergeFile};
use funnel_domain::{Collection, CollectionId, EnvironmentTemplate, RequestId, TestSuite};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Use case: Git for the workspace (screens 21–24). Describes changes per
/// request, test and environment list, commits only the workspace, and runs
/// push, pull and fetch.
pub struct GitService {
    git: Arc<dyn GitPort>,
    format: Arc<dyn WorkspaceFormat>,
}

/// One row of the Changes list, with the file it lives in.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub item: ItemChange,
    /// Relative to the repository root.
    pub file: String,
    /// Where the last commit has it: another file once it's renamed.
    pub old_file: String,
    /// The file isn't in the last commit yet ("NEW FILE · Not in Git yet").
    pub new_file: bool,
}

/// Everything the Git panel shows about the workspace's repository.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GitSnapshot {
    pub state: RepoState,
    pub changes: Vec<Change>,
    /// `(name, email)` for commits; `None` until it's set.
    pub identity: Option<(String, String)>,
}

/// What "Connect" will do with a folder (screen 21).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnectPlan {
    /// Already in a repository; only the remote may change.
    Existing { root: PathBuf },
    /// No collections or tests here yet, and a URL: get the team's repository.
    Clone,
    /// Start a repository here (and add the remote, if given).
    Init,
}

/// What happens to uncommitted changes when switching branch (screen 25).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwitchMode {
    /// They come along (Git refuses when they would be overwritten).
    Bring,
    /// Set aside on the branch you leave; back when you return to it.
    Stash,
    Discard,
}

/// Stash message for changes set aside by Switch repository.
const SET_ASIDE: &str = "funnel: switched to another workspace";

/// Stash message for changes left on `branch`.
fn left_on(branch: &str) -> String {
    format!("funnel: left on {branch}")
}

impl GitService {
    pub fn new(git: Arc<dyn GitPort>, format: Arc<dyn WorkspaceFormat>) -> Self {
        Self { git, format }
    }

    /// `None` when Git isn't installed.
    pub fn version(&self) -> Option<String> {
        self.git.version()
    }

    pub fn discover(&self, dir: &Path) -> Option<PathBuf> {
        self.git.discover(dir)
    }

    /// `folder_is_empty`: nothing of the user's there yet (Funnel's own
    /// empty files don't count).
    pub fn plan_connect(&self, folder: &Path, url: &str, folder_is_empty: bool) -> ConnectPlan {
        match self.git.discover(folder) {
            Some(root) => ConnectPlan::Existing { root },
            None if !url.trim().is_empty() && folder_is_empty => ConnectPlan::Clone,
            None => ConnectPlan::Init,
        }
    }

    /// Make `folder` a Git workspace. Returns the repository root.
    pub fn connect(&self, folder: &Path, url: &str, branch: &str, folder_is_empty: bool) -> GitResult<PathBuf> {
        let url = url.trim();
        not_an_option("A repository address", url)?;
        not_an_option("A branch name", branch.trim())?;
        let root = match self.plan_connect(folder, url, folder_is_empty) {
            ConnectPlan::Existing { root } => root,
            ConnectPlan::Clone => {
                self.git.clone_repo(url, folder, None)?;
                return self
                    .git
                    .discover(folder)
                    .ok_or_else(|| GitError("The repository was cloned but can't be read.".into()));
            }
            ConnectPlan::Init => {
                let branch = branch.trim();
                self.git.init(folder, if branch.is_empty() { "main" } else { branch })?;
                self.git
                    .discover(folder)
                    .ok_or_else(|| GitError("git init finished but the repository can't be read.".into()))?
            }
        };
        if !url.is_empty() {
            self.git.set_remote(&root, url)?;
        }
        Ok(root)
    }

    /// The state of the workspace's repository and its uncommitted changes.
    /// `None` when the workspace isn't in one. `collections` (the current
    /// ones) name the requests that test steps use.
    pub fn snapshot(&self, workspace: &Path, collections: &[Collection]) -> GitResult<Option<GitSnapshot>> {
        let Some(root) = self.git.discover(workspace) else {
            return Ok(None);
        };
        let state = self.git.state(&root)?;
        let mut files = self.git.working_changes(&root, workspace)?;
        // Conflicted files are shown by the merge view, not as changes.
        if let Some(m) = &state.merging {
            files.retain(|f| !m.files.contains(&f.path));
        }
        let base = state.head.as_ref().map(|_| "HEAD");
        let changes = self.describe(&root, &files, base, Version::WorkingTree, collections)?;
        Ok(Some(GitSnapshot {
            identity: self.git.identity(&root),
            state,
            changes,
        }))
    }

    /// What a commit changed in the workspace, compared with its parent.
    pub fn commit_details(
        &self,
        root: &Path,
        workspace: &Path,
        rev: &str,
        collections: &[Collection],
    ) -> GitResult<Vec<Change>> {
        not_an_option("A commit", rev)?;
        let files = self.git.commit_changes(root, rev, workspace)?;
        let parent = format!("{rev}~1");
        self.describe(root, &files, Some(&parent), Version::Commit(rev), collections)
    }

    pub fn raw_diff(&self, root: &Path, rev: Option<&str>, file: &str) -> GitResult<String> {
        not_an_option("A commit", rev.unwrap_or_default())?;
        let version = rev.map_or(Version::WorkingTree, Version::Commit);
        self.git.raw_diff(root, version, file)
    }

    /// The committed (HEAD) version of a collection file, to put a request back.
    pub fn committed_collection(&self, root: &Path, file: &str) -> Option<Collection> {
        let text = self.read_one(root, Version::Commit("HEAD"), file)?;
        self.format.parse_collection(&text).ok()
    }

    pub fn committed_suite(&self, root: &Path, file: &str) -> Option<TestSuite> {
        let text = self.read_one(root, Version::Commit("HEAD"), file)?;
        self.format.parse_suite(&text).ok()
    }

    fn read_one(&self, root: &Path, version: Version<'_>, file: &str) -> Option<String> {
        let bytes = self.git.read_files(root, version, &[file.to_string()]).ok()?.pop()??;
        String::from_utf8(bytes).ok()
    }

    pub fn commit(&self, root: &Path, workspace: &Path, message: &str) -> GitResult<()> {
        let message = message.trim();
        if message.is_empty() {
            return Err(GitError("Write a commit message first.".into()));
        }
        self.git.commit(root, workspace, message)
    }

    pub fn push(&self, root: &Path) -> GitResult<()> {
        self.git.push(root)
    }

    pub fn pull(&self, root: &Path) -> GitResult<PullOutcome> {
        self.git.pull(root)
    }

    /// Get a team's repository into a new (or empty) folder (screen 21.10).
    /// Branches to choose from before opening a repository.
    pub fn remote_branches(&self, url: &str) -> GitResult<crate::ports::RemoteBranches> {
        let url = url.trim();
        if url.is_empty() {
            return Err(GitError("Choose a repository first.".into()));
        }
        not_an_option("A repository address", url)?;
        self.git.remote_branches(url)
    }

    pub fn clone_repository(&self, url: &str, folder: &Path, branch: Option<&str>) -> GitResult<PathBuf> {
        let url = url.trim();
        if url.is_empty() {
            return Err(GitError("Choose a repository first.".into()));
        }
        not_an_option("A repository address", url)?;
        not_an_option("A branch name", branch.unwrap_or_default().trim())?;
        self.git
            .clone_repo(url, folder, branch.filter(|b| !b.trim().is_empty()))?;
        self.git
            .discover(folder)
            .ok_or_else(|| GitError("The repository was downloaded but can't be read.".into()))
    }

    /// The conflicted files of a pull in progress, ready to resolve.
    pub fn merge_files(&self, root: &Path, merge: &MergeInfo) -> GitResult<Vec<MergeFile>> {
        merge.files.iter().map(|path| self.git.conflict(root, path)).collect()
    }

    /// Your version of a conflicted collection, to show while the merge is
    /// open (the file on disk has conflict markers and can't be read).
    pub fn merge_ours_collection(&self, file: &MergeFile) -> Option<Collection> {
        if file.ours_deleted || !file.path.ends_with(".yaml") {
            return None;
        }
        self.format.parse_collection(&file.side(true)).ok()
    }

    /// `(badge, name)` of a conflicted file, from your version of it.
    pub fn merge_label(&self, file: &MergeFile) -> (String, String) {
        let text = file.side(true);
        let path = file.path.as_str();
        let in_dir = |d: &str| path.starts_with(&format!("{d}/")) || path.contains(&format!("/{d}/"));
        let name = path.rsplit('/').next().unwrap_or(path).to_string();
        if path.ends_with("environments.yaml") {
            ("ENV".into(), "Environments".into())
        } else if in_dir("collections") {
            match self.format.parse_collection(&text) {
                Ok(c) => ("COL".into(), c.name),
                Err(_) => ("COL".into(), name),
            }
        } else if in_dir("tests") && !in_dir("load") {
            match self.format.parse_suite(&text) {
                Ok(s) => ("TEST".into(), s.name),
                Err(_) => ("TEST".into(), name),
            }
        } else {
            ("FILE".into(), name)
        }
    }

    /// Why a resolved file wouldn't load in Funnel, if it wouldn't.
    pub fn check_merged(&self, path: &str, text: &str) -> Result<(), String> {
        let yaml = path.ends_with(".yaml") || path.ends_with(".yml");
        let in_dir = |d: &str| path.starts_with(&format!("{d}/")) || path.contains(&format!("/{d}/"));
        let result = if !yaml {
            Ok(())
        } else if path.ends_with("environments.yaml") {
            self.format
                .parse_env_template(text)
                .map(drop)
                .map_err(|e| ("environment list", e))
        } else if in_dir("collections") {
            self.format
                .parse_collection(text)
                .map(drop)
                .map_err(|e| ("collection", e))
        } else if in_dir("tests") && !in_dir("load") {
            self.format.parse_suite(text).map(drop).map_err(|e| ("test", e))
        } else {
            Ok(())
        };
        result.map_err(|(what, e)| format!("The result isn't a valid {what} yet: {e}"))
    }

    /// Write the chosen versions and commit the merge.
    pub fn finish_merge(&self, root: &Path, files: &[MergeFile]) -> GitResult<()> {
        let mut out = Vec::new();
        for f in files {
            let Some(result) = f.result() else {
                return Err(GitError(format!("{} still has conflicts to resolve.", f.path)));
            };
            let merged = match result {
                None => Merged::Deleted,
                Some(_) if f.binary => match f.conflicts().next().and_then(|c| c.choice.as_ref()) {
                    Some(Choice::Ours) => Merged::Ours,
                    Some(Choice::Theirs) => Merged::Theirs,
                    _ => {
                        return Err(GitError(format!(
                            "{} isn't text: choose your version or theirs.",
                            f.path
                        )))
                    }
                },
                Some(text) => {
                    self.check_merged(&f.path, &text).map_err(GitError)?;
                    Merged::Text(text)
                }
            };
            out.push((f.path.clone(), merged));
        }
        self.git.finish_merge(root, &out)
    }

    /// Switch repository › Stash: uncommitted changes under `workspace` are
    /// set aside until this workspace is opened again.
    pub fn set_aside(&self, root: &Path, workspace: &Path) -> GitResult<()> {
        self.git.stash(root, workspace, SET_ASIDE)
    }

    /// Back in a workspace: what [`set_aside`](Self::set_aside) kept comes back.
    pub fn bring_back(&self, root: &Path) -> GitResult<bool> {
        self.git.unstash(root, SET_ASIDE)
    }

    pub fn set_system_ssh(&self, on: bool) {
        self.git.set_system_ssh(on);
    }

    pub fn abort_merge(&self, root: &Path) -> GitResult<()> {
        self.git.abort_merge(root)
    }

    /// Uncommitted files that also changed on `branch`, or in what was left
    /// there earlier: Git can't carry them over when switching.
    pub fn switch_conflicts(&self, root: &Path, workspace: &Path, branch: &str, remote: Option<&str>) -> Vec<String> {
        let target = match remote {
            Some(r) => format!("refs/remotes/{r}/{branch}"),
            None => format!("refs/heads/{branch}"),
        };
        let dirty = self.git.working_changes(root, workspace).unwrap_or_default();
        let mut changed = self
            .git
            .changed_between(root, "HEAD", &target, workspace)
            .unwrap_or_default();
        changed.extend(self.git.stashed(root, &left_on(branch)));
        dirty
            .into_iter()
            .filter(|f| changed.contains(&f.path))
            .map(|f| f.local)
            .collect()
    }

    /// Switch branch, doing `mode` with uncommitted changes first. Changes
    /// left on the target branch earlier come back. Returns whether they did.
    pub fn switch_with(
        &self,
        root: &Path,
        workspace: &Path,
        branch: &str,
        remote: Option<&str>,
        mode: SwitchMode,
    ) -> GitResult<bool> {
        not_an_option("A branch name", branch)?;
        not_an_option("A remote's name", remote.unwrap_or_default())?;
        let current = self.git.state(root)?.branch;
        let dirty = !self.git.working_changes(root, workspace)?.is_empty();
        match mode {
            SwitchMode::Bring => {}
            SwitchMode::Stash if dirty => {
                let from = current.as_deref().unwrap_or("this commit");
                self.git.stash(root, workspace, &left_on(from))?;
            }
            SwitchMode::Discard if dirty => self.git.discard_all(root, workspace)?,
            _ => {}
        }
        if let Err(e) = self.git.switch(root, branch, remote) {
            // Put the changes back where they were.
            if mode == SwitchMode::Stash && dirty {
                let _ = self
                    .git
                    .unstash(root, &left_on(current.as_deref().unwrap_or("this commit")));
            }
            return Err(e);
        }
        self.git.unstash(root, &left_on(branch))
    }

    /// New branch (screen 24.1): from `start`, with or without the
    /// uncommitted changes, optionally published right away.
    pub fn create_branch_with(
        &self,
        root: &Path,
        workspace: &Path,
        name: &str,
        start: Option<&str>,
        leave_changes: bool,
        publish: bool,
    ) -> GitResult<()> {
        let name = self.check_branch_name(name)?;
        not_an_option("A branch name", start.unwrap_or_default())?;
        let current = self.git.state(root)?.branch;
        let dirty = !self.git.working_changes(root, workspace)?.is_empty();
        let stashed = leave_changes && dirty;
        if stashed {
            self.git
                .stash(root, workspace, &left_on(current.as_deref().unwrap_or("this commit")))?;
        }
        if let Err(e) = self.git.create_branch(root, &name, start.filter(|s| !s.is_empty())) {
            if stashed {
                let _ = self
                    .git
                    .unstash(root, &left_on(current.as_deref().unwrap_or("this commit")));
            }
            return Err(e);
        }
        if publish {
            self.git
                .push(root)
                .map_err(|e| GitError(format!("Created {name}, but publishing it failed. {e}")))?;
        }
        Ok(())
    }

    /// Restore this version (screen 23): the commit's items go back to how
    /// they were in it, as uncommitted changes. Returns what the files held
    /// before, for Undo.
    pub fn restore_version(
        &self,
        root: &Path,
        workspace: &Path,
        rev: &str,
    ) -> GitResult<Vec<(PathBuf, Option<Vec<u8>>)>> {
        not_an_option("A commit", rev)?;
        // The files in conflict would be written over, markers and all.
        if self.git.state(root)?.merging.is_some() {
            return Err(GitError(
                "Finish or abort the merge first: the workspace files are in the middle of it.".into(),
            ));
        }
        let mut paths: Vec<String> = self
            .git
            .commit_changes(root, rev, workspace)?
            .into_iter()
            .map(|f| f.path)
            .collect();
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        // An item renamed since has another file now, which that commit
        // doesn't have: it goes back as one.
        let versions = self.git.read_files(root, Version::Commit(rev), &paths)?;
        let back = paths.iter().zip(versions).filter(|(_, v)| v.is_some());
        let now: Vec<String> = back
            .flat_map(|(p, _)| self.git.same_item(root, p))
            .filter(|p| !paths.contains(p))
            .collect();
        paths.extend(now);
        let before = self.git.read_files(root, Version::WorkingTree, &paths)?;
        self.git.restore(root, rev, &paths)?;
        Ok(paths.iter().map(|p| root.join(p)).zip(before).collect())
    }

    /// Compare with now (screen 23): what differs between a commit and the
    /// files on disk.
    pub fn compare_with_now(
        &self,
        root: &Path,
        workspace: &Path,
        rev: &str,
        collections: &[Collection],
    ) -> GitResult<Vec<Change>> {
        not_an_option("A commit", rev)?;
        let files = self.git.changed_since(root, rev, workspace)?;
        self.describe(root, &files, Some(rev), Version::WorkingTree, collections)
    }

    pub fn fetch(&self, root: &Path) -> GitResult<()> {
        self.git.fetch(root)
    }

    pub fn log(&self, root: &Path, limit: usize) -> GitResult<Vec<CommitInfo>> {
        self.git.log(root, limit)
    }

    pub fn branches(&self, root: &Path) -> GitResult<Vec<BranchInfo>> {
        self.git.branches(root)
    }

    pub fn switch(&self, root: &Path, branch: &str, remote: Option<&str>) -> GitResult<()> {
        not_an_option("A branch name", branch)?;
        not_an_option("A remote's name", remote.unwrap_or_default())?;
        self.git.switch(root, branch, remote)
    }

    /// The trimmed name, or why Git wouldn't accept it.
    pub fn check_branch_name(&self, name: &str) -> GitResult<String> {
        let name = name.trim();
        if valid_branch_name(name) {
            Ok(name.to_string())
        } else {
            Err(GitError(format!(
                "\"{name}\" can't be a branch name. Use letters, numbers, - _ . and /, without spaces."
            )))
        }
    }

    pub fn create_branch(&self, root: &Path, name: &str) -> GitResult<()> {
        let name = self.check_branch_name(name)?;
        self.git.create_branch(root, &name, None)
    }

    pub fn set_identity(&self, root: &Path, name: &str, email: &str) -> GitResult<()> {
        let (name, email) = (name.trim(), email.trim());
        if name.is_empty() || !email.contains('@') {
            return Err(GitError("Enter your name and an email address.".into()));
        }
        self.git.set_identity(root, name, email)
    }

    pub fn discard_file(&self, root: &Path, file: &str) -> GitResult<()> {
        self.git.discard(root, file)
    }

    /// Turn changed files into items people recognise.
    fn describe(
        &self,
        root: &Path,
        files: &[ChangedFile],
        old_rev: Option<&str>,
        new: Version<'_>,
        collections: &[Collection],
    ) -> GitResult<Vec<Change>> {
        let paths: Vec<String> = files.iter().map(|f| f.path.clone()).collect();
        let old_bytes = match old_rev {
            Some(rev) => self.git.read_files(root, Version::Commit(rev), &paths)?,
            None => vec![None; paths.len()],
        };
        let new_bytes = self.git.read_files(root, new, &paths)?;

        let (mut old_cols, mut new_cols) = (Vec::new(), Vec::new());
        let (mut old_suites, mut new_suites) = (Vec::new(), Vec::new());
        let mut env: Option<(String, Option<EnvironmentTemplate>, Option<EnvironmentTemplate>)> = None;
        let mut col_file: HashMap<CollectionId, String> = HashMap::new();
        let mut suite_file = HashMap::new();
        let (mut col_old, mut suite_old) = (HashMap::new(), HashMap::new());
        let mut others = Vec::new();
        let mut parsed_files = Vec::new();

        for ((f, old), new) in files.iter().zip(old_bytes).zip(new_bytes) {
            let text = |b: &Option<Vec<u8>>| b.as_ref().and_then(|b| String::from_utf8(b.clone()).ok());
            let (ot, nt) = (text(&old), text(&new));
            let yaml = f.local.ends_with(".yaml") || f.local.ends_with(".yml");
            // Whether what's in it is the same, however it's written.
            let mut same = true;
            let parsed = if yaml && f.local.starts_with("collections/") && !f.local[12..].contains('/') {
                let o = ot.as_deref().map(|t| self.format.parse_collection(t));
                let n = nt.as_deref().map(|t| self.format.parse_collection(t));
                match (o.transpose(), n.transpose()) {
                    (Ok(o), Ok(n)) => {
                        for c in o.iter().chain(&n) {
                            // The new file wins when a rename moved the collection.
                            if n.as_ref().is_some_and(|n| n.id == c.id) || !col_file.contains_key(&c.id) {
                                col_file.insert(c.id, f.path.clone());
                            }
                        }
                        same = o == n;
                        col_old.extend(o.iter().map(|c| (c.id, f.path.clone())));
                        old_cols.extend(o);
                        new_cols.extend(n);
                        true
                    }
                    _ => false,
                }
            } else if yaml && f.local.starts_with("tests/") && !f.local[6..].contains('/') {
                let o = ot.as_deref().map(|t| self.format.parse_suite(t));
                let n = nt.as_deref().map(|t| self.format.parse_suite(t));
                match (o.transpose(), n.transpose()) {
                    (Ok(o), Ok(n)) => {
                        for s in o.iter().chain(&n) {
                            if n.as_ref().is_some_and(|n| n.id == s.id) || !suite_file.contains_key(&s.id) {
                                suite_file.insert(s.id, f.path.clone());
                            }
                        }
                        same = o == n;
                        suite_old.extend(o.iter().map(|s| (s.id, f.path.clone())));
                        old_suites.extend(o);
                        new_suites.extend(n);
                        true
                    }
                    _ => false,
                }
            } else if f.local == "environments.yaml" {
                let o = ot.as_deref().map(|t| self.format.parse_env_template(t));
                let n = nt.as_deref().map(|t| self.format.parse_env_template(t));
                match (o.transpose(), n.transpose()) {
                    (Ok(o), Ok(n)) => {
                        same = o == n;
                        env = Some((f.path.clone(), o, n));
                        true
                    }
                    _ => false,
                }
            } else {
                false
            };
            if parsed {
                parsed_files.push((f.clone(), old, new, same));
            } else {
                others.push(file_item(f, old.as_deref(), new.as_deref()));
            }
        }

        let mut out = Vec::new();
        for item in changes::diff_collections(&old_cols, &new_cols) {
            let id = match &item.key {
                ItemKey::Request { collection, .. } | ItemKey::Collection(collection) => *collection,
                _ => continue,
            };
            let file = col_file.get(&id).cloned().unwrap_or_default();
            out.push(Change {
                item,
                old_file: col_old.get(&id).unwrap_or(&file).clone(),
                file,
                new_file: false,
            });
        }
        let known: Vec<&Collection> = collections.iter().chain(&new_cols).chain(&old_cols).collect();
        let name = |id: RequestId| {
            known
                .iter()
                .find_map(|c| c.find_request(id))
                .map(|r| format!("{} {}", r.badge(), r.name))
                .unwrap_or_else(|| "(request not found)".into())
        };
        for item in changes::diff_suites(&old_suites, &new_suites, &name) {
            let ItemKey::Suite(id) = item.key else { continue };
            let file = suite_file.get(&id).cloned().unwrap_or_default();
            out.push(Change {
                item,
                old_file: suite_old.get(&id).unwrap_or(&file).clone(),
                file,
                new_file: false,
            });
        }
        if let Some((file, o, n)) = env {
            for item in changes::diff_env_template(o.as_ref(), n.as_ref()) {
                out.push(Change {
                    item,
                    file: file.clone(),
                    old_file: file.clone(),
                    new_file: false,
                });
            }
        }
        // A file that changed only in how it's written (e.g. a newer Funnel
        // saved it more tidily) still needs committing: list it as a file.
        for (f, old, new, same) in parsed_files {
            if !out.iter().any(|c| c.file == f.path || c.old_file == f.path) {
                let mut item = file_item(&f, old.as_deref(), new.as_deref());
                item.item.summary = if same {
                    "Reformatted · nothing in it changed".into()
                } else {
                    "Order or hidden details changed".into()
                };
                out.push(item);
            }
        }
        out.extend(others);
        for c in &mut out {
            c.new_file = files.iter().any(|f| f.path == c.file && f.state == FileState::Added);
        }
        Ok(out)
    }
}

/// Git would read it as an option, not as the address, branch or commit it
/// is: `--upload-pack=…` runs a command, a branch named `-f` forces a switch.
fn not_an_option(what: &str, value: &str) -> GitResult<()> {
    if value.starts_with('-') {
        return Err(GitError(format!("{what} can't start with \"-\".")));
    }
    Ok(())
}

/// Git's rules, simplified: no spaces, no `..`, no leading `-` or `/`.
fn valid_branch_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(['-', '/', '.'])
        && !name.ends_with(['/', '.'])
        && !name.contains("..")
        && !name.ends_with(".lock")
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | '/'))
}

/// Any other workspace file (a stored proto, a README…).
fn file_item(f: &ChangedFile, old: Option<&[u8]>, new: Option<&[u8]>) -> Change {
    let kind = match f.state {
        FileState::Added => ChangeKind::Added,
        FileState::Modified => ChangeKind::Modified,
        FileState::Deleted => ChangeKind::Deleted,
    };
    let (dir, name) = match f.local.rsplit_once('/') {
        Some((d, n)) => (d.to_string(), n.to_string()),
        None => (String::new(), f.local.clone()),
    };
    let proto = f.local.starts_with("protos/");
    let text = |b: Option<&[u8]>| b.map(|b| std::str::from_utf8(b).ok().map(str::to_string));
    let (ot, nt) = (text(old), text(new));
    let binary = matches!(ot, Some(None)) || matches!(nt, Some(None));
    let (sections, summary) = if binary {
        let summary = match (kind, proto) {
            (ChangeKind::Added, true) => "New schema (compiled .proto)",
            (ChangeKind::Modified, true) => "Schema updated",
            (ChangeKind::Deleted, true) => "Schema removed",
            (ChangeKind::Added, false) => "New file",
            (ChangeKind::Modified, false) => "File changed",
            (ChangeKind::Deleted, false) => "Deleted",
        };
        (Vec::new(), summary.to_string())
    } else {
        let (o, n) = (ot.flatten().unwrap_or_default(), nt.flatten().unwrap_or_default());
        let lines = changes::diff_lines(&o, &n);
        let plus = lines.iter().filter(|l| l.kind == LineKind::Added).count();
        let minus = lines.iter().filter(|l| l.kind == LineKind::Removed).count();
        let summary = match kind {
            ChangeKind::Added => "New file".to_string(),
            ChangeKind::Deleted => "Deleted".to_string(),
            ChangeKind::Modified => format!("+{plus} −{minus} lines"),
        };
        (
            vec![Section {
                title: name.clone(),
                lines,
            }],
            summary,
        )
    };
    Change {
        item: ItemChange {
            kind,
            key: ItemKey::File(f.path.clone()),
            badge: if proto {
                "PROTO"
            } else if f.local.starts_with("tests/load/") {
                "LOAD"
            } else {
                "FILE"
            }
            .into(),
            name,
            place: dir,
            summary,
            sections,
            unchanged: Vec::new(),
        },
        file: f.path.clone(),
        old_file: f.path.clone(),
        new_file: false,
    }
}

#[cfg(test)]
mod git_tests {
    use super::*;

    #[test]
    fn branch_names() {
        for ok in ["main", "feature/refresh-token", "fix_1.2"] {
            assert!(valid_branch_name(ok), "{ok}");
        }
        for bad in ["", "has space", "-x", "a..b", "x/", "a.lock", "a:b"] {
            assert!(!valid_branch_name(bad), "{bad}");
        }
    }
}
