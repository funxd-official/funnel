use super::TabId;
use funnel_application::import::ImportSource;
use funnel_domain::testing::SuiteId;
use funnel_domain::{CollectionId, EnvironmentId, FolderId, RequestId};
use std::path::PathBuf;

pub enum Dialog {
    Import(ImportDialog),
    Delete(DeleteDialog),
    ConfirmProduction {
        tab: TabId,
        method: String,
        env: String,
    },
    Palette(PaletteState),
    Rename(RenameDialog),
    Shortcuts,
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
    /// Commits only on this computer (a new remote won't have them).
    pub unpushed: usize,
}

impl GitConnectDialog {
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

#[derive(Default)]
pub struct ServerImport {
    pub address: String,
    pub tls: bool,
    pub loading: bool,
    /// Sources found on servers so far, one per address.
    pub sources: Vec<ImportSource>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeleteTarget {
    Request { collection: CollectionId, id: RequestId },
    Folder { collection: CollectionId, id: FolderId },
    Collection(CollectionId),
    Environment(EnvironmentId),
    Variable(String),
    TestSuite(SuiteId),
    LoadTest(funnel_domain::loadtest::LoadTestId),
}

pub struct DeleteDialog {
    pub target: DeleteTarget,
    pub title: String,
    pub body: String,
    pub impact: Vec<String>,
    pub not_affected: String,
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
}

pub struct RenameDialog {
    pub target: RenameTarget,
    pub name: String,
}
