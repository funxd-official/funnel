//! Presentation state: what is open, selected and in flight.
//! Entities live in the domain; this only describes the screen.

mod dialogs;
mod git;
mod tabs;
mod tests;
mod tools;
mod update;
mod ws;

pub use dialogs::*;
pub use git::*;
pub use tabs::*;
pub use tests::*;
pub use tools::*;
pub use update::*;
pub use ws::*;

use funnel_domain::{Collection, CollectionId, EnvironmentSet, HistoryEntry, HistoryId, Protocol, Settings};
use std::collections::HashSet;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Collections,
    Tests,
    History,
    Env,
    Git,
    Tools,
    Settings,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsPage {
    General,
    Accounts,
    Appearance,
    Requests,
    DataPrivacy,
    Shortcuts,
    About,
}

impl SettingsPage {
    pub const ALL: [SettingsPage; 7] = [
        SettingsPage::General,
        SettingsPage::Accounts,
        SettingsPage::Appearance,
        SettingsPage::Requests,
        SettingsPage::DataPrivacy,
        SettingsPage::Shortcuts,
        SettingsPage::About,
    ];

    pub fn title(self) -> &'static str {
        match self {
            SettingsPage::General => "General",
            SettingsPage::Accounts => "Accounts",
            SettingsPage::Appearance => "Appearance",
            SettingsPage::Requests => "Requests",
            SettingsPage::DataPrivacy => "Data & privacy",
            SettingsPage::Shortcuts => "Keyboard shortcuts",
            SettingsPage::About => "About & updates",
        }
    }
}

#[derive(Default)]
pub struct TreeState {
    pub collapsed: HashSet<String>,
    pub search: String,
    pub selected: Option<funnel_domain::RequestId>,
    /// An "e.g." row (request, example id) picked in the tree.
    pub selected_example: Option<(funnel_domain::RequestId, String)>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HistoryFilter {
    #[default]
    All,
    Succeeded,
    Failed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HistoryPane {
    #[default]
    Sent,
    Response,
    Timing,
}

#[derive(Default)]
pub struct HistoryState {
    pub entries: Vec<std::sync::Arc<HistoryEntry>>,
    pub revision: u64,
    pub selected: Option<HistoryId>,
    pub filter: HistoryFilter,
    pub protocol: Option<Protocol>,
    pub search: String,
    pub pane: HistoryPane,
    pub banner_closed: bool,
}

#[derive(Default)]
pub struct EnvViewState {
    pub search: String,
    /// What the page shows: Globals or one environment. `None` follows the
    /// active environment. Viewing never changes the active one.
    pub viewing: Option<EnvView>,
    /// The To fill banner was closed for this view at this count; it comes
    /// back when the count changes.
    pub banner_closed: Option<(EnvView, usize)>,
    /// Focus this on the next frame: `name` (its Name field) or `value:name`.
    pub focus_variable: Option<String>,
    /// The row the Used in card is about.
    pub selected: Option<String>,
    /// Secret values shown with Show (by variable name).
    pub shown: std::collections::HashSet<String>,
    /// The + Variable row being filled in.
    pub new_var: Option<NewVariable>,
    /// The 👁 Quick look popover is open.
    pub quick_look: bool,
}

/// Globals, or one environment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnvView {
    Globals,
    Env(funnel_domain::EnvironmentId),
}

/// The inline row of + Variable (B3).
#[derive(Default)]
pub struct NewVariable {
    pub name: String,
    pub value: String,
    /// Ticked by the user; never guessed from the name.
    pub secret: bool,
    pub error: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusKind {
    Normal,
    Busy,
    Error,
}

pub struct Status {
    pub text: String,
    pub kind: StatusKind,
}

/// Changes waiting to be written; flushed shortly after editing stops.
#[derive(Default)]
pub struct Dirty {
    pub collections: HashSet<CollectionId>,
    pub suites: HashSet<funnel_domain::testing::SuiteId>,
    pub loads: HashSet<funnel_domain::loadtest::LoadTestId>,
    pub envs: bool,
    /// Environment names not in the shared file yet (the values are saved).
    pub names: bool,
    pub settings: bool,
    pub since: Option<Instant>,
}

impl Dirty {
    pub fn touch(&mut self) {
        self.since = Some(Instant::now());
    }

    /// Collections, tests or load tests not on disk yet.
    pub fn has_files(&self) -> bool {
        !self.collections.is_empty() || !self.suites.is_empty() || !self.loads.is_empty()
    }

