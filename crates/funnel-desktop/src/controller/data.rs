//! Creating, importing, renaming and deleting things — with Undo.

use super::{Controller, UNDO_WINDOW};
use crate::actions::{DropPlace, NewKind};
use crate::runtime::AppEvent;
use crate::state::{
    AppState, DeleteDialog, DeleteTarget, Dialog, ImportDialog, ImportTarget, RenameDialog, RenameTarget, Section,
    TabId, Toast, Undo,
};
use funnel_application::import::{ImportFile, SourceKind};
use funnel_application::sample;
use funnel_domain::{
    Collection, CollectionId, Folder, FolderId, HistoryId, HttpRequest, Node, NodeKey, Request, RequestError,
    RequestId, RequestKind, WsRequest,
};
use std::path::PathBuf;
use std::time::Instant;

impl Controller {
    /// The collection new things go into: the active tab's, else the first.
    fn target_collection(&mut self, state: &mut AppState) -> CollectionId {
        if let Some(cid) = state.active_tab().map(|t| t.collection) {
            return cid;
        }
        if let Some(c) = state.collections.first() {
            return c.id;
        }
        let c = Collection::new("My Collection");
        let id = c.id;
        state.collections.push(c);
        state.mark_collection_dirty(id);
        id
    }

    fn add_and_open(&mut self, state: &mut AppState, request: Request) {
        let cid = self.target_collection(state);
        let rid = request.id;
        if let Some(c) = state.collection_mut(cid) {
            c.nodes.push(Node::Request(request));
        }
        state.mark_collection_dirty(cid);
        self.open_request(state, cid, rid, false);
    }

    fn blank_http(state: &AppState) -> Request {
        let url = if state.envs.variables.iter().any(|v| v.name == "api") {
            "{{api}}/".to_string()
        } else {
            String::new()
        };
        Request::new(
            "New request",
            RequestKind::Http(HttpRequest {
                url,
                ..Default::default()
            }),
        )
    }

    fn blank_ws() -> Request {
        Request::new(
            "New WebSocket",
            RequestKind::WebSocket(WsRequest {
                url: "wss://".into(),
                ..Default::default()
            }),
        )
    }

    pub(super) fn new_http(&mut self, state: &mut AppState) {
        let request = Self::blank_http(state);
        self.add_and_open(state, request);
    }

    pub(super) fn new_ws(&mut self, state: &mut AppState) {
        self.add_and_open(state, Self::blank_ws());
    }

    /// "New …" from a tree row: created inside that folder, which is expanded
    /// so the new item is visible. Folders are named right away.
    pub(super) fn new_in(&mut self, state: &mut AppState, cid: CollectionId, folder: Option<FolderId>, kind: NewKind) {
        let node = match kind {
            NewKind::Http => Node::Request(Self::blank_http(state)),
            NewKind::WebSocket => Node::Request(Self::blank_ws()),
            NewKind::Folder => Node::Folder(Folder::new("New folder")),
        };
        let created = match &node {
            Node::Request(r) => RenameOrOpen::Open(r.id),
            Node::Folder(f) => RenameOrOpen::Rename(f.id),
        };
        let Some(c) = state.collection_mut(cid) else {
            return;
        };
        if !c.add_node(folder, node) {
            state.toast_error("That folder no longer exists.");
            return;
        }
        if let Some(fid) = folder {
            state.set_folder_collapsed(fid.to_string(), false);
        }
        state.mark_collection_dirty(cid);
        state.section = Section::Collections;
        match created {
            RenameOrOpen::Open(rid) => self.open_request(state, cid, rid, false),
            RenameOrOpen::Rename(fid) => self.ask_rename(
                state,
                RenameTarget::Folder {
                    collection: cid,
                    id: fid,
                },
            ),
        }
    }

    pub(super) fn duplicate(&mut self, state: &mut AppState, cid: CollectionId, id: RequestId) {
        let Some(copy) = state.collection_mut(cid).and_then(|c| c.duplicate_request(id)) else {
            return;
        };
        state.mark_collection_dirty(cid);
        self.open_request(state, cid, copy, false);
    }

    pub(super) fn new_folder(&mut self, state: &mut AppState) {
        let cid = self.target_collection(state);
        let folder = Folder::new("New folder");
        let fid = folder.id;
        if let Some(c) = state.collection_mut(cid) {
            c.nodes.push(Node::Folder(folder));
        }
        state.mark_collection_dirty(cid);
        state.section = Section::Collections;
        self.ask_rename(
            state,
            RenameTarget::Folder {
                collection: cid,
                id: fid,
            },
        );
    }

    pub(super) fn new_collection(&mut self, state: &mut AppState) {
        let c = Collection::new("New collection");
        let id = c.id;
        state.collections.push(c);
        state.mark_collection_dirty(id);
        state.section = Section::Collections;
        self.ask_rename(state, RenameTarget::Collection(id));
    }

    // ------------------------------------------------------------ import

    pub(super) fn open_import(&mut self, state: &mut AppState, files: Vec<PathBuf>) {
        let target = state
            .active_tab()
            .map(|t| t.collection)
            .or_else(|| state.collections.first().map(|c| c.id))
            .map(ImportTarget::Existing)
            .unwrap_or(ImportTarget::New);
        let mut dialog = ImportDialog {
            files: Vec::new(),
            sources: Vec::new(),
            paste: String::new(),
            pasted: None,
            target,
            new_name: "Imported".into(),
            server: Default::default(),
        };
        self.add_import_files(&mut dialog, files);
        state.dialog = Some(Dialog::Import(dialog));
    }

    fn add_import_files(&mut self, dialog: &mut ImportDialog, files: Vec<PathBuf>) {
        for f in files {
            if !dialog.files.contains(&f) {
                dialog.files.push(f);
            }
        }
        let inputs = dialog
            .files
            .iter()
            .map(|path| ImportFile {
                path: path.clone(),
                contents: if path.extension().is_some_and(|e| e == "proto") {
                    Ok(String::new()) // protox reads these itself
                } else {
                    std::fs::read_to_string(path)
                        .map(|t| funnel_domain::without_bom(&t).to_string())
                        .map_err(|e| format!("Can't read this file: {e}"))
                },
            })
            .collect();
        dialog.sources = self.services.import.detect(inputs);
    }

    /// An import isn't next to the .proto or above it: let the user point
    /// at the folder that has it, remember it, and read the files again.
    pub(super) fn choose_proto_folder(&mut self, state: &mut AppState) {
        let start = match &state.dialog {
            Some(Dialog::Import(d)) => d
                .files
                .iter()
                .find_map(|f| f.parent().map(std::path::Path::to_path_buf)),
            _ => None,
        };
        let mut picker = rfd::FileDialog::new().set_title("Choose the folder your .proto imports start from");
        if let Some(dir) = start {
            picker = picker.set_directory(dir);
        }
        let Some(folder) = picker.pick_folder() else {
            return;
        };
        self.add_proto_folder(state, folder);
    }

