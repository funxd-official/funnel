//! Intents emitted by views. The controller turns them into use-case calls,
//! so views stay free of IO and async work.

use crate::state::{DeleteTarget, GitTab, RenameTarget, Section, SettingsPage, TabId};
use funnel_domain::changes::ItemKey;
use funnel_domain::loadtest::{LoadRunId, LoadTestId};
use funnel_domain::testing::{RunId, SuiteId};
use funnel_domain::{CollectionId, EnvironmentId, FolderId, HistoryId, NodeKey, RequestId};
use std::path::PathBuf;

/// A finished run a report is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReportRun {
    Load(LoadRunId),
    Test(RunId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReportFormat {
    Pdf,
    /// One page for any browser, offline.
    Html,
    Json,
    Csv,
    /// Plain text for chat, to the clipboard.
    Summary,
    /// A load test as `ghz` / `oha` print it, to the clipboard.
    Terminal,
}

impl ReportFormat {
    pub fn extension(self) -> &'static str {
        match self {
            ReportFormat::Pdf => "pdf",
            ReportFormat::Html => "html",
            ReportFormat::Json => "json",
            ReportFormat::Csv => "csv",
            ReportFormat::Summary | ReportFormat::Terminal => "txt",
        }
    }
}

#[derive(Clone, Debug)]
pub enum Action {
    // Navigation
    Section(Section),
    OpenSettings(SettingsPage),
    /// Anything in Tools.
    Tool(crate::state::ToolAction),
    /// The request/response divider was dragged (`None` = back to default).
    SetPaneSplit(Option<f32>),
    /// The response under the request (true) or next to it.
    SetResponseBelow(bool),
    /// Read a gRPC schema from its server again (↻, a folder's menu, a schema error).
    ReloadSchema(crate::controller::ReloadFrom),
    /// Response panel › Save Response › Save as example.
    SaveResponseAsExample(TabId),
    /// An "e.g." row in the tree.
    OpenExample {
        collection: CollectionId,
        request: RequestId,
        id: String,
    },
    DeleteExample {
        request: RequestId,
        id: String,
    },
    /// Undo of a delete (8 s toast).
    RestoreExample(RequestId, Box<funnel_save_response::model::Example>),
    /// ⇧⌘T: open the tabs closed last.
    ReopenClosedTab,
    /// The sidebar was dragged to this width (`None` = back to the default).
    SetSidebarWidth(Option<f32>),
    /// Open or close the Terminal under a load test.
    ShowTerminal(bool),
    /// The Terminal was dragged to this height (`None` = back to the default).
    SetTerminalHeight(Option<f32>),
    /// The Terminal's text was zoomed to this size.
    SetTerminalFont(f32),
    OpenRequest {
        collection: CollectionId,
        request: RequestId,
        preview: bool,
    },
    ActivateTab(usize),
    /// Drag a tab left or right: from index, to index (in the list without it).
    MoveTab {
        from: usize,
        to: usize,
    },
    CloseTab(usize),
    CloseOtherTabs(usize),
    CloseSavedTabs,
    CloseAllTabs,

    // Create
    NewHttp,
    NewWebSocket,
    NewGrpc,
    NewFolder,
    NewCollection,
    /// Fold (true) or open every collection in the sidebar.
    CollapseCollections(bool),
    /// Opens the New environment dialog (B2).
    NewEnvironment,
    /// Create the environment the dialog describes.
    CreateEnvironment,
    /// The + Variable row under the table (B3), in the viewed environment or Globals.
    NewVariable,
    SaveNewVariable,
    CancelNewVariable,
    /// Show Globals or an environment on the Env page; the active one stays.
    ViewEnv(crate::state::EnvView),
    /// Make an environment active and say so (dropdown, ⌘E, Use this environment).
    UseEnv(Option<EnvironmentId>),
    /// The switch toast's Undo: back to the one before, without another toast.
    UndoEnvSwitch(Option<EnvironmentId>),
    /// Open an environment with its first empty value focused.
    FillIn(EnvironmentId),
    /// 👁 in the title bar.
    ToggleQuickLook,
    /// A variable's ⋯ › Mark as (not) secret.
    ToggleSecret(String),
    /// Import .env with no environment yet (B1): one named after the file.
    ImportDotEnvNew,
    /// From a tree row's menu: create right there (folder `None` = top level).
    NewIn {
        collection: CollectionId,
        folder: Option<FolderId>,
        kind: NewKind,
    },
    Duplicate {
        collection: CollectionId,
        id: RequestId,
    },
    /// Drag & drop or "Move to": a request or folder to a new place.
    MoveNode {
        from: CollectionId,
        key: NodeKey,
        to: CollectionId,
        place: DropPlace,
    },
    /// Import dialog aimed at this collection.
    ImportInto(CollectionId),

