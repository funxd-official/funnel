use crate::ports::{CollectionRepository, ProtoRegistry, StorageResult};
use funnel_domain::environment::TemplateMerge;
use funnel_domain::{Collection, CollectionId, EnvironmentSet, EnvironmentTemplate, GrpcRequest, Node, RequestKind};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Use case: load and persist collections.
pub struct WorkspaceService {
    repo: Arc<dyn CollectionRepository>,
    /// The environment names as they were last shared or read here: what
    /// differs from them is what changed on this computer.
    shared_names: Mutex<Option<EnvironmentTemplate>>,
}

impl WorkspaceService {
    pub fn new(repo: Arc<dyn CollectionRepository>) -> Self {
        Self {
            repo,
            shared_names: Mutex::default(),
        }
    }

    pub fn load_all(&self) -> StorageResult<Vec<Collection>> {
        self.repo.load_all()
    }

    pub fn load_readable(&self) -> StorageResult<(Vec<Collection>, Vec<String>)> {
        self.repo.load_readable()
    }

    pub fn restore_from_git(&self, collection: Collection) -> StorageResult<Collection> {
        self.repo.restore_from_git(collection)
    }

    pub fn save(&self, collection: &Collection) -> StorageResult<()> {
        self.repo.save(collection)
    }

    pub fn delete(&self, id: CollectionId) -> StorageResult<()> {
        self.repo.delete(id)
    }

    pub fn store_proto(&self, file_name: &str, contents: &[u8]) -> StorageResult<std::path::PathBuf> {
        self.repo.store_proto(file_name, contents)
    }

    pub fn root(&self) -> &Path {
        self.repo.root()
    }

    /// Bring the team's environment names into `envs`. Nothing is written
    /// back (a name a teammate took out would come back), except the first
    /// file of a workspace.
    pub fn sync_env_template(&self, envs: &mut EnvironmentSet) -> StorageResult<TemplateMerge> {
        let Some(file) = self.repo.load_env_template()? else {
            self.save_env_template(envs)?;
            return Ok(TemplateMerge::default());
        };
        let added = envs.merge_template(&file);
        let now = envs.template();
        match &mut *self.shared_names.lock().expect("shared names") {
            Some(seen) => seen.catch_up(&file, &now),
            seen => *seen = Some(now),
        }
        Ok(added)
    }

    /// Share the names added, changed and taken out on this computer.
    pub fn save_env_template(&self, envs: &EnvironmentSet) -> StorageResult<()> {
        let now = envs.template();
        let mut seen = self.shared_names.lock().expect("shared names");
        if seen.as_ref() == Some(&now) {
            return Ok(());
        }
        let file = match self.repo.load_env_template()? {
            Some(file) => file.with_changes(&seen.clone().unwrap_or_default(), &now),
            None => now.clone(),
        };
        self.repo.save_env_template(&file)?;
        *seen = Some(now);
        Ok(())
    }

    /// `.proto` files from outside the workspace, kept inside it so a request
    /// needs nothing from this computer. They are copied as they are into
    /// `protos/<stem>/`, folders kept so their imports still resolve and Git
    /// shows readable diffs; the same files reuse that folder, different ones
    /// get `<stem>-2/`. When they can't be copied that way (no folder in
    /// common), one descriptor set `protos/<stem>.binpb` instead.
    /// Returns where `files` are inside the workspace.
    pub fn bundle_protos(&self, protos: &dyn ProtoRegistry, files: &[PathBuf]) -> Option<Vec<PathBuf>> {
        self.copy_protos(protos, files).or_else(|| {
            let bytes = protos.descriptor_set(files).ok()?;
            self.store_unique("", &stem_of(files), "binpb", &bytes).map(|p| vec![p])
        })
    }

    fn copy_protos(&self, protos: &dyn ProtoRegistry, files: &[PathBuf]) -> Option<Vec<PathBuf>> {
        if files.iter().any(|f| f.extension().is_some_and(|e| e != "proto")) {
            return None; // a descriptor set is bundled as one
        }
        let sources = protos.source_files(files).ok()?;
        let all: Vec<PathBuf> = sources.iter().map(|(p, _)| p.clone()).collect();
        let base = common_folder(&all)?;
        let stem = stem_of(files);
        for n in 1..100 {
            let dir = if n == 1 { stem.clone() } else { format!("{stem}-{n}") };
            let clash = sources.iter().any(|(path, bytes)| {
                relative(path, &base)
                    .and_then(|rel| self.repo.stored_proto(&format!("{dir}/{rel}")))
                    .is_some_and(|old| old != *bytes)
            });
            if clash {
                continue;
            }
            let mut stored = HashMap::new();
            for (path, bytes) in &sources {
                let rel = relative(path, &base)?;
                let at = self.repo.store_proto(&format!("{dir}/{rel}"), bytes).ok()?;
                stored.insert(path.clone(), at);
            }
            return files.iter().map(|f| stored.get(f).cloned()).collect();
        }
        None
    }