    pub(super) fn add_proto_folder(&mut self, state: &mut AppState, folder: PathBuf) {
        if !state.settings.proto_folders.contains(&folder) {
            state.settings.proto_folders.push(folder.clone());
            state.mark_settings_dirty();
        }
        self.services
            .requests
            .protos()
            .set_search_folders(state.settings.proto_folders.clone());
        if let Some(Dialog::Import(dialog)) = &mut state.dialog {
            self.add_import_files(dialog, Vec::new());
        }
        let name = folder
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        state.toast(format!("Imports are also looked for in {name}"));
    }

    pub(super) fn browse_import(&mut self, state: &mut AppState) {
        let picked = rfd::FileDialog::new()
            .add_filter(
                "Funnel can import",
                &["proto", "json", "yaml", "yml", "env", "txt", "sh"],
            )
            .add_filter("All files", &["*"])
            .pick_files();
        let Some(files) = picked else {
            return;
        };
        match &mut state.dialog {
            Some(Dialog::Import(dialog)) => self.add_import_files(dialog, files),
            _ => self.open_import(state, files),
        }
    }

    /// Read the services of the server typed in the Import dialog (reflection).
    pub(super) fn import_from_server(&mut self, state: &mut AppState) {
        let scope = state.envs.scope();
        let job = state.next_job_id();
        let Some(Dialog::Import(dialog)) = &mut state.dialog else {
            return;
        };
        let typed = dialog.server.address.trim().to_string();
        if typed.is_empty() || dialog.server.loading {
            return;
        }
        let address = scope.interpolate(&typed).0;
        let tls = dialog.server.tls;
        dialog.server.loading = true;
        dialog.server.job = job;
        let timeout = std::time::Duration::from_secs(state.settings.timeout_secs.max(1) as u64);
        let service = self.services.requests.clone();
        let emitter = self.runtime.emitter();
        self.runtime.spawn(async move {
            let result = service.reflect(&address, tls, timeout).await;
            emitter.emit(AppEvent::Reflected {
                job,
                address,
                tls,
                result,
            });
        });
    }

    /// From a gRPC tab: open Import with that tab's server and load it.
    pub(super) fn load_services_from_server(&mut self, state: &mut AppState, tab_id: TabId) {
        let Some(tab) = state.tab_mut(tab_id) else {
            return;
        };
        let RequestKind::Grpc(g) = &tab.draft.kind else {
            return;
        };
        let (address, tls) = (g.address.clone(), g.tls);
        let collection = tab.collection;
        self.open_import(state, Vec::new());
        if let Some(Dialog::Import(dialog)) = &mut state.dialog {
            dialog.target = ImportTarget::Existing(collection);
            dialog.server.address = address;
            dialog.server.tls = tls;
        }
        self.import_from_server(state);
    }

