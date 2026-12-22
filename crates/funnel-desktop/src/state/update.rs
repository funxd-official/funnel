//! App update on screen (37.x): what the status card, the status-bar chip,
//! the Settings dot and the Help menu show.

use funnel_domain::update::{Manifest, UpdateState};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Instant;

#[derive(Default)]
pub struct UpdateUi {
    pub state: UpdateState,
    /// The newest release offered (its notes are "What's new").
    pub release: Option<Manifest>,
    /// `release` is an older Stable version replacing the installed beta
    /// (never downloaded on its own).
    pub back_to_stable: bool,
    /// The newest version on Stable and on Beta, from the last check.
    pub latest: funnel_domain::update::Latest,
    /// Release notes of the version that is staged or was just installed.
    pub staged_notes: Option<String>,
    /// Stops the running download (Pause).
    pub stop: Option<Arc<AtomicBool>>,
    /// Id of the running check / download, so a stale answer is ignored.
    pub job: u64,
    /// When the next automatic check is due.
    pub next_check: Option<Instant>,
    /// "Restart when the test finishes".
    pub restart_when_idle: bool,
    /// The last check was started from the page or the Help menu.
    pub manual: bool,
    /// Why a restart can't install the update where Funnel runs.
    pub blocked: Option<String>,
}

impl UpdateUi {
    pub fn checking(&self) -> bool {
        matches!(self.state, UpdateState::Checking)
    }

    pub fn downloading(&self) -> bool {
        matches!(self.state, UpdateState::Downloading { .. })
    }

    pub fn ready(&self) -> Option<&str> {
        match &self.state {
            UpdateState::Ready { version } => Some(version),
            _ => None,
        }
    }

    /// Notes for "What's new": the offered release, else what is staged or
    /// was just installed (then it is about `current`).
    pub fn notes(&self, current: &str) -> Option<(String, Vec<String>)> {
        if let Some(r) = &self.release {
            return Some((r.version.clone(), r.note_lines()));
        }
        let notes = self.staged_notes.as_deref()?;
        let version = self.state.version().unwrap_or(current).to_string();
        Some((version, funnel_domain::update::notes_to_lines(notes)))
    }
}