    /// A newer schema from the server over the file requests already use
    /// (Reload from server): every request on it gets the new one.
    pub fn replace_proto(&self, path: &Path, bytes: &[u8]) -> StorageResult<PathBuf> {
        let protos = self.root().join("protos");
        let rel = relative(path, &protos).ok_or_else(|| {
            crate::ports::StorageError(format!("{} isn't in the workspace's protos folder", path.display()))
        })?;
        self.repo.store_proto(&rel, bytes)
    }

    /// A server's schema (reflection), read from where the Import dialog kept
    /// it, stored as `protos/reflected/<name>` when the import is applied.
    pub fn store_reflected(&self, kept: &Path, bytes: &[u8]) -> Option<PathBuf> {
        let stem = kept
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "server".into());
        self.store_unique("reflected/", &stem, "binpb", bytes)
    }

    /// `protos/<folder><stem>.<ext>`, or `<stem>-2.<ext>`… when another file
    /// already has that name: an existing file is never replaced by a
    /// different one (requests may use it).
    fn store_unique(&self, folder: &str, stem: &str, ext: &str, bytes: &[u8]) -> Option<PathBuf> {
        for n in 1..100 {
            let name = if n == 1 {
                format!("{folder}{stem}.{ext}")
            } else {
                format!("{folder}{stem}-{n}.{ext}")
            };
            match self.repo.stored_proto(&name) {
                Some(existing) if existing != bytes => continue,
                _ => return self.repo.store_proto(&name, bytes).ok(),
            }
        }
        None
    }

    /// gRPC requests that point at `.proto` files outside the workspace get a
    /// copy inside it instead (see [`bundle_protos`](Self::bundle_protos)),
    /// so the shared YAML never needs a path from this computer. Returns the
    /// changed collections and the names of the copied files.
    pub fn adopt_external_protos(
        &self,
        collections: &mut [Collection],
        protos: &dyn ProtoRegistry,
    ) -> (Vec<CollectionId>, Vec<String>) {
        let root = self.root().to_path_buf();
        let mut bundled: HashMap<Vec<PathBuf>, Option<Vec<PathBuf>>> = HashMap::new();
        let (mut changed, mut copied) = (Vec::new(), Vec::new());
        for c in collections.iter_mut() {
            let mut touched = false;
            for_each_grpc(&mut c.nodes, &mut |g| {
                if g.proto_files.iter().all(|p| p.starts_with(&root)) {
                    return;
                }
                let target = bundled
                    .entry(g.proto_files.clone())
                    .or_insert_with(|| {
                        let path = self.bundle_protos(protos, &g.proto_files);
                        if path.is_some() {
                            if let Some(name) = g.proto_files.first().and_then(|f| f.file_name()) {
                                copied.push(name.to_string_lossy().into_owned());
                            }
                        }
                        path
                    })
                    .clone();
                if let Some(paths) = target {
                    g.proto_files = paths;
                    touched = true;
                }
            });
            if touched {
                changed.push(c.id);
            }
        }
        (changed, copied)
    }

    /// Bring collections from another workspace into this one: their stored
    /// proto files are copied and paths pointing into the old folder are
    /// moved to the new one. Paths outside the old workspace are kept.
    pub fn adopt(&self, from: &WorkspaceService, collections: &mut [Collection]) -> StorageResult<()> {
        self.repo.copy_protos_from(from.root())?;
        for c in collections.iter_mut() {
            rebase(&mut c.nodes, from.root(), self.root());
            self.repo.save(c)?;
        }
        Ok(())
    }
}

/// The first file's name without its extension (`orders` for `orders.proto`).
fn stem_of(files: &[PathBuf]) -> String {
    files
        .first()
        .and_then(|f| f.file_stem())
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.trim_matches('.').is_empty())
        .unwrap_or_else(|| "schema".into())
}

/// The deepest folder all `paths` are in; none when that is the disk's root
/// (copying from there would make paths no one can read).
fn common_folder(paths: &[PathBuf]) -> Option<PathBuf> {
    let mut base = paths.first()?.parent()?.to_path_buf();
    while !paths.iter().all(|p| p.starts_with(&base)) {
        base = base.parent()?.to_path_buf();
    }
    base.parent().is_some().then_some(base)
}