    pub(super) fn on_reflected(
        &mut self,
        state: &mut AppState,
        job: u64,
        address: String,
        tls: bool,
        result: Result<Vec<u8>, RequestError>,
    ) {
        // Only the answer the dialog waits for: not one for a dialog closed
        // or opened again meanwhile, nor an older Load services.
        let Some(Dialog::Import(dialog)) = &mut state.dialog else {
            return;
        };
        if !dialog.server.loading || dialog.server.job != job {
            return;
        }
        // Kept outside the workspace until Apply: cancelling leaves nothing
        // in it (or in Git), and a schema in use is never replaced.
        let source = match result {
            Ok(bytes) => {
                let dir = self.services.paths.data_dir.join("reflected");
                let kept = dir.join(format!("{}.binpb", file_safe(&address)));
                match std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(&kept, &bytes)) {
                    Ok(()) => self.services.import.detect_reflected(&address, tls, kept),
                    Err(e) => self.services.import.reflection_failed(&address, e.to_string()),
                }
            }
            Err(e) => self.services.import.reflection_failed(&address, e.sentence()),
        };
        dialog.server.loading = false;
        dialog.server.sources.retain(|s| s.title != address);
        dialog.server.sources.push(source);
    }

    /// Re-detect the paste box of the Import dialog.
    pub fn refresh_import_paste(&mut self, state: &mut AppState) {
        if let Some(Dialog::Import(dialog)) = &mut state.dialog {
            dialog.pasted = self.services.import.detect_text(&dialog.paste);
        }
    }

    pub fn import_summary(&self, dialog: &ImportDialog) -> String {
        let a = self.services.import.summarize(&dialog.sources);
        let b = self.services.import.summarize(dialog.pasted.as_slice());
        let s = self.services.import.summarize(&dialog.server.sources);
        funnel_application::import::ImportSummary {
            requests: a.requests + b.requests + s.requests,
            environments: a.environments + b.environments + s.environments,
            proto_files: a.proto_files + b.proto_files + s.proto_files,
            already_there: 0,
        }
        .sentence()
    }

    pub(super) fn apply_import(&mut self, state: &mut AppState) {
        let importable = match &state.dialog {
            Some(Dialog::Import(d)) => d
                .sources
                .iter()
                .chain(d.pasted.iter())
                .chain(d.server.sources.iter())
                .any(|s| s.is_importable()),
            _ => false,
        };
        // Nothing to import: keep the dialog open rather than create an empty collection.
        if !importable {
            return;
        }
        // A .env locked with a password: ask for it, then come back here.
        if self.import_needs_password(state) {
            return;
        }
        let Some(Dialog::Import(mut dialog)) = state.dialog.take() else {
            return;
        };
        // .proto files become one descriptor set inside the workspace, so the
        // requests work on any machine that has the workspace (e.g. via Git).
        let (workspace, protos) = (&self.services.workspace, self.services.requests.protos().clone());
        // A server's schema moves into the workspace now, not when it was loaded.
        self.services
            .import
            .store_reflected(&mut dialog.server.sources, |kept| {
                let bytes = std::fs::read(kept).ok()?;
                let stored = workspace.store_reflected(kept, &bytes)?;
                let _ = std::fs::remove_file(kept);
                Some(stored)
            });
        self.services.import.bundle_protos(&mut dialog.sources, |files| {
            workspace.bundle_protos(protos.as_ref(), files)
        });
        let cid = match &dialog.target {
            ImportTarget::Existing(id) if state.collection(*id).is_some() => *id,
            _ => {
                let name = if dialog.new_name.trim().is_empty() {
                    "Imported"
                } else {
                    dialog.new_name.trim()
                };
                let c = Collection::new(name);
                let id = c.id;
                state.collections.push(c);
                id
            }
        };
        let before: Vec<_> = state
            .collection(cid)
            .map(|c| c.requests().iter().map(|r| r.id).collect())
            .unwrap_or_default();
        let folders_before: Vec<_> = state
            .collection(cid)
            .map(|c| c.folders().into_iter().map(|(id, _, _)| id).collect())
            .unwrap_or_default();
        let envs_before = (state.envs.environments.len(), state.envs.variables.len());

        let mut summary = funnel_application::import::ImportSummary::default();
        {
            let AppState { collections, envs, .. } = state;
            let Some(collection) = collections.iter_mut().find(|c| c.id == cid) else {
                return;
            };
            for list in [
                &dialog.sources[..],
                dialog.pasted.as_slice(),
                &dialog.server.sources[..],
            ] {
                let s = self.services.import.apply(list, collection, envs);
                summary.requests += s.requests;
                summary.environments += s.environments;
                summary.proto_files += s.proto_files;
                summary.already_there += s.already_there;
            }
        }
        state.mark_collection_dirty(cid);
        if (state.envs.environments.len(), state.envs.variables.len()) != envs_before {
            state.mark_envs_dirty();
        }
        state.section = Section::Collections;
        let added = state
            .collection(cid)
            .and_then(|c| c.requests().into_iter().find(|r| !before.contains(&r.id)).map(|r| r.id));
        if let Some(rid) = added {
            self.open_request(state, cid, rid, false);
        }
        // A big import (many .proto files) arrives folded: only the folders
        // holding a request open in a tab (the one just opened) stay open.
        let open: Vec<RequestId> = state.tabs.iter().map(|t| t.request_id).collect();
        let fold = state
            .collection(cid)
            .map(|c| new_folded_folders(c, &folders_before, &open))
            .unwrap_or_default();
        for key in fold {
            state.set_folder_collapsed(key, true);
        }
        let text = summary.sentence().replacen("Adds", "Imported", 1);
        state.toast(text);
        self.flush(state);
    }

    pub(super) fn import_pasted(&mut self, state: &mut AppState, text: String) {
        match self.services.import.detect_text(&text) {
            Some(source) if source.kind == SourceKind::Curl && source.is_importable() => {
                let cid = self.target_collection(state);
                let before: Vec<_> = state
                    .collection(cid)
                    .map(|c| c.requests().iter().map(|r| r.id).collect())
                    .unwrap_or_default();
                {
                    let AppState { collections, envs, .. } = state;
                    if let Some(c) = collections.iter_mut().find(|c| c.id == cid) {
                        self.services.import.apply(std::slice::from_ref(&source), c, envs);
                    }
                }
                state.mark_collection_dirty(cid);
                state.welcome_paste.clear();
                let added = state
                    .collection(cid)
                    .and_then(|c| c.requests().into_iter().find(|r| !before.contains(&r.id)).map(|r| r.id));
                if let Some(rid) = added {
                    self.open_request(state, cid, rid, false);
                }
            }
            other => {
                self.open_import(state, Vec::new());
                if let Some(Dialog::Import(d)) = &mut state.dialog {
                    d.paste = text;
                    d.pasted = other;
                }
            }
        }
    }

    pub(super) fn create_sample(&mut self, state: &mut AppState) {
        let (collection, envs) = sample::create(&self.services.workspace);
        let cid = collection.id;
        let first = collection.requests().first().map(|r| r.id);
        state.collections.push(collection);
        state.mark_collection_dirty(cid);
        if state.envs.environments.is_empty() {
            state.envs = envs;
            state.mark_envs_dirty();
        }
        state.section = Section::Collections;
        if let Some(rid) = first {
            self.open_request(state, cid, rid, false);
        }
        self.flush(state);
        state.toast("Sample collection added — try Send");
    }

    pub(super) fn import_dotenv(&mut self, state: &mut AppState, env: funnel_domain::EnvironmentId) {
        let Some(path) = rfd::FileDialog::new().pick_file() else {
            return;
        };
        self.import_dotenv_from(state, env, path);
    }

    // ------------------------------------------------------------ history

    pub(super) fn resend(&mut self, state: &mut AppState, id: HistoryId) {
        if self.open_history(state, id) {
            if let Some(tab) = state.active_tab().map(|t| t.id) {
                self.send(state, tab, false);
            }
        }
    }

    pub(super) fn open_history(&mut self, state: &mut AppState, id: HistoryId) -> bool {
        let Some(entry) = self.services.history.get(id) else {
            return false;
        };
        let found = entry.request_id.and_then(|rid| {
            state
                .collections
                .iter()
                .find(|c| c.find_request(rid).is_some())
                .map(|c| (c.id, rid))
        });
        match found {
            Some((cid, rid)) => {
                self.open_request(state, cid, rid, false);
                true
            }
            None => {
                state.toast_error("That request no longer exists in a collection.");
                false
            }
        }
    }

    // ------------------------------------------------------------ delete

    pub(super) fn ask_delete(&mut self, state: &mut AppState, target: DeleteTarget) {
        let not_affected_req = "Not affected: other requests, environments and history.".to_string();
        let dialog = match &target {
            DeleteTarget::Request { collection, id } => {
                let Some(c) = state.collection(*collection) else { return };
                let Some(r) = c.find_request(*id) else { return };
                let mut place = vec![c.name.clone()];
                place.extend(c.folder_trail(*id).unwrap_or_default());
                let tests: Vec<String> = state
                    .tests
                    .suites
                    .iter()
                    .filter(|s| s.steps.iter().any(|st| st.request == *id))
                    .map(|s| s.name.clone())
                    .collect();
                DeleteDialog {
                    target: target.clone(),
                    title: format!("Delete \"{}\"?", r.name),
                    body: format!(
                        "This removes the request from {}. You can undo for 10 seconds, and its history is kept.",
                        place.join(" › ")
                    ),
                    impact: (!tests.is_empty())
                        .then(|| {
                            format!(
                                "Used by the test {} — that step will fail until you pick another request",
                                tests.join(", ")
                            )
                        })
                        .into_iter()
                        .collect(),
                    not_affected: not_affected_req,
                    also_reports: None,
                    confirm: "Delete request".into(),
                }
            }
            DeleteTarget::Folder { collection, id } => {
                let Some(c) = state.collection(*collection) else { return };
                let Some(f) = find_folder(&c.nodes, *id) else { return };
                DeleteDialog {
                    target: target.clone(),
                    title: format!("Delete \"{}\"?", f.name),
                    body: "This removes the folder and everything in it. You can undo for 10 seconds.".into(),
                    impact: vec![format!("{} requests inside will be removed", f.request_count())],
                    not_affected: "Not affected: .proto files on disk, environments and history.".into(),
                    also_reports: None,
                    confirm: "Delete folder".into(),
                }
            }
            DeleteTarget::Collection(id) => {
                let Some(c) = state.collection(*id) else { return };
                DeleteDialog {
                    target: target.clone(),
                    title: format!("Delete \"{}\"?", c.name),
                    body: "This removes the collection file from the workspace. You can undo for 10 seconds.".into(),
                    impact: vec![format!("{} requests will be removed", c.requests().len())],
                    not_affected: "Not affected: environments and history.".into(),
                    also_reports: None,
                    confirm: "Delete collection".into(),
                }
            }
            DeleteTarget::Environment(id) => {
                let Some(e) = state.envs.get(*id) else { return };
                DeleteDialog {
                    target: target.clone(),
                    title: format!("Delete \"{}\"?", e.name),
                    body: "Its variable values are removed. You can undo for 10 seconds.".into(),
                    impact: Vec::new(),
                    not_affected: "Not affected: requests, other environments and history.".into(),
                    also_reports: None,
                    confirm: "Delete environment".into(),
                }
            }
            DeleteTarget::LoadTest(id) => {
                let Some(t) = state.tests.load.test(*id) else { return };
                let runs = state.tests.load.runs.iter().filter(|r| r.test == *id).count();
                DeleteDialog {
                    target: target.clone(),
                    title: format!("Delete \"{}\"?", t.name),
                    body: "This removes the load test and its settings. You can undo for 10 seconds.".into(),
                    impact: (runs > 0)
                        .then(|| {
                            format!(
                                "{} stay readable under Recent runs",
                                crate::ui::kit::plural(runs, "report")
                            )
                        })
                        .into_iter()
                        .collect(),
                    not_affected: "Not affected: the request it sends, environments and history.".into(),
                    also_reports: (runs > 0).then_some(false),
                    confirm: "Delete load test".into(),
                }
            }
            DeleteTarget::TestSuite(id) => {
                let Some(s) = state.tests.suite(*id) else { return };
                let runs = state.tests.runs.iter().filter(|r| r.suite == *id).count();
                DeleteDialog {
                    target: target.clone(),
                    title: format!("Delete \"{}\"?", s.name),
                    body: "This removes the test and its steps. You can undo for 10 seconds.".into(),
                    impact: (runs > 0)
                        .then(|| {
                            format!(
                                "{} stay readable under Recent runs",
                                crate::ui::kit::plural(runs, "report")
                            )
                        })
                        .into_iter()
                        .collect(),
                    not_affected: "Not affected: the requests it uses, environments and history.".into(),
                    also_reports: (runs > 0).then_some(false),
                    confirm: "Delete test".into(),
                }
            }
            DeleteTarget::Report(run) => {
                let name = match run {
                    crate::actions::ReportRun::Load(id) => {
                        state.tests.load.run(*id).map(|r| format!("{} #{}", r.name, r.number))
                    }
                    crate::actions::ReportRun::Test(id) => {
                        state.tests.run(*id).map(|r| format!("{} #{}", r.suite_name, r.number))
                    }
                };
                let Some(name) = name else { return };
                DeleteDialog {
                    target: target.clone(),
                    title: format!("Delete the report \"{name}\"?"),
                    body: "Its numbers and, for a load test, every call it logged are removed. This can't be undone."
                        .into(),
                    impact: Vec::new(),
                    not_affected: "Not affected: the test, its other reports and History.".into(),
                    also_reports: None,
                    confirm: "Delete report".into(),
                }
            }
            DeleteTarget::AllReports => {
                let n = state.tests.runs.len() + state.tests.load.runs.len();
                if n == 0 {
                    return;
                }
                DeleteDialog {
                    target: target.clone(),
                    title: "Clear all reports?".into(),
                    body: "Every report under Recent runs is removed, with the calls load tests logged. This can't be undone.".into(),
                    impact: vec![crate::ui::kit::plural(n, "report")],
                    not_affected: "Not affected: the tests themselves and History.".into(),
                    also_reports: None,
                    confirm: "Clear all reports".into(),
                }
            }
            DeleteTarget::Variable(name) => {
                let uses = count_variable_uses(state, name);
                DeleteDialog {
                    target: target.clone(),
                    title: format!("Delete {{{{{name}}}}}?"),
                    body: "Its value is removed from every environment. You can undo for 10 seconds.".into(),
                    impact: (uses > 0)
                        .then(|| {
                            format!(
                                "Used in {} — they will show it as Missing",
                                crate::ui::kit::plural(uses, "request")
                            )
                        })
                        .into_iter()
                        .collect(),
                    not_affected: "Not affected: requests themselves, history.".into(),
                    also_reports: None,
                    confirm: "Delete variable".into(),
                }
            }
        };
        state.dialog = Some(Dialog::Delete(dialog));
    }

    pub(super) fn confirm_delete(&mut self, state: &mut AppState) {
        let Some(Dialog::Delete(dialog)) = state.dialog.take() else {
            return;
        };
        // Reports go for good (their call logs too): no Undo.
        match dialog.target {
            DeleteTarget::Report(run) => return self.delete_reports(state, &[run], "Deleted the report"),
            DeleteTarget::AllReports => {
                let all: Vec<_> = (state.tests.runs.iter().map(|r| crate::actions::ReportRun::Test(r.id)))
                    .chain(
                        state
                            .tests
                            .load
                            .runs
                            .iter()
                            .map(|r| crate::actions::ReportRun::Load(r.id)),
                    )
                    .collect();
                return self.delete_reports(state, &all, "Cleared all reports");
            }
            _ => {}
        }
        let with_reports = dialog.also_reports == Some(true);
        let (title, detail, undo) = match dialog.target {
            DeleteTarget::Request { collection, id } => {
                let Some(c) = state.collection_mut(collection) else {
                    return;
                };
                let undo = undo_of(c, NodeKey::Request(id));
                let Some((removed, _)) = c.remove_request(id) else {
                    return;
                };
                self.drop_tabs_for(state, |t| t.of_request() == id);
                state.mark_collection_dirty(collection);
                (format!("Deleted \"{}\"", removed.name), None, undo)
            }
            DeleteTarget::Folder { collection, id } => {
                let Some(c) = state.collection_mut(collection) else {
                    return;
                };
                let undo = undo_of(c, NodeKey::Folder(id));
                let name = find_folder(&c.nodes, id).map(|f| f.name.clone()).unwrap_or_default();
                c.remove_folder(id);
                let remaining: Vec<_> = c.requests().iter().map(|r| r.id).collect();
                self.drop_tabs_for(state, |t| {
                    t.collection == collection && !remaining.contains(&t.of_request())
                });
                state.mark_collection_dirty(collection);
                (format!("Deleted \"{name}\""), None, undo)
            }
            DeleteTarget::Collection(id) => {
                let Some(pos) = state.collections.iter().position(|c| c.id == id) else {
                    return;
                };
                let removed = state.collections.remove(pos);
                self.drop_tabs_for(state, |t| t.collection == id);
                if let Err(e) = self.services.workspace.delete(id) {
                    state.toast_error(e.to_string());
                }
                (format!("Deleted \"{}\"", removed.name), None, Undo::Collection(removed))
            }
            DeleteTarget::Environment(id) => {
                let Some(removed) = RemovedEnvironment::take(&mut state.envs, id) else {
                    return;
                };
                let name = removed.environment.name.clone();
                state.mark_envs_dirty();
                (format!("Deleted \"{name}\""), None, Undo::Environment(removed))
            }
            DeleteTarget::LoadTest(id) => {
                if state.tests.load.is_running(id) {
                    state.toast_error("Stop the load test before deleting it.");
                    return;
                }
                let Some(pos) = state.tests.load.tests.iter().position(|t| t.id == id) else {
                    return;
                };
                let removed = state.tests.load.tests.remove(pos);
                if state.tests.load.selected == Some(id) {
                    state.tests.load.selected = None;
                    state.tests.load.report = None;
                }
                if let Err(e) = self.services.load.delete_test(id) {
                    state.toast_error(e.to_string());
                }
                if with_reports {
                    let runs: Vec<_> = state
                        .tests
                        .load
                        .runs
                        .iter()
                        .filter(|r| r.test == id)
                        .map(|r| crate::actions::ReportRun::Load(r.id))
                        .collect();
                    self.delete_reports(state, &runs, "");
                }
                (format!("Deleted \"{}\"", removed.name), None, Undo::LoadTest(removed))
            }
            DeleteTarget::TestSuite(id) => {
                if state.tests.is_running(id) {
                    state.toast_error("Stop the run before deleting this test.");
                    return;
                }
                let Some(pos) = state.tests.suites.iter().position(|s| s.id == id) else {
                    return;
                };
                let removed = state.tests.suites.remove(pos);
                if state.tests.selected == Some(id) {
                    state.tests.selected = None;
                    state.tests.report = None;
                }
                if let Err(e) = self.services.tests.delete_suite(id) {
                    state.toast_error(e.to_string());
                }
                if with_reports {
                    let runs: Vec<_> = state
                        .tests
                        .runs
                        .iter()
                        .filter(|r| r.suite == id)
                        .map(|r| crate::actions::ReportRun::Test(r.id))
                        .collect();
                    self.delete_reports(state, &runs, "");
                }
                (format!("Deleted \"{}\"", removed.name), None, Undo::Suite(removed))
            }
            DeleteTarget::Report(_) | DeleteTarget::AllReports => return,
            DeleteTarget::Variable(name) => {
                let Some(at) = state.envs.variables.iter().position(|v| v.name == name) else {
                    return;
                };
                let removed = state.envs.variables.remove(at);
                state.mark_envs_dirty();
                let uses = count_variable_uses(state, &name);
                let detail = (uses > 0).then(|| format!("{uses} requests now show it as missing"));
                (format!("Deleted {{{{{name}}}}}"), detail, Undo::Variable(at, removed))
            }
        };
        state.toasts.push(Toast {
            title,
            detail,
            undo: Some(undo),
            action: None,
            created: Instant::now(),
            ttl: UNDO_WINDOW,
            error: false,
            links: Vec::new(),
            note: None,
        });
        self.flush(state);
    }

    /// Remove reports from the lists and from disk; `said` is the toast (none when empty).
    fn delete_reports(&mut self, state: &mut AppState, runs: &[crate::actions::ReportRun], said: &str) {
        use crate::actions::ReportRun;
        let tests: Vec<_> = runs
            .iter()
            .filter_map(|r| match r {
                ReportRun::Test(id) => Some(*id),
                _ => None,
            })
            .collect();
        let loads: Vec<_> = runs
            .iter()
            .filter_map(|r| match r {
                ReportRun::Load(id) => Some(*id),
                _ => None,
            })
            .collect();
        state.tests.runs.retain(|r| !tests.contains(&r.id));
        state.tests.load.runs.retain(|r| !loads.contains(&r.id));
        // A report on screen that's gone: back to its test.
        if state.tests.report.is_some_and(|id| tests.contains(&id)) {
            state.tests.report = None;
        }
        if state.tests.load.report.is_some_and(|id| loads.contains(&id)) {
            state.tests.load.report = None;
        }
        let saved = [
            (!tests.is_empty()).then(|| self.services.tests.delete_runs(&tests)),
            (!loads.is_empty()).then(|| self.services.load.delete_runs(&loads)),
        ];
        for e in saved.into_iter().flatten().filter_map(Result::err) {
            state.toast_error(format!("The reports couldn't be deleted from disk: {e}"));
        }
        if !said.is_empty() {
            state.toast(said);
        }
    }

    /// Undo what one toast is about, or the newest thing that can be undone (the shortcut).
    pub(super) fn undo(&mut self, state: &mut AppState, toast: Option<Instant>) {
        let found = (state.toasts.iter()).rposition(|t| t.undo.is_some() && toast.is_none_or(|at| t.created == at));
        let Some(pos) = found else {
            return;
        };
        let toast = state.toasts.remove(pos);
        // Edits in open tabs first, so they aren't in the way.
        self.flush(state);
        match toast.undo {
            Some(Undo::Collection(snapshot)) => {
                let id = snapshot.id;
                match state.collections.iter_mut().find(|c| c.id == id) {
                    Some(c) => *c = snapshot,
                    None => state.collections.push(snapshot),
                }
                state.mark_collection_dirty(id);
            }
            Some(Undo::Node {
                collection,
                key,
                before,
            }) => {
                if !undo_node(state, collection, key, before) {
                    state.toast_error("Its collection no longer exists.");
                    return;
                }
            }
            Some(Undo::Moved {
                from,
                to,
                key,
                parent,
                index,
            }) => {
                if state.collection(from).is_none() {
                    state.toast_error("Its collection no longer exists.");
                    return;
                }
                if let Some(node) = state.collection_mut(to).and_then(|c| c.take(key)) {
                    undo_node(state, from, key, Some(Box::new((parent, index, node))));
                    state.mark_collection_dirty(to);
                    repair_references(state);
                }
            }
            Some(Undo::Environment(removed)) => {
                removed.put_back(&mut state.envs);
                state.mark_envs_dirty();
            }
            Some(Undo::Variable(at, variable)) => {
                let list = &mut state.envs.variables;
                if !list.iter().any(|v| v.name == variable.name) {
                    list.insert(at.min(list.len()), variable);
                    state.mark_envs_dirty();
                }
            }
            Some(Undo::History(cleared)) => match self.services.history.restore(cleared) {
                Ok(()) => state.toast("History is back"),
                Err(e) => state.toast_error(e.to_string()),
            },
            Some(Undo::Suite(suite)) => {
                let id = suite.id;
                match state.tests.suite_mut(id) {
                    Some(s) => *s = suite,
                    None => state.tests.suites.push(suite),
                }
                state.mark_suite_dirty(id);
            }
            Some(Undo::LoadTest(test)) => {
                let id = test.id;
                state.tests.load.tests.push(test);
                state.mark_load_dirty(id);
            }
            Some(Undo::File(path, bytes)) => {
                let restored = match bytes {
                    Some(b) => funnel_infrastructure::storage::write_atomic(&path, &b).map_err(|e| e.0),
                    None => std::fs::remove_file(&path).map_err(|e| e.to_string()),
                };
                if let Err(e) = restored {
                    state.toast_error(format!("Couldn't restore {}: {e}", path.display()));
                    return;
                }
                self.reload_from_disk(state);
                self.git_refresh(state);
            }
            Some(Undo::Files(files)) if self.git_wait_first(state) => {
                // Not now: keep the toast so Undo can be pressed again.
                state.toasts.push(Toast {
                    title: "Undo waits for Git".into(),
                    detail: Some("Press Undo again once Git is done.".into()),
                    undo: Some(Undo::Files(files)),
                    action: None,
                    created: Instant::now(),
                    ttl: UNDO_WINDOW,
                    error: false,
                    links: Vec::new(),
                    note: None,
                });
                return;
            }
            Some(Undo::Files(files)) => {
                let mut failed = false;
                for (path, bytes) in files {
                    let restored = match bytes {
                        Some(b) => funnel_infrastructure::storage::write_atomic(&path, &b).map_err(|e| e.0),
                        None => std::fs::remove_file(&path).map_err(|e| e.to_string()),
                    };
                    if let Err(e) = restored {
                        state.toast_error(format!("Couldn't restore {}: {e}", path.display()));
                        failed = true;
                    }
                }
                self.reload_from_disk(state);
                self.git_refresh(state);
                if failed {
                    // The error toasts say what didn't come back: no "Restored" under them.
                    self.flush(state);
                    return;
                }
            }
            None => {}
        }
        self.flush(state);
        state.toast("Restored");
    }

    fn drop_tabs_for(&mut self, state: &mut AppState, matches: impl Fn(&crate::state::Tab) -> bool) {
        let active = state.active_tab().map(|t| t.id);
        // A request that is deleted is no longer sent: as when its tab is closed.
        let mut cancelled = false;
        for t in state.tabs.iter().filter(|t| matches(t)) {
            if let crate::state::RunState::Sending { handle, .. } = &t.view.run {
                handle.abort();
                cancelled = true;
            }
            if let Some(c) = &t.view.ws.conn {
                c.close();
            }
        }
        if cancelled {
            state.set_status("Request cancelled", crate::state::StatusKind::Normal);
        }
        state.tabs.retain(|t| !matches(t));
        state.active = active
            .and_then(|id| state.tab_index(id))
            .or_else(|| (!state.tabs.is_empty()).then(|| state.tabs.len() - 1));
        state.sync_tree_selection();
    }

    // ------------------------------------------------------------ rename

    pub(super) fn ask_rename(&mut self, state: &mut AppState, target: RenameTarget) {
        let name = match &target {
            RenameTarget::Request { collection, id } => state
                .collection(*collection)
                .and_then(|c| c.find_request(*id))
                .map(|r| r.name.clone()),
            RenameTarget::Folder { collection, id } => state
                .collection(*collection)
                .and_then(|c| find_folder(&c.nodes, *id))
                .map(|f| f.name.clone()),
            RenameTarget::Collection(id) => state.collection(*id).map(|c| c.name.clone()),
            RenameTarget::Environment(id) => state.envs.get(*id).map(|e| e.name.clone()),
            RenameTarget::TestSuite(id) => state.tests.suite(*id).map(|s| s.name.clone()),
            RenameTarget::LoadTest(id) => state.tests.load.test(*id).map(|t| t.name.clone()),
            RenameTarget::Example { request, id } => crate::examples::examples_of(state, *request)
                .iter()
                .find(|e| e.id == *id)
                .map(|e| e.name.clone()),
        };
        if let Some(name) = name {
            state.dialog = Some(Dialog::Rename(RenameDialog { target, name }));
        }
    }

    pub(super) fn confirm_rename(&mut self, state: &mut AppState) {
        let Some(Dialog::Rename(dialog)) = state.dialog.take() else {
            return;
        };
        let name = dialog.name.trim().to_string();
        // Nothing to rename to: the dialog stays (its button is off meanwhile).
        if name.is_empty() {
            state.dialog = Some(Dialog::Rename(dialog));
            return;
        }
        if let RenameTarget::Environment(id) = dialog.target {
            let clash = state
                .envs
                .environments
                .iter()
                .any(|e| e.id != id && e.name.eq_ignore_ascii_case(&name));
            if clash {
                state.toast_error(format!(
                    "Another environment is already called \"{name}\". Names identify environments when they're shared."
                ));
                state.dialog = Some(Dialog::Rename(dialog));
                return;
            }
        }
        match dialog.target {
            RenameTarget::Request { collection, id } => {
                if let Some(r) = state.collection_mut(collection).and_then(|c| c.find_request_mut(id)) {
                    r.name = name.clone();
                }
                for tab in state.tabs.iter_mut().filter(|t| t.request_id == id) {
                    tab.draft.name = name.clone();
                    tab.saved.name = name.clone();
                }
                state.mark_collection_dirty(collection);
            }
            RenameTarget::Folder { collection, id } => {
                if let Some(c) = state.collection_mut(collection) {
                    if let Some(f) = find_folder_mut(&mut c.nodes, id) {
                        f.name = name;
                    }
                }
                state.mark_collection_dirty(collection);
            }
            RenameTarget::Collection(id) => {
                if let Some(c) = state.collection_mut(id) {
                    c.name = name;
                }
                state.mark_collection_dirty(id);
            }
            RenameTarget::Environment(id) => {
                if let Some(e) = state.envs.environments.iter_mut().find(|e| e.id == id) {
                    e.name = name;
                }
                state.mark_envs_dirty();
            }
            RenameTarget::TestSuite(id) => {
                if let Some(s) = state.tests.suite_mut(id) {
                    s.name = name;
                }
                state.mark_suite_dirty(id);
            }
            RenameTarget::LoadTest(id) => {
                if let Some(t) = state.tests.load.test_mut(id) {
                    t.name = name;
                }
                state.mark_load_dirty(id);
            }
            RenameTarget::Example { request, id } => {
                if let Err(e) = crate::examples::rename_example(state, request, &id, &name) {
                    state.toast_error(format!("Couldn't rename the example: {e}"));
                }
            }
        }
        self.flush(state);
    }
}

