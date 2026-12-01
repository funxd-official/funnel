use funnel_application::import::ImportService;
use funnel_application::{
    AccountService, EnvironmentService, GitService, HistoryService, LoadService, RequestService, SettingsService,
    TestService, WorkspaceService,
};
use funnel_infrastructure::AppPaths;
use std::path::Path;
use std::sync::Arc;

/// The services bound to one workspace folder.
pub struct WorkspaceParts {
    pub workspace: WorkspaceService,
    pub environments: EnvironmentService,
    pub tests: Arc<TestService>,
    pub load: Arc<LoadService>,
}

/// Builds [`WorkspaceParts`] for a folder; set up by the composition root so
/// the controller can switch workspaces without knowing the adapters.
pub type WorkspaceFactory = Box<dyn Fn(&Path) -> WorkspaceParts>;

/// The application use cases the UI is allowed to call.
pub struct Services {
    pub requests: Arc<RequestService>,
    pub workspace: WorkspaceService,
    pub environments: EnvironmentService,
    pub history: Arc<HistoryService>,
    pub settings: SettingsService,
    pub import: ImportService,
    pub tests: Arc<TestService>,
    pub load: Arc<LoadService>,
    pub git: Arc<GitService>,
    pub accounts: Arc<AccountService>,
    /// Writes test reports as PDF.
    pub reports: Arc<dyn funnel_application::ports::ReportPdf>,
    /// Runs request scripts (Before request / After response).
    pub scripts: Arc<dyn funnel_application::ports::ScriptRunner>,
    /// Locks exported environment values with a password.
    pub sealer: Arc<dyn funnel_application::ports::Sealer>,
    /// Where app updates come from and how they are installed.
    pub updates: Arc<dyn funnel_application::ports::Updates>,
    pub paths: AppPaths,
    pub open_workspace: WorkspaceFactory,
}
