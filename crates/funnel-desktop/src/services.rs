use funnel_application::import::ImportService;
use funnel_application::{
    EnvironmentService, HistoryService, RequestService, SettingsService, TestService, WorkspaceService,
};
use funnel_infrastructure::AppPaths;
use std::sync::Arc;

/// The application use cases the UI is allowed to call.
pub struct Services {
    pub requests: Arc<RequestService>,
    pub workspace: WorkspaceService,
    pub environments: EnvironmentService,
    pub history: Arc<HistoryService>,
    pub settings: SettingsService,
    pub import: ImportService,
    pub tests: Arc<TestService>,
    pub paths: AppPaths,
}
