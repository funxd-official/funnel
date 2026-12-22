//! Funnel desktop entry point and composition root: the only place that
//! knows every layer and wires concrete adapters into the use cases.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod actions;
mod app;
mod build_info;
mod controller;
#[cfg(feature = "screenshot")]
mod debug;
mod examples;
#[cfg(feature = "screenshot")]
mod overlap;
mod platform;
mod runtime;
mod services;
mod single_instance;
mod state;
mod ui;

use funnel_application::import::ImportService;
use funnel_application::ports::StorageError;
use funnel_application::{
    AccountService, EnvironmentService, GitService, HistoryService, LoadService, RequestService, SettingsService,
    TestService, WorkspaceService,
};
use funnel_infrastructure::{
    AppPaths, FileLoadRepository, FileTestRepository, GitCli, HttpGitHosts, JsonAccountRepository,
    JsonEnvironmentRepository, JsonSettingsRepository, JsonlHistoryRepository, KeyringSecretStore, MemorySecretStore,
    NativeLoadTransport, ProtoxRegistry, ReqwestHttpTransport, TonicGrpcTransport, TungsteniteWsTransport,
    YamlCollectionRepository, YamlFormat,
};
use std::sync::Arc;

fn environments_file(data_dir: &std::path::Path, workspace: &std::path::Path) -> std::path::PathBuf {
    let key = funnel_infrastructure::paths::workspace_key(workspace);
    data_dir.join("environments").join(format!("{key}.json"))
}

/// Environment values of one workspace: another one's requests never see them.
fn environments_of(
    data_dir: &std::path::Path,
    workspace: &std::path::Path,
    secrets: &Arc<dyn funnel_application::ports::SecretStore>,
) -> EnvironmentService {
    let key = funnel_infrastructure::paths::workspace_key(workspace);
    let file = environments_file(data_dir, workspace);
    EnvironmentService::new(Arc::new(JsonEnvironmentRepository::new(file)), secrets.clone(), &key)
}

/// Before, every workspace shared `environments.json`. The open workspace
/// gets all of it, the others known here the names in their own
/// environments.yaml. The old file stays as it is.
fn move_shared_environments(
    paths: &AppPaths,
    recent: &[std::path::PathBuf],
    secrets: &Arc<dyn funnel_application::ports::SecretStore>,
) -> Result<(), StorageError> {
    let (old, done) = (
        paths.data_dir.join("environments.json"),
        paths.data_dir.join("environments").join("moved"),
    );
    if done.exists() || !old.is_file() {
        return Ok(());
    }
    let shared = EnvironmentService::new(Arc::new(JsonEnvironmentRepository::new(old)), secrets.clone(), "");
    let (set, problem) = shared.load();
    if let Some(e) = problem {
        return Err(e);
    }
    let open = &paths.workspace_dir;
    // One that has its file already (the last try stopped halfway) keeps it.
    let waits = |dir: &std::path::Path| !environments_file(&paths.data_dir, dir).exists();
    if waits(open) {
        environments_of(&paths.data_dir, open, secrets).save(&set)?;
    }
    for dir in recent.iter().filter(|d| *d != open && waits(d)) {
        let repo = YamlCollectionRepository::new(dir.clone(), paths.data_dir.join("local-paths.json"));
        // Not readable now (an unplugged disk): it starts with no values.
        if let Ok(Some(names)) = funnel_application::ports::CollectionRepository::load_env_template(&repo) {
            environments_of(&paths.data_dir, dir, secrets).save(&set.for_workspace(Some(&names)))?;
        }
    }
    std::fs::write(&done, "").map_err(|e| StorageError(format!("Can't write {}: {e}", done.display())))
}

