use crate::ports::{HistoryRepository, StorageResult};
use chrono::{Duration, Utc};
use funnel_domain::{HistoryEntry, HistoryId, HistoryOutcome};
use std::sync::{Arc, Mutex};

/// History keeps a shorter copy of each body: a 5 MB response sent a few
/// times a day would otherwise make the file (read in full at start) huge.
pub const BODY_LIMIT: usize = 128 * 1024;
/// The newest entries kept in memory and shown.
pub const MAX_ENTRIES: usize = 500;

/// `text` cut to at most `limit` bytes, on a character boundary.
fn cut(text: &mut String, limit: usize) -> bool {
    if text.len() <= limit {
        return false;
    }
    let mut at = limit;
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    text.truncate(at);
    true
}

/// Use case: keep a searchable log of every request that reached a server.
pub struct HistoryService {
    repo: Arc<dyn HistoryRepository>,
    entries: Mutex<Vec<Arc<HistoryEntry>>>,
    /// Bumped on every change so the UI can refresh cheaply.
    revision: Mutex<u64>,
    /// Why the last entry couldn't be written to disk (shown once).
    write_error: Mutex<Option<String>>,
}

impl HistoryService {
    pub fn new(repo: Arc<dyn HistoryRepository>, keep_days: u32) -> Self {
        let cutoff = Utc::now() - Duration::days(keep_days as i64);
        // The file holds no more than the list shows, so a busy month
        // doesn't make every start read thousands of entries.
        let _ = repo.prune(cutoff, MAX_ENTRIES);
        let mut entries = repo.load().unwrap_or_default();
        entries.retain(|e| e.at >= cutoff);
        entries.sort_by_key(|e| std::cmp::Reverse(e.at));
        entries.truncate(MAX_ENTRIES);
        Self {
            repo,
            entries: Mutex::new(entries.into_iter().map(Arc::new).collect()),
            revision: Mutex::new(0),
            write_error: Mutex::new(None),
        }
    }

    pub fn record(&self, mut entry: HistoryEntry) {
        cut(&mut entry.sent.body, BODY_LIMIT);
        if let HistoryOutcome::Response(r) = &mut entry.outcome {
            r.raw = Default::default();
            if cut(&mut r.body, BODY_LIMIT) {
                r.truncated = true;
            }
        }
        // File and memory change under one lock, so a Clear in between can't
        // leave an entry on disk that the list no longer shows.
        let mut entries = self.entries.lock().expect("history lock");
        if let Err(e) = self.repo.append(&entry) {
            *self.write_error.lock().expect("history lock") = Some(e.to_string());
        }
        entries.insert(0, Arc::new(entry));
        entries.truncate(MAX_ENTRIES);
        drop(entries);
        *self.revision.lock().expect("history lock") += 1;
    }

    /// Newest first. Shared, not copied: bodies can add up to 100 MB.
    pub fn list(&self) -> Vec<Arc<HistoryEntry>> {
        self.entries.lock().expect("history lock").clone()
    }

    /// Why History couldn't be saved, once (the entry still shows until restart).
    pub fn take_write_error(&self) -> Option<String> {
        self.write_error.lock().expect("history lock").take()
    }

    pub fn revision(&self) -> u64 {
        *self.revision.lock().expect("history lock")
    }

    pub fn get(&self, id: HistoryId) -> Option<Arc<HistoryEntry>> {
        self.entries
            .lock()
            .expect("history lock")
            .iter()
            .find(|e| e.id == id)
            .cloned()
    }

    /// Empty History. What was in it comes back, for an Undo: one click on
    /// a small link is all Clear takes.
    pub fn clear(&self) -> StorageResult<Vec<Arc<HistoryEntry>>> {
        let mut entries = self.entries.lock().expect("history lock");
        self.repo.replace_all(&[])?;
        let cleared = std::mem::take(&mut *entries);
        drop(entries);
        *self.revision.lock().expect("history lock") += 1;
        Ok(cleared)
    }

