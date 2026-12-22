//! Git section (screens 21–24): the repository as last read, what is
//! selected, the commit message and the operation in flight.

use funnel_application::ports::{BranchInfo, CommitInfo, RepoState};
use funnel_application::services::git::{Change, GitSnapshot, SwitchMode};
use funnel_domain::accounts::{Account, AccountStatus, Provider, RemoteRepo};
use funnel_domain::changes::ItemKey;
use funnel_domain::merge::MergeFile;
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
    /// Pull, then push (after a rejected push, 22.1).
    PullPush,
    /// Write the chosen versions and commit the merge.
    FinishMerge(Vec<funnel_domain::merge::MergeFile>),
    /// `quiet`: the automatic fetch, which only reports in the sidebar.
    Fetch {
        quiet: bool,
    },
    /// Switch to a local branch, or check out `remote`'s branch.
    Switch {
        branch: String,
        remote: Option<String>,
        mode: SwitchMode,
    },
    NewBranch {
        branch: String,
        start: Option<String>,
        leave: bool,
        publish: bool,
    },
    Connect {
        folder: PathBuf,
    },
    /// Open a collection from Git (21.10).
    Clone {
        url: String,
        folder: PathBuf,
        branch: Option<String>,
        repo: String,
    },
}

impl GitOp {
    /// Changes (or reads into a commit) the files in the workspace, so
    /// nothing else may write them meanwhile.
    pub fn changes_files(&self) -> bool {
        !matches!(self, GitOp::Push | GitOp::Fetch { .. })
    }

    pub fn busy_label(&self) -> String {
        match self {
            GitOp::Commit { push: true, .. } => "Committing and pushing…".into(),
            GitOp::Commit { .. } => "Committing…".into(),
            GitOp::Push => "Pushing…".into(),
            GitOp::Pull => "Pulling…".into(),
            GitOp::PullPush => "Pulling, then pushing…".into(),
            GitOp::FinishMerge(_) => "Finishing the merge…".into(),
            GitOp::Fetch { .. } => "Checking the remote…".into(),
            GitOp::Switch { branch, .. } => format!("Switching to {branch}…"),
            GitOp::NewBranch { branch, .. } => format!("Creating {branch}…"),
            GitOp::Connect { .. } => "Connecting to Git…".into(),
            GitOp::Clone { repo, .. } => format!("Downloading {repo}…"),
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
    /// When `busy` started, for "· 12 s" next to it.
    pub busy_since: Option<std::time::Instant>,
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
    /// Settings › Accounts, as last read.
    pub accounts: Vec<Account>,
    /// The last push was rejected because the remote is ahead (22.1).
    pub push_rejected: bool,
    /// A push waits for the remote (offline) or a sign-in (22.2).
    pub push_queued: bool,
    /// What was asked for during the background check, and in which
    /// repository: it runs when the check ends.
    pub after_check: Option<(std::path::PathBuf, GitOp)>,
    /// A merge was waiting on disk when the workspace opened. Until Git's
    /// own answer arrives, files stay as they are: a reopened tab's edits
    /// would otherwise be saved over the conflicted file.
    pub merge_on_disk: bool,
    /// Push once the pull (or the merge it started) is done.
    pub push_after_pull: bool,
    /// What was just pushed, for "Everything is pushed" (22.3).
    pub last_push: Option<LastPush>,
    /// "Compare with now" for the selected commit (23).
    pub compare: Option<(String, Vec<Change>)>,
    /// Pull conflicts being resolved (26–28).
    pub merge: Option<MergeView>,
    /// The banner above a change was closed (not published / rejected).
    pub banner_closed: bool,
    /// Workspaces for Switch repository, newest first.
    pub recent: Vec<RecentRepo>,
    /// Switch to this workspace once the commit in flight is done (22.8).
    pub switch_after_commit: Option<PathBuf>,
    /// The rule-based message put in the commit box, while it's unedited.
    pub suggested: Option<String>,
}

/// Who push and pull go as (README: `auth: SignedIn{user} | SignedOut | Expired`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RepoAuth {
    /// An account in Funnel (`Some(user)`), or the computer's own sign-in
    /// (SSH key, saved password) when there's none (`None`).
    SignedIn(Option<String>),
    SignedOut,
    Expired,
}

/// A workspace in Switch repository (22.8).
#[derive(Clone, Debug, PartialEq)]
pub struct RecentRepo {
    pub path: PathBuf,
    /// Its `origin` URL, read from `.git/config`.
    pub remote: Option<String>,
}

impl RecentRepo {
    /// `("psw/1-0old", "Bitbucket · Shop Backend · this window")`.
    pub fn describe(&self, current: bool, accounts: &[Account]) -> (String, String) {
        let folder = self
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.path.display().to_string());
        let repo = self.remote.as_deref().and_then(RemoteRepo::parse);
        let provider = repo.as_ref().and_then(|r| {
            accounts
                .iter()
                .find(|a| a.host() == r.host)
                .map(|a| a.provider)
                .or_else(|| Provider::guess(&r.host))
        });
        let title = match (&repo, provider) {
            (Some(r), Some(p)) => r.display_path(p),
            (Some(r), None) => r.path.clone(),
            (None, _) => folder.clone(),
        };
        let kind = match (&repo, provider) {
            (_, Some(p)) => p.name().to_string(),
            (Some(r), None) => r.host.clone(),
            (None, _) if self.remote.is_some() => "Git".into(),
            (None, _) => "Not connected to Git".into(),
        };
        let place = if current {
            format!("{folder} · this window")
        } else {
            let full = self.path.display().to_string();
            let home = std::env::var("HOME")
                .or_else(|_| std::env::var("USERPROFILE"))
                .unwrap_or_default();
            match full.strip_prefix(&home) {
                Some(rest) if !home.is_empty() => format!("~{rest}"),
                _ => full,
            }
        };
        (title, format!("{kind} · {place}"))
    }
}

