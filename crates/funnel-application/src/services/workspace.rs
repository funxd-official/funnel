use crate::ports::{CollectionRepository, ProtoRegistry, StorageResult};
use funnel_domain::environment::TemplateMerge;
use funnel_domain::{Collection, CollectionId, EnvironmentSet, GrpcRequest, Node, RequestKind};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Use case: load and persist collections.
pub struct WorkspaceService {
    repo: Arc<dyn CollectionRepository>,
}

impl WorkspaceService {
    pub fn new(repo: Arc<dyn CollectionRepository>) -> Self {
        Self { repo }
    }

    pub fn load_all(&self) -> StorageResult<Vec<Collection>> {
        self.repo.load_all()
    }

    pub fn load_readable(&self) -> StorageResult<(Vec<Collection>, Vec<String>)> {
        self.repo.load_readable()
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

    /// Bring the team's environment names into `envs`; also writes the
    /// template back, so names created here are shared on the next commit.
    pub fn sync_env_template(&self, envs: &mut EnvironmentSet) -> StorageResult<TemplateMerge> {
        let added = match self.repo.load_env_template()? {
            Some(template) => envs.merge_template(&template),
            None => TemplateMerge::default(),
        };
        self.repo.save_env_template(&envs.template())?;
        Ok(added)
    }

    pub fn save_env_template(&self, envs: &EnvironmentSet) -> StorageResult<()> {
        self.repo.save_env_template(&envs.template())
    }

    /// Compile `.proto` files into one descriptor set stored in the workspace
    /// (`protos/<stem>.binpb`), so a request needs nothing outside it. A
    /// different schema that would get the same name becomes `<stem>-2.binpb`.
    pub fn bundle_protos(&self, protos: &dyn ProtoRegistry, files: &[PathBuf]) -> Option<PathBuf> {
        let bytes = protos.descriptor_set(files).ok()?;
        let stem = files
            .first()
            .and_then(|f| f.file_stem())
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "schema".into());
        for n in 1..100 {
            let name = if n == 1 {
                format!("{stem}.binpb")
            } else {
                format!("{stem}-{n}.binpb")
            };
            match self.repo.stored_proto(&name) {
                Some(existing) if existing != bytes => continue,
                _ => return self.repo.store_proto(&name, &bytes).ok(),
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
        let mut bundled: HashMap<Vec<PathBuf>, Option<PathBuf>> = HashMap::new();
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
                if let Some(path) = target {
                    g.proto_files = vec![path];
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
    use funnel_domain::{EnvironmentTemplate, Request};
    use std::sync::Mutex;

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
}
