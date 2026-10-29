//! Git (screens 21–24): read the repository in the background, commit,
//! push, pull and switch branches, and put single changes back.

use super::Controller;
use crate::runtime::AppEvent;
use crate::state::{AppState, Dialog, GitConnectDialog, GitOp, GitTab, Section, StatusKind, Toast, Undo, FETCH_EVERY};
use crate::ui::kit::plural;
use funnel_application::services::git::GitSnapshot;
use funnel_domain::changes::{ChangeKind, ItemKey};
use funnel_domain::{Node, NodeKey};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

impl Controller {
    /// Check that Git is installed, then read the repository.
    pub fn git_start(&mut self, state: &mut AppState) {
        state.git.version = self.services.git.version();
        self.git_refresh(state);
    }

    /// Read the repository again in the background. While one read runs,
    /// another request waits for it instead of starting a second.
    pub(super) fn git_refresh(&mut self, state: &mut AppState) {
        if state.git.version.is_none() {
            return;
        }
        if state.git.refreshing.is_some() {
            state.git.refresh_again = true;
            return;
        }
        let job = state.next_job_id();
        state.git.refreshing = Some(job);
        let git = self.services.git.clone();
        let workspace = self.services.paths.workspace_dir.clone();
        let collections = state.collections.clone();
        let emit = self.runtime.emitter();
        self.runtime.spawn_blocking(move || {
            let result = git.snapshot(&workspace, &collections).map_err(|e| e.0);
            emit.emit(AppEvent::GitSnapshot { job, result });
        });
    }

    pub(super) fn on_git_snapshot(
        &mut self,
        state: &mut AppState,
        job: u64,
        result: Result<Option<GitSnapshot>, String>,
    ) {
        if state.git.refreshing != Some(job) {
            return;
        }
        state.git.refreshing = None;
        match result {
            Ok(Some(snapshot)) => {
                let keys: Vec<&ItemKey> = snapshot.changes.iter().map(|c| &c.item.key).collect();
                if !state.git.selected.as_ref().is_some_and(|k| keys.contains(&k)) {
                    state.git.selected = keys.first().map(|k| (*k).clone());
                }
                state.git.not_a_repo = false;
                state.git.snapshot = Some(snapshot);
                state.workspace.git = state
                    .git
                    .branch_label()
                    .map(|b| (state.git.repo().map(|r| r.root.clone()).unwrap_or_default(), b));
                state.git.raw_diff = None;
                if state.git.raw {
                    self.git_load_raw(state);
                }
            }
            Ok(None) => {
                state.git.snapshot = None;
                state.git.not_a_repo = true;
                state.workspace.git = None;
            }
            Err(e) => state.set_status(format!("Git: {e}"), StatusKind::Error),
        }
        if std::mem::take(&mut state.git.refresh_again) {
            self.git_refresh(state);
        }
    }

    /// Every frame: check the remote for new commits now and then.
    pub(super) fn git_tick(&mut self, state: &mut AppState) {
        let has_remote = state.git.repo().is_some_and(|r| r.remote.is_some());
        let due = state.git.fetched_at.is_none_or(|t| t.elapsed() > FETCH_EVERY);
        if has_remote && due && state.git.busy.is_none() {
            self.git_start_op(state, GitOp::Fetch { quiet: true });
        }
    }

    fn git_root(&self, state: &AppState) -> Option<PathBuf> {
        state.git.repo().map(|r| r.root.clone())
    }

