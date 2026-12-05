use super::TabId;
use funnel_application::import::ImportSource;
use funnel_domain::testing::SuiteId;
use funnel_domain::{CollectionId, EnvironmentId, FolderId, RequestId};
use std::path::PathBuf;

pub enum Dialog {
    Import(ImportDialog),
    Delete(DeleteDialog),
    /// A test or load test on a protected environment: what it does there,
    /// and the action that runs it.
    ConfirmRun {
        name: String,
        env: String,
        what: String,
        run: crate::actions::Action,
    },
    ConfirmProduction {
        tab: TabId,
        method: String,
        env: String,
        /// Send without scripts asks too, and keeps them off once confirmed.
        scripts: bool,
    },
    Palette(PaletteState),
    Rename(RenameDialog),
    Shortcuts,
    /// Support Funnel: the QRIS code.
    Donate,
    SwitchWorkspace(SwitchWorkspaceDialog),
    GitConnect(GitConnectDialog),
    /// Sign in to GitHub, GitLab or Bitbucket (21.1–21.4).
    SignIn(SignInDialog),
    /// Sign out (21.6) or remove (21.8) an account, by key.
    AccountConfirm {
        key: String,
        remove: bool,
    },
    /// Discard one change (22.4).
    GitDiscard(funnel_domain::changes::ItemKey),
    /// Push needs a sign-in (22.2).
    PushSignIn,
    GitNewBranch(NewBranchDialog),
    /// Switching branch with uncommitted changes (25).
    GitSwitch(SwitchDialog),
    /// Fill in environment values after opening from Git (21.11).
    FillEnv(FillEnvDialog),
    /// Switching repository with uncommitted changes: Commit · Stash · Cancel.
    SwitchRepo(PathBuf),
    /// Disconnect the workspace from its remote.
    Disconnect,
    /// Export one environment to a file.
    ExportEnv(ExportEnvDialog),
    /// A file's values are locked with a password: ask for it.
    Unlock(UnlockDialog),
    /// Right-click › Capture to variable… on a line of a JSON response.
    SaveVariable(SaveVariableDialog),
    /// + New environment (B2).
    NewEnvironment(NewEnvironmentDialog),
}

/// The New environment dialog: name, colour, protection and "use right away".
pub struct NewEnvironmentDialog {
    pub name: String,
    pub color: String,
    pub protected: bool,
    pub use_now: bool,
    pub error: Option<String>,
}

/// Save one value of a response into a variable of the active environment.
pub struct SaveVariableDialog {
    pub tab: TabId,
    /// Body path of the value, e.g. `data.access_token`.
    pub path: String,
    pub name: String,
    /// Also add a Capture rule, so every later send updates it.
    pub every_send: bool,
}

/// Export an environment: format, secrets, an optional password.
pub struct ExportEnvDialog {
    pub env: EnvironmentId,
    pub format: funnel_domain::environment::ExportFormat,
    pub with_secrets: bool,
    pub protect: bool,
    pub password: String,
    pub repeat: String,
    /// Where to write without asking (scripted runs).
    pub path: Option<PathBuf>,
}

impl ExportEnvDialog {
    pub const MIN_PASSWORD: usize = 8;

    pub fn new(env: EnvironmentId) -> Self {
        Self {
            env,
            format: Default::default(),
            with_secrets: true,
            protect: false,
            password: String::new(),
            repeat: String::new(),
            path: None,
        }
    }

    /// A password locks `.env` files only (JSON is for other tools).
    pub fn locks(&self) -> bool {
        self.protect && self.format == funnel_domain::environment::ExportFormat::DotEnv
    }

    /// Why Export is off, if it is.
    pub fn problem(&self) -> Option<&'static str> {
        if !self.locks() {
            return None;
        }
        if self.password.chars().count() < Self::MIN_PASSWORD {
            Some("Use at least 8 characters.")
        } else if self.password != self.repeat {
            Some("Passwords don’t match.")
        } else {
            None
        }
    }
}

/// What a password unlocks.
pub enum UnlockTarget {
    /// Env › Import .env file… into this environment.
    Env(EnvironmentId),
    /// Import…: the dialog waits here and continues once unlocked.
    Import(Box<ImportDialog>),
}

pub struct UnlockDialog {
    pub target: UnlockTarget,
    /// The file's name, for the title.
    pub file: String,
    /// The locked `.env` text (Env target).
    pub text: String,
    pub password: String,
    pub error: Option<String>,
}