    pub fn is_due(&self) -> bool {
        self.since.is_some_and(|t| t.elapsed() > Duration::from_millis(700))
    }
}

pub struct Toast {
    pub title: String,
    pub detail: Option<String>,
    pub undo: Option<Undo>,
    /// A button such as "Create pull request ↗".
    pub action: Option<(String, crate::actions::Action)>,
    pub created: Instant,
    pub ttl: Duration,
    pub error: bool,
    /// Buttons under the text (the first is the main one), with a × to
    /// close: "Open · Show in Finder" after saving a report.
    pub links: Vec<(String, crate::actions::Action)>,
    /// A line before `links`, which then sit on the right: "Funnel is free…".
    pub note: Option<String>,
}

/// A request or folder, its folder (`None`: the top level) and its index.
pub type NodePlace = (Option<funnel_domain::FolderId>, usize, funnel_domain::Node);

/// Snapshot to restore when the user clicks Undo.
/// Only what was taken away or moved: edits made since stay.
pub enum Undo {
    /// A collection that was deleted or put back as committed.
    Collection(Collection),
    /// A request or folder as it was, and where (`None`: it wasn't there).
    Node {
        collection: CollectionId,
        key: funnel_domain::NodeKey,
        before: Option<Box<NodePlace>>,
    },
    /// Move it back.
    Moved {
        from: CollectionId,
        to: CollectionId,
        key: funnel_domain::NodeKey,
        parent: Option<funnel_domain::FolderId>,
        index: usize,
    },
    Environment(crate::controller::RemovedEnvironment),
    /// A deleted variable and its place in the list.
    Variable(usize, funnel_domain::Variable),
    /// Put back (replaces the suite with the same id, or adds it).
    Suite(funnel_domain::TestSuite),
    LoadTest(funnel_domain::loadtest::LoadTest),
    /// A workspace file Git discarded: its path and previous bytes.
    File(std::path::PathBuf, Option<Vec<u8>>),
    /// Files a restore rewrote (23).
    Files(Vec<(std::path::PathBuf, Option<Vec<u8>>)>),
    /// What Clear history took.
    History(Vec<std::sync::Arc<funnel_domain::HistoryEntry>>),
}

pub struct AppState {
    pub section: Section,
    pub collections: Vec<Collection>,
    pub envs: EnvironmentSet,
    pub settings: Settings,
    pub tabs: Vec<Tab>,
    pub active: Option<usize>,
    /// Tabs closed lately, one entry per close (Close all is one), newest last.
    pub closed_tabs: Vec<Vec<(funnel_domain::CollectionId, funnel_domain::RequestId)>>,
    pub tree: TreeState,
    /// Saved examples per request, read from disk when first shown.
    pub examples: std::collections::HashMap<funnel_domain::RequestId, Vec<funnel_save_response::model::Example>>,
    pub history: HistoryState,
    pub env_view: EnvViewState,
    pub tests: TestsState,
    pub workspace: WorkspaceInfo,
    pub git: GitState,
    pub tools: ToolsState,
    pub settings_page: SettingsPage,
    pub dialog: Option<Dialog>,
    pub toasts: Vec<Toast>,
    pub status: Status,
    pub user_host: String,
    pub dirty: Dirty,
    pub welcome_paste: String,
    /// Quit was refused once (unsaved edits during a merge).
    pub quit_asked: Option<Instant>,
    /// App updates (37.x).
    pub update: UpdateUi,
    next_tab: u64,
    next_job: u64,
}

impl AppState {
    pub fn new(collections: Vec<Collection>, envs: EnvironmentSet, settings: Settings, user_host: String) -> Self {
        Self {
            section: Section::Collections,
            collections,
            envs,
            settings,
            tabs: Vec::new(),
            closed_tabs: Vec::new(),
            active: None,
            tree: TreeState::default(),
            examples: Default::default(),
            history: HistoryState::default(),
            env_view: EnvViewState::default(),
            tests: TestsState::default(),
            workspace: WorkspaceInfo::default(),
            git: GitState::default(),
            tools: ToolsState::default(),
            settings_page: SettingsPage::Requests,
            dialog: None,
            toasts: Vec::new(),
            status: Status {
                text: "Ready".into(),
                kind: StatusKind::Normal,
            },
            user_host,
            dirty: Dirty::default(),
            welcome_paste: String::new(),
            quit_asked: None,
            update: UpdateUi::default(),
            next_tab: 1,
            next_job: 1,
        }
    }

    pub fn next_tab_id(&mut self) -> TabId {
        self.next_tab += 1;
        TabId(self.next_tab)
    }

    pub fn next_job_id(&mut self) -> u64 {
        self.next_job += 1;
        self.next_job
    }

    pub fn active_tab(&self) -> Option<&Tab> {
        self.active.and_then(|i| self.tabs.get(i))
    }

    pub fn active_tab_mut(&mut self) -> Option<&mut Tab> {
        self.active.and_then(|i| self.tabs.get_mut(i))
    }

    pub fn tab_index(&self, id: TabId) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    pub fn tab_mut(&mut self, id: TabId) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|t| t.id == id)
    }

    pub fn collection(&self, id: CollectionId) -> Option<&Collection> {
        self.collections.iter().find(|c| c.id == id)
    }

    pub fn collection_mut(&mut self, id: CollectionId) -> Option<&mut Collection> {
        self.collections.iter_mut().find(|c| c.id == id)
    }

