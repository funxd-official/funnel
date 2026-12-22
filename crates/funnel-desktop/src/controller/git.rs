//! Git (screens 21–28): read the repository in the background, commit,
//! push, pull and switch branches, put single changes back, and resolve
//! pull conflicts.

use super::Controller;
use crate::actions::Action;
use crate::runtime::AppEvent;
use crate::state::{
    AppState, ConnectMode, Dialog, GitConnectDialog, GitOp, GitTab, LastPush, MergeView, NewBranchDialog, RemoteChoice,
    RepoList, Section, StatusKind, SwitchDialog, Toast, Undo, FETCH_EVERY,
};
use crate::ui::kit::plural;
use funnel_application::ports::{GitError, GitErrorKind, PullOutcome};
use funnel_application::services::git::{GitSnapshot, SwitchMode};
use funnel_domain::accounts::{Provider, RemoteRepo};
use funnel_domain::changes::{ChangeKind, ItemKey};
use funnel_domain::merge::Choice;
use funnel_domain::{Node, NodeKey};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

impl Controller {
    /// Check that Git is installed, then read the repository.
    pub fn git_start(&mut self, state: &mut AppState) {
        state.git.version = self.services.git.version();
        self.refresh_accounts(state);
        self.validate_accounts();
        self.git_refresh(state);
    }