/// What happens after signing in.
#[derive(Default)]
pub enum AfterSignIn {
    #[default]
    Nothing,
    /// Back to Connect repository (or its clone tab).
    Connect(Box<GitConnectDialog>),
    /// Push the queued commits (22.2).
    Push,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SignInStage {
    Choose,
    /// Waiting for approval in the browser (21.2).
    Waiting {
        code: funnel_application::ports::DeviceCode,
        until: std::time::Instant,
    },
    Checking,
    Done(funnel_domain::accounts::Account),
    /// `(label, sentence)`: `EXPIRED`, `The code … expired …`.
    Failed(String, String),
}

/// The live check of a self-hosted server URL (21.1b).
#[derive(Clone, Debug, Default, PartialEq)]
pub enum ServerStatus {
    #[default]
    Unknown,
    Checking,
    /// `Bitbucket Data Center 8.19`
    Ok(String),
    Failed(String),
}

pub struct SignInDialog {
    pub provider: funnel_domain::accounts::Provider,
    pub self_hosted: bool,
    /// Self-hosted server URL.
    pub server: String,
    pub method: funnel_domain::accounts::SignInMethod,
    pub token: String,
    pub stage: SignInStage,
    pub then: AfterSignIn,
    pub server_status: ServerStatus,
    /// The server URL was edited at; checked once typing pauses.
    pub server_edited: Option<std::time::Instant>,
    /// Providers whose cloud server has browser sign-in set up.
    pub browser: Vec<funnel_domain::accounts::Provider>,
    pub job: u64,
}

impl SignInDialog {
    /// "Sign in with browser" works for the chosen provider and server.
    pub fn browser_ok(&self) -> bool {
        !self.self_hosted && self.browser.contains(&self.provider)
    }

    /// `https://gitlab.com` or the self-hosted URL.
    pub fn server_url(&self) -> String {
        if self.self_hosted && !self.server.trim().is_empty() {
            funnel_domain::accounts::server_url(&self.server)
        } else {
            format!("https://{}", self.provider.cloud_host())
        }
    }
}

pub struct NewBranchDialog {
    pub name: String,
    /// `(label, rev)` start points; the first is the current branch.
    pub starts: Vec<(String, String)>,
    pub start: usize,
    /// Leave the uncommitted changes on the current branch.
    pub leave: bool,
    pub publish: bool,
}

pub struct SwitchDialog {
    pub branch: String,
    pub remote: Option<String>,
    pub mode: funnel_application::services::git::SwitchMode,
    /// Uncommitted files that also changed on the target.
    pub conflicts: Vec<String>,
}

pub struct FillEnvDialog {
    /// `acme/shop-backend-api`
    pub repo: String,
    pub env: Option<EnvironmentId>,
    /// Typed values per `(environment, variable)`.
    pub values: std::collections::HashMap<(EnvironmentId, String), String>,
    /// Secret rows shown in plain text.
    pub shown: std::collections::HashSet<String>,
    /// Requests using each variable, counted when the dialog opens.
    pub users: std::collections::HashMap<String, usize>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ConnectMode {
    #[default]
    Connect,
    Clone,
}

/// The remote card picked in Connect (21): a provider, or SSH / any URL.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoteChoice {
    Provider(funnel_domain::accounts::Provider),
    Url,
}

/// The Branch dropdown of Open from Git.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum BranchList {
    /// No repository chosen yet.
    #[default]
    Idle,
    Loading {
        url: String,
    },
    Loaded {
        url: String,
        branches: Vec<String>,
        default: Option<String>,
    },
    /// Couldn't list them (offline, signed out…): the field takes a typed name.
    Failed {
        url: String,
        error: String,
    },
}

impl BranchList {
    pub fn url(&self) -> Option<&str> {
        match self {
            BranchList::Idle => None,
            BranchList::Loading { url } | BranchList::Loaded { url, .. } | BranchList::Failed { url, .. } => Some(url),
        }
    }
}

/// Any `scheme://host/path` (a self-hosted `https://git.local/shop.git` has
/// no owner) or `git@host:owner/repo`.
pub fn looks_like_remote(url: &str) -> bool {
    funnel_domain::accounts::RemoteRepo::parse(url).is_some()
        || url.split_once("://").is_some_and(|(scheme, rest)| {
            !scheme.is_empty()
                && rest
                    .split_once('/')
                    .is_some_and(|(host, path)| !host.is_empty() && !path.is_empty())
        })
}