/// What puts `key` back as it is in `c` now.
pub(super) fn undo_of(c: &Collection, key: NodeKey) -> Undo {
    let before = c.locate(key).and_then(|(parent, index)| {
        let siblings = match parent {
            None => &c.nodes,
            Some(id) => &find_folder(&c.nodes, id)?.children,
        };
        Some(Box::new((parent, index, siblings.get(index)?.clone())))
    });
    Undo::Node {
        collection: c.id,
        key,
        before,
    }
}

/// False when the collection is gone. A folder that's gone: the top level.
fn undo_node(
    state: &mut AppState,
    collection: CollectionId,
    key: NodeKey,
    before: Option<Box<crate::state::NodePlace>>,
) -> bool {
    let Some(c) = state.collection_mut(collection) else {
        return false;
    };
    c.take(key);
    let mut back = Vec::new();
    if let Some((parent, index, node)) = before.map(|b| *b) {
        back = node.request_ids();
        let parent = parent.filter(|p| find_folder(&c.nodes, *p).is_some());
        c.insert(parent, index, node);
    }
    let requests: Vec<_> = back.iter().filter_map(|id| c.find_request(*id).cloned()).collect();
    // Open tabs show it, or their old version would be saved over it.
    for r in requests {
        for tab in state.tabs.iter_mut().filter(|t| t.request_id == r.id) {
            tab.draft = r.clone();
            tab.saved = r.clone();
        }
    }
    state.mark_collection_dirty(collection);
    true
}