/// `in_memory`: secrets and tokens aren't put in the keychain. Also what
/// couldn't be read, to say once the window is open.
fn build_services(
    mut paths: AppPaths,
    in_memory: bool,
) -> (services::Services, funnel_domain::Settings, Vec<StorageError>) {
    let protos = Arc::new(ProtoxRegistry::new());
    // (search folders are set below, once the settings are read)

    let settings = SettingsService::new(Arc::new(JsonSettingsRepository::new(
        paths.config_dir.join("settings.json"),
    )));
    let (loaded_settings, settings_problem) = settings.load();
    paths.use_saved_workspace(loaded_settings.workspace_dir.as_deref());
    protos.set_search_folders(loaded_settings.proto_folders.clone());
    let history = Arc::new(HistoryService::new(
        Arc::new(JsonlHistoryRepository::new(paths.data_dir.join("history.jsonl"))),
        loaded_settings.history_days,
    ));
    let requests = Arc::new(RequestService::new(
        Arc::new(ReqwestHttpTransport::default()),
        Arc::new(TonicGrpcTransport::new(protos.clone())),
        Arc::new(TungsteniteWsTransport),
        protos.clone(),
        history.clone(),
    ));
    let secrets: Arc<dyn funnel_application::ports::SecretStore> = if in_memory {
        Arc::new(MemorySecretStore::default())
    } else {
        Arc::new(KeyringSecretStore::new())
    };
    // Git account tokens: keychain service `funnel`, account `<provider>:<host>:<user>`.
    let tokens: Arc<dyn funnel_application::ports::SecretStore> = if in_memory {
        Arc::new(MemorySecretStore::default())
    } else {
        Arc::new(KeyringSecretStore::with_service("funnel"))
    };
    let accounts = Arc::new(AccountService::new(
        Arc::new(JsonAccountRepository::new(paths.config_dir.join("accounts.json"))),
        Arc::new(HttpGitHosts::default()),
        tokens,
    ));
    let import = ImportService::new(protos.clone());
    let load_transport = Arc::new(NativeLoadTransport::new(protos.clone()));
    // Collections and test suites live in the workspace folder (often a Git
    // repo); test reports stay in the local data folder.
    let open_workspace: services::WorkspaceFactory = {
        let (requests, runs) = (requests.clone(), paths.data_dir.join("test_runs.jsonl"));
        let load_runs = paths.data_dir.join("load_runs.jsonl");
        let registry: Arc<dyn funnel_application::ports::ProtoRegistry> = protos.clone();
        // Paths outside the workspace stay on this computer, never in the YAML.
        let local_paths = paths.data_dir.join("local-paths.json");
        let (data_dir, secrets) = (paths.data_dir.clone(), secrets.clone());
        Box::new(move |dir: &std::path::Path| services::WorkspaceParts {
            environments: environments_of(&data_dir, dir, &secrets),
            workspace: WorkspaceService::new(Arc::new(YamlCollectionRepository::new(
                dir.to_path_buf(),
                local_paths.clone(),
            ))),
            tests: Arc::new(TestService::new(
                Arc::new(FileTestRepository::new(dir.to_path_buf(), runs.clone())),
                requests.clone(),
                Arc::new(funnel_infrastructure::QuickJsRunner),
            )),
            load: Arc::new(LoadService::new(
                load_transport.clone(),
                registry.clone(),
                Arc::new(FileLoadRepository::new(dir.to_path_buf(), load_runs.clone())),
            )),
        })
    };
    let services::WorkspaceParts {
        workspace,
        environments,
        tests,
        load,
    } = open_workspace(&paths.workspace_dir);
    let moved = move_shared_environments(&paths, &loaded_settings.recent_workspaces, &secrets);

    let services = services::Services {
        requests,
        workspace,
        environments,
        history,
        settings,
        import,
        tests,
        load,
        git: Arc::new(GitService::new(
            Arc::new(GitCli::new(accounts.clone())),
            Arc::new(YamlFormat),
        )),
        accounts,
        reports: Arc::new(funnel_infrastructure::report_pdf::PdfReports {
            fonts: funnel_infrastructure::report_pdf::ReportFonts {
                sans: ui::theme::PLEX,
                sans_bold: ui::theme::PLEX_SEMIBOLD,
                mono: ui::theme::MONO,
                mono_bold: ui::theme::MONO_SEMIBOLD,
            },
            version: build_info::version().to_string(),
            // The computer's name only, never the user's.
            hostname: platform::user_at_host()
                .rsplit('@')
                .next()
                .unwrap_or_default()
                .to_string(),
        }),
        sealer: Arc::new(funnel_infrastructure::PasswordSealer),
        scripts: Arc::new(funnel_infrastructure::QuickJsRunner),
        updates: Arc::new(funnel_infrastructure::HttpUpdates::new(&paths.data_dir)),
        paths,
        open_workspace,
    };
    let problems = settings_problem.into_iter().chain(moved.err()).collect();
    (services, loaded_settings, problems)
}

