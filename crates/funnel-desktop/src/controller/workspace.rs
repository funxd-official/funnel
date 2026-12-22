//! Workspace folder (Settings › General): choose where collections and
//! tests live — typically a Git repo — and reload them after `git pull`.

use super::Controller;
use crate::state::{AppState, Dialog, SwitchWorkspaceDialog, WorkspaceInfo};
use funnel_domain::RequestKind;
use std::path::PathBuf;

impl Controller {
    pub(super) fn choose_workspace(&mut self, state: &mut AppState) {
        let picked = rfd::FileDialog::new()
            .set_title("Choose a workspace folder (e.g. a Git repository)")
            .set_directory(&state.workspace.path)
            .pick_folder();
        if let Some(path) = picked {
            self.prepare_workspace_switch(state, path);
        }
    }

    /// Look at the target folder, then ask before switching.
    pub(super) fn prepare_workspace_switch(&mut self, state: &mut AppState, path: PathBuf) {
        if state.workspace.from_env {
            state.toast_error("FUNNEL_WORKSPACE is set, so the workspace can't be changed here.");
            return;
        }
        if state.tests.running.is_some() || state.tests.load.running.is_some() {
            state.toast_error("Stop the running test before switching workspace.");
            return;
        }
        if self.git_wait_first(state) {
            return;
        }
        if path == state.workspace.path {
            state.toast("That folder is already the workspace.");
            return;
        }
        let parts = (self.services.open_workspace)(&path);
        let existing = (
            parts.workspace.load_all().map(|c| c.len()).unwrap_or(0),
            parts.tests.load_suites().0.len(),
        );
        let current = (state.collections.len(), state.tests.suites.len());
        state.dialog = Some(Dialog::SwitchWorkspace(SwitchWorkspaceDialog {
            git_branch: funnel_infrastructure::paths::git_info(&path).map(|(_, b)| b),
            // Bringing your work along is the expected default for an empty folder.
            copy: existing == (0, 0) && current != (0, 0),
            existing,
            current,
            path,
        }));
    }

    pub(super) fn confirm_workspace_switch(&mut self, state: &mut AppState) {
        let Some(Dialog::SwitchWorkspace(d)) = state.dialog.take() else {
            return;
        };
        self.switch_workspace(state, d.path, d.copy);
    }

    /// Switch repository: straight to another workspace (nothing copied).
    pub(super) fn switch_workspace_now(&mut self, state: &mut AppState, path: PathBuf) {
        if state.workspace.from_env {
            state.toast_error("FUNNEL_WORKSPACE is set, so the workspace can't be changed here.");
            return;
        }
        if state.tests.running.is_some() || state.tests.load.running.is_some() {
            state.toast_error("Stop the running test before switching workspace.");
            return;
        }
        if self.git_wait_first(state) {
            return;
        }
        self.switch_workspace(state, path, false);
    }

    fn switch_workspace(&mut self, state: &mut AppState, path: PathBuf, copy: bool) {
        let d = SwitchWorkspaceDialog {
            path,
            copy,
            existing: (0, 0),
            current: (0, 0),
            git_branch: None,
        };
        if !self.may_leave_workspace(state) {
            return;
        }
        let parts = (self.services.open_workspace)(&d.path);
        if d.copy {
            let mut collections = state.collections.clone();
            let copied = parts
                .workspace
                .adopt(&self.services.workspace, &mut collections)
                .and_then(|()| state.tests.suites.iter().try_for_each(|s| parts.tests.save_suite(s)))
                .and_then(|()| state.tests.load.tests.iter().try_for_each(|t| parts.load.save_test(t)))
                .and_then(|()| match parts.environments.load().0 {
                    e if e.environments.is_empty() && e.variables.is_empty() => {
                        parts.environments.save(&state.envs.for_workspace(None))
                    }
                    _ => Ok(()),
                });
            if let Err(e) = copied {
                state.toast_error(format!("Couldn't copy into the new workspace: {e}"));
                return;
            }
        }
        self.enter_workspace(state, parts, d.path.clone());
        state.settings.remember_workspace(&d.path);
        state.settings.workspace_dir = (d.path != self.services.paths.default_workspace()).then(|| d.path.clone());
        state.mark_settings_dirty();
        // Changes set aside when leaving this workspace come back.
        if let Some(root) = self.services.git.discover(&d.path) {
            match self.services.git.bring_back(&root) {
                Ok(true) => state.toast("Your uncommitted changes in this workspace are back."),
                Ok(false) => {}
                Err(e) => state.toast_error(e.0),
            }
        }
        state.git = crate::state::GitState {
            version: state.git.version.clone(),
            accounts: std::mem::take(&mut state.git.accounts),
            ..Default::default()
        };
        self.reload_workspace(state);
    }