/// A deleted environment with its values, to put back.
pub struct RemovedEnvironment {
    environment: funnel_domain::Environment,
    at: usize,
    active: bool,
    /// By variable.
    values: Vec<(String, String)>,
}

impl RemovedEnvironment {
    fn take(envs: &mut funnel_domain::EnvironmentSet, id: funnel_domain::EnvironmentId) -> Option<Self> {
        let at = envs.environments.iter().position(|e| e.id == id)?;
        let values = envs
            .variables
            .iter()
            .filter_map(|v| Some((v.name.clone(), v.values.get(&id)?.clone())))
            .collect();
        let removed = Self {
            environment: envs.environments[at].clone(),
            at,
            active: envs.active == Some(id),
            values,
        };
        envs.remove_environment(id);
        Some(removed)
    }

    fn put_back(self, envs: &mut funnel_domain::EnvironmentSet) {
        let id = self.environment.id;
        for (name, value) in self.values {
            if let Some(v) = envs.variables.iter_mut().find(|v| v.name == name) {
                v.values.insert(id, value);
            }
        }
        if self.active {
            envs.active = Some(id);
        }
        envs.environments
            .insert(self.at.min(envs.environments.len()), self.environment);
    }
}

pub fn find_folder(nodes: &[Node], id: funnel_domain::FolderId) -> Option<&Folder> {
    nodes.iter().find_map(|n| match n {
        Node::Folder(f) if f.id == id => Some(f),
        Node::Folder(f) => find_folder(&f.children, id),
        Node::Request(_) => None,
    })
}