/// Branches matching what was typed in the dropdown's filter.
pub fn filter_branches<'a>(branches: &'a [String], query: &str) -> Vec<&'a String> {
    let q = query.trim().to_lowercase();
    branches
        .iter()
        .filter(|b| q.is_empty() || b.to_lowercase().contains(&q))
        .collect()
}

/// Repositories of an account, loaded in the background.
#[derive(Default)]
pub struct RepoList {
    /// Account key they belong to.
    pub key: String,
    pub loading: bool,
    pub items: Vec<funnel_application::ports::HostRepo>,
    pub error: Option<String>,
}

/// Confirm moving to another workspace folder.
pub struct SwitchWorkspaceDialog {
    pub path: PathBuf,
    /// Copy the current collections and tests into the new folder.
    pub copy: bool,
    /// How many collections / tests the new folder already has.
    pub existing: (usize, usize),
    /// How many the current workspace has (what `copy` would bring).
    pub current: (usize, usize),
    pub git_branch: Option<String>,
}

/// Connect a Git repository (screen 21).
pub struct GitConnectDialog {
    pub folder: PathBuf,
    /// Branch of the repository the folder is already in.
    pub repo_branch: Option<String>,
    pub folder_is_empty: bool,
    pub url: String,
    /// Branch for a new repository.
    pub branch: String,
    /// The remote the repository already has.
    pub current_url: Option<String>,
    pub mode: ConnectMode,
    /// The folder was disconnected from this remote: offer to reconnect.
    pub reconnect: Option<String>,
    pub remote: RemoteChoice,
    /// `acme/shop-backend-api` (or a URL) for the chosen provider.
    pub repo: String,
    pub repos: RepoList,
    /// Clone tab: provider (`None`: paste a URL).
    pub clone_from: Option<funnel_domain::accounts::Provider>,
    pub clone_query: String,
    /// Chosen repository: `(path, clone URL, default branch)`.
    pub clone_pick: Option<(String, String, String)>,
    pub clone_url: String,
    pub clone_folder: PathBuf,
    pub clone_branch: String,
    /// Branches of the repository to open, for the Branch dropdown.
    pub clone_branches: BranchList,
    /// Filter typed in the Branch dropdown (long lists).
    pub clone_branch_query: String,
    /// When the pasted URL last changed: branches are listed once it rests.
    pub clone_url_edited: Option<std::time::Instant>,
    /// Commits only on this computer (a new remote won't have them).
    pub unpushed: usize,
}

impl GitConnectDialog {
    /// The repository Open from Git would download: the chosen one, or a
    /// pasted URL that looks like a remote.
    pub fn clone_source(&self) -> Option<String> {
        match (&self.clone_from, &self.clone_pick) {
            (Some(_), Some((_, url, _))) => Some(url.clone()),
            (Some(_), None) => None,
            (None, _) => {
                let url = self.clone_url.trim();
                let remote = looks_like_remote(url);
                (remote || (!url.is_empty() && std::path::Path::new(url).is_dir())).then(|| url.to_string())
            }
        }
    }