/// `path` under `base` with `/` between folders, the same on every system.
fn relative(path: &Path, base: &Path) -> Option<String> {
    let rel = path.strip_prefix(base).ok()?;
    let parts: Vec<String> = rel
        .components()
        .map(|c| match c {
            std::path::Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Option<_>>()?;
    (!parts.is_empty()).then(|| parts.join("/"))
}

fn for_each_grpc(nodes: &mut [Node], f: &mut impl FnMut(&mut GrpcRequest)) {
    for node in nodes {
        match node {
            Node::Folder(folder) => for_each_grpc(&mut folder.children, f),
            Node::Request(r) => {
                if let RequestKind::Grpc(g) = &mut r.kind {
                    f(g);
                }
            }
        }
    }
}

fn rebase(nodes: &mut [Node], from: &Path, to: &Path) {
    for node in nodes {
        match node {
            Node::Folder(f) => rebase(&mut f.children, from, to),
            Node::Request(r) => {
                if let RequestKind::Grpc(g) = &mut r.kind {
                    for p in &mut g.proto_files {
                        if let Ok(rel) = p.strip_prefix(from) {
                            *p = to.join(rel);
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::{ProtoSchema, SchemaIssue};
    use funnel_domain::Request;

    /// Stores protos in memory under `/ws/protos/`.
    #[derive(Default)]
    struct MemRepo(Mutex<HashMap<String, Vec<u8>>>);

    impl CollectionRepository for MemRepo {
        fn load_all(&self) -> StorageResult<Vec<Collection>> {
            Ok(Vec::new())
        }
        fn save(&self, _: &Collection) -> StorageResult<()> {
            Ok(())
        }
        fn delete(&self, _: CollectionId) -> StorageResult<()> {
            Ok(())
        }
        fn store_proto(&self, name: &str, bytes: &[u8]) -> StorageResult<PathBuf> {
            self.0.lock().unwrap().insert(name.into(), bytes.to_vec());
            Ok(Path::new("/ws/protos").join(name))
        }
        fn stored_proto(&self, name: &str) -> Option<Vec<u8>> {
            self.0.lock().unwrap().get(name).cloned()
        }
        fn load_env_template(&self) -> StorageResult<Option<EnvironmentTemplate>> {
            Ok(None)
        }
        fn save_env_template(&self, _: &EnvironmentTemplate) -> StorageResult<()> {
            Ok(())
        }
        fn copy_protos_from(&self, _: &Path) -> StorageResult<()> {
            Ok(())
        }
        fn root(&self) -> &Path {
            Path::new("/ws")
        }
    }

    /// The "compiled" schema is just the joined file paths.
    struct Joiner;

    impl ProtoRegistry for Joiner {
        fn load(&self, _: &[PathBuf]) -> Result<ProtoSchema, String> {
            unreachable!()
        }
        fn validate(&self, _: &[PathBuf], _: &str, _: &str, _: &str) -> Result<(), SchemaIssue> {
            Ok(())
        }
        fn example_message(&self, _: &[PathBuf], _: &str, _: &str) -> Result<String, String> {
            unreachable!()
        }
        fn descriptor_set(&self, files: &[PathBuf]) -> Result<Vec<u8>, String> {
            Ok(format!("{files:?}").into_bytes())
        }
    }

    fn grpc(files: &[&str]) -> Node {
        Node::Request(Request::new(
            "Call",
            RequestKind::Grpc(GrpcRequest {
                proto_files: files.iter().map(PathBuf::from).collect(),
                ..Default::default()
            }),
        ))
    }

    fn files(c: &Collection) -> Vec<Vec<PathBuf>> {
        c.requests()
            .iter()
            .filter_map(|r| match &r.kind {
                RequestKind::Grpc(g) => Some(g.proto_files.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_stem_of_dots_is_not_a_folder_name() {
        assert_eq!(stem_of(&["/a/orders.proto".into()]), "orders");
        assert_eq!(stem_of(&["/a/...proto".into()]), "schema");
    }

    #[test]
    fn outside_protos_are_copied_in_once_and_named_without_clashes() {
        let ws = WorkspaceService::new(Arc::new(MemRepo::default()));
        let mut a = Collection::new("A");
        a.nodes = vec![
            grpc(&["/Users/me/repo/timeout.proto"]),
            grpc(&["/Users/me/repo/timeout.proto"]),
            grpc(&["/ws/protos/hello.binpb"]),
        ];
        let mut b = Collection::new("B");
        // Same file name, different schema: must not overwrite A's copy.
        b.nodes = vec![grpc(&["/Users/me/other/timeout.proto"])];
        let untouched = Collection::new("C");

        let mut all = vec![a, b, untouched];
        let (changed, copied) = ws.adopt_external_protos(&mut all, &Joiner);

        assert_eq!(changed, vec![all[0].id, all[1].id]);
        assert_eq!(copied, ["timeout.proto", "timeout.proto"]);
        assert_eq!(
            files(&all[0]),
            [
                vec![PathBuf::from("/ws/protos/timeout.binpb")],
                vec![PathBuf::from("/ws/protos/timeout.binpb")],
                vec![PathBuf::from("/ws/protos/hello.binpb")],
            ]
        );
        assert_eq!(files(&all[1]), [vec![PathBuf::from("/ws/protos/timeout-2.binpb")]]);

        // Running it again changes nothing.
        let (changed, copied) = ws.adopt_external_protos(&mut all, &Joiner);
        assert!(changed.is_empty() && copied.is_empty());
    }

    /// Knows the .proto sources on disk: a file and what it imports.
    struct Sources;

    impl ProtoRegistry for Sources {
        fn load(&self, _: &[PathBuf]) -> Result<ProtoSchema, String> {
            unreachable!()
        }
        fn validate(&self, _: &[PathBuf], _: &str, _: &str, _: &str) -> Result<(), SchemaIssue> {
            Ok(())
        }
        fn example_message(&self, _: &[PathBuf], _: &str, _: &str) -> Result<String, String> {
            unreachable!()
        }
        fn descriptor_set(&self, files: &[PathBuf]) -> Result<Vec<u8>, String> {
            Ok(format!("{files:?}").into_bytes())
        }
        fn source_files(&self, files: &[PathBuf]) -> Result<Vec<(PathBuf, Vec<u8>)>, String> {
            let main = &files[0];
            // `orders/v1/orders.proto` imports `common/money.proto` from the repo's root.
            let root = main.ancestors().nth(3).unwrap_or(Path::new("/"));
            let tag = root.display().to_string();
            Ok(vec![
                (main.clone(), format!("orders in {tag}").into_bytes()),
                (root.join("common/money.proto"), b"money".to_vec()),
            ])
        }
    }

    #[test]
    fn proto_sources_are_copied_with_their_folders_and_imports() {
        let repo = Arc::new(MemRepo::default());
        let ws = WorkspaceService::new(repo.clone());
        let main = PathBuf::from("/Users/me/repo/orders/v1/orders.proto");
        let copied = ws.bundle_protos(&Sources, std::slice::from_ref(&main)).unwrap();
        assert_eq!(copied, [PathBuf::from("/ws/protos/orders/orders/v1/orders.proto")]);
        assert_eq!(
            repo.stored_proto("orders/common/money.proto").as_deref(),
            Some(&b"money"[..]),
            "the import is copied next to it, so it still resolves"
        );
        // The same files again: the same folder, nothing new.
        assert_eq!(ws.bundle_protos(&Sources, &[main]).unwrap(), copied);
        // Another orders.proto with other contents gets a folder of its own.
        let other = PathBuf::from("/Users/me/other/orders/v1/orders.proto");
        assert_eq!(
            ws.bundle_protos(&Sources, &[other]).unwrap(),
            [PathBuf::from("/ws/protos/orders-2/orders/v1/orders.proto")]
        );
        assert!(!repo.0.lock().unwrap().keys().any(|k| k.ends_with(".binpb")));
    }

    #[test]
    fn a_file_at_the_disks_root_is_bundled_as_a_descriptor_set() {
        let ws = WorkspaceService::new(Arc::new(MemRepo::default()));
        let at_root = PathBuf::from("/x/orders.proto");
        // Its import would sit at "/": no folder in common to copy from.
        assert_eq!(
            ws.bundle_protos(&Sources, &[at_root]).unwrap(),
            [PathBuf::from("/ws/protos/orders.binpb")]
        );
    }

    #[test]
    fn a_servers_schema_goes_to_reflected_and_never_replaces_another() {
        let repo = Arc::new(MemRepo::default());
        let ws = WorkspaceService::new(repo.clone());
        let kept = Path::new("/data/reflected/grpcb.in-9001.binpb");
        let first = ws.store_reflected(kept, b"v1").unwrap();
        assert_eq!(first, PathBuf::from("/ws/protos/reflected/grpcb.in-9001.binpb"));
        assert_eq!(
            ws.store_reflected(kept, b"v1").unwrap(),
            first,
            "the same schema is reused"
        );
        // The server changed: requests using v1 keep it.
        assert_eq!(
            ws.store_reflected(kept, b"v2").unwrap(),
            PathBuf::from("/ws/protos/reflected/grpcb.in-9001-2.binpb")
        );
        assert_eq!(
            repo.stored_proto("reflected/grpcb.in-9001.binpb").as_deref(),
            Some(&b"v1"[..])
        );
    }
}