fn find_folder_mut(nodes: &mut [Node], id: funnel_domain::FolderId) -> Option<&mut Folder> {
    for n in nodes {
        if let Node::Folder(f) = n {
            if f.id == id {
                return Some(f);
            }
            if let Some(found) = find_folder_mut(&mut f.children, id) {
                return Some(found);
            }
        }
    }
    None
}

/// Folders an import added that hold no request open in a tab: they start
/// closed. Folders that were there before keep how they were.
fn new_folded_folders(c: &Collection, before: &[funnel_domain::FolderId], open: &[RequestId]) -> Vec<String> {
    c.folders()
        .into_iter()
        .map(|(id, _, _)| id)
        .filter(|id| !before.contains(id))
        .filter(|id| {
            find_folder(&c.nodes, *id).is_some_and(|f| {
                !f.children
                    .iter()
                    .any(|n| open.iter().any(|r| n.contains(NodeKey::Request(*r))))
            })
        })
        .map(|id| id.to_string())
        .collect()
}

/// Requests that use `{{name}}` (also written `{{ name }}`, as sending
/// reads it), counting unsaved edits in open tabs.
pub fn count_variable_uses(state: &AppState, name: &str) -> usize {
    variable_uses(state, name).len()
}

pub fn variable_users(state: &AppState, name: &str) -> Vec<String> {
    variable_uses(state, name).into_iter().map(|(_, _, n)| n).collect()
}