    /// Everything is saved, so nothing of this workspace ends up in the next.
    pub(super) fn may_leave_workspace(&mut self, state: &mut AppState) -> bool {
        self.flush(state);
        if !state.dirty.has_files() && !state.dirty.envs {
            return true;
        }
        if state.git.files_locked() {
            self.files_wait_first(state);
        }
        false
    }

    /// The services of another workspace, and its environments.
    pub(super) fn enter_workspace(
        &mut self,
        state: &mut AppState,
        parts: crate::services::WorkspaceParts,
        dir: PathBuf,
    ) {
        self.services.workspace = parts.workspace;
        self.services.environments = parts.environments;
        self.services.tests = parts.tests;
        self.services.load = parts.load;
        self.services.paths.workspace_dir = dir;
        let (envs, problem) = self.services.environments.load();
        state.envs = envs;
        state.dirty.names = false;
        state.env_view = Default::default();
        if let Some(e) = problem {
            state.toast_error(e.to_string());
        }
        // An Undo of the workspace before would land in this one.
        state.toasts.retain(|t| t.undo.is_none());
    }

    /// Re-read collections and tests from the workspace folder, e.g. after
    /// `git pull` in a terminal.
    pub(super) fn reload_workspace(&mut self, state: &mut AppState) {
        if !self.reload_from_disk(state) {
            return;
        }
        let name = state
            .workspace
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        state.toast(format!(
            "Workspace {name}: {}, {}",
            crate::ui::kit::plural(state.collections.len(), "collection"),
            crate::ui::kit::plural(state.tests.suites.len(), "test"),
        ));
    }

    /// Read collections and tests again. Unsaved edits are saved first;
    /// open tabs show the version on disk, or close if it's gone.
    pub(super) fn reload_from_disk(&mut self, state: &mut AppState) -> bool {
        self.flush_or_stop(state) && self.load_from_disk(state)
    }

    /// Read collections, tests and load tests as they are on disk now.
    pub(super) fn load_from_disk(&mut self, state: &mut AppState) -> bool {
        // A file this version can't read (damaged, or written by a newer
        // Funnel) is left out, as at start-up; the rest still shows what's on
        // disk now, so nothing older gets saved over a teammate's changes.
        let (collections, mut problems) = match self.services.workspace.load_readable() {
            Ok(read) => read,
            Err(e) => {
                state.toast_error(format!("Some files couldn't be read: {e}"));
                return false;
            }
        };
        state.collections = collections;
        // Read again when next shown: Git or another workspace may have changed them.
        state.examples.clear();
        self.sync_tabs_with_collections(state);
        let (suites, bad) = self.services.tests.load_suites();
        state.tests.suites = suites;
        problems.extend(bad);
        if state.tests.selected.is_some_and(|id| state.tests.suite(id).is_none()) {
            state.tests.selected = None;
        }
        state.tests.report = None;
        let (load_tests, bad) = self.services.load.load_tests();
        state.tests.load.tests = load_tests;
        problems.extend(bad);
        state.toast_unreadable(&problems);
        if state
            .tests
            .load
            .selected
            .is_some_and(|id| state.tests.load.test(id).is_none())
        {
            state.tests.load.selected = None;
        }
        state.git.merge_on_disk = funnel_infrastructure::paths::merge_in_progress(&self.services.paths.workspace_dir);
        state.workspace = WorkspaceInfo::read(&self.services.paths);
        state.restore_tree();
        self.sync_env_template(state);
        self.adopt_external_protos(state);
        self.git_refresh(state);
        true
    }