    /// Run a Git operation in the background (one at a time).
    pub(super) fn git_start_op(&mut self, state: &mut AppState, op: GitOp) {
        if let Some(busy) = &state.git.busy {
            if !matches!(op, GitOp::Fetch { quiet: true }) {
                state.toast(format!("Wait a moment: {}", busy.busy_label().to_lowercase()));
            }
            return;
        }
        let root = self.git_root(state);
        if root.is_none() && !matches!(op, GitOp::Connect { .. }) {
            return;
        }
        // Push / pull need somewhere to go: say so instead of running Git.
        let needs_remote = matches!(op, GitOp::Push | GitOp::Pull | GitOp::Fetch { quiet: false });
        if needs_remote && state.git.repo().is_some_and(|r| r.remote.is_none()) {
            state.toast_error("This repository has no remote yet. Add one with Git › Add a remote….");
            return;
        }
        let root = root.unwrap_or_default();
        // What's on screen goes to disk first, so Git sees it.
        if !matches!(op, GitOp::Fetch { .. } | GitOp::Push) {
            self.flush(state);
        }
        let git = self.services.git.clone();
        let workspace = self.services.paths.workspace_dir.clone();
        let message = state.git.message.clone();
        let remote = state
            .git
            .repo()
            .and_then(|r| r.upstream.clone().or_else(|| r.remote.as_ref().map(|r| r.name.clone())))
            .unwrap_or_else(|| "the remote".into());
        let ahead = state.git.repo().map_or(0, |r| r.ahead);
        let connect = match (&op, &state.dialog) {
            (GitOp::Connect { .. }, Some(Dialog::GitConnect(d))) => {
                Some((d.url.clone(), d.branch.clone(), d.folder_is_empty))
            }
            _ => None,
        };
        if !matches!(op, GitOp::Fetch { quiet: true }) {
            state.set_status(op.busy_label(), StatusKind::Busy);
        }
        state.git.busy = Some(op.clone());
        let emit = self.runtime.emitter();
        self.runtime.spawn_blocking(move || {
            let commits = |n: usize| plural(n, "commit");
            let result = match &op {
                GitOp::Commit { push, count } => git.commit(&root, &workspace, &message).and_then(|()| {
                    let what = plural(*count, "change");
                    if *push {
                        git.push(&root)
                            .map(|()| format!("Committed {what} and pushed to {remote}"))
                            .map_err(|e| {
                                funnel_application::ports::GitError(format!("Committed, but the push failed. {e}"))
                            })
                    } else {
                        Ok(format!("Committed {what}"))
                    }
                }),
                GitOp::Push => git
                    .push(&root)
                    .map(|()| format!("Pushed {} to {remote}", commits(ahead.max(1)))),
                GitOp::Pull => git.pull(&root).map(|n| match n {
                    0 => "Already up to date".to_string(),
                    n => format!("Pulled {} from {remote}", commits(n)),
                }),
                GitOp::Fetch { .. } => git.fetch(&root).map(|()| String::new()),
                GitOp::Switch { branch, remote } => git
                    .switch(&root, branch, remote.as_deref())
                    .map(|()| format!("Switched to {branch}")),
                GitOp::NewBranch { branch } => git
                    .create_branch(&root, branch)
                    .map(|()| format!("Created {branch} and switched to it")),
                GitOp::Connect { folder } => {
                    let (url, branch, empty) = connect.unwrap_or_default();
                    git.connect(folder, &url, &branch, empty).map(|_| String::new())
                }
            };
            emit.emit(AppEvent::GitDone {
                op,
                result: result.map_err(|e| e.0),
            });
        });
    }

    pub(super) fn on_git_done(&mut self, state: &mut AppState, op: GitOp, result: Result<String, String>) {
        state.git.busy = None;
        if !matches!(op, GitOp::Fetch { quiet: true }) {
            state.set_status("Ready", StatusKind::Normal);
        }
        let ok = result.is_ok();
        match (&op, result) {
            (GitOp::Fetch { quiet }, result) => {
                state.git.fetched_at = Some(Instant::now());
                state.git.fetch_error = result.err();
                if !quiet {
                    match &state.git.fetch_error {
                        Some(e) => state.toast_error(e.clone()),
                        None => state.toast("Checked the remote"),
                    }
                }
            }
            (GitOp::Connect { folder }, Ok(_)) => {
                state.dialog = None;
                if *folder == self.services.paths.workspace_dir {
                    // A clone brings the team's collections in.
                    self.reload_from_disk(state);
                    state.git.fetched_at = None;
                    state.toast("Connected to Git");
                } else {
                    // The workspace moves to the repository folder (asks first).
                    self.prepare_workspace_switch(state, folder.clone());
                }
            }
            (_, Ok(message)) => {
                if matches!(op, GitOp::Commit { .. }) {
                    state.git.message.clear();
                }
                if matches!(op, GitOp::Pull | GitOp::Switch { .. } | GitOp::NewBranch { .. }) {
                    self.reload_from_disk(state);
                    state.git.branches.clear();
                }
                if matches!(op, GitOp::Push | GitOp::Pull | GitOp::Commit { push: true, .. }) {
                    state.git.fetched_at = Some(Instant::now());
                    state.git.fetch_error = None;
                }
                state.toast(message);
            }
            (_, Err(e)) => {
                state.toasts.push(Toast {
                    title: format!("{} didn't finish", op_name(&op)),
                    detail: Some(e),
                    undo: None,
                    created: Instant::now(),
                    ttl: Duration::from_secs(10),
                    error: true,
                });
            }
        }
        if ok && state.git.tab == GitTab::Commits {
            self.git_load_commits(state);
        }
        self.git_refresh(state);
    }

