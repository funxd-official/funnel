use crate::ports::{SettingsRepository, StorageResult};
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

    pub fn load(&self) -> Settings {
        self.repo.load().unwrap_or_default()
    }

    pub fn save(&self, settings: &Settings) -> StorageResult<()> {
        self.repo.save(settings)
    }
}
