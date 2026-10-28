use crate::ports::{CollectionRepository, StorageResult};
use funnel_domain::{Collection, CollectionId};
use std::path::Path;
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
}