    /// Read the repository again in the background. While one read runs,
    /// another request waits for it instead of starting a second.
    pub(super) fn git_refresh(&mut self, state: &mut AppState) {
        self.refresh_recent(state);
        if state
            .settings
            .disconnected(&self.services.paths.workspace_dir)
            .is_some()
        {
            state.git.snapshot = None;
            state.git.merge = None;
            state.git.not_a_repo = true;
            state.workspace.git = None;
            return;
        }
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
            let result = git
                .snapshot(&workspace, &collections)
                .map(|s| s.map(Box::new))
                .map_err(|e| e.0);
            emit.emit(AppEvent::GitSnapshot { job, result });
        });
    }

    pub(super) fn on_git_snapshot(
        &mut self,
        state: &mut AppState,
        job: u64,
        result: Result<Option<Box<GitSnapshot>>, String>,
    ) {
        if state.git.refreshing != Some(job) {
            return;
        }
        state.git.refreshing = None;
        match result {
            Ok(Some(snapshot)) => {
                let keys: Vec<&ItemKey> = snapshot.changes.iter().map(|c| &c.item.key).collect();
                let merging = snapshot.state.merging.is_some();
                if !state.git.selected.as_ref().is_some_and(|k| keys.contains(&k)) {
                    // While merging, the conflicts are shown first.
                    state.git.selected = if merging {
                        None
                    } else {
                        keys.first().map(|k| (*k).clone())
                    };
                }
                state.git.not_a_repo = false;
                let suggestion = super::git_message::suggest(&snapshot.changes);
                let unedited = match &state.git.suggested {
                    Some(old) => state.git.message == *old,
                    None => state.git.message.trim().is_empty(),
                };
                if unedited {
                    state.git.message = suggestion.clone();
                    state.git.suggested = Some(suggestion).filter(|s| !s.is_empty());
                }
                state.git.snapshot = Some(*snapshot);
                state.workspace.git = state
                    .git
                    .branch_label()
                    .map(|b| (state.git.repo().map(|r| r.root.clone()).unwrap_or_default(), b));
                state.git.raw_diff = None;
                if state.git.raw {
                    self.git_load_raw(state);
                }
                self.sync_merge(state);
            }
            Ok(None) => {
                state.git.merge = None;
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
    /// Open the merge view when a pull stopped on conflicts (also after a
    /// restart in the middle of one), close it when the merge is gone.
    fn sync_merge(&mut self, state: &mut AppState) {
        let Some(info) = state.git.repo().and_then(|r| r.merging.clone()) else {
            state.git.merge = None;
            return;
        };
        let same =
            state.git.merge.as_ref().is_some_and(|m| {
                m.files.len() == info.files.len() && m.files.iter().all(|f| info.files.contains(&f.path))
            });
        if same {
            return;
        }
        let Some(root) = self.git_root(state) else { return };
        match self.services.git.merge_files(&root, &info) {
            Ok(files) => {
                // Opened in the middle of a merge: conflicted collections can't
                // be read from disk, so show your version of them meanwhile.
                let mut shown = Vec::new();
                for f in &files {
                    let ours = self.services.git.merge_ours_collection(f);
                    if let Some(c) = ours.and_then(|c| self.services.workspace.restore_from_git(c).ok()) {
                        shown.push(c.name.clone());
                        if state.collection(c.id).is_none() {
                            state.collections.push(c);
                        }
                        state.toasts.retain(|t| !t.title.contains(&f.path));
                    }
                }
                if !shown.is_empty() {
                    state.toast(format!(
                        "A pull is waiting in Git: {} shows your version until the merge is finished.",
                        shown.join(", ")
                    ));
                }
                let labels = files.iter().map(|f| self.services.git.merge_label(f)).collect();
                state.git.merge = Some(MergeView {
                    files,
                    labels,
                    ..Default::default()
                });
                state.git.tab = GitTab::Changes;
                state.git.selected = None;
            }
            Err(e) => state.toast_error(e.0),
        }
    }

    pub(super) fn git_tick(&mut self, state: &mut AppState) {
        let due = state.git.fetched_at.is_none_or(|t| t.elapsed() > FETCH_EVERY);
        if state.git.auto_fetch() && due && state.git.busy.is_none() {
            self.git_start_op(state, GitOp::Fetch { quiet: true });
        }
    }

    /// Work done right away on the repository waits for a running Git
    /// operation, so two Git processes never fight over the index.
    pub(super) fn git_wait_first(&mut self, state: &mut AppState) -> bool {
        match &state.git.busy {
            Some(op) if state.git.working() => {
                let label = op.busy_label().to_lowercase();
                state.toast(format!("Wait a moment: {label}"));
                true
            }
            _ => false,
        }
    }

    /// True (and says why) while Git is changing the workspace's files or a
    /// merge is open, so nothing else writes them meanwhile.
    pub(super) fn files_wait_first(&mut self, state: &mut AppState) -> bool {
        if !state.git.files_locked() {
            return false;
        }
        if !self.git_wait_first(state) {
            state.toast("Finish or abort the merge first: the workspace files are in the middle of it.");
        }
        true
    }

    fn git_root(&self, state: &AppState) -> Option<PathBuf> {
        state.git.repo().map(|r| r.root.clone())
    }

    /// Run a Git operation in the background (one at a time).
    pub(super) fn git_start_op(&mut self, state: &mut AppState, op: GitOp) {
        if let Some(busy) = &state.git.busy {
            if !matches!(op, GitOp::Fetch { quiet: true }) {
                // The background check starts by itself, so nobody knows to
                // wait for it: what was asked for runs right after it.
                if let (GitOp::Fetch { quiet: true }, Some(root)) = (busy, self.git_root(state)) {
                    state.git.after_check = Some((root, op));
                    state.set_status("Checking the remote first…", StatusKind::Busy);
                    return;
                }
                state.toast(format!("Wait a moment: {}", busy.busy_label().to_lowercase()));
            }
            return;
        }
        let root = self.git_root(state);
        if root.is_none() && !matches!(op, GitOp::Connect { .. } | GitOp::Clone { .. }) {
            return;
        }
        // Push / pull need somewhere to go: say so instead of running Git.
        let needs_remote = matches!(
            op,
            GitOp::Push | GitOp::Pull | GitOp::PullPush | GitOp::Fetch { quiet: false }
        );
        if needs_remote && state.git.repo().is_some_and(|r| r.remote.is_none()) {
            state.toast_error("This repository has no remote yet. Add one with Git › Add a remote….");
            return;
        }
        // Every commit is on the remote already: say that, not "Pushed 1 commit".
        let nothing_new = |r: &funnel_application::ports::RepoState| r.branch.is_some() && r.published && r.ahead == 0;
        if matches!(op, GitOp::Push) && state.git.repo().is_some_and(nothing_new) {
            state.toast("Nothing to push: the remote has every commit.");
            return;
        }
        let root = root.unwrap_or_default();
        // What's on screen goes to disk first, so Git sees it.
        if !matches!(op, GitOp::Fetch { .. } | GitOp::Push) && !self.flush_or_stop(state) {
            return;
        }
        // Signed out (22.7): nothing reaches the remote until signing in.
        let remote_op = matches!(op, GitOp::Push | GitOp::Pull | GitOp::PullPush | GitOp::Fetch { .. });
        if remote_op && state.git.repo().is_some_and(|r| r.remote.is_some()) && !state.git.can_sync() {
            match op {
                GitOp::Fetch { quiet: true } => {}
                GitOp::Push | GitOp::PullPush => {
                    state.git.push_queued = true;
                    state.dialog = Some(Dialog::PushSignIn);
                }
                _ => state.toast("Sign in to pull. You can still commit on this computer."),
            }
            return;
        }
        // Only the background check and its end may run while a merge is open.
        if state.git.merging() && !matches!(op, GitOp::Fetch { .. } | GitOp::FinishMerge(_)) {
            state.toast_error("Finish or abort the merge first.");
            return;
        }
        self.services.git.set_system_ssh(state.settings.git_ssh);
        let git = self.services.git.clone();
        let workspace = self.services.paths.workspace_dir.clone();
        let message = state.git.message.clone();
        let remote = state
            .git
            .repo()
            .and_then(|r| r.upstream.clone().or_else(|| r.remote.as_ref().map(|r| r.name.clone())))
            .unwrap_or_else(|| "the remote".into());
        let ahead = state.git.repo().map_or(0, |r| r.ahead);
        let on = state
            .git
            .provider()
            .map(|p| format!(" on {}", p.name()))
            .unwrap_or_default();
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
        state.git.busy_since = Some(Instant::now());
        let emit = self.runtime.emitter();
        self.runtime.spawn_blocking(move || {
            let commits = |n: usize| plural(n, "commit");
            let pulled = |o: PullOutcome| match o {
                PullOutcome::Merged(0) => "Already up to date".to_string(),
                PullOutcome::Merged(n) => format!("Pulled {} from {remote}", commits(n)),
                // The merge view takes over; nothing to say in a toast.
                PullOutcome::Conflicts(_) => String::new(),
            };
            // A push failure the app reacts to keeps its kind; others say the commit is safe.
            let push_failed = |e: GitError| match e.kind() {
                GitErrorKind::Other => GitError(format!("Committed, but the push failed. {e}")),
                _ => e,
            };
            let result = match &op {
                GitOp::Commit { push, count } => git.commit(&root, &workspace, &message).and_then(|()| {
                    let what = plural(*count, "change");
                    if *push {
                        git.push(&root)
                            .map(|()| format!("Pushed {} to {remote}{on}", commits(ahead + 1)))
                            .map_err(push_failed)
                    } else {
                        Ok(format!("Committed {what}"))
                    }
                }),
                GitOp::Push => git
                    .push(&root)
                    .map(|()| format!("Pushed {} to {remote}{on}", commits(ahead.max(1)))),
                GitOp::Pull => git.pull(&root).map(pulled),
                GitOp::PullPush => git.pull(&root).and_then(|o| match o {
                    PullOutcome::Conflicts(_) => Ok(String::new()),
                    PullOutcome::Merged(_) => {
                        let ahead = git
                            .snapshot(&workspace, &[])
                            .ok()
                            .flatten()
                            .map_or(1, |s| s.state.ahead.max(1));
                        git.push(&root)
                            .map(|()| format!("Pushed {} to {remote}{on}", commits(ahead)))
                    }
                }),
                GitOp::FinishMerge(files) => git
                    .finish_merge(&root, files)
                    .map(|()| "Merge finished. Your changes and theirs are both in.".to_string()),
                GitOp::Fetch { .. } => git.fetch(&root).map(|()| String::new()),
                GitOp::Switch { branch, remote, mode } => git
                    .switch_with(&root, &workspace, branch, remote.as_deref(), *mode)
                    .map(|back| match back {
                        true => format!("Switched to {branch} · the changes you left there are back"),
                        false => format!("Switched to {branch}"),
                    }),
                GitOp::NewBranch {
                    branch,
                    start,
                    leave,
                    publish,
                } => git
                    .create_branch_with(&root, &workspace, branch, start.as_deref(), *leave, *publish)
                    .map(|()| match publish {
                        true => format!("Created {branch} and published it"),
                        false => format!("Created {branch} and switched to it"),
                    }),
                GitOp::Connect { folder } => {
                    let (url, branch, empty) = connect.unwrap_or_default();
                    git.connect(folder, &url, &branch, empty).map(|_| String::new())
                }
                GitOp::Clone {
                    url, folder, branch, ..
                } => git
                    .clone_repository(url, folder, branch.as_deref())
                    .map(|_| String::new()),
            };
            emit.emit(AppEvent::GitDone { op, result });
        });
    }

    pub(super) fn on_git_done(&mut self, state: &mut AppState, op: GitOp, result: Result<String, GitError>) {
        state.git.busy = None;
        if result.is_err() {
            state.git.switch_after_commit = None;
        }
        if !matches!(op, GitOp::Fetch { quiet: true }) {
            state.set_status("Ready", StatusKind::Normal);
        }
        let ok = result.is_ok();
        let pushes = matches!(op, GitOp::Push | GitOp::PullPush | GitOp::Commit { push: true, .. });
        match (&op, result) {
            (GitOp::Fetch { quiet }, result) => {
                state.git.fetched_at = Some(Instant::now());
                state.git.fetch_error = result.err().map(|e| e.0);
                if !quiet {
                    match &state.git.fetch_error {
                        Some(e) => state.toast_error(e.clone()),
                        None => state.toast("Checked the remote"),
                    }
                }
                if let Some((root, next)) = state.git.after_check.take() {
                    state.set_status("Ready", StatusKind::Normal);
                    // Another workspace by now: not the repository it was for.
                    if self.git_root(state).as_ref() == Some(&root) {
                        self.git_refresh(state);
                        self.git_start_op(state, next);
                        return;
                    }
                }
                // The remote is back: run the push that waited (state 41).
                let ahead = state.git.repo().map_or(0, |r| r.ahead);
                if state.git.fetch_error.is_none() && state.git.push_queued && ahead > 0 {
                    self.git_refresh(state);
                    self.git_start_op(state, GitOp::Push);
                    return;
                }
            }
            (GitOp::FinishMerge(_), Ok(message)) => {
                state.git.merge = None;
                // Until the repository is read again, it's no longer merging.
                if let Some(snap) = &mut state.git.snapshot {
                    snap.state.merging = None;
                    snap.state.ahead += 1;
                }
                self.reload_after_git(state);
                state.toast(message);
                if std::mem::take(&mut state.git.push_after_pull) {
                    self.git_refresh(state);
                    self.git_start_op(state, GitOp::Push);
                    return;
                }
            }
            (GitOp::Clone { folder, repo, .. }, Ok(_)) => {
                // Only its own dialog: another one may have opened since
                // Hide.
                if matches!(state.dialog, Some(Dialog::GitConnect(_))) {
                    state.dialog = None;
                }
                self.open_cloned_workspace(state, folder.clone(), repo.clone());
            }
            (GitOp::Connect { folder }, Ok(_)) => {
                if matches!(state.dialog, Some(Dialog::GitConnect(_))) {
                    state.dialog = None;
                }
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
            (GitOp::Commit { .. }, Ok(message)) if state.git.switch_after_commit.is_some() => {
                state.git.message.clear();
                state.git.suggested = None;
                state.toast(message);
                if let Some(path) = state.git.switch_after_commit.take() {
                    self.switch_workspace_now(state, path);
                }
                return;
            }
            (_, Ok(message)) => {
                if matches!(op, GitOp::Commit { .. }) {
                    state.git.message.clear();
                    state.git.suggested = None;
                }
                // A pull that stopped on conflicts says nothing: the merge view opens.
                let paused = message.is_empty() && matches!(op, GitOp::Pull | GitOp::PullPush);
                // Files with conflict markers aren't read until the merge is done.
                if !paused
                    && matches!(
                        op,
                        GitOp::Pull | GitOp::PullPush | GitOp::Switch { .. } | GitOp::NewBranch { .. }
                    )
                {
                    self.reload_after_git(state);
                    state.git.branches.clear();
                    state.git.banner_closed = false;
                }
                if matches!(
                    op,
                    GitOp::Push | GitOp::Pull | GitOp::PullPush | GitOp::Commit { push: true, .. }
                ) {
                    state.git.fetched_at = Some(Instant::now());
                    state.git.fetch_error = None;
                    state.git.push_rejected = false;
                }
                if paused {
                    state.git.push_after_pull = matches!(op, GitOp::PullPush);
                } else if pushes {
                    self.pushed(state, message);
                } else if !message.is_empty() {
                    state.toast(message);
                }
            }
            (_, Err(e)) if pushes && e.kind() != GitErrorKind::Other => {
                if matches!(op, GitOp::Commit { .. }) {
                    state.git.message.clear();
                }
                self.push_failed(state, e);
            }
            (_, Err(e)) => {
                state.toasts.push(Toast {
                    title: format!("{} didn't finish", op_name(&op)),
                    detail: Some(e.0),
                    undo: None,
                    action: None,
                    created: Instant::now(),
                    ttl: Duration::from_secs(10),
                    error: true,
                    links: Vec::new(),
                    note: None,
                });
            }
        }
        if ok && state.git.tab == GitTab::Commits {
            self.git_load_commits(state);
        }
        self.git_refresh(state);
    }

    /// 22.3: the toast with "Create pull request ↗", and what was pushed.
    fn pushed(&mut self, state: &mut AppState, message: String) {
        state.git.push_queued = false;
        state.git.push_after_pull = false;
        let provider = state.git.provider();
        if let Some(repo) = state.git.remote_repo() {
            let name = state
                .workspace
                .path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            self.services
                .accounts
                .note_workspace(&repo.host, &name, &format!("{}/{}", repo.host, repo.path));
        }
        if let Some(head) = state.git.repo().and_then(|r| r.head.clone()) {
            let root = self.git_root(state).unwrap_or_default();
            let items = self
                .services
                .git
                .commit_details(
                    &root,
                    &self.services.paths.workspace_dir,
                    &head.hash,
                    &state.collections,
                )
                .map_or(0, |c| c.len());
            state.git.last_push = Some(LastPush { commit: head, items });
        }
        let action = provider.map(|p| {
            (
                format!("Create {} ↗", p.pr_label().to_lowercase()),
                Action::GitOpenPullRequest,
            )
        });
        state.toasts.push(Toast {
            title: message,
            detail: None,
            undo: None,
            action,
            created: Instant::now(),
            ttl: Duration::from_secs(10),
            error: false,
            links: Vec::new(),
            note: None,
        });
        self.refresh_accounts(state);
    }

    /// 22.1 rejected, 22.2 sign-in needed, 41 offline.
    fn push_failed(&mut self, state: &mut AppState, e: GitError) {
        match e.kind() {
            GitErrorKind::Rejected => {
                state.git.push_rejected = true;
                state.git.banner_closed = false;
                state.toast_error("Push rejected: someone pushed first. Pull & push from the Git panel.");
                // Count what came in and who made it, for the banner.
                self.git_start_op(state, GitOp::Fetch { quiet: true });
            }
            GitErrorKind::SignIn if state.git.remote_repo().is_some_and(|r| r.is_https()) => {
                if let Some(key) = state.git.remote_account().filter(|a| a.active()).map(|a| a.key()) {
                    self.services.accounts.mark_expired(&key);
                    self.refresh_accounts(state);
                }
                state.git.push_queued = true;
                state.dialog = Some(Dialog::PushSignIn);
            }
            GitErrorKind::Unreachable => {
                state.git.push_queued = true;
                let host = state.git.remote_repo().map_or("the remote".into(), |r| r.host);
                state.toasts.push(Toast {
                    title: "Offline: the push is queued".into(),
                    detail: Some(format!(
                        "Your commits are saved. They're pushed when {host} can be reached."
                    )),
                    undo: None,
                    action: None,
                    created: Instant::now(),
                    ttl: Duration::from_secs(10),
                    error: true,
                    links: Vec::new(),
                    note: None,
                });
            }
            _ => state.toast_error(e.0),
        }
    }

    pub(super) fn git_open_pull_request(&mut self, state: &mut AppState) {
        let (Some(repo), Some(provider), Some(branch)) = (
            state.git.remote_repo(),
            state.git.provider(),
            state.git.repo().and_then(|r| r.branch.clone()),
        ) else {
            return;
        };
        self.runtime
            .ctx()
            .open_url(egui::OpenUrl::new_tab(repo.pr_url(provider, &branch)));
    }

    pub(super) fn git_push_later(&mut self, state: &mut AppState) {
        state.dialog = None;
        state.git.push_queued = true;
        state.toast("The push waits. Sign in, then push from the Git panel.");
    }

    /// "Sign in & push" (22.2), or another account.
    pub(super) fn git_sign_in_to_push(&mut self, state: &mut AppState, other: bool) {
        let repo = state.git.remote_repo();
        let provider = state.git.provider();
        let server = repo.map(|r| format!("{}://{}", r.scheme.as_deref().unwrap_or("https"), r.host));
        self.open_sign_in(
            state,
            if other { None } else { provider },
            if other { None } else { server },
            crate::state::AfterSignIn::Push,
        );
    }

    // ------------------------------------------------------------ merge (26–28)

    pub(super) fn git_merge_choose(&mut self, state: &mut AppState, file: usize, block: usize, choice: Choice) {
        let Some(m) = &mut state.git.merge else { return };
        if let Some(c) = m.files.get_mut(file).and_then(|f| f.conflict_mut(block)) {
            c.choice = Some(choice);
        }
        m.reopened.remove(&(file, block));
        // On to the next file with open blocks.
        if m.files.get(file).is_some_and(|f| f.unresolved() == 0) {
            if let Some(next) = m.files.iter().position(|f| f.unresolved() > 0) {
                m.selected = next;
            }
        }
    }

    pub(super) fn git_finish_merge(&mut self, state: &mut AppState) {
        if self.git_wait_first(state) {
            return;
        }
        let Some(m) = &state.git.merge else { return };
        if m.unresolved() > 0 {
            state.toast_error(format!("Resolve {} first.", plural(m.unresolved(), "conflict")));
            return;
        }
        let files = m.files.clone();
        self.git_start_op(state, GitOp::FinishMerge(files));
    }

    pub(super) fn git_abort_merge(&mut self, state: &mut AppState) {
        if self.git_wait_first(state) {
            return;
        }
        let Some(root) = self.git_root(state) else { return };
        match self.services.git.abort_merge(&root) {
            Ok(()) => {
                state.git.merge = None;
                state.git.push_after_pull = false;
                if let Some(snap) = &mut state.git.snapshot {
                    snap.state.merging = None;
                }
                self.reload_after_git(state);
                state.toast("Pull undone. Everything is as it was before it.");
            }
            Err(e) => state.toast_error(e.0),
        }
        self.git_refresh(state);
    }

    // ------------------------------------------------------------ branches (24–25)

    /// Switch now, or ask what to do with uncommitted changes first (25).
    pub(super) fn git_switch(&mut self, state: &mut AppState, branch: String, remote: Option<String>) {
        if state.git.merging() {
            state.toast_error("Finish or abort the merge before switching branch.");
            return;
        }
        if state.git.changes().is_empty() {
            self.git_start_op(
                state,
                GitOp::Switch {
                    branch,
                    remote,
                    mode: SwitchMode::Bring,
                },
            );
            return;
        }
        self.flush(state);
        let workspace = &self.services.paths.workspace_dir;
        let conflicts = match self.git_root(state) {
            Some(root) => self
                .services
                .git
                .switch_conflicts(&root, workspace, &branch, remote.as_deref()),
            None => Vec::new(),
        };
        let mode = if conflicts.is_empty() {
            SwitchMode::Bring
        } else {
            SwitchMode::Stash
        };
        state.dialog = Some(Dialog::GitSwitch(SwitchDialog {
            branch,
            remote,
            mode,
            conflicts,
        }));
    }

    pub(super) fn confirm_git_switch(&mut self, state: &mut AppState) {
        let Some(Dialog::GitSwitch(d)) = state.dialog.take() else {
            return;
        };
        self.git_start_op(
            state,
            GitOp::Switch {
                branch: d.branch,
                remote: d.remote,
                mode: d.mode,
            },
        );
    }

    /// 24.1: name, start point, the uncommitted changes, publish now.
    pub(super) fn open_new_branch(&mut self, state: &mut AppState) {
        if state.git.branches.is_empty() {
            self.git_load_branches(state);
        }
        let Some(repo) = state.git.repo().cloned() else { return };
        let current = state.git.branch_label().unwrap_or_default();
        let status = match (&repo.upstream, repo.ahead, repo.behind) {
            (Some(_), 0, 0) => " · up to date with origin".to_string(),
            (Some(_), a, 0) => format!(" · {a} to push"),
            (Some(_), _, b) => format!(" · {b} behind origin"),
            (None, _, _) if repo.remote.is_some() => " · not published".into(),
            _ => String::new(),
        };
        let mut starts = vec![(format!("{current}{status}"), String::new())];
        for b in &state.git.branches {
            if b.current {
                continue;
            }
            match &b.remote {
                None => starts.push((b.name.clone(), format!("refs/heads/{}", b.name))),
                Some(r) => starts.push((format!("{r}/{}", b.name), format!("{r}/{}", b.name))),
            }
        }
        if let Some(u) = &repo.upstream {
            if !starts.iter().any(|(_, rev)| rev == u) {
                starts.insert(1, (u.clone(), u.clone()));
            }
        }
        state.dialog = Some(Dialog::GitNewBranch(NewBranchDialog {
            name: String::new(),
            starts,
            start: 0,
            leave: false,
            publish: repo.remote.is_some(),
        }));
    }

    pub(super) fn confirm_new_branch(&mut self, state: &mut AppState) {
        let Some(Dialog::GitNewBranch(d)) = &state.dialog else {
            return;
        };
        let name = d.name.trim().replace(' ', "-");
        let branch = match self.services.git.check_branch_name(&name) {
            Ok(b) => b,
            Err(e) => {
                state.toast_error(e.0);
                return;
            }
        };
        if state
            .git
            .branches
            .iter()
            .any(|b| b.remote.is_none() && b.name == branch)
        {
            state.toast_error(format!("There's already a branch named {branch}."));
            return;
        }
        let start = d
            .starts
            .get(d.start)
            .map(|(_, rev)| rev.clone())
            .filter(|r| !r.is_empty());
        let has_remote = state.git.repo().is_some_and(|r| r.remote.is_some());
        let (leave, publish) = (d.leave, d.publish && has_remote);
        state.dialog = None;
        self.git_start_op(
            state,
            GitOp::NewBranch {
                branch,
                start,
                leave,
                publish,
            },
        );
    }

    // ------------------------------------------------------------ history (23)

    pub(super) fn git_restore_version(&mut self, state: &mut AppState, hash: String) {
        if self.git_wait_first(state) {
            return;
        }
        let Some(root) = self.git_root(state) else { return };
        if !self.flush_or_stop(state) {
            return;
        }
        let workspace = self.services.paths.workspace_dir.clone();
        match self.services.git.restore_version(&root, &workspace, &hash) {
            Ok(before) if before.is_empty() => state.toast("That commit didn't change anything in the workspace."),
            Ok(before) => {
                let n = before.len();
                self.reload_from_disk(state);
                let short: String = hash.chars().take(7).collect();
                state.toasts.push(Toast {
                    title: format!("Restored {} from {short}", plural(n, "file")),
                    detail: Some("They're uncommitted changes now: review them in Changes.".into()),
                    undo: Some(Undo::Files(before)),
                    action: None,
                    created: Instant::now(),
                    ttl: super::UNDO_WINDOW,
                    error: false,
                    links: Vec::new(),
                    note: None,
                });
                state.git.tab = GitTab::Changes;
            }
            Err(e) => state.toast_error(e.0),
        }
        self.git_refresh(state);
    }

    pub(super) fn git_compare(&mut self, state: &mut AppState, hash: Option<String>) {
        let (Some(root), Some(hash)) = (self.git_root(state), hash) else {
            state.git.compare = None;
            return;
        };
        self.flush(state);
        let workspace = self.services.paths.workspace_dir.clone();
        match self
            .services
            .git
            .compare_with_now(&root, &workspace, &hash, &state.collections)
        {
            Ok(changes) => state.git.compare = Some((hash, changes)),
            Err(e) => state.toast_error(e.0),
        }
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
            state.git.compare = None;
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
            ItemKey::Environments | ItemKey::Environment(_) => state.section = Section::Env,
            ItemKey::File(_) => {}
        }
    }

    // ------------------------------------------------------------ discard

    fn committed_collection(&self, root: &Path, file: &str) -> Option<funnel_domain::Collection> {
        let c = self.services.git.committed_collection(root, file)?;
        self.services.workspace.restore_from_git(c).ok()
    }

    /// Put one item back as it is in the last commit. Requests, tests and
    /// collections are changed in the app (so other edits in the same file
    /// stay); other files are restored by Git. Undo brings the change back.
    pub(super) fn git_discard(&mut self, state: &mut AppState, key: ItemKey) {
        if self.git_wait_first(state) {
            return;
        }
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
                let committed = self.committed_collection(&root, &change.old_file);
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
                Some(super::data::undo_of(&before, key))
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
                    let Some(c) = self.committed_collection(&root, &change.old_file) else {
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
                        self.committed_collection(&root, &change.old_file),
                    ) else {
                        return;
                    };
                    if let Some(c) = state.collection_mut(*id) {
                        c.lay_out_as(&committed);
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
                        let Some(committed) = self.services.git.committed_suite(&root, &change.old_file) else {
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
                // It can be a collection: what's shown would be saved over it.
                self.reload_from_disk(state);
                Some(Undo::File(full, bytes))
            }
            ItemKey::Environments | ItemKey::Environment(_) => return,
        };
        self.flush(state);
        state.toasts.push(Toast {
            title: format!("Discarded changes to {name}"),
            detail: Some("Back to how it is in the last commit.".into()),
            undo,
            action: None,
            created: Instant::now(),
            ttl: super::UNDO_WINDOW,
            error: false,
            links: Vec::new(),
            note: None,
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
        d.current_url = current_url.clone();
        // The card that fits: the current remote's provider, else a signed-in one.
        let from_remote = current_url.as_deref().and_then(RemoteRepo::parse);
        d.remote = match &from_remote {
            Some(r) if r.is_https() => Provider::guess(&r.host).map_or(RemoteChoice::Url, RemoteChoice::Provider),
            Some(_) => RemoteChoice::Url,
            None => state
                .git
                .accounts
                .iter()
                .find(|a| a.active())
                .map_or(RemoteChoice::Url, |a| RemoteChoice::Provider(a.provider)),
        };
        if let (RemoteChoice::Provider(_), Some(r)) = (d.remote, &from_remote) {
            d.repo = r.path.clone();
        }
        d.clone_from = state.git.accounts.iter().find(|a| a.active()).map(|a| a.provider);
        d.unpushed = state.git.repo().map_or(0, |r| r.ahead);
        d.reconnect = state.settings.disconnected(&d.folder).map(|x| {
            funnel_domain::accounts::RemoteRepo::parse(&x.last_remote).map_or_else(
                || x.last_remote.clone(),
                |r| Provider::guess(&r.host).map_or_else(|| r.path.clone(), |p| r.display_path(p)),
            )
        });
        state.dialog = Some(Dialog::GitConnect(d));
        self.load_repos_for_dialog(state);
    }

    /// Repository menu › Open from Git (clone)….
    pub(super) fn open_from_git(&mut self, state: &mut AppState) {
        self.open_git_connect(state);
        if let Some(Dialog::GitConnect(d)) = &mut state.dialog {
            d.mode = ConnectMode::Clone;
            d.clone_from = d.clone_from.or(state.git.provider());
            d.repos = Default::default();
        }
        self.load_repos_for_dialog(state);
    }

    /// Repository menu › Change remote URL…: the same repository at a new address.
    pub(super) fn change_remote_url(&mut self, state: &mut AppState) {
        self.open_git_connect(state);
        if let Some(Dialog::GitConnect(d)) = &mut state.dialog {
            d.mode = ConnectMode::Connect;
            d.remote = RemoteChoice::Url;
            d.url = d.current_url.clone().unwrap_or_default();
        }
    }

    /// Workspaces for Switch repository, with their remotes.
    pub(super) fn refresh_recent(&mut self, state: &mut AppState) {
        let mut paths = state.settings.recent_workspaces.clone();
        if !paths.contains(&state.workspace.path) {
            paths.insert(0, state.workspace.path.clone());
        }
        state.git.recent = paths
            .into_iter()
            .filter(|p| p.is_dir())
            .map(|path| crate::state::RecentRepo {
                remote: funnel_infrastructure::paths::remote_url(&path),
                path,
            })
            .collect();
    }

    /// Switch repository (22.8): uncommitted changes ask Commit · Stash · Cancel first.
    pub(super) fn switch_repository(&mut self, state: &mut AppState, path: PathBuf) {
        if path == state.workspace.path {
            return;
        }
        if !path.is_dir() {
            state.toast_error(format!("{} was moved or deleted.", path.display()));
            return;
        }
        self.flush(state);
        if !state.git.changes().is_empty() {
            state.dialog = Some(Dialog::SwitchRepo(path));
            return;
        }
        self.switch_workspace_now(state, path);
    }

    pub(super) fn switch_repo_commit(&mut self, state: &mut AppState) {
        let Some(Dialog::SwitchRepo(path)) = state.dialog.take() else {
            return;
        };
        if state.git.message.trim().is_empty() {
            state.git.message = super::git_message::suggest(state.git.changes());
        }
        state.git.switch_after_commit = Some(path);
        self.git_commit(state, false);
        if state.git.busy.is_none() {
            // The commit didn't start (no name and email yet, …): stay here.
            state.git.switch_after_commit = None;
        }
    }

    pub(super) fn switch_repo_stash(&mut self, state: &mut AppState) {
        let Some(Dialog::SwitchRepo(path)) = state.dialog.take() else {
            return;
        };
        if self.git_wait_first(state) {
            return;
        }
        let Some(root) = self.git_root(state) else { return };
        let workspace = self.services.paths.workspace_dir.clone();
        match self.services.git.set_aside(&root, &workspace) {
            Ok(()) => self.switch_workspace_now(state, path),
            Err(e) => state.toast_error(e.0),
        }
    }

    /// Disconnect (22.9): Funnel stops syncing this folder. `.git` and the
    /// remote stay on disk; the remote is remembered for Reconnect.
    pub(super) fn git_disconnect(&mut self, state: &mut AppState) {
        if !matches!(state.dialog, Some(Dialog::Disconnect)) {
            return;
        }
        state.dialog = None;
        if self.git_wait_first(state) {
            return;
        }
        let workspace = self.services.paths.workspace_dir.clone();
        let last_remote = state
            .git
            .repo()
            .and_then(|r| r.remote.as_ref())
            .map(|r| funnel_domain::accounts::without_sign_in(&r.url))
            .unwrap_or_default();
        state.settings.git_disconnected.retain(|d| d.workspace != workspace);
        state
            .settings
            .git_disconnected
            .push(funnel_domain::settings::DisconnectedWorkspace { workspace, last_remote });
        state.mark_settings_dirty();
        self.flush(state);
        state.git = crate::state::GitState {
            version: state.git.version.clone(),
            accounts: std::mem::take(&mut state.git.accounts),
            not_a_repo: true,
            ..Default::default()
        };
        state.workspace.git = None;
        state.toast("Disconnected from Git. Your files and history stay in this folder.");
        self.refresh_recent(state);
    }

    /// Connect again to the remote this workspace was disconnected from.
    pub(super) fn git_reconnect(&mut self, state: &mut AppState) {
        let workspace = self.services.paths.workspace_dir.clone();
        state.settings.git_disconnected.retain(|d| d.workspace != workspace);
        state.mark_settings_dirty();
        if matches!(state.dialog, Some(Dialog::GitConnect(_))) {
            state.dialog = None;
        }
        state.git.not_a_repo = false;
        state.git.fetched_at = None;
        self.git_refresh(state);
        state.toast("Reconnected to Git");
    }

    /// Load the repositories of the account behind the chosen card / tab.
    pub(super) fn load_repos_for_dialog(&mut self, state: &mut AppState) {
        let Some(Dialog::GitConnect(d)) = &mut state.dialog else {
            return;
        };
        let provider = match d.mode {
            ConnectMode::Connect => match d.remote {
                RemoteChoice::Provider(p) => Some(p),
                RemoteChoice::Url => None,
            },
            ConnectMode::Clone => d.clone_from,
        };
        let account = provider.and_then(|p| state.git.accounts.iter().find(|a| a.provider == p && a.active()));
        let Some(key) = account.map(|a| a.key()) else {
            d.repos = RepoList::default();
            return;
        };
        if d.repos.key == key && (d.repos.loading || !d.repos.items.is_empty()) {
            return;
        }
        d.repos = RepoList {
            key: key.clone(),
            loading: true,
            ..Default::default()
        };
        self.load_repos(key);
    }

    /// The Branch dropdown: list what the repository has, in the background.
    pub(super) fn list_clone_branches(&mut self, state: &mut AppState, url: String) {
        let Some(Dialog::GitConnect(d)) = &mut state.dialog else {
            return;
        };
        d.clone_branches = crate::state::BranchList::Loading { url: url.clone() };
        let git = self.services.git.clone();
        let emit = self.runtime.emitter();
        self.runtime.spawn_blocking(move || {
            let result = git.remote_branches(&url).map_err(|e| e.0);
            emit.emit(AppEvent::CloneBranches { url, result });
        });
    }

    pub(super) fn on_clone_branches(
        &mut self,
        state: &mut AppState,
        url: String,
        result: Result<funnel_application::ports::RemoteBranches, String>,
    ) {
        use crate::state::BranchList;
        let Some(Dialog::GitConnect(d)) = &mut state.dialog else {
            return;
        };
        // Another repository was chosen meanwhile: this answer is old.
        if !matches!(&d.clone_branches, BranchList::Loading { url: u } if *u == url) {
            return;
        }
        d.clone_branches = match result {
            Ok(list) => {
                // Keep what was picked if it exists; otherwise the default.
                if !list.branches.contains(&d.clone_branch) {
                    d.clone_branch = list.default.clone().unwrap_or_default();
                }
                d.clone_branch_query.clear();
                BranchList::Loaded {
                    url,
                    branches: list.branches,
                    default: list.default,
                }
            }
            Err(error) => BranchList::Failed { url, error },
        };
    }

    /// "Open from Git": download the team's repository into a new folder.
    pub(super) fn confirm_clone(&mut self, state: &mut AppState) {
        let Some(Dialog::GitConnect(d)) = &state.dialog else {
            return;
        };
        let (url, repo, default_branch) = match (&d.clone_from, &d.clone_pick) {
            (Some(_), Some((path, url, branch))) => (url.clone(), path.clone(), branch.clone()),
            (None, _) if !d.clone_url.trim().is_empty() => {
                let url = d.clone_url.trim().to_string();
                let repo = RemoteRepo::parse(&url).map_or_else(|| url.clone(), |r| r.path);
                (url, repo, String::new())
            }
            _ => {
                state.toast_error("Choose a repository first.");
                return;
            }
        };
        let folder = d.clone_folder.clone();
        if !folder_is_empty(&folder) {
            state.toast_error(format!(
                "{} already has files. Choose an empty or new folder.",
                folder.display()
            ));
            return;
        }
        if state.workspace.from_env {
            state.toast_error("FUNNEL_WORKSPACE is set, so the workspace folder can't change here.");
            return;
        }
        if state.tests.running.is_some() || state.tests.load.running.is_some() {
            state.toast_error("Stop the running test before opening another workspace.");
            return;
        }
        let branch = Some(d.clone_branch.trim().to_string()).filter(|b| !b.is_empty() && *b != default_branch);
        self.git_start_op(
            state,
            GitOp::Clone {
                url,
                folder,
                branch,
                repo,
            },
        );
    }

    pub(super) fn choose_clone_folder(&mut self, state: &mut AppState) {
        let Some(Dialog::GitConnect(d)) = &mut state.dialog else {
            return;
        };
        let start = d.clone_folder.parent().map(Path::to_path_buf).unwrap_or_default();
        if let Some(folder) = rfd::FileDialog::new()
            .set_title("Where to save the collection")
            .set_directory(start)
            .pick_folder()
        {
            d.clone_folder = folder;
        }
    }

    /// After a clone: the workspace moves there, then 21.11 asks for values.
    /// A test started meanwhile keeps its workspace: a toast offers Open.
    pub(super) fn open_cloned_workspace(&mut self, state: &mut AppState, folder: PathBuf, repo: String) {
        if state.tests.running.is_some() || state.tests.load.running.is_some() {
            state.toasts.push(Toast {
                title: format!("Downloaded {repo}"),
                detail: Some("A test is running, so this workspace stays open until you open the new one.".into()),
                undo: None,
                action: Some(("Open".into(), Action::OpenCloned(folder, repo))),
                created: Instant::now(),
                ttl: Duration::from_secs(60),
                error: false,
                links: Vec::new(),
                note: None,
            });
            return;
        }
        if !self.may_leave_workspace(state) {
            return;
        }
        let parts = (self.services.open_workspace)(&folder);
        self.enter_workspace(state, parts, folder.clone());
        state.settings.remember_workspace(&folder);
        state.settings.workspace_dir = (folder != self.services.paths.default_workspace()).then_some(folder);
        state.mark_settings_dirty();
        self.reload_from_disk(state);
        state.workspace = crate::state::WorkspaceInfo::read(&self.services.paths);
        state.restore_tree();
        self.sync_env_template(state);
        state.git.fetched_at = None;
        state.git.snapshot = None;
        self.git_refresh(state);
        // Say which branch came down, so "default" is never a guess.
        let branch = state
            .workspace
            .git
            .as_ref()
            .map(|(_, b)| format!(" · branch {b}"))
            .unwrap_or_default();
        state.toast(format!(
            "Opened {repo}{branch}: {}, {}",
            plural(state.collections.len(), "collection"),
            plural(state.tests.suites.len(), "test")
        ));
        let env = state.envs.active.or(state.envs.environments.first().map(|e| e.id));
        if state.dialog.is_none() && env.is_some_and(|e| state.envs.empty_in(e) > 0) {
            let users = state
                .envs
                .variables
                .iter()
                .map(|v| (v.name.clone(), super::variable_users(state, &v.name).len()))
                .collect();
            state.dialog = Some(Dialog::FillEnv(crate::state::FillEnvDialog {
                repo,
                env: state.envs.active.or(state.envs.environments.first().map(|e| e.id)),
                values: Default::default(),
                shown: Default::default(),
                users,
            }));
        }
    }

    /// 21.11: keep what was typed; empty fields stay missing.
    pub(super) fn save_env_values(&mut self, state: &mut AppState) {
        let Some(Dialog::FillEnv(d)) = state.dialog.take() else {
            return;
        };
        let mut n = 0;
        for ((env, name), value) in d.values {
            let value = value.trim().to_string();
            if value.is_empty() {
                continue;
            }
            if let Some(v) = state.envs.variables.iter_mut().find(|v| v.name == name) {
                v.values.insert(env, value);
                n += 1;
            }
        }
        if n > 0 {
            state.mark_envs_dirty();
            self.flush(state);
            state.toast(format!("Saved {}", plural(n, "value")));
        }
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
        let accounts = state.git.accounts.clone();
        let Some(Dialog::GitConnect(d)) = &mut state.dialog else {
            return;
        };
        // The provider card's repository becomes the URL Git uses.
        d.url = d.remote_url(&accounts);
        let folder = d.folder.clone();
        if state.settings.disconnected(&folder).is_some() {
            state.settings.git_disconnected.retain(|x| x.workspace != folder);
            state.dirty.settings = true;
            state.dirty.touch();
        }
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
        GitOp::PullPush => "Pull & push",
        GitOp::FinishMerge(_) => "The merge",
        GitOp::Clone { .. } => "Open from Git",
        GitOp::Fetch { .. } => "Fetch",
        GitOp::Switch { .. } => "Switching branch",
        GitOp::NewBranch { .. } => "New branch",
        GitOp::Connect { .. } => "Connect",
    }
}

fn connect_dialog_for(folder: PathBuf, url: String) -> GitConnectDialog {
    let parent = folder.parent().map(Path::to_path_buf).unwrap_or_else(|| folder.clone());
    GitConnectDialog {
        repo_branch: funnel_infrastructure::paths::git_info(&folder).map(|(_, b)| b),
        folder_is_empty: folder_is_empty(&folder),
        url,
        branch: "main".into(),
        current_url: None,
        mode: ConnectMode::Connect,
        reconnect: None,
        remote: RemoteChoice::Url,
        repo: String::new(),
        repos: RepoList::default(),
        clone_from: None,
        clone_query: String::new(),
        clone_pick: None,
        clone_url: String::new(),
        clone_folder: parent.join("team-workspace"),
        clone_branch: String::new(),
        clone_branches: Default::default(),
        clone_branch_query: String::new(),
        clone_url_edited: None,
        unpushed: 0,
        folder,
    }
}

/// Nothing of the user's in the folder yet: no collections or tests, at
/// most the files Funnel creates on its own. The team's repository can go
/// there.
pub(super) fn folder_is_empty(folder: &Path) -> bool {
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
