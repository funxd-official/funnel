//! Ports: the boundaries the application needs from the outside world.
//! Infrastructure implements them; the desktop crate wires them together.

use async_trait::async_trait;
use funnel_domain::testing::SuiteId;
use funnel_domain::{
    Collection, CollectionId, EnvironmentSet, EnvironmentTemplate, HistoryEntry, RequestError, Response, Settings,
    TestRun, TestSuite,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct StorageError(pub String);

pub type StorageResult<T> = Result<T, StorageError>;

// ---------------------------------------------------------------- progress

/// One step of an in-flight request (screen 38). Emitted once when the
/// phase starts (`done_ms: None`) and once when it ends.
#[derive(Clone, Debug, PartialEq)]
pub struct Phase {
    pub name: String,
    pub done_ms: Option<f64>,
}

pub type ProgressSink = Arc<dyn Fn(Phase) + Send + Sync>;

// ---------------------------------------------------------------- HTTP

#[derive(Clone, Debug, PartialEq)]
pub enum PreparedBody {
    None,
    Bytes(Vec<u8>),
    Form(Vec<(String, String)>),
    Multipart(Vec<PreparedPart>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum PreparedPart {
    Text { name: String, value: String },
    File { name: String, path: PathBuf },
}

/// An HTTP request with every variable resolved, ready for the wire.
#[derive(Clone, Debug, PartialEq)]
pub struct PreparedHttp {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: PreparedBody,
    pub timeout: Duration,
    pub follow_redirects: bool,
    pub verify_tls: bool,
}

#[async_trait]
pub trait HttpTransport: Send + Sync {
    async fn send(&self, request: PreparedHttp, progress: ProgressSink) -> Result<Response, RequestError>;
}

// ---------------------------------------------------------------- gRPC

#[derive(Clone, Debug, PartialEq)]
pub struct PreparedGrpc {
    pub address: String,
    pub tls: bool,
    pub proto_files: Vec<PathBuf>,
    pub service: String,
    pub method: String,
    pub message_json: String,
    pub metadata: Vec<(String, String)>,
    pub timeout: Duration,
    pub max_message_bytes: usize,
    /// What applies to this call: the request's own choice, else gRPC-Web
    /// for a server remembered to need it, else the default from Settings.
    pub transport: funnel_domain::request::GrpcTransportKind,
}

#[async_trait]
pub trait GrpcTransport: Send + Sync {
    async fn unary(&self, call: PreparedGrpc, progress: ProgressSink) -> Result<Response, RequestError>;

    /// Ask a running server for its services (gRPC server reflection).
    /// Returns an encoded `FileDescriptorSet`.
    async fn reflect(&self, address: &str, tls: bool, timeout: Duration) -> Result<Vec<u8>, RequestError>;
}

#[derive(Clone, Debug, PartialEq)]
pub struct MethodInfo {
    pub name: String,
    pub client_streaming: bool,
    pub server_streaming: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ServiceInfo {
    /// File the service is declared in, e.g. `orders.proto`.
    pub file: String,
    /// Fully qualified, e.g. `orders.v1.OrderService`.
    pub full_name: String,
    pub name: String,
    pub methods: Vec<MethodInfo>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProtoSchema {
    pub services: Vec<ServiceInfo>,
}

/// A JSON message that does not match the proto schema.
#[derive(Clone, Debug, PartialEq)]
pub struct SchemaIssue {
    pub line: usize,
    pub message: String,
    /// The whole message with this issue corrected, when Funnel knows how.
    pub fix: Option<String>,
}

/// Reads .proto files and answers schema questions about them.
pub trait ProtoRegistry: Send + Sync {
    fn load(&self, files: &[PathBuf]) -> Result<ProtoSchema, String>;
    fn validate(&self, files: &[PathBuf], service: &str, method: &str, json: &str) -> Result<(), SchemaIssue>;
    fn example_message(&self, files: &[PathBuf], service: &str, method: &str) -> Result<String, String>;
    /// The compiled schema (with every import) as one encoded
    /// `FileDescriptorSet`, so it works without the original .proto tree.
    fn descriptor_set(&self, files: &[PathBuf]) -> Result<Vec<u8>, String>;
    /// Extra folders where imported files are looked for (chosen by the user).
    fn set_search_folders(&self, _dirs: Vec<PathBuf>) {}
    /// Every `.proto` file `files` needs on disk, with its contents:
    /// themselves and what they import (not the compiler's own
    /// `google/protobuf/…`), so they can be copied as they are. Unknown: the
    /// caller keeps a descriptor set.
    fn source_files(&self, _files: &[PathBuf]) -> Result<Vec<(PathBuf, Vec<u8>)>, String> {
        Err("not supported".into())
    }
}

// ---------------------------------------------------------------- WebSocket

#[derive(Clone, Debug, PartialEq)]
pub enum WsEvent {
    Opened,
    Received {
        text: String,
        binary: bool,
        at: chrono::DateTime<chrono::Local>,
    },
    Pong {
        rtt_ms: f64,
    },
    Error(String),
    Closed {
        reason: String,
    },
}

pub type WsEventSink = Arc<dyn Fn(WsEvent) + Send + Sync>;

/// A live connection. Dropping it does not close it; call `close`.
pub trait WsConnection: Send + Sync {
    fn send_text(&self, text: String) -> Result<(), String>;
    fn close(&self);
}

#[async_trait]
pub trait WsTransport: Send + Sync {
    async fn connect(
        &self,
        url: String,
        headers: Vec<(String, String)>,
        events: WsEventSink,
    ) -> Result<Box<dyn WsConnection>, RequestError>;
}

// ---------------------------------------------------------------- storage

/// Collections as YAML files in the workspace folder (Git-friendly).
pub trait CollectionRepository: Send + Sync {
    fn load_all(&self) -> StorageResult<Vec<Collection>>;
    /// For opening the app: every collection that can be read, and what's
    /// wrong with the others, so one bad file doesn't hide the rest.
    fn load_readable(&self) -> StorageResult<(Vec<Collection>, Vec<String>)> {
        self.load_all().map(|c| (c, Vec::new()))
    }
    /// A collection read from a Git version of its file, with the paths a
    /// file on disk gets when it loads (and the same limits on them).
    fn restore_from_git(&self, collection: Collection) -> StorageResult<Collection> {
        Ok(collection)
    }
    fn save(&self, collection: &Collection) -> StorageResult<()>;
    fn delete(&self, id: CollectionId) -> StorageResult<()>;
    /// Copy a .proto (or a descriptor set) into the workspace so the collection stays portable.
    fn store_proto(&self, file_name: &str, contents: &[u8]) -> StorageResult<PathBuf>;
    /// The bytes of a file stored with `store_proto`, if it exists.
    fn stored_proto(&self, file_name: &str) -> Option<Vec<u8>>;
    /// Environment names shared with the team (no values), `None` if the
    /// workspace has no template yet.
    fn load_env_template(&self) -> StorageResult<Option<EnvironmentTemplate>>;
    /// Writes only when the content changed, so Git sees no noise.
    fn save_env_template(&self, template: &EnvironmentTemplate) -> StorageResult<()>;
    /// Copy another workspace's stored proto files into this one (existing files are kept).
    fn copy_protos_from(&self, other_root: &Path) -> StorageResult<()>;
    fn root(&self) -> &Path;
}

/// Runs a request's Before request or After response script.
pub trait ScriptRunner: Send + Sync {
    fn run(
        &self,
        phase: funnel_domain::script::Phase,
        input: &funnel_domain::script::ScriptInput,
    ) -> funnel_domain::script::ScriptOutput;
}

/// Test suites (YAML in the workspace, next to collections) and their runs.
pub trait TestRepository: Send + Sync {
    /// Every suite that can be read, and what's wrong with the others.
    fn load_suites(&self) -> StorageResult<(Vec<TestSuite>, Vec<String>)>;
    fn save_suite(&self, suite: &TestSuite) -> StorageResult<()>;
    fn delete_suite(&self, id: SuiteId) -> StorageResult<()>;
    /// Oldest first.
    fn load_runs(&self) -> StorageResult<Vec<TestRun>>;
    /// Keeps at most `keep` runs.
    fn append_run(&self, run: &TestRun, keep: usize) -> StorageResult<()>;
    /// Remove these runs (by id) from the log.
    fn delete_runs(&self, _ids: &[String]) -> StorageResult<()> {
        Ok(())
    }
}

/// Environment names and non-secret values. Secret values never land here.
pub trait EnvironmentRepository: Send + Sync {
    fn load(&self) -> StorageResult<EnvironmentSet>;
    fn save(&self, set: &EnvironmentSet) -> StorageResult<()>;
}

/// OS keychain (or equivalent) for secret variable values.
pub trait SecretStore: Send + Sync {
    fn get(&self, key: &str) -> Option<String>;
    fn set(&self, key: &str, value: &str) -> StorageResult<()>;
    fn delete(&self, key: &str);
    /// Why values couldn't be read since the last call (a locked keychain,
    /// access refused), once: `get` only says "not there".
    fn take_error(&self) -> Option<String> {
        None
    }
}

pub trait HistoryRepository: Send + Sync {
    fn load(&self) -> StorageResult<Vec<HistoryEntry>>;
    fn append(&self, entry: &HistoryEntry) -> StorageResult<()>;
    fn replace_all(&self, entries: &[HistoryEntry]) -> StorageResult<()>;
    /// Drop entries older than `cutoff`, and all but the newest `keep` (no
    /// more than History shows). Lines that can't be read (from another
    /// version) are kept, never thrown away with the old ones.
    fn prune(&self, cutoff: chrono::DateTime<chrono::Utc>, keep: usize) -> StorageResult<()> {
        let entries = self.load()?;
        let mut newest_first: Vec<HistoryEntry> = entries.iter().filter(|e| e.at >= cutoff).cloned().collect();
        newest_first.sort_by_key(|e| std::cmp::Reverse(e.at));
        newest_first.truncate(keep);
        if newest_first.len() != entries.len() {
            self.replace_all(&newest_first)?;
        }
        Ok(())
    }
}

pub trait SettingsRepository: Send + Sync {
    fn load(&self) -> StorageResult<Settings>;
    fn save(&self, settings: &Settings) -> StorageResult<()>;
}

// ---------------------------------------------------------------- Git

/// What Git said when something failed, in its own words (first lines).
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct GitError(pub String);

pub type GitResult<T> = Result<T, GitError>;

/// Fixed messages for the failures the app reacts to (push outcomes, 22.1–22.2).
pub const GIT_SIGN_IN_FAILED: &str = "Git couldn't sign in to the remote.";
pub const GIT_REJECTED: &str = "The remote has commits you don't have yet. Pull first, then push.";
pub const GIT_UNREACHABLE: &str = "Can't reach the remote. Check the internet connection and the repository URL.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitErrorKind {
    /// The token expired, or there's no sign-in for the server.
    SignIn,
    /// The remote is ahead (push rejected).
    Rejected,
    /// Offline, or the server is down.
    Unreachable,
    Other,
}

impl GitError {
    pub fn kind(&self) -> GitErrorKind {
        if self.0.starts_with(GIT_SIGN_IN_FAILED) {
            GitErrorKind::SignIn
        } else if self.0 == GIT_REJECTED {
            GitErrorKind::Rejected
        } else if self.0 == GIT_UNREACHABLE {
            GitErrorKind::Unreachable
        } else {
            GitErrorKind::Other
        }
    }
}

/// HTTPS sign-in for Git, from the accounts in Settings › Accounts.
pub trait GitCredentials: Send + Sync {
    /// The host has an account in Funnel that can't be used now (signed
    /// out, expired, or its token is gone): Git mustn't fall back to the
    /// computer's saved passwords, so push and pull ask to sign in.
    fn blocked(&self, _host: &str) -> bool {
        false
    }

    /// `(user, token)` for a host such as `github.com`, when signed in. An
    /// empty user means a bearer token (Bitbucket Data Center).
    fn for_host(&self, host: &str) -> Option<(String, String)>;
}

/// A pull that stopped on conflicts (screens 26–28).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MergeInfo {
    /// Conflicted files, relative to the repository root.
    pub files: Vec<String>,
    /// `origin/main`
    pub theirs: String,
    /// Who made the incoming commits.
    pub theirs_author: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PullOutcome {
    /// How many commits came in.
    Merged(usize),
    /// Stopped on conflicts; the merge is in progress.
    Conflicts(Vec<String>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct CommitInfo {
    pub hash: String,
    pub short: String,
    pub subject: String,
    pub author: String,
    pub when: chrono::DateTime<chrono::Utc>,
    /// On a remote already (false: only on this computer).
    pub pushed: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Remote {
    pub name: String,
    pub url: String,
}

/// Branch, last commit and how far it is from its remote.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RepoState {
    pub root: PathBuf,
    /// `None` when HEAD is detached; `head` then names the commit.
    pub branch: Option<String>,
    /// `None` before the first commit.
    pub head: Option<CommitInfo>,
    /// `origin/main`, when the branch tracks one.
    pub upstream: Option<String>,
    /// Commits to push. Without an upstream: commits on no remote yet.
    pub ahead: usize,
    /// Commits to pull (as of the last fetch).
    pub behind: usize,
    /// `origin` if there is one, else the first remote.
    pub remote: Option<Remote>,
    /// The branch exists on the remote (false: only on this computer).
    pub published: bool,
    /// Authors of the commits to pull, newest first.
    pub incoming_by: Vec<String>,
    /// A pull is waiting for conflicts to be resolved.
    pub merging: Option<MergeInfo>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileState {
    Added,
    Modified,
    Deleted,
}

/// A changed file, with `/` separators.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangedFile {
    /// Relative to the repository root (what Git commands take).
    pub path: String,
    /// Relative to the folder asked about (the workspace).
    pub local: String,
    pub state: FileState,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BranchInfo {
    /// `main`, or `rina/checkout-v2` for a remote branch (without `origin/`).
    pub name: String,
    /// The remote it lives on, for branches not on this computer yet.
    pub remote: Option<String>,
    pub current: bool,
    /// Local branches: commits not pushed yet. Remote ones: commits not in
    /// the current branch.
    pub commits: usize,
    pub when: Option<chrono::DateTime<chrono::Utc>>,
    pub author: String,
}

/// Which version of a file to read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Version<'a> {
    /// The file on disk now.
    WorkingTree,
    /// A commit, e.g. `HEAD` or `a91f3c2~1`.
    Commit(&'a str),
}

/// What a conflicted file becomes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Merged {
    Text(String),
    Deleted,
    /// One side's file as it is (it isn't text).
    Ours,
    Theirs,
}

/// Version control for the workspace. Push, pull and fetch use the Git
/// setup of this computer (SSH keys, credential manager); they never ask
/// for a password interactively.
pub trait GitPort: Send + Sync {
    /// `git version 2.45.0`, or `None` when Git isn't installed.
    fn version(&self) -> Option<String>;
    /// The repository a folder is in.
    fn discover(&self, dir: &Path) -> Option<PathBuf>;
    fn init(&self, dir: &Path, branch: &str) -> GitResult<()>;
    /// Get a repository into `dir` (which may hold Funnel's own files).
    /// `branch`: check out this one instead of the remote's default.
    fn clone_repo(&self, url: &str, dir: &Path, branch: Option<&str>) -> GitResult<()>;
    /// The branches of a repository that isn't downloaded yet, and which
    /// one it opens by default (for picking what to open).
    fn remote_branches(&self, url: &str) -> GitResult<RemoteBranches>;
    /// Add or update `origin`.
    fn set_remote(&self, root: &Path, url: &str) -> GitResult<()>;
    fn state(&self, root: &Path) -> GitResult<RepoState>;
    /// Uncommitted changes under `within` (new files included).
    fn working_changes(&self, root: &Path, within: &Path) -> GitResult<Vec<ChangedFile>>;
    /// Files a commit changed under `within`, compared with its parent.
    fn commit_changes(&self, root: &Path, rev: &str, within: &Path) -> GitResult<Vec<ChangedFile>>;
    /// Several files at one version; `None` where a file doesn't exist.
    fn read_files(&self, root: &Path, version: Version<'_>, paths: &[String]) -> GitResult<Vec<Option<Vec<u8>>>>;
    /// The unified diff of one file (`Raw file` view). `WorkingTree` compares with HEAD.
    fn raw_diff(&self, root: &Path, version: Version<'_>, path: &str) -> GitResult<String>;
    /// Commit everything under `within`, and nothing else.
    fn commit(&self, root: &Path, within: &Path, message: &str) -> GitResult<()>;
    /// Push the current branch; sets its upstream the first time.
    fn push(&self, root: &Path) -> GitResult<()>;
    /// Fetch and merge the upstream. On conflicts the merge stays open
    /// (see [`MergeInfo`]) until it is finished or aborted.
    fn pull(&self, root: &Path) -> GitResult<PullOutcome>;
    fn fetch(&self, root: &Path) -> GitResult<()>;
    fn log(&self, root: &Path, limit: usize) -> GitResult<Vec<CommitInfo>>;
    fn branches(&self, root: &Path) -> GitResult<Vec<BranchInfo>>;
    /// Switch to a local branch, or check out a remote one (`remote` set).
    fn switch(&self, root: &Path, branch: &str, remote: Option<&str>) -> GitResult<()>;
    /// Create a branch from `start` (default: the current commit) and switch
    /// to it. Uncommitted changes come along.
    fn create_branch(&self, root: &Path, name: &str, start: Option<&str>) -> GitResult<()>;
    /// `(name, email)` used for commits, when set.
    fn identity(&self, root: &Path) -> Option<(String, String)>;
    /// Set the commit identity for this repository.
    fn set_identity(&self, root: &Path, name: &str, email: &str) -> GitResult<()>;
    /// Put one file back as it is in HEAD (a new file is removed).
    fn discard(&self, root: &Path, path: &str) -> GitResult<()>;
    /// Put every uncommitted change under `within` back (new files removed).
    fn discard_all(&self, root: &Path, within: &Path) -> GitResult<()>;
    /// Set the uncommitted changes under `within` aside, under `message`.
    fn stash(&self, root: &Path, within: &Path, message: &str) -> GitResult<()>;
    /// Bring back the newest stash named `message`; false when there's none.
    fn unstash(&self, root: &Path, message: &str) -> GitResult<bool>;
    /// Other files of the item in `path`, left by a rename: the same folder
    /// and id in the name (`shop.3f9a1c2e.yaml`).
    fn same_item(&self, root: &Path, path: &str) -> Vec<String>;
    /// The files [`unstash`](Self::unstash) would bring back.
    fn stashed(&self, root: &Path, message: &str) -> Vec<String>;
    /// Files under `within` that differ between two revisions.
    fn changed_between(&self, root: &Path, a: &str, b: &str, within: &Path) -> GitResult<Vec<String>>;
    /// Files under `within` that differ between `rev` and the files on disk.
    fn changed_since(&self, root: &Path, rev: &str, within: &Path) -> GitResult<Vec<ChangedFile>>;
    /// Write files as they were at `rev` (removing those it didn't have),
    /// without committing.
    fn restore(&self, root: &Path, rev: &str, paths: &[String]) -> GitResult<()>;
    /// A conflicted file, ready to resolve.
    fn conflict(&self, root: &Path, path: &str) -> GitResult<funnel_domain::merge::MergeFile>;
    /// Write the resolved files and commit the merge.
    fn finish_merge(&self, root: &Path, files: &[(String, Merged)]) -> GitResult<()>;
    fn abort_merge(&self, root: &Path) -> GitResult<()>;
    /// Settings › Accounts › "Use SSH keys from your system".
    fn set_system_ssh(&self, _on: bool) {}
}

/// Reads the workspace file formats from text, e.g. a version from Git.
pub trait WorkspaceFormat: Send + Sync {
    fn parse_collection(&self, text: &str) -> StorageResult<Collection>;
    fn parse_suite(&self, text: &str) -> StorageResult<TestSuite>;
    fn parse_env_template(&self, text: &str) -> StorageResult<EnvironmentTemplate>;
}

// ---------------------------------------------------------------- accounts

/// The account list (Settings › Accounts). Tokens are kept elsewhere.
pub trait AccountRepository: Send + Sync {
    fn load(&self) -> StorageResult<Vec<funnel_domain::accounts::Account>>;
    fn save(&self, accounts: &[funnel_domain::accounts::Account]) -> StorageResult<()>;
}

#[derive(Clone, Debug, PartialEq)]
pub struct HostUser {
    pub login: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct HostRepo {
    /// `acme/shop-backend-api`
    pub path: String,
    pub clone_url: String,
    pub default_branch: String,
    pub updated: Option<chrono::DateTime<chrono::Utc>>,
    /// Has Funnel files (`collections/` or `environments.yaml`); `None` when not checked.
    pub funnel: Option<bool>,
}

/// Device authorization (screen 21.2).
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceCode {
    pub user_code: String,
    pub verification_uri: String,
    pub device_code: String,
    pub interval_secs: u64,
    pub expires_in_secs: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum DevicePoll {
    Pending,
    /// Wait longer between polls.
    SlowDown,
    Token(String),
}

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum HostError {
    #[error("The token was refused.")]
    Unauthorized,
    #[error("The code expired before it was approved.")]
    Expired,
    #[error("Access was denied on the sign-in page.")]
    Denied,
    #[error("Can't reach {0}.")]
    Unreachable(String),
    #[error("{0}")]
    Other(String),
}

/// GitHub, GitLab and Bitbucket web APIs: who a token belongs to, its
/// repositories, and the browser sign-in.
#[async_trait]
pub trait GitHostApi: Send + Sync {
    async fn user(
        &self,
        provider: funnel_domain::accounts::Provider,
        server: &str,
        token: &str,
    ) -> Result<HostUser, HostError>;
    async fn repos(
        &self,
        provider: funnel_domain::accounts::Provider,
        server: &str,
        token: &str,
    ) -> Result<Vec<HostRepo>, HostError>;
    /// What runs at a self-hosted address, e.g. `Bitbucket Data Center 8.19`
    /// (checked as the URL is typed, 21.1b).
    async fn server_info(&self, provider: funnel_domain::accounts::Provider, server: &str)
        -> Result<String, HostError>;
    /// Browser sign-in is set up for this provider and server (it needs an
    /// OAuth app's client id).
    fn browser_sign_in(&self, provider: funnel_domain::accounts::Provider, server: &str) -> bool;
    async fn start_device(
        &self,
        provider: funnel_domain::accounts::Provider,
        server: &str,
    ) -> Result<DeviceCode, HostError>;
    async fn poll_device(
        &self,
        provider: funnel_domain::accounts::Provider,
        server: &str,
        code: &DeviceCode,
    ) -> Result<DevicePoll, HostError>;
}

// ---------------------------------------------------------------- load tests

/// A request prepared once and sent many times over shared connections
/// (HTTP keep-alive, a pool of gRPC channels).
#[async_trait]
pub trait LoadTarget: Send + Sync {
    /// Send variant `variant` (one per data-file row, round-robin).
    async fn hit(&self, variant: usize) -> funnel_domain::loadtest::CallResult;
    /// `(status, body)` of the first success and the first failure so far.
    fn samples(&self) -> Vec<(String, String)> {
        Vec::new()
    }
}

/// Builds [`LoadTarget`]s. Connecting happens here, so a wrong address fails
/// before the run starts.
#[async_trait]
pub trait LoadTransport: Send + Sync {
    async fn http(&self, variants: Vec<PreparedHttp>) -> Result<Arc<dyn LoadTarget>, RequestError>;
    async fn grpc(&self, variants: Vec<PreparedGrpc>, connections: usize) -> Result<Arc<dyn LoadTarget>, RequestError>;
}

/// Load tests (YAML in the workspace) and their reports (local).
pub trait LoadRepository: Send + Sync {
    /// Every load test that can be read, and what's wrong with the others.
    fn load_tests(&self) -> StorageResult<(Vec<funnel_domain::loadtest::LoadTest>, Vec<String>)>;
    fn save_test(&self, test: &funnel_domain::loadtest::LoadTest) -> StorageResult<()>;
    fn delete_test(&self, id: funnel_domain::loadtest::LoadTestId) -> StorageResult<()>;
    /// Oldest first.
    fn load_runs(&self) -> StorageResult<Vec<funnel_domain::loadtest::LoadRun>>;
    /// Keeps at most `keep` runs.
    fn append_run(&self, run: &funnel_domain::loadtest::LoadRun, keep: usize) -> StorageResult<()>;
    /// A data file, by a path relative to the workspace (or absolute).
    fn read_data_file(&self, path: &str) -> StorageResult<String>;
    /// Every call of a run as CSV, for the report export (kept as long as
    /// the run is).
    fn save_calls(&self, _run: funnel_domain::loadtest::LoadRunId, _csv: &str) -> StorageResult<()> {
        Ok(())
    }
    fn load_calls(&self, _run: funnel_domain::loadtest::LoadRunId) -> StorageResult<Option<String>> {
        Ok(None)
    }
    /// Remove these reports (by id) and their call logs.
    fn delete_runs(&self, _ids: &[String]) -> StorageResult<()> {
        Ok(())
    }
}

/// Branches on a remote, by name, and the one it opens by default.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RemoteBranches {
    /// Sorted, the default first.
    pub branches: Vec<String>,
    pub default: Option<String>,
}

impl RemoteBranches {
    /// Read `git ls-remote --symref <url> HEAD refs/heads/*`.
    pub fn parse(out: &str) -> Self {
        let mut head = None;
        let mut branches = Vec::new();
        for line in out.lines() {
            if let Some(rest) = line.strip_prefix("ref: ") {
                // `ref: refs/heads/main<TAB>HEAD`
                if let Some((target, "HEAD")) = rest.split_once('\t') {
                    head = target.strip_prefix("refs/heads/").map(str::to_string);
                }
            } else if let Some((_, name)) = line.split_once('\t') {
                if let Some(b) = name.strip_prefix("refs/heads/") {
                    branches.push(b.to_string());
                }
            }
        }
        branches.sort();
        branches.dedup();
        // HEAD can name a branch nobody pushed (an old bare repo says
        // `master`): then main, master or the first one.
        let default = head
            .filter(|h| branches.contains(h))
            .or_else(|| {
                ["main", "master"]
                    .iter()
                    .find(|b| branches.iter().any(|x| x == *b))
                    .map(|b| b.to_string())
            })
            .or_else(|| branches.first().cloned());
        if let Some(d) = &default {
            branches.retain(|b| b != d);
            branches.insert(0, d.clone());
        }
        Self { branches, default }
    }
}

#[cfg(test)]
mod remote_branch_tests {
    use super::RemoteBranches;

    #[test]
    fn the_default_comes_first() {
        let out = "ref: refs/heads/main\tHEAD\nabc\tHEAD\nabc\trefs/heads/main\ndef\trefs/heads/stagging\n111\trefs/heads/feature/login\n";
        let b = RemoteBranches::parse(out);
        assert_eq!(b.default.as_deref(), Some("main"));
        assert_eq!(b.branches, ["main", "feature/login", "stagging"]);
    }

    #[test]
    fn a_head_nobody_pushed_falls_back() {
        let out = "ref: refs/heads/master\tHEAD\nabc\trefs/heads/develop\ndef\trefs/heads/main\n";
        assert_eq!(RemoteBranches::parse(out).default.as_deref(), Some("main"));
        let only = RemoteBranches::parse("abc\trefs/heads/develop\n");
        assert_eq!(only.default.as_deref(), Some("develop"));
        let empty = RemoteBranches::parse("");
        assert!(empty.branches.is_empty() && empty.default.is_none());
    }
}

/// Why checking for an update didn't give a manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateCheckError {
    /// No connection: silent, tried again later.
    Offline,
    /// The manifest's signature didn't match this build's key.
    BadSignature,
    /// Anything else (a server error, an unreadable file).
    Other(String),
}

/// Why a download stopped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateDownloadError {
    /// Paused by the user; resumes from `done`.
    Stopped { done: u64 },
    /// The connection dropped at `done`; Try again resumes.
    Network { done: u64 },
    /// Size or checksum didn't match: the file was removed.
    Damaged,
}

/// A downloaded, checked and unpacked update, waiting for a restart.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StagedUpdate {
    pub version: String,
    /// The new `Funnel.app` (macOS) or executable.
    pub payload: PathBuf,
    #[serde(default)]
    pub notes: String,
}

/// Where updates come from and how they are installed (37.x).
#[async_trait]
pub trait Updates: Send + Sync {
    /// Shown only in Copy version info.
    fn endpoint_host(&self) -> String;
    /// Fetch both channels' manifests (signatures checked): what `channel`
    /// offers, and the newest version on each.
    async fn check(
        &self,
        channel: funnel_domain::update::Channel,
    ) -> Result<funnel_domain::update::Checked, UpdateCheckError>;
    /// Bytes of `manifest`'s installer already on disk (to resume).
    fn downloaded(&self, manifest: &funnel_domain::update::Manifest) -> u64;
    /// Download (resuming), check, then unpack it for the next restart.
    async fn download(
        &self,
        manifest: &funnel_domain::update::Manifest,
        progress: Arc<dyn Fn(u64, u64) + Send + Sync>,
        stop: Arc<std::sync::atomic::AtomicBool>,
    ) -> Result<StagedUpdate, UpdateDownloadError>;
    /// The update waiting for a restart, if any.
    fn staged(&self) -> Option<StagedUpdate>;
    /// Remove downloads and staged files.
    fn discard(&self);
    /// Why Funnel can't replace itself where it runs, in words for the user.
    fn install_blocked(&self) -> Option<String> {
        None
    }
    /// Start the helper that swaps in `staged` once this process exits,
    /// then opens Funnel again. The caller quits right after.
    fn install_on_exit(&self, staged: &StagedUpdate) -> Result<(), String>;
}

/// Unlocks one `ENC[…]` token: `None` for a wrong password or a changed token.
pub type Unlock = Box<dyn FnMut(&str) -> Option<String>>;

/// Locks and unlocks exported environment values with a password
/// (`ENC[v1:…]` tokens). The password is never stored.
pub trait Sealer: Send + Sync {
    /// Locks values with `password`; the key is made once per call.
    fn lock_with(&self, password: &str) -> Box<dyn Fn(&str) -> String>;
    /// Unlocks `ENC[…]` tokens with `password`: `None` for a wrong password
    /// or a changed token.
    fn unlock_with(&self, password: &str) -> Unlock;
}

/// Turns a test report into a PDF (screen 20.3).
pub trait ReportPdf: Send + Sync {
    /// The file and how many pages it has.
    fn pdf(&self, report: &funnel_domain::report::Report) -> Result<(Vec<u8>, usize), String>;
}