    // Requests
    Send(TabId),
    /// After a Before request script failed: send it as it is.
    SendWithoutScripts(TabId),
    /// Open the active environment with this variable's value focused.
    FillVariable(String),
    /// Production confirmed; `scripts`: whether the send runs its scripts.
    ConfirmedSend {
        tab: TabId,
        scripts: bool,
    },
    Cancel(TabId),
    RetryWithTimeout(TabId, u32),
    WsConnect(TabId),
    WsDisconnect(TabId),
    WsSend(TabId),
    CopyAsCurl(TabId),
    CopyAsGrpcurl(TabId),
    SaveResponse(TabId),
    FillExample(TabId),
    /// Pick another method from the proto; the message follows its input type.
    SelectGrpcMethod {
        tab: TabId,
        service: String,
        method: String,
    },
    /// Read services from the request's server (reflection) via the Import dialog.
    LoadServicesFromServer(TabId),

    // Data
    OpenImport(Vec<PathBuf>),
    BrowseImportFiles,
    /// Load the services of the server typed in the Import dialog.
    ImportFromServer,
    ApplyImport,
    /// Drop the Nth source shown in the Import dialog (files, then the
    /// pasted text, then servers).
    RemoveImportSource(usize),
    /// A folder to find imported .proto files in (when an import is missing).
    ChooseProtoFolder,
    /// The same with the folder already known (the e2e scripts use it).
    #[cfg_attr(not(feature = "screenshot"), allow(dead_code))]
    AddProtoFolder(PathBuf),
    RemoveProtoFolder(PathBuf),
    CreateSample,
    ImportPasted(String),
    AskDelete(DeleteTarget),
    ConfirmDelete,
    Undo,
    AskRename(RenameTarget),
    ConfirmRename,
    SetActiveEnv(Option<EnvironmentId>),
    CycleEnv,
    ImportDotEnv(EnvironmentId),
    Resend(HistoryId),
    OpenHistoryInTab(HistoryId),
    ClearHistory,
    EditVariable(String),

    // Tests (screen 17)
    NewTestSuite,
    /// "Add to test" from a request: into `suite`, or a new suite.
    AddToSuite {
        collection: CollectionId,
        request: RequestId,
        suite: Option<SuiteId>,
    },
    SelectSuite(SuiteId),
    OpenRun(RunId),
    RunSuite(SuiteId),
    StopTestRun,

    // Load tests (screens 19–20)
    /// For this request, or (`None`) the open / first REST or gRPC request.
    NewLoadTest(Option<(CollectionId, RequestId)>),
    SelectLoadTest(LoadTestId),
    OpenLoadRun(LoadRunId),
    RunLoadTest(LoadTestId),
    /// Asked about the protected environment, and confirmed.
    ConfirmedRunSuite(SuiteId),
    ConfirmedRunLoadTest(LoadTestId),
    StopLoadTest,
    /// Fill the form from the pasted ghz / oha / hey command.
    ApplyLoadCommand(LoadTestId),
    ChooseLoadDataFile(LoadTestId),

    // Workspace (where collections and tests are stored)
    ChooseWorkspace,
    /// Prepare switching to this folder (asks to confirm).
    SwitchWorkspaceTo(PathBuf),
    ConfirmSwitchWorkspace,
    /// Re-read collections and tests from disk, e.g. after `git pull`.
    ReloadWorkspace,
    OpenWorkspaceFolder,

    // Git (screens 21–24)
    /// Read the repository again (changes, branch, ahead/behind).
    GitRefresh,
    GitTab(GitTab),
    GitSelect(ItemKey),
    GitSelectCommit(String),
    /// Unfold or fold one item of a commit.
    GitToggleCommitItem(ItemKey),
    /// Readable (false) or Raw file (true).
    GitRawView(bool),
    GitCommit {
        push: bool,
    },
    GitPush,
    GitPull,
    GitFetch,
    /// Copy the file a change is about, as it is on disk (Raw file view).
    GitCopyFile(String),
    /// Pull, then push (after a rejected push, 22.1).
    GitPullPush,
    /// Close the banner above the Git view (rejected / not published / pull paused).
    GitCloseBanner,
    /// Ask before discarding (22.4).
    GitAskDiscard(ItemKey),
    /// Put an item back as it is in the last commit.
    GitDiscard(ItemKey),
    /// Restore this version (23).
    GitRestoreVersion(String),
    /// Compare with now (23); `None` goes back to the commit.
    GitCompare(Option<String>),
    /// "Push later": keep the commits queued (22.2).
    GitPushLater,
    /// "Sign in & push" (22.2); `true` for another account.
    GitSignInToPush(bool),
    GitOpenPullRequest,
    /// The merge view (26–28).
    GitMergeSelect(usize),
    GitMergeChoose {
        file: usize,
        block: usize,
        choice: funnel_domain::merge::Choice,
    },
    GitMergeReopen {
        file: usize,
        block: usize,
    },
    GitMergeEditor(bool),
    GitFinishMerge,
    GitAbortMerge,
    OpenNewBranch,
    ConfirmNewBranch,
    ConfirmGitSwitch,
    /// Open the request or test a change is about.
    GitOpenItem(ItemKey),
    GitLoadBranches,
    GitSwitch {
        branch: String,
        remote: Option<String>,
    },
    #[cfg_attr(not(feature = "screenshot"), allow(dead_code))]
    GitCreateBranch(String),
    GitSaveIdentity,
    OpenGitConnect,
    /// Repository menu › Switch repository: another workspace on this computer.
    SwitchRepository(PathBuf),
    /// Switch repository with uncommitted changes: commit them first (or stash).
    SwitchRepoCommit,
    SwitchRepoStash,
    /// Repository menu › Open from Git (clone)… (⇧⌘O).
    OpenFromGit,
    /// Repository menu › Change remote URL….
    ChangeRemoteUrl,
    AskDisconnect,
    ConfirmDisconnect,
    /// Connect again to the remote the workspace was disconnected from.
    GitReconnect,
    GitChooseConnectFolder,
    ConfirmGitConnect,
    /// Load an account's repositories (connect / clone).
    LoadRepos,
    ChooseCloneFolder,
    ConfirmClone,
    /// 21.11: save the values typed in; Skip closes the dialog.
    SaveEnvValues,

