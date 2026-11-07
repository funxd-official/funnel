//! Reload from server: read a gRPC schema from the server again and write it
//! over the descriptor set its requests use, without deleting anything (a
//! server deployed with a newer .proto no longer fails "Line 1").

use super::Controller;
use crate::runtime::AppEvent;
use crate::state::{AppState, StatusKind};
use funnel_domain::{CollectionId, FolderId, Node, RequestError, RequestKind};
use std::collections::BTreeSet;
use std::path::PathBuf;

/// Where Reload from server was asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReloadFrom {
    /// The ↻ in a gRPC tab, or the link under a schema error.
    Tab(crate::state::TabId),
    /// Every request in a folder (its right-click menu).
    Folder(CollectionId, FolderId),
}

/// One schema to read again: its file and a server that has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub file: PathBuf,
    pub address: String,
    pub tls: bool,
}

/// The schemas behind `from`, once each (requests sharing one file share a reload).
pub fn targets(state: &AppState, from: ReloadFrom) -> Vec<Target> {
    let mut out: Vec<Target> = Vec::new();
    let mut add = |g: &funnel_domain::GrpcRequest| {
        if let Some(file) = g.server_schema() {
            if !g.address.trim().is_empty() && !out.iter().any(|t| t.file == file) {
                out.push(Target {
                    file: file.to_path_buf(),
                    address: g.address.clone(),
                    tls: g.tls,
                });
            }
        }
    };
    match from {
        ReloadFrom::Tab(id) => {
            if let Some(RequestKind::Grpc(g)) = state.tabs.iter().find(|t| t.id == id).map(|t| &t.draft.kind) {
                add(g);
            }
        }
        ReloadFrom::Folder(collection, id) => {
            fn walk(nodes: &[Node], add: &mut impl FnMut(&funnel_domain::GrpcRequest)) {
                for n in nodes {
                    match n {
                        Node::Folder(f) => walk(&f.children, add),
                        Node::Request(r) => {
                            if let RequestKind::Grpc(g) = &r.kind {
                                add(g);
                            }
                        }
                    }
                }
            }
            if let Some(folder) = state
                .collection(collection)
                .and_then(|c| super::data::find_folder(&c.nodes, id))
            {
                walk(&folder.children, &mut add);
            }
        }
    }
    out
}

impl Controller {
    pub(super) fn reload_schema(&mut self, state: &mut AppState, from: ReloadFrom) {
        let targets = targets(state, from);
        if let (true, ReloadFrom::Tab(id)) = (targets.is_empty(), from) {
            // .proto sources: read the files again (the registry notices edits).
            if let Some(tab) = state.tabs.iter_mut().find(|t| t.id == id) {
                if let RequestKind::Grpc(g) = &tab.draft.kind {
                    // A server's schema with no address: nothing to ask.
                    if g.server_schema().is_some() {
                        state.toast_error("Type the server's address first, then reload.");
                        return;
                    }
                    if !g.proto_files.is_empty() {
                        tab.view.methods_from = None;
                        tab.view.schema_checked = None;
                        state.toast("Read the .proto files again.");
                        return;
                    }
                }
            }
        }
        if targets.is_empty() {
            state.toast_error("Only a schema loaded from a server can be reloaded. Import the .proto file again.");
            return;
        }
        let scope = state.envs.scope();
        let timeout = std::time::Duration::from_secs(state.settings.timeout_secs.max(1) as u64);
        for t in targets {
            let address = scope.interpolate(&t.address).0;
            state.set_status(format!("Reloading the schema from {address}…"), StatusKind::Busy);
            let service = self.services.requests.clone();
            let emitter = self.runtime.emitter();
            let tls = t.tls;
            let file = t.file;
            self.runtime.spawn(async move {
                let result = service.reflect(&address, tls, timeout).await;
                emitter.emit(AppEvent::SchemaReloaded { file, address, result });
            });
        }
    }

