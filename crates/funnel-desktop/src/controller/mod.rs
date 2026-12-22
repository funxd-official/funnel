//! Controller: turns view `Action`s into use-case calls, applies async
//! results to the state and autosaves. The only place where the UI touches
//! services.

mod accounts;
mod data;
mod env_files;
mod env_page;
mod git;
mod git_message;
mod load;
mod report;
mod requests;
mod save_env;
mod schema_reload;
mod scripts;
mod tests;
mod tools;
mod update;
mod workspace;

pub use data::{variable_users, variable_uses, RemovedEnvironment};
pub use env_page::{environment_name_problem, viewed as viewed_env};
pub use git_message::suggest as suggest_message;
pub use report::ReportSaved;
pub use schema_reload::ReloadFrom;
pub use tools::ToolEvent;
pub use update::update_jobs;

use crate::actions::Action;
use crate::runtime::{AppEvent, Runtime};
use crate::services::Services;
use crate::state::{AppState, Dialog, Section, StatusKind, Tab};
use std::time::{Duration, Instant};

pub struct Controller {
    pub services: Services,
    pub runtime: Runtime,
    /// Set to stop the browser sign-in that is waiting for approval.
    device_cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Report files being written now: a second export to the same file
    /// waits instead of writing over it at the same time.
    reports_saving: std::collections::HashSet<std::path::PathBuf>,
    /// What session.json holds now (`Some("")`: no file), and when the tabs
    /// were last compared with it.
    session_written: Option<String>,
    session_checked: Option<Instant>,
}

impl Controller {
    pub fn new(services: Services, runtime: Runtime) -> Self {
        Self {
            services,
            runtime,
            device_cancel: Default::default(),
            reports_saving: Default::default(),
            session_written: None,
            session_checked: None,
        }
    }