/// Collection, request and name of every request that uses `{{name}}`.
pub fn variable_uses(state: &AppState, name: &str) -> Vec<(CollectionId, RequestId, String)> {
    let mut out = Vec::new();
    for c in &state.collections {
        for r in c.requests() {
            let request = state.tabs.iter().find(|t| t.request_id == r.id).map_or(r, |t| &t.draft);
            if mentions(request, name) {
                out.push((c.id, r.id, request.name.clone()));
            }
        }
    }
    out
}

fn mentions(request: &funnel_domain::Request, name: &str) -> bool {
    let inserted = |text: &str| {
        funnel_domain::variables::segments(text)
            .iter()
            .any(|s| matches!(s, funnel_domain::variables::Segment::Var { name: n, .. } if *n == name))
    };
    // `funnel.env.get("token")`
    let quoted = |text: &str| ['"', '\'', '`'].iter().any(|q| text.contains(&format!("{q}{name}{q}")));
    serde_json::to_string(&request.kind).is_ok_and(|text| inserted(&text))
        || [&request.scripts.before, &request.scripts.after]
            .iter()
            .any(|code| inserted(code) || quoted(code))
        || request.captures.iter().any(|c| c.variable.trim() == name)
}

impl Controller {
    /// Move a request or folder (drag & drop, "Move to"). Tabs and test
    /// steps keep pointing at the moved requests; Undo puts it back.
    pub(super) fn move_node(
        &mut self,
        state: &mut AppState,
        from: CollectionId,
        key: NodeKey,
        to: CollectionId,
        place: DropPlace,
    ) {
        if matches!(place, DropPlace::Before(t) | DropPlace::After(t) if t == key) {
            return;
        }
        let Some((parent, index)) = state.collection(from).and_then(|c| c.locate(key)) else {
            return;
        };
        let Some(node) = state.collection(from).and_then(|c| {
            let (parent, i) = c.locate(key)?;
            let siblings = match parent {
                None => &c.nodes,
                Some(fid) => &find_folder(&c.nodes, fid)?.children,
            };
            siblings.get(i).cloned()
        }) else {
            return;
        };
        // A folder can't go inside itself or one of its own subfolders.
        let lands_inside = match place {
            DropPlace::Into(Some(fid)) => node.contains(NodeKey::Folder(fid)),
            DropPlace::Before(t) | DropPlace::After(t) => node.contains(t),
            DropPlace::Into(None) => false,
        };
        if from == to && lands_inside {
            state.toast_error("A folder can't be moved into itself.");
            return;
        }
        let mut snapshots: Vec<Collection> = state.collection(from).cloned().into_iter().collect();
        if to != from {
            snapshots.extend(state.collection(to).cloned());
        }
        let Some(node) = state.collection_mut(from).and_then(|c| c.take(key)) else {
            return;
        };
        let name = match &node {
            Node::Request(r) => r.name.clone(),
            Node::Folder(f) => f.name.clone(),
        };
        let inserted = state.collection_mut(to).is_some_and(|c| {
            let target = match place {
                DropPlace::Into(parent) => c.children_mut(parent).map(|ch| (parent, ch.len())),
                DropPlace::Before(t) => c.locate(t),
                DropPlace::After(t) => c.locate(t).map(|(p, i)| (p, i + 1)),
            };
            target.is_some_and(|(parent, index)| c.insert(parent, index, node))
        });
        if !inserted {
            // Target vanished meanwhile: put everything back as it was.
            for s in snapshots {
                if let Some(c) = state.collection_mut(s.id) {
                    *c = s;
                }
            }
            state.toast_error("That place no longer exists.");
            return;
        }
        if let DropPlace::Into(Some(fid)) = place {
            state.set_folder_collapsed(fid.to_string(), false);
        }
        for id in [from, to] {
            state.mark_collection_dirty(id);
        }
        repair_references(state);
        let dest = match (place, state.collection(to)) {
            (DropPlace::Into(Some(fid)), Some(c)) => find_folder(&c.nodes, fid).map(|f| f.name.clone()),
            (_, Some(c)) if from != to => Some(c.name.clone()),
            _ => None,
        };
        state.toasts.push(Toast {
            title: match dest {
                Some(d) => format!("Moved \"{name}\" to {d}"),
                None => format!("Moved \"{name}\""),
            },
            detail: None,
            undo: Some(Undo::Moved {
                from,
                to,
                key,
                parent,
                index,
            }),
            action: None,
            created: Instant::now(),
            ttl: UNDO_WINDOW,
            error: false,
            links: Vec::new(),
            note: None,
        });
    }
}