    pub(super) fn on_schema_reloaded(
        &mut self,
        state: &mut AppState,
        file: PathBuf,
        address: String,
        result: Result<Vec<u8>, RequestError>,
    ) {
        let bytes = match result {
            Ok(bytes) => bytes,
            Err(e) => {
                state.set_status("Couldn't reload the schema", StatusKind::Error);
                state.toast_error(format!("Couldn't reload from {address}: {}", e.sentence()));
                return;
            }
        };
        if std::fs::read(&file).is_ok_and(|old| old == bytes) {
            state.set_status("Ready", StatusKind::Normal);
            state.toast(format!("The schema from {address} is already up to date."));
            return;
        }
        let protos = self.services.requests.protos().clone();
        let methods = |f: &PathBuf| -> BTreeSet<String> {
            protos
                .load(std::slice::from_ref(f))
                .map(|s| {
                    s.services
                        .iter()
                        .flat_map(|svc| svc.methods.iter().map(move |m| format!("{}/{}", svc.name, m.name)))
                        .collect()
                })
                .unwrap_or_default()
        };
        // Git started changing the files meanwhile: write nothing now.
        if self.files_wait_first(state) {
            state.set_status("Ready", StatusKind::Normal);
            return;
        }
        let before = methods(&file);
        if let Err(e) = self.services.workspace.replace_proto(&file, &bytes) {
            state.set_status("Couldn't reload the schema", StatusKind::Error);
            state.toast_error(format!("Couldn't save the new schema: {e}"));
            return;
        }
        let after = methods(&file);
        // Open tabs on this schema read their methods and check their message again.
        for tab in state.tabs.iter_mut() {
            if let RequestKind::Grpc(g) = &tab.draft.kind {
                if g.server_schema() == Some(file.as_path()) {
                    tab.view.methods_from = None;
                    tab.view.schema_checked = None;
                }
            }
        }
        let added = after.difference(&before).count();
        let removed: Vec<&String> = before.difference(&after).collect();
        let what = match (added, removed.len()) {
            (0, 0) => "same methods, newer messages".to_string(),
            (a, 0) => format!("{a} method{} added", if a == 1 { "" } else { "s" }),
            (0, r) => format!("{r} method{} removed", if r == 1 { "" } else { "s" }),
            (a, r) => format!("{a} added, {r} removed"),
        };
        state.set_status("Schema reloaded", StatusKind::Normal);
        let mut toast_text = format!("Schema reloaded from {address} · {what}");
        if !removed.is_empty() {
            let names: Vec<&str> = removed.iter().map(|m| m.as_str()).take(3).collect();
            toast_text.push_str(&format!(" ({})", names.join(", ")));
        }
        state.toast(toast_text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use funnel_domain::{Collection, EnvironmentSet, Folder, GrpcRequest, Request, Settings};

    fn grpc(name: &str, files: &[&str], address: &str) -> Node {
        Node::Request(Request::new(
            name,
            RequestKind::Grpc(GrpcRequest {
                address: address.into(),
                proto_files: files.iter().map(PathBuf::from).collect(),
                ..Default::default()
            }),
        ))
    }

    #[test]
    fn a_folder_reloads_each_server_schema_once_and_skips_proto_sources() {
        let mut c = Collection::new("Briva");
        let mut folder = Folder::new("briva.proto");
        let fid = folder.id;
        folder.children = vec![
            grpc("A", &["/ws/protos/localhost-8081.binpb"], "localhost:8081"),
            grpc("B", &["/ws/protos/localhost-8081.binpb"], "localhost:8081"),
            grpc("C", &["/ws/protos/orders/orders.proto"], "localhost:9000"),
            grpc("D", &["/ws/protos/reflected/other.binpb"], ""),
        ];
        c.nodes.push(Node::Folder(folder));
        let cid = c.id;
        let state = AppState::new(
            vec![c],
            EnvironmentSet::default(),
            Settings::default(),
            "me@host".into(),
        );
        assert_eq!(
            targets(&state, ReloadFrom::Folder(cid, fid)),
            [Target {
                file: PathBuf::from("/ws/protos/localhost-8081.binpb"),
                address: "localhost:8081".into(),
                tls: false,
            }]
        );
    }
}