    /// Put back what a Clear took, with whatever was sent since.
    pub fn restore(&self, cleared: Vec<Arc<HistoryEntry>>) -> StorageResult<()> {
        let mut entries = self.entries.lock().expect("history lock");
        let mut all: Vec<Arc<HistoryEntry>> = entries.iter().cloned().chain(cleared).collect();
        all.sort_by_key(|e| std::cmp::Reverse(e.at));
        all.truncate(MAX_ENTRIES);
        let files: Vec<HistoryEntry> = all.iter().map(|e| (**e).clone()).collect();
        self.repo.replace_all(&files)?;
        *entries = all;
        drop(entries);
        *self.revision.lock().expect("history lock") += 1;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use funnel_domain::{Response, ResponseStatus, SentRequest, Timing};

    struct Failing;

    impl HistoryRepository for Failing {
        fn load(&self) -> StorageResult<Vec<HistoryEntry>> {
            Ok(Vec::new())
        }
        fn append(&self, _: &HistoryEntry) -> StorageResult<()> {
            Err(crate::ports::StorageError("disk full".into()))
        }
        fn replace_all(&self, _: &[HistoryEntry]) -> StorageResult<()> {
            Ok(())
        }
    }

    fn entry(body: String) -> HistoryEntry {
        HistoryEntry {
            id: HistoryId::new(),
            at: Utc::now(),
            request_id: None,
            name: "Get user".into(),
            protocol: funnel_domain::Protocol::Http,
            badge: "GET".into(),
            environment: None,
            sent: SentRequest {
                body: body.clone(),
                ..Default::default()
            },
            outcome: HistoryOutcome::Response(Response {
                status: ResponseStatus::Http {
                    code: 200,
                    reason: "OK".into(),
                },
                headers: Vec::new(),
                trailers: Vec::new(),
                size_bytes: body.len(),
                raw: body.as_bytes().to_vec().into(),
                body,
                truncated: false,
                timing: Timing::default(),
            }),
            duration_ms: 1.0,
        }
    }

    /// Keeps what it is given, as the file does.
    #[derive(Default)]
    struct Kept(Mutex<Vec<HistoryEntry>>);

    impl HistoryRepository for Kept {
        fn load(&self) -> StorageResult<Vec<HistoryEntry>> {
            Ok(self.0.lock().unwrap().clone())
        }
        fn append(&self, entry: &HistoryEntry) -> StorageResult<()> {
            self.0.lock().unwrap().push(entry.clone());
            Ok(())
        }
        fn replace_all(&self, entries: &[HistoryEntry]) -> StorageResult<()> {
            *self.0.lock().unwrap() = entries.to_vec();
            Ok(())
        }
    }

    #[test]
    fn a_cleared_history_can_be_put_back_with_what_was_sent_since() {
        let repo = Arc::new(Kept::default());
        let history = HistoryService::new(repo.clone(), 30);
        for body in ["one", "two", "three"] {
            history.record(entry(body.into()));
        }
        let cleared = history.clear().unwrap();
        assert_eq!(cleared.len(), 3);
        assert!(
            history.list().is_empty() && repo.load().unwrap().is_empty(),
            "list and file are empty"
        );
        history.record(entry("after".into()));
        history.restore(cleared).unwrap();
        let bodies = |list: Vec<Arc<HistoryEntry>>| list.iter().map(|e| e.sent.body.clone()).collect::<Vec<_>>();
        assert_eq!(bodies(history.list()), ["after", "three", "two", "one"], "newest first");
        assert_eq!(repo.load().unwrap().len(), 4, "and on disk again");
        // Nothing to clear is nothing to put back.
        assert!(HistoryService::new(Arc::new(Kept::default()), 30)
            .clear()
            .unwrap()
            .is_empty());
    }

    #[test]
    fn big_bodies_are_cut_the_list_is_capped_and_a_failed_write_is_told() {
        let history = HistoryService::new(Arc::new(Failing), 30);
        // Multi-byte characters across the limit: the cut stays on a boundary.
        history.record(entry("é".repeat(BODY_LIMIT)));
        let first = &history.list()[0];
        assert!(first.sent.body.len() <= BODY_LIMIT);
        let HistoryOutcome::Response(r) = &first.outcome else {
            panic!()
        };
        assert!(r.truncated && r.body.len() <= BODY_LIMIT && r.raw.is_empty());
        assert_eq!(r.size_bytes, 2 * BODY_LIMIT, "the real size stays");

        assert_eq!(history.take_write_error().as_deref(), Some("disk full"));
        assert_eq!(history.take_write_error(), None, "told once");

        for _ in 0..MAX_ENTRIES + 5 {
            history.record(entry("{}".into()));
        }
        assert_eq!(history.list().len(), MAX_ENTRIES);
    }
}