pub struct LastPush {
    pub commit: CommitInfo,
    /// Items the commit changed.
    pub items: usize,
}

/// Screens 26–28: the conflicted files and the choices made so far.
#[derive(Default)]
pub struct MergeView {
    pub files: Vec<MergeFile>,
    /// `(badge, name)` per file: `COL`, `Shop Backend`.
    pub labels: Vec<(String, String)>,
    pub selected: usize,
    /// Merge editor (28) instead of the readable view (26/27).
    pub editor: bool,
    /// Values typed in "Custom" / "Edit", per `(file, block)`.
    pub drafts: std::collections::HashMap<(usize, usize), String>,
    /// Blocks reopened with "Change".
    pub reopened: std::collections::HashSet<(usize, usize)>,
    pub banner_closed: bool,
}

impl MergeView {
    pub fn unresolved(&self) -> usize {
        self.files.iter().map(MergeFile::unresolved).sum()
    }

    pub fn total(&self) -> usize {
        self.files.iter().map(MergeFile::total).sum()
    }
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

    /// Where the remote lives (`github.com`, `acme/api`), when it's a web host.
    pub fn remote_repo(&self) -> Option<RemoteRepo> {
        RemoteRepo::parse(&self.repo()?.remote.as_ref()?.url)
    }

    /// GitHub / GitLab / Bitbucket for the remote: from a signed-in account
    /// on its host, or the host's name.
    pub fn provider(&self) -> Option<Provider> {
        let host = self.remote_repo()?.host;
        self.accounts
            .iter()
            .find(|a| a.host() == host)
            .map(|a| a.provider)
            .or_else(|| Provider::guess(&host))
    }

    /// The account the remote's host uses, a connected one first.
    pub fn remote_account(&self) -> Option<&Account> {
        let host = self.remote_repo()?.host;
        let on_host = |a: &&Account| a.host() == host;
        self.accounts
            .iter()
            .filter(on_host)
            .rev()
            .find(|a| a.status == AccountStatus::Connected)
            .or_else(|| self.accounts.iter().find(on_host))
    }

    /// Autosave waits: Git is changing the workspace, or a merge is open
    /// (the in-memory collections are the version from before the pull).
    pub fn files_locked(&self) -> bool {
        self.busy.as_ref().is_some_and(GitOp::changes_files)
            || self.merging()
            || (self.merge_on_disk && self.snapshot.is_none() && self.version.is_some())
    }

    /// Git is working on something other than the quiet background check.
    pub fn working(&self) -> bool {
        self.busy
            .as_ref()
            .is_some_and(|op| !matches!(op, GitOp::Fetch { quiet: true }))
    }

    /// How push and pull sign in to the remote.
    pub fn auth(&self) -> RepoAuth {
        let https = self.remote_repo().is_some_and(|r| r.is_https());
        match self.remote_account().filter(|_| https) {
            None => RepoAuth::SignedIn(None),
            Some(a) => match a.status {
                AccountStatus::Connected => RepoAuth::SignedIn(Some(a.user.clone())),
                AccountStatus::SignedOut => RepoAuth::SignedOut,
                AccountStatus::Expired => RepoAuth::Expired,
            },
        }
    }

    /// Pull, push and fetch can reach the remote now.
    pub fn can_sync(&self) -> bool {
        self.repo().is_some_and(|r| r.remote.is_some()) && matches!(self.auth(), RepoAuth::SignedIn(_))
    }

    /// The remote is checked every few minutes (paused while signed out).
    pub fn auto_fetch(&self) -> bool {
        self.can_sync()
    }

    pub fn merging(&self) -> bool {
        self.repo().is_some_and(|r| r.merging.is_some())
    }

    /// The branch is only on this computer and could be published.
    pub fn unpublished(&self) -> bool {
        self.repo()
            .is_some_and(|r| r.remote.is_some() && r.branch.is_some() && r.head.is_some() && !r.published)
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