    /// After collections changed underneath the tabs (reload, discard):
    /// every tab shows its request as it is now, or closes when it's gone.
    pub(super) fn sync_tabs_with_collections(&mut self, state: &mut AppState) {
        let mut gone = Vec::new();
        for (i, tab) in state.tabs.iter_mut().enumerate() {
            let found = state
                .collections
                .iter()
                .find_map(|c| c.find_request(tab.request_id).map(|r| (c.id, r.clone())));
            match found {
                Some((collection, request)) => {
                    tab.collection = collection;
                    tab.draft = request.clone();
                    tab.saved = request;
                }
                None => gone.push(i),
            }
        }
        if !gone.is_empty() {
            self.close_tabs(state, |i, _| gone.contains(&i));
        }
        state.sync_tree_selection();
    }

    /// Bring in the environment names the team shares through the
    /// workspace, and tell the user what to fill in.
    pub fn sync_env_template(&mut self, state: &mut AppState) {
        match self.services.workspace.sync_env_template(&mut state.envs) {
            Ok(added) if !added.is_empty() => {
                state.mark_envs_dirty();
                let mut parts = Vec::new();
                if !added.environments.is_empty() {
                    parts.push(crate::ui::kit::plural(added.environments.len(), "environment"));
                }
                if !added.variables.is_empty() {
                    parts.push(crate::ui::kit::plural(added.variables.len(), "variable"));
                }
                state.toasts.push(crate::state::Toast {
                    title: format!("{} from your team", parts.join(" and ")),
                    detail: Some("Add your own values in Env — they stay on this computer.".into()),
                    undo: None,
                    action: None,
                    created: std::time::Instant::now(),
                    ttl: std::time::Duration::from_secs(8),
                    error: false,
                    links: Vec::new(),
                    note: None,
                });
            }
            Ok(_) => {}
            Err(e) => state.toast_error(format!("Shared environment names couldn't be read: {e}")),
        }
    }

    /// Requests that use a `.proto` outside the workspace get a copy inside
    /// it, so the shared YAML holds no path from this computer.
    pub fn adopt_external_protos(&mut self, state: &mut AppState) {
        let protos = self.services.requests.protos().clone();
        let (changed, mut copied) = self
            .services
            .workspace
            .adopt_external_protos(&mut state.collections, protos.as_ref());
        if changed.is_empty() {
            return;
        }
        for id in &changed {
            state.mark_collection_dirty(*id);
        }
        // Open tabs follow, or autosave would write the old path back.
        for tab in &mut state.tabs {
            let Some(saved) = state
                .collections
                .iter()
                .find(|c| c.id == tab.collection)
                .and_then(|c| c.find_request(tab.request_id))
            else {
                continue;
            };
            if let RequestKind::Grpc(now) = &saved.kind {
                for r in [&mut tab.draft, &mut tab.saved] {
                    if let RequestKind::Grpc(g) = &mut r.kind {
                        g.proto_files = now.proto_files.clone();
                    }
                }
            }
        }
        copied.sort();
        copied.dedup();
        state.toasts.push(crate::state::Toast {
            title: format!("Copied {} into the workspace", copied.join(", ")),
            detail: Some("So your team can use it. After changing the .proto, import it again.".into()),
            undo: None,
            action: None,
            created: std::time::Instant::now(),
            ttl: std::time::Duration::from_secs(8),
            error: false,
            links: Vec::new(),
            note: None,
        });
    }
}

#[cfg(test)]
mod tests {
    use crate::state::DeleteTarget;
    use funnel_domain::{Collection, HttpRequest, Node, Request, RequestKind};

    fn request(name: &str) -> Request {
        Request::new(name, RequestKind::Http(HttpRequest::default()))
    }