    pub fn dispatch(&mut self, state: &mut AppState, action: Action, ctx: &egui::Context) {
        if writes_workspace_now(state, &action) && self.files_wait_first(state) {
            return;
        }
        match action {
            Action::Section(s) => {
                if s == Section::Git && state.section != Section::Git {
                    self.git_refresh(state);
                    if state.git.tab == crate::state::GitTab::Commits {
                        self.git_load_commits(state);
                    }
                }
                state.section = s;
                if s == Section::Tools {
                    self.tool(state, crate::state::ToolAction::Show(state.tools.tool));
                }
            }
            Action::Tool(action) => self.tool(state, action),
            Action::OpenSettings(page) => {
                state.section = Section::Settings;
                state.settings_page = page;
            }
            Action::SetPaneSplit(share) => {
                if state.settings.response_below {
                    state.settings.pane_split_below = share;
                } else {
                    state.settings.pane_split = share;
                }
                state.mark_settings_dirty();
            }
            Action::ReopenClosedTab => self.reopen_closed_tab(state),
            Action::SetSidebarWidth(width) => {
                state.settings.sidebar_width = width;
                state.mark_settings_dirty();
            }
            Action::ShowTerminal(open) => state.tests.load.terminal_open = open,
            Action::SetTerminalHeight(height) => {
                state.settings.terminal_height = height;
                state.mark_settings_dirty();
            }
            Action::SetTerminalFont(size) => {
                state.settings.terminal_font = Some(size);
                state.mark_settings_dirty();
            }
            Action::SaveResponseAsExample(tab) => {
                if let Err(e) = crate::examples::save_as_example(state, tab) {
                    state.toast_error(format!("Couldn't save the example: {e}"));
                }
            }
            Action::OpenExample {
                collection,
                request,
                id,
            } => {
                crate::examples::open_example(state, collection, request, &id);
            }
            Action::DeleteExample { request, id } => match crate::examples::delete_example(state, request, &id) {
                Ok(ex) => state.toasts.push(crate::state::Toast {
                    title: format!("Deleted example \"{}\"", ex.name),
                    detail: None,
                    undo: None,
                    action: Some(("Undo".into(), Action::RestoreExample(request, Box::new(ex)))),
                    created: Instant::now(),
                    ttl: Duration::from_secs(8),
                    error: false,
                    links: Vec::new(),
                    note: None,
                }),
                Err(e) => state.toast_error(format!("Couldn't delete the example: {e}")),
            },
            Action::RestoreExample(request, ex) => {
                if let Err(e) = crate::examples::restore_example(state, request, &ex) {
                    state.toast_error(format!("Couldn't bring the example back: {e}"));
                }
            }
            Action::ReloadSchema(from) => self.reload_schema(state, from),
            Action::SetResponseBelow(below) => {
                state.settings.response_below = below;
                state.mark_settings_dirty();
            }
            Action::OpenRequest {
                collection,
                request,
                preview,
            } => {
                let preview = preview && state.settings.preview_tabs;
                self.open_request(state, collection, request, preview)
            }
            Action::ActivateTab(i) => {
                if i < state.tabs.len() {
                    state.active = Some(i);
                    state.section = Section::Collections;
                    state.sync_tree_selection();
                }
            }
            Action::MoveTab { from, to } => move_tab(state, from, to),
            Action::CloseTab(i) => self.close_asked(state, |idx, _| idx == i),
            Action::CloseOtherTabs(i) => self.close_asked(state, |idx, _| idx != i),
            Action::CloseSavedTabs => self.close_tabs(state, |_, t| !t.is_dirty() && !t.is_sending()),
            Action::CloseAllTabs => self.close_asked(state, |_, _| true),

            Action::Send(tab) => self.send(state, tab, false),
            Action::SendWithoutScripts(tab) => self.send_with(state, tab, false, false),
            Action::FillVariable(name) => env_page::fill_variable(state, &name),
            Action::ConfirmedSend { tab, scripts } => {
                state.dialog = None;
                self.send_with(state, tab, true, scripts)
            }
            Action::Cancel(tab) => self.cancel(state, tab),
            Action::RetryWithTimeout(tab, secs) => self.retry_with_timeout(state, tab, secs),
            Action::WsConnect(tab) => self.ws_connect(state, tab),
            Action::WsDisconnect(tab) => self.ws_disconnect(state, tab),
            Action::WsSend(tab) => self.ws_send(state, tab),
            Action::CopyAsCurl(tab) => self.copy_as_curl(state, tab, ctx),
            Action::CopyAsGrpcurl(tab) => self.copy_as_grpcurl(state, tab, ctx),
            Action::SaveResponse(tab) => self.save_response(state, tab),
            Action::FillExample(tab) => self.fill_example(state, tab),

            Action::NewHttp => self.new_http(state),
            Action::NewWebSocket => self.new_ws(state),
            // Both ways to get gRPC methods live in the Import dialog.
            Action::NewGrpc => self.open_import(state, Vec::new()),
            Action::NewFolder => self.new_folder(state),
            Action::NewCollection => self.new_collection(state),
            Action::CollapseCollections(collapsed) => {
                for id in state.collections.iter().map(|c| c.id.to_string()).collect::<Vec<_>>() {
                    state.set_folder_collapsed(id, collapsed);
                }
            }
            Action::NewEnvironment => env_page::open_new_environment(state),
            Action::CreateEnvironment => env_page::create_environment(state),
            Action::NewVariable => env_page::start_new_variable(state),
            Action::SaveNewVariable => env_page::save_new_variable(state),
            Action::CancelNewVariable => state.env_view.new_var = None,
            Action::ViewEnv(view) => env_page::view(state, view),
            Action::UseEnv(id) => env_page::use_env(state, id),
            Action::UndoEnvSwitch(id) => env_page::undo_switch(state, id),
            Action::FillIn(id) => env_page::fill_in(state, id),
            Action::ToggleQuickLook => state.env_view.quick_look = !state.env_view.quick_look,
            Action::ToggleSecret(name) => {
                if let Some(v) = state.envs.variables.iter_mut().find(|v| v.name == name) {
                    v.secret = !v.secret;
                    state.mark_envs_dirty();
                }
            }
            Action::ImportDotEnvNew => self.import_dotenv_new(state),

            Action::OpenImport(files) => self.open_import(state, files),
            Action::BrowseImportFiles => self.browse_import(state),
            Action::NewTestSuite => self.new_test_suite(state),
            Action::AddToSuite {
                collection,
                request,
                suite,
            } => self.add_to_suite(state, collection, request, suite),
            Action::SelectSuite(id) => self.select_suite(state, id),
            Action::OpenRun(id) => self.open_run(state, id),
            Action::RunSuite(id) => self.run_suite(state, id, false),
            Action::ConfirmedRunSuite(id) => {
                state.dialog = None;
                self.run_suite(state, id, true)
            }
            Action::ConfirmedRunLoadTest(id) => {
                state.dialog = None;
                self.run_load_test(state, id, true)
            }
            Action::StopTestRun => self.stop_test_run(state),
            Action::NewLoadTest(target) => self.new_load_test(state, target),
            Action::SelectLoadTest(id) => self.select_load_test(state, id),
            Action::OpenLoadRun(id) => self.open_load_run(state, id),
            Action::RunLoadTest(id) => self.run_load_test(state, id, false),
            Action::StopLoadTest => self.stop_load_test(state),
            Action::ApplyLoadCommand(id) => self.apply_load_command(state, id),
            Action::ChooseLoadDataFile(id) => self.choose_load_data_file(state, id),
            Action::NewIn {
                collection,
                folder,
                kind,
            } => self.new_in(state, collection, folder, kind),
            Action::Duplicate { collection, id } => self.duplicate(state, collection, id),
            Action::MoveNode { from, key, to, place } => self.move_node(state, from, key, to, place),
            Action::ImportInto(collection) => {
                self.open_import(state, Vec::new());
                if let Some(crate::state::Dialog::Import(d)) = &mut state.dialog {
                    d.target = crate::state::ImportTarget::Existing(collection);
                }
            }
            Action::ImportFromServer => self.import_from_server(state),
            Action::LoadServicesFromServer(tab) => self.load_services_from_server(state, tab),
            Action::SelectGrpcMethod { tab, service, method } => self.select_grpc_method(state, tab, service, method),
            Action::ApplyImport => self.apply_import(state),
            Action::RemoveImportSource(i) => {
                if let Some(Dialog::Import(d)) = &mut state.dialog {
                    d.remove_source(i);
                }
            }
            Action::ChooseProtoFolder => self.choose_proto_folder(state),
            Action::AddProtoFolder(dir) => self.add_proto_folder(state, dir),
            Action::RemoveProtoFolder(dir) => {
                state.settings.proto_folders.retain(|d| *d != dir);
                state.mark_settings_dirty();
                self.services
                    .requests
                    .protos()
                    .set_search_folders(state.settings.proto_folders.clone());
            }
            Action::CreateSample => self.create_sample(state),
            Action::ImportPasted(text) => self.import_pasted(state, text),
            Action::AskDelete(target) => self.ask_delete(state, target),
            Action::ConfirmDelete => self.confirm_delete(state),
            Action::Undo => self.undo(state, None),
            Action::UndoToast(at) => self.undo(state, Some(at)),
            Action::AskRename(target) => self.ask_rename(state, target),
            Action::ConfirmRename => self.confirm_rename(state),
            Action::CycleEnv => self.cycle_env(state),
            Action::ImportDotEnv(env) => self.import_dotenv(state, env),
            Action::Resend(id) => self.resend(state, id),
            Action::OpenHistoryInTab(id) => {
                self.open_history(state, id);
            }
            Action::ClearHistory => match self.services.history.clear() {
                Ok(cleared) => {
                    state.history.selected = None;
                    state.toast("History cleared");
                    // One click clears it all: it can be taken back, like a delete.
                    if let Some(toast) = state.toasts.last_mut().filter(|_| !cleared.is_empty()) {
                        toast.undo = Some(crate::state::Undo::History(cleared));
                        toast.ttl = UNDO_WINDOW;
                    }
                }
                Err(e) => state.toast_error(e.to_string()),
            },
            Action::EditVariable(name) => {
                state.section = Section::Env;
                // Straight to the value in the active environment: that's what needs typing.
                state.env_view.focus_variable = Some(match state.envs.active {
                    Some(env) => format!("{name}@{env}"),
                    None => name,
                });
            }

            Action::GitRefresh => self.git_refresh(state),
            Action::GitTab(tab) => {
                state.section = Section::Git;
                self.git_set_tab(state, tab)
            }
            Action::GitSelect(key) => self.git_select(state, key),
            Action::GitSelectCommit(hash) => self.git_select_commit(state, hash),
            Action::GitToggleCommitItem(key) => {
                let open = &mut state.git.commit_open;
                match open.iter().position(|k| *k == key) {
                    Some(i) => {
                        open.remove(i);
                    }
                    None => open.push(key),
                }
            }
            Action::GitRawView(raw) => self.git_raw_view(state, raw),
            Action::GitCommit { push } => self.git_commit(state, push),
            Action::GitPush => self.git_start_op(state, crate::state::GitOp::Push),
            Action::GitPull => self.git_start_op(state, crate::state::GitOp::Pull),
            Action::GitPullPush => {
                state.git.push_after_pull = true;
                self.git_start_op(state, crate::state::GitOp::PullPush)
            }
            Action::GitCopyFile(file) => {
                let root = state.git.repo().map(|r| r.root.clone()).unwrap_or_default();
                match std::fs::read_to_string(root.join(&file)) {
                    Ok(text) => {
                        ctx.copy_text(text);
                        state.toast("Copied the file");
                    }
                    Err(e) => state.toast_error(format!("Can't read {file}: {e}")),
                }
            }
            Action::GitCloseBanner => {
                state.git.banner_closed = true;
                if let Some(m) = &mut state.git.merge {
                    m.banner_closed = true;
                }
            }
            Action::GitAskDiscard(key) => state.dialog = Some(crate::state::Dialog::GitDiscard(key)),
            Action::GitRestoreVersion(hash) => self.git_restore_version(state, hash),
            Action::GitCompare(hash) => self.git_compare(state, hash),
            Action::GitPushLater => self.git_push_later(state),
            Action::GitSignInToPush(other) => self.git_sign_in_to_push(state, other),
            Action::GitOpenPullRequest => self.git_open_pull_request(state),
            Action::GitMergeSelect(i) => {
                state.section = Section::Git;
                state.git.tab = crate::state::GitTab::Changes;
                state.git.selected = None;
                if let Some(m) = &mut state.git.merge {
                    m.selected = i.min(m.files.len().saturating_sub(1));
                }
            }
            Action::GitMergeChoose { file, block, choice } => self.git_merge_choose(state, file, block, choice),
            Action::GitMergeReopen { file, block } => {
                if let Some(m) = &mut state.git.merge {
                    m.reopened.insert((file, block));
                    if let Some(c) = m.files.get_mut(file).and_then(|f| f.conflict_mut(block)) {
                        c.choice = None;
                    }
                }
            }
            Action::GitMergeEditor(on) => {
                if let Some(m) = &mut state.git.merge {
                    m.editor = on;
                }
            }
            Action::GitFinishMerge => self.git_finish_merge(state),
            Action::GitAbortMerge => self.git_abort_merge(state),
            Action::OpenNewBranch => self.open_new_branch(state),
            Action::ConfirmNewBranch => self.confirm_new_branch(state),
            Action::ConfirmGitSwitch => self.confirm_git_switch(state),
            Action::LoadRepos => self.load_repos_for_dialog(state),
            Action::ChooseCloneFolder => self.choose_clone_folder(state),
            Action::ConfirmClone => self.confirm_clone(state),
            Action::SaveEnvValues => self.save_env_values(state),
            Action::OpenSignIn { provider, server } => {
                let then = match state.dialog.take() {
                    Some(crate::state::Dialog::GitConnect(d)) => crate::state::AfterSignIn::Connect(Box::new(d)),
                    _ => crate::state::AfterSignIn::Nothing,
                };
                self.open_sign_in(state, provider, server, then)
            }
            Action::StartSignIn => self.start_sign_in(state),
            Action::CheckSignInServer => self.check_sign_in_server(state),
            Action::SignInAgain { token } => self.sign_in_again(state, token),
            Action::SignInDone => self.sign_in_done(state),
            Action::AskSignOut(key) => self.ask_account(state, key, false),
            Action::AskRemoveAccount(key) => self.ask_account(state, key, true),
            Action::ConfirmAccount => self.confirm_account(state),
            Action::GitFetch => self.git_start_op(state, crate::state::GitOp::Fetch { quiet: false }),
            Action::GitDiscard(key) => {
                if matches!(state.dialog, Some(crate::state::Dialog::GitDiscard(_))) {
                    state.dialog = None;
                }
                self.git_discard(state, key)
            }
            Action::GitOpenItem(key) => self.git_open_item(state, key),
            Action::GitLoadBranches => self.git_load_branches(state),
            Action::GitSwitch { branch, remote } => self.git_switch(state, branch, remote),
            Action::GitCreateBranch(branch) => {
                state.git.new_branch = None;
                match self.services.git.check_branch_name(&branch) {
                    Ok(branch) => self.git_start_op(
                        state,
                        crate::state::GitOp::NewBranch {
                            branch,
                            start: None,
                            leave: false,
                            publish: false,
                        },
                    ),
                    Err(e) => state.toast_error(e.0),
                }
            }
            Action::GitSaveIdentity => self.git_save_identity(state),
            Action::OpenGitConnect => self.open_git_connect(state),
            Action::SwitchRepository(path) => self.switch_repository(state, path),
            Action::SwitchRepoCommit => self.switch_repo_commit(state),
            Action::SwitchRepoStash => self.switch_repo_stash(state),
            Action::OpenFromGit => self.open_from_git(state),
            Action::ChangeRemoteUrl => self.change_remote_url(state),
            Action::AskDisconnect => {
                if state.git.repo().is_some_and(|r| r.remote.is_some()) {
                    state.dialog = Some(crate::state::Dialog::Disconnect);
                }
            }
            Action::ConfirmDisconnect => self.git_disconnect(state),
            Action::GitReconnect => self.git_reconnect(state),
            Action::GitChooseConnectFolder => self.git_choose_connect_folder(state),
            Action::ConfirmGitConnect => self.confirm_git_connect(state),

            Action::FocusSearch => {
                if matches!(state.section, Section::Git | Section::Tools | Section::Settings) {
                    state.section = Section::Collections;
                }
                crate::ui::kit::focus_search(ctx);
            }
            Action::OpenUrl(url) => ctx.open_url(egui::OpenUrl::new_tab(url)),
            Action::ListCloneBranches(url) => self.list_clone_branches(state, url),
            Action::AskExportEnv(env) => self.ask_export_env(state, env),
            Action::ConfirmExportEnv => self.confirm_export_env(state),
            Action::ImportDotEnvFrom(env, path) => self.import_dotenv_from(state, env, path),
            Action::UnlockFile => self.unlock_file(state),
            Action::AskSaveVariable(tab, path) => save_env::ask_save_variable(state, tab, path),
            Action::ConfirmSaveVariable => save_env::confirm_save_variable(state),
            Action::AddSaveRule(tab, path) => save_env::add_save_rule(state, tab, &path),
            Action::RevealPath(path) => crate::platform::reveal(&path),
            Action::OpenPath(path) => crate::platform::open_file(&path),
            Action::ExportReport(run, format) => self.export_report(state, run, format),
            Action::ExportReportTo(run, format, path) => self.write_report(state, run, format, path),
            Action::DismissToast(at) => state.toasts.retain(|t| t.created != at),
            Action::CheckForUpdates => self.check_for_updates(state, true),
            Action::PauseUpdate => self.pause_update(state),
            Action::ResumeUpdate => self.start_download(state),
            Action::SkipUpdate => self.skip_update(state),
            Action::UnskipUpdate => {
                state.settings.update_skipped = None;
                state.mark_settings_dirty();
                self.check_for_updates(state, true);
            }
            Action::RestartToUpdate => self.restart_to_update(state),
            Action::RestartWhenIdle => {
                state.update.restart_when_idle = true;
                state.toast("Funnel restarts into the update when the test finishes.");
            }
            Action::UpdateLater => {
                state.update.restart_when_idle = false;
                state.toast("The update waits. Restart from the status bar or Help menu when you’re ready.");
            }
            Action::SetUpdateChannel(channel) => self.set_update_channel(state, channel),
            Action::SetUpdateAutoCheck(on) => self.set_update_auto_check(state, on),
            Action::SetUpdateAutoDownload(on) => self.set_update_auto_download(state, on),
            Action::CopyVersionInfo => self.copy_version_info(state),
            Action::OpenRunningJob => self.open_running_job(state),
            Action::OpenCloned(folder, repo) => self.open_cloned_workspace(state, folder, repo),
            Action::FilledFromCurl => state.toast("Filled in from the cURL command: method, URL, headers and body."),
            Action::CurlRefused(why) => state.toast_error(why),
            Action::ShowAuth(id) => {
                if let Some(t) = state.tab_mut(id) {
                    t.view.http_pane = crate::state::HttpPane::Auth;
                    t.view.grpc_pane = crate::state::GrpcPane::Auth;
                }
            }
            Action::OpenPalette => state.dialog = Some(crate::state::Dialog::Palette(Default::default())),
            Action::OpenShortcuts => state.dialog = Some(crate::state::Dialog::Shortcuts),
            Action::OpenDonate => state.dialog = Some(crate::state::Dialog::Donate),
            Action::SaveDonateQr => {
                // For scanning from the phone's gallery. Cancelled: the dialog stays.
                if let Some(path) = rfd::FileDialog::new().set_file_name("funnel-qris.jpg").save_file() {
                    match std::fs::write(&path, crate::ui::dialogs::donate::QRIS) {
                        Ok(()) => state.toast("QR image saved"),
                        Err(e) => state.toast_error(format!("Couldn't save {}: {e}", path.display())),
                    }
                }
            }
            Action::CloseDialog => {
                // A browser sign-in stops listening for the approval.
                self.cancel_sign_in(state);
                state.dialog = None
            }
            Action::Copy(text) => {
                ctx.copy_text(text);
                state.toast("Copied to clipboard");
            }
            Action::OpenDataFolder => crate::platform::reveal(&self.services.paths.data_dir),
            Action::OpenWorkspaceFolder => crate::platform::reveal(&state.workspace.path),
            Action::ChooseWorkspace => self.choose_workspace(state),
            Action::SwitchWorkspaceTo(path) => self.prepare_workspace_switch(state, path),
            Action::ConfirmSwitchWorkspace => self.confirm_workspace_switch(state),
            Action::ReloadWorkspace => self.reload_workspace(state),
            Action::SaveNow => self.flush(state),
            Action::Quit => {
                if self.may_quit(state) {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
    }

    /// Per-frame housekeeping: async results, schema checks, autosave, toasts.
    pub fn tick(&mut self, state: &mut AppState) {
        for event in self.runtime.drain() {
            self.apply_event(state, event);
        }
        self.refresh_schema(state);
        self.git_tick(state);
        self.update_tick(state);
        self.keep_tabs_meanwhile(state);
        self.refresh_load_preview(state);

        let revision = self.services.history.revision();
        if revision != state.history.revision || state.history.entries.is_empty() && revision == 0 {
            state.history.revision = revision;
            state.history.entries = self.services.history.list();
            if let Some(e) = self.services.history.take_write_error() {
                state.toast_error(format!("History couldn't be saved: {e}"));
            }
        }

        for tab in &mut state.tabs {
            if tab.is_dirty() && tab.preview {
                tab.preview = false;
            }
        }
        if state.tabs.iter().any(Tab::is_dirty) && state.dirty.since.is_none() {
            state.dirty.touch();
        }
        if state.dirty.is_due() {
            self.flush(state);
        }

        state.toasts.retain(|t| t.created.elapsed() < t.ttl);
    }

    /// Edits that can't be saved (a merge is open, the disk is full) would be lost by
    /// quitting: the first try says so, a second one within 10 s quits.
    pub fn may_quit(&mut self, state: &mut AppState) -> bool {
        let merging = state.git.merging();
        let locked = state.git.files_locked();
        if !locked {
            self.flush(state);
        }
        let unsaved = state.dirty.has_files()
            || !locked && state.dirty.envs
            || merging && state.tabs.iter().any(crate::state::Tab::is_dirty);
        // Git at work is waited for in `before_exit`.
        if !unsaved || locked && !merging {
            return true;
        }
        if state.quit_asked.is_some_and(|t| t.elapsed() < UNDO_WINDOW) {
            return true;
        }
        state.quit_asked = Some(Instant::now());
        state.toasts.push(crate::state::Toast {
            title: if merging {
                "Unsaved edits wait for the merge".into()
            } else {
                "Some edits couldn't be saved".into()
            },
            detail: Some(if merging {
                "Finish or abort the merge in Git to save them. Quit again to leave without them.".into()
            } else {
                "Check the disk and the folder's permissions. Quit again to leave without them.".into()
            }),
            undo: None,
            action: None,
            created: Instant::now(),
            ttl: UNDO_WINDOW,
            error: true,
            links: Vec::new(),
            note: None,
        });
        false
    }

    /// Leaving: a Git operation that is changing the workspace finishes
    /// first (up to 20 s), so edits made meanwhile are saved on top of it;
    /// a report being written finishes too (up to 10 s).
    pub fn before_exit(&mut self, state: &mut AppState) {
        let until = Instant::now() + Duration::from_secs(20);
        while state.git.busy.as_ref().is_some_and(crate::state::GitOp::changes_files) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
            for event in self.runtime.drain() {
                self.apply_event(state, event);
            }
        }
        // A report being written finishes too, so its file isn't left half done.
        let until = Instant::now() + Duration::from_secs(10);
        while !self.reports_saving.is_empty() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
            for event in self.runtime.drain() {
                self.apply_event(state, event);
            }
        }
        self.flush(state);
        self.keep_tabs_for_next_launch(state);
    }

    /// After Git changed the workspace (pull, switch, new branch, merge):
    /// read it again without writing first. Edits made meanwhile in open
    /// tabs stay as unsaved drafts on top of the new version; other edits
    /// made meanwhile (a rename in the tree…) were made to the old version
    /// and are left out, with a word about it.
    pub(super) fn reload_after_git(&mut self, state: &mut AppState) {
        let drafts: Vec<(funnel_domain::RequestId, funnel_domain::Request)> = state
            .tabs
            .iter()
            .filter(|t| t.is_dirty())
            .map(|t| (t.request_id, t.draft.clone()))
            .collect();
        let mut dropped =
            !state.dirty.collections.is_empty() || !state.dirty.suites.is_empty() || !state.dirty.loads.is_empty();
        state.dirty.collections.clear();
        state.dirty.suites.clear();
        state.dirty.loads.clear();
        // Tabs show the new version; their drafts come back below.
        for t in &mut state.tabs {
            t.draft = t.saved.clone();
        }
        self.load_from_disk(state);
        let (total, mut kept) = (drafts.len(), 0);
        for (id, draft) in drafts {
            if let Some(tab) = state.tabs.iter_mut().find(|t| t.request_id == id) {
                tab.draft = draft;
                kept += 1;
            }
        }
        if kept > 0 {
            state.dirty.touch();
        }
        // A tab whose request is gone (deleted, or its collection can't be
        // read now) closed with its draft: say so too.
        dropped |= kept < total;
        if dropped {
            state.toasts.push(crate::state::Toast {
                title: "Some edits made while Git was working were left out".into(),
                detail: Some(if kept < total {
                    "A request edited in a tab is gone after Git updated the files, or its collection can't be read now."
                        .into()
                } else {
                    "They changed the version from before Git updated the files. Edits in open tabs are kept.".into()
                }),
                undo: None,
                action: None,
                created: Instant::now(),
                ttl: Duration::from_secs(10),
                error: true,
                links: Vec::new(),
                note: None,
            });
        }
    }

    /// Save, and say whether it's safe to read the files again or to leave
    /// them: false (the reason was shown) when an edit couldn't be written.
    fn flush_or_stop(&mut self, state: &mut AppState) -> bool {
        self.flush(state);
        state.git.files_locked() || !state.dirty.has_files()
    }

    /// Write every pending change: tab drafts into collections, then files.
    pub fn flush(&mut self, state: &mut AppState) {
        // While Git changes the workspace, edits wait in memory: writing
        // them now could clobber what Git is writing (see `reload_after_git`).
        if state.git.files_locked() {
            let waiting = state.tabs.iter().any(crate::state::Tab::is_dirty)
                || !state.dirty.collections.is_empty()
                || !state.dirty.suites.is_empty()
                || !state.dirty.loads.is_empty()
                || state.dirty.envs;
            if std::mem::take(&mut state.dirty.settings) {
                if let Err(e) = self.services.settings.save(&state.settings) {
                    state.toast_error(e.to_string());
                }
            }
            state.dirty.since = None;
            if waiting && state.status.kind == StatusKind::Normal {
                let when = if state.git.merging() {
                    "after the merge"
                } else {
                    "when Git is done"
                };
                state.set_status(format!("Edits are saved {when}"), StatusKind::Normal);
            }
            return;
        }
        let mut touched = Vec::new();
        for i in 0..state.tabs.len() {
            if !state.tabs[i].is_dirty() {
                continue;
            }
            let (cid, draft) = (state.tabs[i].collection, state.tabs[i].draft.clone());
            if let Some(slot) = state.collection_mut(cid).and_then(|c| c.find_request_mut(draft.id)) {
                *slot = draft.clone();
                touched.push(cid);
            }
            state.tabs[i].saved = draft;
        }
        for cid in touched {
            state.dirty.collections.insert(cid);
        }

        let mut errors = Vec::new();
        let wrote = !state.dirty.collections.is_empty()
            || !state.dirty.suites.is_empty()
            || !state.dirty.loads.is_empty()
            || state.dirty.envs;
        let mut ids = std::mem::take(&mut state.dirty.collections);
        save_each(&mut ids, &mut errors, |id| {
            state.collection(id).map_or(Ok(()), |c| self.services.workspace.save(c))
        });
        state.dirty.collections = ids;
        // Name the requests steps and load tests use, for people reading the files.
        let label = |state: &AppState, c: funnel_domain::CollectionId, r: funnel_domain::RequestId| {
            state
                .collection(c)
                .and_then(|c| c.find_request(r))
                .map(|r| format!("{} {}", r.badge(), r.name))
        };
        for id in state.dirty.suites.clone() {
            let names: Vec<Option<String>> = state
                .tests
                .suite(id)
                .map(|s| {
                    s.steps
                        .iter()
                        .map(|st| label(state, st.collection, st.request))
                        .collect()
                })
                .unwrap_or_default();
            if let Some(suite) = state.tests.suite_mut(id) {
                for (step, name) in suite.steps.iter_mut().zip(names) {
                    if let Some(name) = name {
                        step.request_name = name;
                    }
                }
            }
        }
        for id in state.dirty.loads.clone() {
            let name = state
                .tests
                .load
                .test(id)
                .and_then(|t| label(state, t.collection, t.request));
            if let (Some(test), Some(name)) = (state.tests.load.tests.iter_mut().find(|t| t.id == id), name) {
                test.request_name = name;
            }
        }
        let mut ids = std::mem::take(&mut state.dirty.suites);
        save_each(&mut ids, &mut errors, |id| {
            let suite = state.tests.suite(id);
            suite.map_or(Ok(()), |s| self.services.tests.save_suite(s))
        });
        state.dirty.suites = ids;
        let mut ids = std::mem::take(&mut state.dirty.loads);
        save_each(&mut ids, &mut errors, |id| {
            let test = state.tests.load.test(id);
            test.map_or(Ok(()), |t| self.services.load.save_test(t))
        });
        state.dirty.loads = ids;
        if std::mem::take(&mut state.dirty.envs) {
            state.dirty.names = true;
            if let Err(e) = self.services.environments.save(&state.envs) {
                errors.push(e.to_string());
                state.dirty.envs = true;
            }
        }
        // Names (never values) go to the workspace so the team sees them.
        if std::mem::take(&mut state.dirty.names) {
            if let Err(e) = self.services.workspace.save_env_template(&state.envs) {
                errors.push(e.to_string());
                state.dirty.names = true;
            }
        }
        if std::mem::take(&mut state.dirty.settings) {
            if let Err(e) = self.services.settings.save(&state.settings) {
                errors.push(e.to_string());
                state.dirty.settings = true;
            }
        }
        // What failed stays unsaved and is tried again.
        state.dirty.since = (!errors.is_empty()).then(|| Instant::now() + Duration::from_secs(30));
        // The Changes list follows what was just saved.
        if wrote {
            self.git_refresh(state);
        }
        match errors.first() {
            Some(e) => state.toast_error(e.clone()),
            None if state.status.kind == StatusKind::Normal => state.set_status("Autosaved", StatusKind::Normal),
            None => {}
        }
    }

    fn apply_event(&mut self, state: &mut AppState, event: AppEvent) {
        match event {
            AppEvent::Progress { tab, job, phase } => requests::on_progress(state, tab, job, phase),
            AppEvent::Finished { tab, job, result } => {
                requests::on_finished(state, tab, job, result, self.services.scripts.as_ref())
            }
            AppEvent::WsConnected { tab, attempt, result } => requests::on_ws_connected(state, tab, attempt, result),
            AppEvent::Ws { tab, attempt, event } => requests::on_ws_event(state, tab, attempt, event),
            AppEvent::SchemaReloaded { file, address, result } => self.on_schema_reloaded(state, file, address, result),
            AppEvent::Reflected {
                job,
                address,
                tls,
                result,
            } => self.on_reflected(state, job, address, tls, result),
            AppEvent::Tool(event) => self.on_tool_event(state, event),
            AppEvent::Update(event) => self.on_update_event(state, event),
            AppEvent::CloneBranches { url, result } => self.on_clone_branches(state, url, result),
            AppEvent::ReportSaved(saved) => self.on_report_saved(state, *saved),
            AppEvent::TestProgress { job, run, done, writes } => self.on_test_progress(state, job, run, done, writes),
            AppEvent::LoadProgress { job, run, done } => self.on_load_progress(state, job, run, done),
            AppEvent::GitSnapshot { job, result } => self.on_git_snapshot(state, job, result),
            AppEvent::GitDone { op, result } => self.on_git_done(state, op, result),
            AppEvent::DeviceCode { job, result } => self.on_device_code(state, job, result),
            AppEvent::SignedIn { job, result } => self.on_signed_in(state, job, result),
            AppEvent::Repos { key, result } => self.on_repos(state, key, result),
            AppEvent::ServerChecked { url, result } => self.on_server_checked(state, url, result),
            AppEvent::AccountsChecked(expired) => self.on_accounts_checked(state, expired),
        }
    }

    /// Close asked for by hand. While Git holds the workspace files a tab's
    /// edits can't be saved yet, so that tab stays open instead of losing them.
    fn close_asked(&mut self, state: &mut AppState, close: impl Fn(usize, &Tab) -> bool) {
        let waits = |t: &Tab| t.is_dirty() && t.example.is_none();
        let kept = if state.git.files_locked() {
            (state.tabs.iter().enumerate())
                .filter(|(i, t)| close(*i, t) && waits(t))
                .count()
        } else {
            0
        };
        if kept == 0 {
            return self.close_tabs(state, close);
        }
        self.close_tabs(state, |i, t| close(i, t) && !waits(t));
        let when = if state.git.merging() {
            "after the merge"
        } else {
            "when Git is done"
        };
        state.toast(match kept {
            1 => format!("That tab stays open: its edits are saved {when}."),
            n => format!("{n} tabs stay open: their edits are saved {when}."),
        });
    }

    fn close_tabs(&mut self, state: &mut AppState, close: impl Fn(usize, &Tab) -> bool) {
        self.flush(state);
        let active_id = state.active_tab().map(|t| t.id);
        let active_at = state.active;
        // The tabs that stay left of the active one: where its neighbour ends up.
        let mut kept_before = 0;
        let mut idx = 0;
        let mut closed = Vec::new();
        let mut cancelled = false;
        state.tabs.retain_mut(|t| {
            let remove = close(idx, t);
            if !remove && active_at.is_some_and(|a| idx < a) {
                kept_before += 1;
            }
            idx += 1;
            if remove && t.example.is_none() {
                closed.push((t.collection, t.draft.id));
            }
            if remove {
                if let crate::state::RunState::Sending { handle, .. } = &t.view.run {
                    handle.abort();
                    cancelled = true;
                }
                if let Some(c) = &t.view.ws.conn {
                    c.close();
                }
            }
            !remove
        });
        // The active tab closed: the one on its right takes its place (or the
        // one on its left, at the end), as in a browser. It used to be the
        // last tab, a jump across the whole strip.
        state.active = active_id
            .and_then(|id| state.tab_index(id))
            .or_else(|| (!state.tabs.is_empty()).then(|| kept_before.min(state.tabs.len() - 1)));
        state.sync_tree_selection();
        if cancelled {
            state.set_status("Request cancelled", StatusKind::Normal);
        }
        if !closed.is_empty() {
            let title = match closed.len() {
                1 => "Tab closed".to_string(),
                n => format!("{n} tabs closed"),
            };
            state.closed_tabs.push(closed);
            // The last 10 closes are enough to undo a slip.
            if state.closed_tabs.len() > 10 {
                state.closed_tabs.remove(0);
            }
            state.toasts.push(crate::state::Toast {
                title,
                detail: None,
                undo: None,
                action: Some(("Reopen".into(), Action::ReopenClosedTab)),
                created: Instant::now(),
                ttl: Duration::from_secs(5),
                error: false,
                links: Vec::new(),
                note: None,
            });
        }
    }

    /// Open again the tabs closed last; ones whose request is gone are skipped.
    fn reopen_closed_tab(&mut self, state: &mut AppState) {
        let Some(closed) = state.closed_tabs.pop() else {
            return;
        };
        let mut opened = 0;
        for (_, request) in closed {
            let holder = state.collections.iter().find(|c| c.find_request(request).is_some());
            if let Some(collection) = holder.map(|c| c.id) {
                self.open_request(state, collection, request, false);
                opened += 1;
            }
        }
        if opened == 0 {
            state.toast_error("That request isn't there any more.");
        }
    }

    pub(super) fn open_request(
        &mut self,
        state: &mut AppState,
        collection: funnel_domain::CollectionId,
        request: funnel_domain::RequestId,
        preview: bool,
    ) {
        state.section = Section::Collections;
        state.tree.selected = Some(request);
        state.tree.selected_example = None;
        if let Some(i) = state.tabs.iter().position(|t| t.request_id == request) {
            if !preview {
                state.tabs[i].preview = false;
            }
            state.active = Some(i);
            return;
        }
        let Some(req) = state
            .collection(collection)
            .and_then(|c| c.find_request(request))
            .cloned()
        else {
            return;
        };
        let id = state.next_tab_id();
        let tab = Tab::new(id, collection, req, preview);
        // A single click replaces the current preview tab instead of piling up.
        if preview {
            if let Some(i) = state
                .tabs
                .iter()
                .position(|t| t.preview && !t.is_dirty() && !t.is_sending())
            {
                state.tabs[i] = tab;
                state.active = Some(i);
                return;
            }
        }
        state.tabs.push(tab);
        state.active = Some(state.tabs.len() - 1);
    }

    fn cycle_env(&mut self, state: &mut AppState) {
        let envs = &state.envs.environments;
        if envs.is_empty() {
            state.toast("No environments yet. Create one in Env.");
            return;
        }
        let next = match state.envs.active.and_then(|a| envs.iter().position(|e| e.id == a)) {
            Some(i) => envs[(i + 1) % envs.len()].id,
            None => envs[0].id,
        };
        env_page::use_env(state, Some(next));
    }
}

/// Actions that write workspace files straight away rather than through
/// `flush`, which waits while Git changes them.
fn writes_workspace_now(state: &AppState, action: &Action) -> bool {
    use crate::state::{DeleteTarget, RenameTarget};
    match action {
        Action::SaveResponseAsExample(_)
        | Action::DeleteExample { .. }
        | Action::ApplyImport
        | Action::ReloadSchema(_) => true,
        Action::ConfirmDelete => {
            matches!(&state.dialog, Some(Dialog::Delete(d)) if matches!(d.target, DeleteTarget::Collection(_)))
        }
        Action::ConfirmRename => {
            matches!(&state.dialog, Some(Dialog::Rename(d)) if matches!(d.target, RenameTarget::Example { .. }))
        }
        _ => false,
    }
}

/// `base`, or `base 2`, `base 3`, … whichever is free first.
fn free_name(base: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(base) {
        return base.to_string();
    }
    (2..)
        .map(|i| format!("{base} {i}"))
        .find(|n| !taken(n))
        .expect("some name is free")
}

/// Seconds elapsed, for the live "1.2 s" counters.
pub fn elapsed_label(since: Instant) -> String {
    funnel_domain::response::format_ms(since.elapsed().as_secs_f64() * 1000.0)
}

pub const UNDO_WINDOW: Duration = Duration::from_secs(10);

/// Move the tab at `from` so it ends up at `to`; the same tab stays active.
fn move_tab(state: &mut AppState, from: usize, to: usize) {
    if from >= state.tabs.len() || from == to {
        return;
    }
    let active = state.active_tab().map(|t| t.id);
    let tab = state.tabs.remove(from);
    state.tabs.insert(to.min(state.tabs.len()), tab);
    state.active = active.and_then(|id| state.tabs.iter().position(|t| t.id == id));
}
/// Save each item; those that fail stay in `ids`.
fn save_each<T: Copy + Eq + std::hash::Hash>(
    ids: &mut std::collections::HashSet<T>,
    errors: &mut Vec<String>,
    save: impl Fn(T) -> funnel_application::ports::StorageResult<()>,
) {
    ids.retain(|id| match save(*id) {
        Ok(()) => false,
        Err(e) => {
            errors.push(e.to_string());
            true
        }
    });
}

/// A controller over `home`; secrets stay in memory.
#[cfg(test)]
fn test_app(home: &std::path::Path) -> (Controller, AppState) {
    let paths = funnel_infrastructure::AppPaths::in_folder(home);
    let (services, settings, _) = crate::build_services(paths, true);
    let runtime = crate::runtime::Runtime::new(egui::Context::default());
    let mut state = AppState::new(Vec::new(), Default::default(), settings, String::new());
    state.workspace.path = services.paths.workspace_dir.clone();
    (Controller::new(services, runtime), state)
}

#[cfg(test)]
mod save_tests {
    #[test]
    fn what_cant_be_saved_stays_unsaved() {
        let mut ids = std::collections::HashSet::from([1, 2, 3]);
        let mut errors = Vec::new();
        super::save_each(&mut ids, &mut errors, |id| match id {
            2 => Err(funnel_application::ports::StorageError("disk full".into())),
            _ => Ok(()),
        });
        assert_eq!(
            (ids.into_iter().collect::<Vec<_>>(), errors),
            (vec![2], vec!["disk full".to_string()])
        );
    }
}