    // Accounts (21.1–21.9)
    /// Sign in; `provider` and `server` preset, e.g. for Reconnect.
    OpenSignIn {
        provider: Option<funnel_domain::accounts::Provider>,
        server: Option<String>,
    },
    /// Continue in browser / Sign in with the token.
    StartSignIn,
    /// Check what runs at the typed self-hosted URL (21.1b).
    CheckSignInServer,
    /// Back to the method choice (Try again / Use a token instead).
    SignInAgain {
        token: bool,
    },
    /// Done: back to where sign-in started.
    SignInDone,
    AskSignOut(String),
    AskRemoveAccount(String),
    ConfirmAccount,

    /// Show a request's Auth tab (from the 401 banner).
    ShowAuth(TabId),
    /// A cURL command was pasted into the URL field and filled the request.
    FilledFromCurl,
    /// A pasted cURL command that can't be read, and why.
    CurlRefused(String),
    /// Open a workspace cloned while a test ran: `(folder, owner/repo)`.
    OpenCloned(std::path::PathBuf, String),

    // App
    OpenPalette,
    /// ⌘P: the sidebar's search box (Collections when the page has none).
    FocusSearch,
    OpenUrl(String),
    /// Env column ⋯ › Export…
    AskExportEnv(EnvironmentId),
    ConfirmExportEnv,
    /// Import a `.env` file into an environment (asks for a password if
    /// locked). The menu goes through the file picker; scripted runs use this.
    #[cfg_attr(not(feature = "screenshot"), allow(dead_code))]
    ImportDotEnvFrom(EnvironmentId, PathBuf),
    /// Try the password typed in the Unlock dialog.
    UnlockFile,
    /// Right-click › Capture to variable… on a response line (its body path).
    AskSaveVariable(TabId, String),
    /// Capture to variable dialog › Save.
    ConfirmSaveVariable,
    /// Right-click › Capture on every send: add a Capture rule for the path.
    AddSaveRule(TabId, String),
    /// Show a file selected in Finder / Explorer.
    RevealPath(PathBuf),
    /// Export a test report (screen 20.1): asks where, then writes it.
    ExportReport(ReportRun, ReportFormat),
    /// Write it again to the same file (Try again).
    ExportReportTo(ReportRun, ReportFormat, PathBuf),
    /// Open a file with its app (a saved report).
    OpenPath(PathBuf),
    /// Close the toast made at this moment.
    DismissToast(std::time::Instant),
    /// List the branches of the repository Open from Git would download.
    ListCloneBranches(String),
    // App updates (37.x)
    CheckForUpdates,
    PauseUpdate,
    /// Resume a paused download, or Try again after a failed one.
    ResumeUpdate,
    SkipUpdate,
    RestartToUpdate,
    /// "Restart when the test finishes".
    RestartWhenIdle,
    UpdateLater,
    SetUpdateChannel(funnel_domain::update::Channel),
    SetUpdateAutoCheck(bool),
    SetUpdateAutoDownload(bool),
    CopyVersionInfo,
    /// Open the running load test (or the Tests section when several jobs run).
    OpenRunningJob,
    OpenShortcuts,
    /// Support Funnel: show the QRIS code.
    OpenDonate,
    SaveDonateQr,
    CloseDialog,
    Copy(String),
    OpenDataFolder,
    SaveNow,
    Quit,
}

/// What "New …" creates from the tree's menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NewKind {
    Http,
    WebSocket,
    Folder,
}

/// Where a dragged node lands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropPlace {
    /// At the end of a folder (or of the collection's top level for `None`).
    Into(Option<FolderId>),
    Before(NodeKey),
    After(NodeKey),
}
