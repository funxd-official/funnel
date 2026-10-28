//! Intents emitted by views. The controller turns them into use-case calls,
//! so views stay free of IO and async work.

use crate::state::{DeleteTarget, RenameTarget, Section, SettingsPage, TabId};
use funnel_domain::testing::{RunId, SuiteId};
use funnel_domain::{CollectionId, EnvironmentId, FolderId, HistoryId, RequestId};
use std::path::PathBuf;

#[derive(Clone, Debug)]
pub enum Action {
    // Navigation
    Section(Section),
    OpenSettings(SettingsPage),
    OpenRequest {
        collection: CollectionId,
        request: RequestId,
        preview: bool,
    },
    ActivateTab(usize),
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
    NewEnvironment,
    NewVariable,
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
    /// Import dialog aimed at this collection.
    ImportInto(CollectionId),

    // Requests
    Send(TabId),
    ConfirmedSend(TabId),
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

    // App
    OpenPalette,
    OpenShortcuts,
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
