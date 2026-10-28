use crate::ports::{HistoryRepository, StorageResult};
use chrono::{Duration, Utc};
use funnel_domain::{HistoryEntry, HistoryId};
use std::sync::{Arc, Mutex};

/// Use case: keep a searchable log of every request that reached a server.
pub struct HistoryService {
    repo: Arc<dyn HistoryRepository>,
    entries: Mutex<Vec<HistoryEntry>>,
    /// Bumped on every change so the UI can refresh cheaply.
    revision: Mutex<u64>,
}

impl HistoryService {
    pub fn new(repo: Arc<dyn HistoryRepository>, keep_days: u32) -> Self {
        let mut entries = repo.load().unwrap_or_default();
        let cutoff = Utc::now() - Duration::days(keep_days as i64);
        let before = entries.len();
        entries.retain(|e| e.at >= cutoff);
        if entries.len() != before {
            let _ = repo.replace_all(&entries);
        }
        entries.sort_by_key(|e| std::cmp::Reverse(e.at));
        Self {
            repo,
            entries: Mutex::new(entries),
            revision: Mutex::new(0),
        }
    }

    pub fn record(&self, entry: HistoryEntry) {
        let _ = self.repo.append(&entry);
        self.entries.lock().expect("history lock").insert(0, entry);
        *self.revision.lock().expect("history lock") += 1;
    }

    /// Newest first.
    pub fn list(&self) -> Vec<HistoryEntry> {
        self.entries.lock().expect("history lock").clone()
    }

    pub fn revision(&self) -> u64 {
        *self.revision.lock().expect("history lock")
    }

    pub fn get(&self, id: HistoryId) -> Option<HistoryEntry> {
        self.entries
            .lock()
            .expect("history lock")
            .iter()
            .find(|e| e.id == id)
            .cloned()
    }

    pub fn clear(&self) -> StorageResult<()> {
        self.repo.replace_all(&[])?;
        self.entries.lock().expect("history lock").clear();
        *self.revision.lock().expect("history lock") += 1;
        Ok(())
    }
}
