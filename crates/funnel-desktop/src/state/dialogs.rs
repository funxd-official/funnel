use super::TabId;
use funnel_application::import::ImportSource;
use funnel_domain::testing::SuiteId;
use funnel_domain::{CollectionId, EnvironmentId, FolderId, RequestId};
use std::path::PathBuf;

pub enum Dialog {
    Import(ImportDialog),
    Delete(DeleteDialog),
    ConfirmProduction { tab: TabId, method: String, env: String },
    Palette(PaletteState),
    Rename(RenameDialog),
    Shortcuts,
    SwitchWorkspace(SwitchWorkspaceDialog),
    GitConnect(GitConnectDialog),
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