/// After requests move between collections, point tabs and test steps at
/// the collection that now holds each request.
fn repair_references(state: &mut AppState) {
    let owner = |state: &AppState, id: RequestId| {
        state
            .collections
            .iter()
            .find(|c| c.find_request(id).is_some())
            .map(|c| c.id)
    };
    let fixes: Vec<(usize, CollectionId)> = state
        .tabs
        .iter()
        .enumerate()
        .filter_map(|(i, t)| {
            owner(state, t.request_id)
                .filter(|c| *c != t.collection)
                .map(|c| (i, c))
        })
        .collect();
    for (i, c) in fixes {
        state.tabs[i].collection = c;
    }
    let mut dirty = Vec::new();
    for si in 0..state.tests.suites.len() {
        for st in 0..state.tests.suites[si].steps.len() {
            let step = &state.tests.suites[si].steps[st];
            if let Some(c) = owner(state, step.request).filter(|c| *c != step.collection) {
                state.tests.suites[si].steps[st].collection = c;
                dirty.push(state.tests.suites[si].id);
            }
        }
    }
    for id in dirty {
        state.mark_suite_dirty(id);
    }
}

enum RenameOrOpen {
    Open(RequestId),
    Rename(FolderId),
}

/// `grpcb.in:9001` → `grpcb.in-9001`, for the stored descriptor set's file name.
fn file_safe(address: &str) -> String {
    address
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_brings_back_only_what_was_deleted() {
        let request = |name: &str| Request::new(name, RequestKind::Http(HttpRequest::default()));
        let (a, b) = (request("A"), request("B"));
        let mut c = Collection::new("Shop");
        let cid = c.id;
        c.nodes = vec![Node::Request(a.clone()), Node::Request(b.clone())];
        let mut state = AppState::new(vec![c], Default::default(), Default::default(), "me@host".into());

        let c = state.collection_mut(cid).unwrap();
        let Undo::Node { key, before, .. } = undo_of(c, NodeKey::Request(a.id)) else {
            panic!()
        };
        c.remove_request(a.id);
        // An edit made before Undo.
        c.find_request_mut(b.id).unwrap().name = "B edited".into();
        assert!(undo_node(&mut state, cid, key, before));
        let names: Vec<&str> = state
            .collection(cid)
            .unwrap()
            .requests()
            .iter()
            .map(|r| r.name.as_str())
            .collect();
        assert_eq!(names, ["A", "B edited"]);

        let staging = state.envs.add_environment("Staging");
        let qa = state.envs.add_environment("QA");
        state.envs.set_value(staging, "token", "s");
        let removed = RemovedEnvironment::take(&mut state.envs, staging).unwrap();
        state.envs.set_value(qa, "token", "captured since");
        removed.put_back(&mut state.envs);
        let token = &state.envs.variables[0];
        assert_eq!((token.value_in(staging), token.value_in(qa)), ("s", "captured since"));
        assert_eq!(state.envs.active, Some(staging));
        assert_eq!(state.envs.environments[0].id, staging);
    }

    #[test]
    fn a_script_or_a_capture_uses_a_variable_too() {
        let mut r = Request::new("r", RequestKind::Http(HttpRequest::default()));
        assert!(!mentions(&r, "token"));
        r.scripts.after = "funnel.env.set('token', 1)".into();
        assert!(mentions(&r, "token") && !mentions(&r, "tok"));
        r.scripts.after.clear();
        r.captures = vec![funnel_domain::env_save::EnvSave::new("token", "data.t")];
        assert!(mentions(&r, "token"));
    }

    #[test]
    fn imported_folders_start_closed_except_the_one_in_use() {
        let folder = |name: &str, children: Vec<Node>| {
            let mut f = Folder::new(name);
            f.children = children;
            Node::Folder(f)
        };
        let in_use = Request::new("InquiryBancass", RequestKind::Http(HttpRequest::default()));
        let other = Request::new("GetBICode", RequestKind::Http(HttpRequest::default()));
        let mut c = Collection::new("Business-Logic-v1");
        let old = folder("kept.proto", vec![]);
        let old_id = match &old {
            Node::Folder(f) => f.id,
            _ => unreachable!(),
        };
        c.nodes.push(old);
        let service = folder("BancassAccountClosingService", vec![Node::Request(in_use.clone())]);
        c.nodes.push(folder("bancass_closing.proto", vec![service]));
        c.nodes.push(folder(
            "bicode.proto",
            vec![folder("BICode", vec![Node::Request(other)])],
        ));
        let names = |keys: Vec<String>| -> Vec<String> {
            c.folders()
                .into_iter()
                .filter(|(id, _, _)| keys.contains(&id.to_string()))
                .map(|(_, n, _)| n)
                .collect()
        };
        let folded = new_folded_folders(&c, &[old_id], &[in_use.id]);
        assert_eq!(
            names(folded),
            ["bicode.proto", "bicode.proto › BICode"],
            "the file in use and its service stay open; the one from before is left alone"
        );
        let folded = new_folded_folders(&c, &[old_id], &[]);
        assert_eq!(names(folded).len(), 4, "nothing open: every new folder closed");
    }
}