    /// The tree highlights the request of the active tab (or nothing).
    pub fn sync_tree_selection(&mut self) {
        self.tree.selected = self.active_tab().map(|t| t.request_id);
        if self.tree.selected_example.is_some() {
            let front = self.active_tab().and_then(|t| t.example.as_ref());
            self.tree.selected_example = front.map(|e| (e.request, e.view.example.id.clone()));
        }
    }

    pub fn mark_collection_dirty(&mut self, id: CollectionId) {
        self.dirty.collections.insert(id);
        self.dirty.touch();
    }

    pub fn mark_suite_dirty(&mut self, id: funnel_domain::testing::SuiteId) {
        self.dirty.suites.insert(id);
        self.dirty.touch();
    }

    pub fn mark_load_dirty(&mut self, id: funnel_domain::loadtest::LoadTestId) {
        self.dirty.loads.insert(id);
        self.dirty.touch();
    }

    pub fn mark_envs_dirty(&mut self) {
        self.dirty.envs = true;
        self.dirty.touch();
    }

    pub fn mark_settings_dirty(&mut self) {
        self.dirty.settings = true;
        self.dirty.touch();
    }

    /// Open or close a folder in the tree; remembered for next launch.
    pub fn set_folder_collapsed(&mut self, folder: String, collapsed: bool) {
        let changed = if collapsed {
            self.tree.collapsed.insert(folder)
        } else {
            self.tree.collapsed.remove(&folder)
        };
        if changed {
            let folders = self.tree.collapsed.iter().cloned().collect();
            self.settings.set_collapsed(&self.workspace.path, folders);
            self.mark_settings_dirty();
        }
    }

    /// The finished run whose report is on screen in Tests, if any.
    pub fn open_report(&self) -> Option<crate::actions::ReportRun> {
        if self.section != Section::Tests {
            return None;
        }
        if let Some(id) = self.tests.load.report.filter(|id| self.tests.load.run(*id).is_some()) {
            return Some(crate::actions::ReportRun::Load(id));
        }
        if self.tests.load.selected.is_some() {
            return None;
        }
        self.tests
            .report
            .filter(|id| self.tests.run(*id).is_some() && self.tests.running.is_none())
            .map(crate::actions::ReportRun::Test)
    }

    /// A clone or connect shows its progress in its own dialog, so the
    /// status bar leaves it out until the dialog is hidden.
    pub fn progress_in_dialog(&self) -> bool {
        matches!(self.dialog, Some(Dialog::GitConnect(_)))
            && matches!(self.git.busy, Some(GitOp::Connect { .. } | GitOp::Clone { .. }))
    }

    /// The tree as it was left in this workspace.
    pub fn restore_tree(&mut self) {
        self.tree.collapsed = self.settings.collapsed_in(&self.workspace.path).into_iter().collect();
    }

    pub fn set_status(&mut self, text: impl Into<String>, kind: StatusKind) {
        self.status = Status {
            text: text.into(),
            kind,
        };
    }

    pub fn toast(&mut self, title: impl Into<String>) {
        self.toasts.push(Toast {
            title: title.into(),
            detail: None,
            undo: None,
            action: None,
            created: Instant::now(),
            ttl: Duration::from_secs(4),
            error: false,
            links: Vec::new(),
            note: None,
        });
    }

    pub fn toast_error(&mut self, title: impl Into<String>) {
        self.toasts.push(Toast {
            title: title.into(),
            detail: None,
            undo: None,
            action: None,
            created: Instant::now(),
            ttl: Duration::from_secs(7),
            error: true,
            links: Vec::new(),
            note: None,
        });
    }

    /// Name the workspace files that were left out because they can't be read.
    pub fn toast_unreadable(&mut self, problems: &[String]) {
        if !problems.is_empty() {
            self.toast_error(format!("Some files couldn't be read: {}", problems.join(" · ")));
        }
    }

    /// How many requests are in flight or connected (status bar "● N running").
    pub fn running_count(&self) -> usize {
        self.tabs
            .iter()
            .filter(|t| matches!(t.view.run, RunState::Sending { .. }) || t.view.ws.is_live())
            .count()
            + usize::from(self.tests.running.is_some())
            + usize::from(self.tests.load.running.is_some())
    }
}

/// Where collections and tests are stored, and whether that's in Git.
#[derive(Clone, Debug, Default)]
pub struct WorkspaceInfo {
    pub path: std::path::PathBuf,
    /// The built-in folder, for "Use default".
    pub default_path: std::path::PathBuf,
    pub is_default: bool,
    /// Set by `FUNNEL_WORKSPACE`; the Settings choice is ignored then.
    pub from_env: bool,
    /// `(repository root, branch)` when the folder is inside a Git repo.
    pub git: Option<(std::path::PathBuf, String)>,
}

impl WorkspaceInfo {
    pub fn read(paths: &funnel_infrastructure::AppPaths) -> Self {
        Self {
            path: paths.workspace_dir.clone(),
            default_path: paths.default_workspace(),
            is_default: paths.workspace_dir == paths.default_workspace(),
            from_env: paths.workspace_from_env,
            git: funnel_infrastructure::paths::git_info(&paths.workspace_dir),
        }
    }
}