    pub(super) fn git_set_tab(&mut self, state: &mut AppState, tab: GitTab) {
        state.git.tab = tab;
        if tab == GitTab::Commits {
            self.git_load_commits(state);
        }
    }

    pub(super) fn git_load_commits(&mut self, state: &mut AppState) {
        let Some(root) = self.git_root(state) else {
            return;
        };
        match self.services.git.log(&root, 100) {
            Ok(commits) => {
                state.git.commits = commits;
                let keep = state
                    .git
                    .commit
                    .clone()
                    .filter(|h| state.git.commits.iter().any(|c| &c.hash == h));
                match keep.or_else(|| state.git.commits.first().map(|c| c.hash.clone())) {
                    Some(hash) => self.git_select_commit(state, hash),
                    None => {
                        state.git.commit = None;
                        state.git.commit_changes.clear();
                    }
                }
            }
            Err(e) => state.toast_error(e.0),
        }
    }

    pub(super) fn git_select_commit(&mut self, state: &mut AppState, hash: String) {
        let Some(root) = self.git_root(state) else {
            return;
        };
        state.git.tab = GitTab::Commits;
        if state.git.commit.as_deref() != Some(&hash) {
            state.git.commit_open.clear();
        }
        let workspace = self.services.paths.workspace_dir.clone();
        match self
            .services
            .git
            .commit_details(&root, &workspace, &hash, &state.collections)
        {
            Ok(changes) => state.git.commit_changes = changes,
            Err(e) => {
                state.git.commit_changes.clear();
                state.toast_error(e.0);
            }
        }
        state.git.commit = Some(hash);
    }

    pub(super) fn git_select(&mut self, state: &mut AppState, key: ItemKey) {
        state.git.tab = GitTab::Changes;
        state.git.selected = Some(key);
        if state.git.raw {
            self.git_load_raw(state);
        }
    }

    pub(super) fn git_raw_view(&mut self, state: &mut AppState, raw: bool) {
        state.git.raw = raw;
        if raw {
            self.git_load_raw(state);
        }
    }

    fn git_load_raw(&mut self, state: &mut AppState) {
        let (Some(root), Some(change)) = (self.git_root(state), state.git.selected_change()) else {
            return;
        };
        let file = change.file.clone();
        if state
            .git
            .raw_diff
            .as_ref()
            .is_some_and(|(f, rev, _)| *f == file && rev.is_none())
        {
            return;
        }
        let text = self
            .services
            .git
            .raw_diff(&root, None, &file)
            .unwrap_or_else(|e| format!("Can't show the file diff: {e}"));
        state.git.raw_diff = Some((file, None, text));
    }

    pub(super) fn git_load_branches(&mut self, state: &mut AppState) {
        let Some(root) = self.git_root(state) else {
            return;
        };
        match self.services.git.branches(&root) {
            Ok(b) => state.git.branches = b,
            Err(e) => state.toast_error(e.0),
        }
    }

    pub(super) fn git_commit(&mut self, state: &mut AppState, push: bool) {
        let count = state.git.changes().len();
        if count == 0 {
            state.toast("Nothing to commit: everything is saved in the last commit.");
            return;
        }
        if state.git.message.trim().is_empty() {
            state.toast_error("Write a commit message first: what changed and why.");
            return;
        }
        if state.git.snapshot.as_ref().is_some_and(|s| s.identity.is_none()) {
            state.toast_error("Add your name and email for commits first (above the message).");
            return;
        }
        self.git_start_op(state, GitOp::Commit { push, count });
    }

    pub(super) fn git_save_identity(&mut self, state: &mut AppState) {
        let Some(root) = self.git_root(state) else {
            return;
        };
        let (name, email) = (state.git.identity_name.clone(), state.git.identity_email.clone());
        match self.services.git.set_identity(&root, &name, &email) {
            Ok(()) => {
                state.toast(format!("Commits will be signed {}", name.trim()));
                self.git_refresh(state);
            }
            Err(e) => state.toast_error(e.0),
        }
    }

