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
}

pub struct RenameDialog {
    pub target: RenameTarget,
    pub name: String,
}
