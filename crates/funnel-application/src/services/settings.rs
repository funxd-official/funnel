use crate::ports::{SettingsRepository, StorageError, StorageResult};
use funnel_domain::Settings;
use std::sync::Arc;

/// Use case: read and persist app-wide defaults.
pub struct SettingsService {
    repo: Arc<dyn SettingsRepository>,
}

impl SettingsService {
    pub fn new(repo: Arc<dyn SettingsRepository>) -> Self {
        Self { repo }
    }

    /// The saved settings, or the defaults and why they couldn't be read.
    pub fn load(&self) -> (Settings, Option<StorageError>) {
        match self.repo.load() {
            Ok(s) => (s, None),
            Err(e) => (Settings::default(), Some(e)),
        }
    }

    pub fn save(&self, settings: &Settings) -> StorageResult<()> {
        self.repo.save(settings)
    }
}