fn main() -> eframe::Result {
    let Some(_one_funnel) = single_instance::claim(&AppPaths::resolve().data_dir) else {
        return Ok(());
    };
    let in_memory = std::env::var("FUNNEL_SECRETS").is_ok_and(|v| v == "memory");
    let (services, settings, start_problems) = build_services(AppPaths::resolve(), in_memory);
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Funnel")
        .with_inner_size([1280.0, 800.0])
        .with_min_inner_size([1024.0, 640.0])
        .with_icon(std::sync::Arc::new(platform::app_icon()));
    if platform::draws_window_controls() {
        // Funnel draws the title bar (WINDOWS.md §1); Windows 11 adds the
        // rounded corners and the shadow.
        viewport = viewport.with_decorations(false).with_transparent(false);
    } else if cfg!(target_os = "macos") {
        // Content runs under the traffic lights, like the mockups.
        viewport = viewport
            .with_fullsize_content_view(true)
            .with_titlebar_shown(false)
            .with_title_shown(false);
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "Funnel",
        options,
        Box::new(move |cc| {
            ui::theme::install(&cc.egui_ctx);
            let runtime = runtime::Runtime::new(cc.egui_ctx.clone());
            let (collections, mut problems) = match services.workspace.load_readable() {
                Ok(read) => read,
                Err(e) => (Vec::new(), vec![e.to_string()]),
            };
            let (envs, envs_problem) = services.environments.load();
            let mut state = state::AppState::new(collections, envs, settings, platform::user_at_host());
            let (suites, bad_suites) = services.tests.load_suites();
            state.tests.suites = suites;
            state.workspace = state::WorkspaceInfo::read(&services.paths);
            state.git.merge_on_disk = funnel_infrastructure::paths::merge_in_progress(&services.paths.workspace_dir);
            state.restore_tree();
            if state.settings.recent_workspaces.first() != Some(&services.paths.workspace_dir) {
                state.settings.remember_workspace(&services.paths.workspace_dir);
                state.mark_settings_dirty();
            }
            state.tests.runs = services.tests.load_runs();
            let (load_tests, bad_load_tests) = services.load.load_tests();
            state.tests.load.tests = load_tests;
            state.tests.load.runs = services.load.load_runs();
            problems.extend(bad_suites.into_iter().chain(bad_load_tests));
            state.toast_unreadable(&problems);
            for e in start_problems.iter().chain(&envs_problem) {
                state.toast_error(e.to_string());
            }
            let mut controller = controller::Controller::new(services, runtime);
            controller.sync_env_template(&mut state);
            controller.adopt_external_protos(&mut state);
            controller.git_start(&mut state);
            controller.update_start(&mut state);
            Ok(Box::new(app::FunnelApp::new(state, controller)))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_environments_move_into_each_workspace_once() {
        let dir = tempfile::tempdir().unwrap();
        let secrets: Arc<dyn funnel_application::ports::SecretStore> = Arc::new(MemorySecretStore::default());
        let mut paths = AppPaths::resolve();
        paths.data_dir = dir.path().join("data");
        paths.workspace_dir = dir.path().join("a");
        let b = dir.path().join("b");
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(
            b.join("environments.yaml"),
            "environments:\n- name: Staging\n  variables:\n    token: (secret)\n",
        )
        .unwrap();

        let mut set = funnel_domain::EnvironmentSet::default();
        let staging = set.add_environment("Staging");
        set.set_value(staging, "token", "t-1");
        set.set_value(staging, "client_a_key", "k-1");
        let old = paths.data_dir.join("environments.json");
        EnvironmentService::new(
            Arc::new(JsonEnvironmentRepository::new(old.clone())),
            secrets.clone(),
            "",
        )
        .save(&set)
        .unwrap();

        let open = |ws: &std::path::Path| environments_of(&paths.data_dir, ws, &secrets);
        move_shared_environments(&paths, std::slice::from_ref(&b), &secrets).unwrap();
        assert_eq!(open(&paths.workspace_dir).load().0, set);
        let theirs = open(&b).load().0;
        assert_eq!(theirs.scope().get("token"), Some("t-1"));
        assert_eq!(theirs.scope().get("client_a_key"), None);
        assert!(open(&dir.path().join("cloned")).load().0.variables.is_empty());
        assert!(old.is_file());

        // Deleting it in one workspace leaves the other's secret alone.
        open(&b).save(&Default::default()).unwrap();
        assert_eq!(open(&paths.workspace_dir).load().0, set);
        // Not again, also when the last try stopped halfway: what was
        // deleted since doesn't come back.
        std::fs::remove_file(paths.data_dir.join("environments/moved")).unwrap();
        move_shared_environments(&paths, std::slice::from_ref(&b), &secrets).unwrap();
        assert!(open(&b).load().0.variables.is_empty());
    }
}