    /// Every row of Changes can be put back, stays so, and Undo brings it back.
    #[test]
    fn discarded_changes_stay_discarded_until_undone() {
        fn wait(app: &mut super::Controller, state: &mut super::AppState) {
            for _ in 0..1000 {
                app.tick(state);
                if state.git.refreshing.is_none() && state.git.busy.is_none() {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("Git never finished");
        }
        type Change = fn(&mut super::AppState);
        let cases: [(&str, Change); 5] = [
            ("renamed", |s| {
                s.collections[0].name = "Toko".into();
                if let Node::Request(r) = &mut s.collections[0].nodes[0] {
                    r.name = "A2".into();
                }
            }),
            ("order", |s| s.collections[0].nodes.reverse()),
            ("hidden body", |s| {
                if let Node::Request(r) = &mut s.collections[0].nodes[0] {
                    if let RequestKind::Http(h) = &mut r.kind {
                        h.body.raw = "hidden".into();
                    }
                }
            }),
            ("folder", |s| {
                if let Node::Folder(f) = &mut s.collections[0].nodes[2] {
                    f.name = "G".into();
                }
            }),
            ("suite", |s| s.tests.suites[0].name = "Smoke 2".into()),
        ];
        for (case, change) in cases {
            let home = tempfile::tempdir().unwrap();
            let (mut app, mut state) = super::super::test_app(home.path());
            let ws = state.workspace.path.clone();
            std::fs::create_dir_all(&ws).unwrap();
            let git = |args: &[&str]| {
                let out = std::process::Command::new("git").args(args).current_dir(&ws).output();
                String::from_utf8(out.unwrap().stdout).unwrap()
            };
            git(&["init", "--quiet"]);
            git(&["config", "user.name", "a"]);
            git(&["config", "user.email", "a@b"]);
            let request = |n: &str| Node::Request(Request::new(n, RequestKind::Http(HttpRequest::default())));
            let mut shop = Collection::new("Shop");
            let mut folder = funnel_domain::Folder::new("F");
            folder.children.push(request("C"));
            shop.nodes = vec![request("A"), request("B"), Node::Folder(folder)];
            let (id, mut suite) = (shop.id, funnel_domain::testing::TestSuite::new("Smoke"));
            suite.iterations = 2;
            let sid = suite.id;
            state.collections.push(shop.clone());
            state.tests.suites.push(suite.clone());
            state.mark_collection_dirty(id);
            state.mark_suite_dirty(sid);
            app.flush(&mut state);
            app.sync_env_template(&mut state);
            git(&["add", "--all"]);
            git(&["commit", "--quiet", "--message", "one"]);
            app.git_start(&mut state);
            wait(&mut app, &mut state);

            change(&mut state);
            state.mark_collection_dirty(id);
            state.mark_suite_dirty(sid);
            app.flush(&mut state);
            let changed = (state.collections.clone(), state.tests.suites.clone());
            app.git_refresh(&mut state);
            wait(&mut app, &mut state);
            let keys: Vec<_> = state.git.changes().iter().map(|c| c.item.key.clone()).collect();
            assert_eq!(keys.len(), if case == "renamed" { 2 } else { 1 }, "{case}: {keys:?}");
            for key in &keys {
                app.git_discard(&mut state, key.clone());
                wait(&mut app, &mut state);
            }
            assert_eq!(state.collections, [shop.clone()], "{case}");
            assert_eq!(state.tests.suites, [suite.clone()], "{case}");
            assert_eq!(git(&["status", "--porcelain"]), "", "{case}");
            // Saving again changes nothing.
            state.mark_collection_dirty(id);
            app.flush(&mut state);
            assert_eq!(git(&["status", "--porcelain"]), "", "{case}");

            for _ in &keys {
                app.undo(&mut state, None);
                wait(&mut app, &mut state);
            }
            assert_eq!(
                (&state.collections, &state.tests.suites),
                (&changed.0, &changed.1),
                "{case}: Undo"
            );
        }
    }

    /// Nothing of the user's is lost, and nothing lands in the wrong place.
    #[test]
    fn edits_and_environments_stay_with_their_workspace() {
        let home = tempfile::tempdir().unwrap();
        let (mut c, mut state) = crate::controller::test_app(home.path());
        let (first, second) = (home.path().join("workspace"), home.path().join("b"));
        std::fs::create_dir_all(&second).unwrap();
        let (r, other) = (request("R"), request("Other"));
        let mut shop = Collection::new("Shop");
        let cid = shop.id;
        shop.nodes = vec![Node::Request(r.clone()), Node::Request(other.clone())];
        state.collections.push(shop);
        state.mark_collection_dirty(cid);
        let env = state.envs.add_environment("Client A");
        state.envs.set_value(env, "token", "secret-a");
        state.mark_envs_dirty();
        c.flush(&mut state);
        assert!(!state.dirty.has_files() && !state.dirty.envs);

        // The folder can't be written: the edit waits, and nothing that
        // would drop it goes on.
        let (folder, aside) = (first.join("collections"), first.join("aside"));
        std::fs::rename(&folder, &aside).unwrap();
        std::fs::write(&folder, "").unwrap();
        state.collection_mut(cid).unwrap().find_request_mut(r.id).unwrap().name = "Edited".into();
        state.mark_collection_dirty(cid);
        c.flush(&mut state);
        assert!(state.dirty.has_files());
        assert!(!c.reload_from_disk(&mut state));
        c.switch_workspace_now(&mut state, second.clone());
        assert_eq!(c.services.paths.workspace_dir, first);
        assert!(!c.may_quit(&mut state), "asks first");
        std::fs::remove_file(&folder).unwrap();
        std::fs::rename(&aside, &folder).unwrap();

        // Another workspace sees none of it.
        c.switch_workspace_now(&mut state, second.clone());
        assert_eq!(c.services.paths.workspace_dir, second);
        assert!(state.collections.is_empty() && state.envs.environments.is_empty());
        let shared = std::fs::read_to_string(second.join("environments.yaml")).unwrap_or_default();
        assert!(!shared.contains("Client A") && !shared.contains("token"), "{shared}");
        c.switch_workspace_now(&mut state, first);
        let names = |state: &crate::state::AppState| -> Vec<String> {
            let c = state.collection(cid).unwrap();
            c.requests().iter().map(|r| r.name.clone()).collect()
        };
        assert_eq!(names(&state), ["Edited", "Other"]);
        assert_eq!(state.envs.scope().get("token"), Some("secret-a"));

        // Undo keeps what was edited since the delete.
        c.ask_delete(
            &mut state,
            DeleteTarget::Request {
                collection: cid,
                id: r.id,
            },
        );
        c.confirm_delete(&mut state);
        assert_eq!(names(&state), ["Other"]);
        state
            .collection_mut(cid)
            .unwrap()
            .find_request_mut(other.id)
            .unwrap()
            .name = "Other 2".into();
        c.undo(&mut state, None);
        assert_eq!(names(&state), ["Edited", "Other 2"]);

        // Copied into an empty folder, values included.
        let copy = home.path().join("copy");
        std::fs::create_dir_all(&copy).unwrap();
        c.prepare_workspace_switch(&mut state, copy);
        c.confirm_workspace_switch(&mut state);
        assert_eq!(names(&state), ["Edited", "Other 2"]);
        assert_eq!(state.envs.scope().get("token"), Some("secret-a"));

        // A toast's own Undo brings back what that toast is about, not the newest delete.
        for id in [r.id, other.id] {
            c.ask_delete(&mut state, DeleteTarget::Request { collection: cid, id });
            c.confirm_delete(&mut state);
        }
        let first = state.toasts.iter().find(|t| t.undo.is_some()).map(|t| t.created);
        c.undo(&mut state, first);
        assert_eq!(names(&state), ["Edited"]);
        c.undo(&mut state, None);
        // Both are back. Undone oldest first, the second lands where it was when it was deleted: before the first.
        assert_eq!(names(&state), ["Other 2", "Edited"]);
    }
}