    /// The URL Connect sets as the remote: the pasted one, or the chosen
    /// provider's `owner/repository` over HTTPS.
    pub fn remote_url(&self, accounts: &[funnel_domain::accounts::Account]) -> String {
        match self.remote {
            RemoteChoice::Url => self.url.trim().to_string(),
            RemoteChoice::Provider(p) => {
                let repo = self.repo.trim();
                if repo.is_empty() {
                    String::new()
                } else if repo.contains("://") || repo.contains('@') {
                    repo.to_string()
                } else {
                    match accounts.iter().find(|a| a.provider == p && a.active()) {
                        // Data Center: https://host/scm/PROJ/repo.git
                        Some(a) => a.clone_url(repo),
                        None => funnel_domain::accounts::https_clone_url(&format!("https://{}", p.cloud_host()), repo),
                    }
                }
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImportTarget {
    Existing(CollectionId),
    New,
}

pub struct ImportDialog {
    pub files: Vec<PathBuf>,
    pub sources: Vec<ImportSource>,
    pub paste: String,
    pub pasted: Option<ImportSource>,
    pub target: ImportTarget,
    pub new_name: String,
    /// "From a running server" (gRPC reflection).
    pub server: ServerImport,
}

impl ImportDialog {
    /// Drop the Nth source the dialog shows (files, then the pasted text,
    /// then servers). A file source takes its files along, so reading the
    /// files again (a proto folder chosen) doesn't bring it back.
    pub fn remove_source(&mut self, mut i: usize) {
        if i < self.sources.len() {
            let gone = source_files(&self.files, i);
            self.files.retain(|f| !gone.contains(f));
            self.sources.remove(i);
            return;
        }
        i -= self.sources.len();
        if self.pasted.is_some() {
            if i == 0 {
                self.pasted = None;
                self.paste.clear();
                return;
            }
            i -= 1;
        }
        if i < self.server.sources.len() {
            self.server.sources.remove(i);
        }
    }
}

fn is_proto(f: &std::path::Path) -> bool {
    f.extension().is_some_and(|e| e == "proto")
}

/// The files behind file source `i`, in the order detection makes them:
/// all .proto files as one source first (when there are any), then one
/// source per other file.
fn source_files(files: &[PathBuf], i: usize) -> Vec<PathBuf> {
    let protos: Vec<PathBuf> = files.iter().filter(|f| is_proto(f)).cloned().collect();
    let first_other = usize::from(!protos.is_empty());
    if i < first_other {
        return protos;
    }
    files
        .iter()
        .filter(|f| !is_proto(f))
        .nth(i - first_other)
        .cloned()
        .into_iter()
        .collect()
}

#[derive(Default)]
pub struct ServerImport {
    pub address: String,
    pub tls: bool,
    pub loading: bool,
    /// The Load services being waited for: an older answer is dropped.
    pub job: u64,
    /// Sources found on servers so far, one per address.
    pub sources: Vec<ImportSource>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeleteTarget {
    Request {
        collection: CollectionId,
        id: RequestId,
    },
    Folder {
        collection: CollectionId,
        id: FolderId,
    },
    Collection(CollectionId),
    Environment(EnvironmentId),
    Variable(String),
    TestSuite(SuiteId),
    LoadTest(funnel_domain::loadtest::LoadTestId),
    /// One report under Recent runs.
    Report(crate::actions::ReportRun),
    /// Every report under Recent runs.
    AllReports,
}

pub struct DeleteDialog {
    pub target: DeleteTarget,
    pub title: String,
    pub body: String,
    pub impact: Vec<String>,
    pub not_affected: String,
    /// Deleting a test that has reports: also delete them (ticked by hand).
    pub also_reports: Option<bool>,
    pub confirm: String,
}

#[derive(Default)]
pub struct PaletteState {
    pub query: String,
    pub selected: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RenameTarget {
    Request { collection: CollectionId, id: RequestId },
    Folder { collection: CollectionId, id: FolderId },
    Collection(CollectionId),
    Environment(EnvironmentId),
    TestSuite(SuiteId),
    LoadTest(funnel_domain::loadtest::LoadTestId),
    Example { request: RequestId, id: String },
}

pub struct RenameDialog {
    pub target: RenameTarget,
    pub name: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_removed_file_source_takes_its_files_along() {
        let files: Vec<PathBuf> = ["a.proto", "env.json", "b.proto", "curl.txt"]
            .iter()
            .map(PathBuf::from)
            .collect();
        let p = |n: &[&str]| n.iter().map(PathBuf::from).collect::<Vec<_>>();
        assert_eq!(
            source_files(&files, 0),
            p(&["a.proto", "b.proto"]),
            "all protos are one source"
        );
        assert_eq!(source_files(&files, 1), p(&["env.json"]));
        assert_eq!(source_files(&files, 2), p(&["curl.txt"]));
        assert_eq!(source_files(&files, 3), p(&[]), "past the end: nothing");
        let no_protos = p(&["env.json", "curl.txt"]);
        assert_eq!(source_files(&no_protos, 0), p(&["env.json"]));
    }

    #[test]
    fn addresses_that_can_list_branches() {
        for (url, ok) in [
            ("https://github.com/acme/api.git", true),
            ("http://127.0.0.1:8080/shop.git", true),
            ("git@github.com:acme/api.git", true),
            ("https://", false),
            ("not a url", false),
            ("", false),
        ] {
            assert_eq!(looks_like_remote(url), ok, "{url}");
        }
    }

    #[test]
    fn the_branch_filter_matches_any_part_ignoring_case() {
        let branches: Vec<String> = ["main", "stagging", "feature/Login", "release/1.3"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(filter_branches(&branches, "").len(), 4);
        assert_eq!(filter_branches(&branches, "login"), [&branches[2]]);
        assert_eq!(filter_branches(&branches, " 1.3 "), [&branches[3]]);
        assert!(filter_branches(&branches, "nope").is_empty());
    }
}