    pub(super) fn git_open_item(&mut self, state: &mut AppState, key: ItemKey) {
        match key {
            ItemKey::Request { collection, request } => {
                let exists = state
                    .collection(collection)
                    .and_then(|c| c.find_request(request))
                    .is_some();
                if exists {
                    self.open_request(state, collection, request, false);
                } else {
                    state.toast("That request isn't in your collections any more.");
                }
            }
            ItemKey::Suite(id) => self.select_suite(state, id),
            ItemKey::Collection(_) => state.section = Section::Collections,
            ItemKey::Environments => state.section = Section::Env,
            ItemKey::File(_) => {}
        }
    }

    // ------------------------------------------------------------ discard

    /// Put one item back as it is in the last commit. Requests, tests and
    /// collections are changed in the app (so other edits in the same file
    /// stay); other files are restored by Git. Undo brings the change back.
    pub(super) fn git_discard(&mut self, state: &mut AppState, key: ItemKey) {
        let (Some(root), Some(change)) = (
            self.git_root(state),
            state.git.changes().iter().find(|c| c.item.key == key).cloned(),
        ) else {
            return;
        };
        self.flush(state);
        let kind = change.item.kind;
        let name = change.item.name.clone();
        let undo = match &key {
            ItemKey::Request { collection, request } => {
                let Some(before) = state.collection(*collection).cloned() else {
                    return;
                };
                let committed = self.services.git.committed_collection(&root, &change.file);
                let mut after = before.clone();
                let key = NodeKey::Request(*request);
                let old = committed.as_ref().and_then(|c| {
                    let (folder, index) = c.locate(key)?;
                    Some((folder, index, c.find_request(*request)?.clone()))
                });
                after.take(key);
                if kind != ChangeKind::Added {
                    let Some((folder, index, request)) = old else {
                        state.toast_error(
                            "This request was moved from another collection. Move it back in Collections.",
                        );
                        return;
                    };
                    let parent = folder.filter(|f| after.folders().iter().any(|(id, _, _)| id == f));
                    let len = after.children_mut(parent).map_or(0, |c| c.len());
                    after.insert(parent, index.min(len), Node::Request(request));
                }
                let id = after.id;
                if let Some(c) = state.collection_mut(id) {
                    *c = after;
                }
                state.mark_collection_dirty(id);
                self.sync_tabs_with_collections(state);
                Some(Undo::Collection(before))
            }
            ItemKey::Collection(id) => match kind {
                ChangeKind::Added => {
                    let Some(before) = state.collection(*id).cloned() else {
                        return;
                    };
                    if let Err(e) = self.services.workspace.delete(*id) {
                        state.toast_error(e.to_string());
                        return;
                    }
                    state.collections.retain(|c| c.id != *id);
                    self.sync_tabs_with_collections(state);
                    Some(Undo::Collection(before))
                }
                ChangeKind::Deleted => {
                    let Some(c) = self.services.git.committed_collection(&root, &change.file) else {
                        return;
                    };
                    let id = c.id;
                    state.collections.push(c);
                    state.mark_collection_dirty(id);
                    None
                }
                ChangeKind::Modified => {
                    let (Some(before), Some(committed)) = (
                        state.collection(*id).cloned(),
                        self.services.git.committed_collection(&root, &change.file),
                    ) else {
                        return;
                    };
                    if let Some(c) = state.collection_mut(*id) {
                        c.name = committed.name;
                    }
                    state.mark_collection_dirty(*id);
                    Some(Undo::Collection(before))
                }
            },
            ItemKey::Suite(id) => {
                let before = state.tests.suite(*id).cloned();
                match kind {
                    ChangeKind::Added => {
                        if let Err(e) = self.services.tests.delete_suite(*id) {
                            state.toast_error(e.to_string());
                            return;
                        }
                        state.tests.suites.retain(|s| s.id != *id);
                        if state.tests.selected == Some(*id) {
                            state.tests.selected = None;
                        }
                    }
                    _ => {
                        let Some(committed) = self.services.git.committed_suite(&root, &change.file) else {
                            return;
                        };
                        match state.tests.suite_mut(*id) {
                            Some(s) => *s = committed,
                            None => state.tests.suites.push(committed),
                        }
                        state.mark_suite_dirty(*id);
                    }
                }
                before.map(Undo::Suite)
            }
            ItemKey::File(path) => {
                let full = root.join(path);
                let bytes = std::fs::read(&full).ok();
                if let Err(e) = self.services.git.discard_file(&root, path) {
                    state.toast_error(e.0);
                    return;
                }
                Some(Undo::File(full, bytes))
            }
            ItemKey::Environments => return,
        };
        self.flush(state);
        state.toasts.push(Toast {
            title: format!("Discarded changes to {name}"),
            detail: Some("Back to how it is in the last commit.".into()),
            undo,
            created: Instant::now(),
            ttl: super::UNDO_WINDOW,
            error: false,
        });
        self.git_refresh(state);
    }

