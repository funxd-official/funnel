//! Git section (screens 21–24): the repository as last read, what is
//! selected, the commit message and the operation in flight.

use funnel_application::ports::{BranchInfo, CommitInfo, RepoState};
use funnel_application::services::git::{Change, GitSnapshot};
use funnel_domain::changes::ItemKey;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// How often the remote is checked for new commits.
pub const FETCH_EVERY: Duration = Duration::from_secs(5 * 60);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GitTab {
    #[default]
    Changes,
    Commits,
}

/// Long-running Git work; one at a time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitOp {
    Commit {
        push: bool,
        count: usize,
    },
    Push,
    Pull,
    /// `quiet`: the automatic fetch, which only reports in the sidebar.
    Fetch {
        quiet: bool,
    },
    /// Switch to a local branch, or check out `remote`'s branch.
    Switch {
        branch: String,
        remote: Option<String>,
    },
    NewBranch {
        branch: String,
    },
    Connect {
        folder: PathBuf,
    },
}

impl GitOp {
    pub fn busy_label(&self) -> String {
        match self {
            GitOp::Commit { push: true, .. } => "Committing and pushing…".into(),
            GitOp::Commit { .. } => "Committing…".into(),
            GitOp::Push => "Pushing…".into(),
            GitOp::Pull => "Pulling…".into(),
            GitOp::Fetch { .. } => "Checking the remote…".into(),
            GitOp::Switch { branch, .. } => format!("Switching to {branch}…"),
            GitOp::NewBranch { branch } => format!("Creating {branch}…"),
            GitOp::Connect { .. } => "Connecting to Git…".into(),
        }
    }
}

#[derive(Default)]
pub struct GitState {
    /// `git --version`; `None` when Git isn't installed.
    pub version: Option<String>,
    pub snapshot: Option<GitSnapshot>,
    /// The workspace was checked and isn't in a repository.
    pub not_a_repo: bool,
    /// Job id of the refresh in flight, and whether another was asked for meanwhile.
    pub refreshing: Option<u64>,
    pub refresh_again: bool,
    pub tab: GitTab,
    pub selected: Option<ItemKey>,
    /// Raw file view instead of Readable.
    pub raw: bool,
    /// `(file, commit, diff)` for the Raw file view.
    pub raw_diff: Option<(String, Option<String>, String)>,
    pub message: String,
    pub busy: Option<GitOp>,
    pub fetched_at: Option<Instant>,
    pub fetch_error: Option<String>,
    pub commits: Vec<CommitInfo>,
    /// Selected commit (hash) and what it changed.
    pub commit: Option<String>,
    pub commit_changes: Vec<Change>,
    /// Commit rows whose diff is unfolded.
    pub commit_open: Vec<ItemKey>,
    pub branches: Vec<BranchInfo>,
    pub branch_query: String,
    pub new_branch: Option<String>,
    pub identity_name: String,
    pub identity_email: String,
}

impl GitState {
    pub fn repo(&self) -> Option<&RepoState> {
        self.snapshot.as_ref().map(|s| &s.state)
    }

    pub fn changes(&self) -> &[Change] {
        self.snapshot.as_ref().map_or(&[], |s| &s.changes)
    }

    pub fn selected_change(&self) -> Option<&Change> {
        let key = self.selected.as_ref()?;
        self.changes().iter().find(|c| &c.item.key == key)
    }

    pub fn selected_commit(&self) -> Option<&CommitInfo> {
        let hash = self.commit.as_deref()?;
        self.commits.iter().find(|c| c.hash == hash)
    }

    /// `main`, or the short commit when HEAD is detached.
    pub fn branch_label(&self) -> Option<String> {
        let repo = self.repo()?;
        Some(match (&repo.branch, &repo.head) {
            (Some(b), _) => b.clone(),
            (None, Some(h)) => h.short.clone(),
            (None, None) => "no branch".into(),
        })
    }
}