    // ------------------------------------------------------------ connect

    pub(super) fn open_git_connect(&mut self, state: &mut AppState) {
        if state.git.version.is_none() {
            state.toast_error("Git isn't installed on this computer. Get it from git-scm.com, then restart Funnel.");
            return;
        }
        let folder = self.services.paths.workspace_dir.clone();
        let current_url = state.git.repo().and_then(|r| r.remote.as_ref()).map(|r| r.url.clone());
        let mut d = connect_dialog_for(folder, current_url.clone().unwrap_or_default());
        d.current_url = current_url;
        state.dialog = Some(Dialog::GitConnect(d));
    }

    pub(super) fn git_choose_connect_folder(&mut self, state: &mut AppState) {
        let Some(Dialog::GitConnect(d)) = &state.dialog else {
            return;
        };
        let picked = rfd::FileDialog::new()
            .set_title("Choose the folder for your collections")
            .set_directory(&d.folder)
            .pick_folder();
        if let Some(folder) = picked {
            let same = folder == self.services.paths.workspace_dir;
            let current_url = d.current_url.clone().filter(|_| same);
            let mut next = connect_dialog_for(folder, d.url.clone());
            next.current_url = current_url;
            state.dialog = Some(Dialog::GitConnect(next));
        }
    }

    pub(super) fn confirm_git_connect(&mut self, state: &mut AppState) {
        let Some(Dialog::GitConnect(d)) = &state.dialog else {
            return;
        };
        if d.repo_branch.is_some() && d.url.trim().is_empty() && d.folder == self.services.paths.workspace_dir {
            state.dialog = None;
            self.git_refresh(state);
            return;
        }
        if state.workspace.from_env && d.folder != self.services.paths.workspace_dir {
            state.toast_error("FUNNEL_WORKSPACE is set, so the workspace folder can't change here.");
            return;
        }
        let folder = d.folder.clone();
        self.git_start_op(state, GitOp::Connect { folder });
    }
}

fn op_name(op: &GitOp) -> &'static str {
    match op {
        GitOp::Commit { push: true, .. } => "Commit & push",
        GitOp::Commit { .. } => "Commit",
        GitOp::Push => "Push",
        GitOp::Pull => "Pull",
        GitOp::Fetch { .. } => "Fetch",
        GitOp::Switch { .. } => "Switching branch",
        GitOp::NewBranch { .. } => "New branch",
        GitOp::Connect { .. } => "Connect",
    }
}

fn connect_dialog_for(folder: PathBuf, url: String) -> GitConnectDialog {
    GitConnectDialog {
        repo_branch: funnel_infrastructure::paths::git_info(&folder).map(|(_, b)| b),
        folder_is_empty: folder_is_empty(&folder),
        url,
        branch: "main".into(),
        current_url: None,
        folder,
    }
}

/// Nothing of the user's in the folder yet: no collections or tests, at
/// most the files Funnel creates on its own. The team's repository can go
/// there.
fn folder_is_empty(folder: &Path) -> bool {
    let has_yaml = |dir: &Path| {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .any(|e| e.path().extension().is_some_and(|x| x == "yaml" || x == "yml"))
    };
    let Ok(entries) = std::fs::read_dir(folder) else {
        return true;
    };
    entries.flatten().all(|e| {
        let name = e.file_name().to_string_lossy().into_owned();
        match name.as_str() {
            "environments.yaml" | ".DS_Store" | "protos" => true,
            "collections" | "tests" => !has_yaml(&e.path()),
            _ => false,
        }
    })
}
