//! App updates (37.x): check at launch and every 6 hours, download in the
//! background (resumable), restart into the new version and bring the tabs
//! back. Offline is silent; nothing here pops up.

use super::Controller;
use crate::runtime::{AppEvent, UpdateEvent};
use crate::state::{AppState, Section, SettingsPage, Toast};
use funnel_application::ports::{StagedUpdate, UpdateCheckError, UpdateDownloadError};
use funnel_domain::update::{back_to_stable, offer, Checked, FailReason, UpdateState};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Between automatic checks.
pub const CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// The first automatic check waits a moment, so start-up stays quick.
const FIRST_CHECK_AFTER: Duration = Duration::from_secs(3);

/// Tabs and unsaved drafts kept across an update restart.
#[derive(serde::Serialize, serde::Deserialize)]
struct Session {
    tabs: Vec<SessionTab>,
    active: Option<usize>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct SessionTab {
    collection: funnel_domain::CollectionId,
    draft: funnel_domain::Request,
    /// The request as saved when Funnel closed. `None` from older builds.
    #[serde(default)]
    saved: Option<funnel_domain::Request>,
    preview: bool,
}

impl Controller {
    /// Launch: an update waiting for a restart, the "Updated to …" toast
    /// after one (37.6), restored tabs, and the first check.
    pub fn update_start(&mut self, state: &mut AppState) {
        let current = crate::build_info::version();
        state.update.blocked = self.services.updates.install_blocked();
        if let Some(target) = state.settings.update_installing.take() {
            state.mark_settings_dirty();
            let restored = self.restore_session(state);
            if funnel_domain::update::parse_version(&target) == funnel_domain::update::parse_version(current) {
                self.services.updates.discard();
                state.update.staged_notes = self.take_installed_notes();
                state.toasts.push(Toast {
                    title: format!("Updated to Funnel {current}"),
                    detail: Some(if restored {
                        "Your tabs and unsaved edits were restored.".into()
                    } else {
                        "You're on the new version.".into()
                    }),
                    undo: None,
                    action: Some((
                        "What's new".into(),
                        crate::actions::Action::OpenSettings(SettingsPage::About),
                    )),
                    created: Instant::now(),
                    // Two things to read: what happened, and the ask.
                    ttl: Duration::from_secs(12),
                    error: false,
                    links: vec![("Donate".into(), crate::actions::Action::OpenDonate)],
                    note: Some("Funnel is free. Support its development?".into()),
                });
            } else {
                state.toasts.push(Toast {
                    title: format!("The update to {target} didn't finish"),
                    detail: Some(format!("Funnel {current} is still installed and works as before.")),
                    undo: None,
                    action: Some((
                        "Details".into(),
                        crate::actions::Action::OpenSettings(SettingsPage::About),
                    )),
                    created: Instant::now(),
                    ttl: Duration::from_secs(10),
                    error: true,
                    links: Vec::new(),
                    note: None,
                });
            }
        } else if state.settings.reopen_tabs {
            self.restore_session(state);
        } else {
            let _ = std::fs::remove_file(self.session_file());
        }
        match self.services.updates.staged() {
            Some(staged) if offer(&staged.version, current, None) => {
                state.update.staged_notes = Some(staged.notes.clone());
                state.update.state = UpdateState::Ready {
                    version: staged.version,
                };
            }
            // Staged but not newer (already installed, or skipped): clean up.
            Some(_) => self.services.updates.discard(),
            None => {}
        }
        if state.settings.update_auto_check {
            state.update.next_check = Some(Instant::now() + FIRST_CHECK_AFTER);
        }
    }

    /// Per frame: the automatic check, and a restart waiting for jobs.
    pub(super) fn update_tick(&mut self, state: &mut AppState) {
        if state.settings.update_auto_check
            && state.update.next_check.is_some_and(|t| Instant::now() >= t)
            && !state.update.checking()
            && !state.update.downloading()
        {
            self.check_for_updates(state, false);
        }
        if state.update.restart_when_idle && state.update.ready().is_some() && update_jobs(state).is_empty() {
            state.update.restart_when_idle = false;
            self.restart_to_update(state);
        }
    }

    pub(super) fn check_for_updates(&mut self, state: &mut AppState, manual: bool) {
        state.update.next_check = state.settings.update_auto_check.then(|| Instant::now() + CHECK_EVERY);
        if state.update.checking() || state.update.downloading() {
            return;
        }
        // An update is already waiting: a check only looks for a newer one.
        if !matches!(
            state.update.state,
            UpdateState::Ready { .. } | UpdateState::Paused { .. }
        ) {
            state.update.state = UpdateState::Checking;
        }
        state.update.manual = manual;
        let job = state.next_job_id();
        state.update.job = job;
        let updates = self.services.updates.clone();
        let channel = state.settings.update_channel;
        let emit = self.runtime.emitter();
        self.runtime.spawn(async move {
            let result = updates.check(channel).await;
            emit.emit(AppEvent::Update(UpdateEvent::Checked { job, result }));
        });
    }

    pub(super) fn on_update_event(&mut self, state: &mut AppState, event: UpdateEvent) {
        match event {
            UpdateEvent::Checked { job, result } if job == state.update.job => self.on_checked(state, result),
            UpdateEvent::Progress { job, done, total } if job == state.update.job => {
                if let UpdateState::Downloading { version, .. } = &state.update.state {
                    state.update.state = UpdateState::Downloading {
                        version: version.clone(),
                        done,
                        total,
                    };
                }
            }
            UpdateEvent::Downloaded { job, result } if job == state.update.job => self.on_downloaded(state, result),
            _ => {} // an answer to an older check or download
        }
    }

    fn on_checked(&mut self, state: &mut AppState, result: Result<Checked, UpdateCheckError>) {
        let now = chrono::Utc::now();
        let manifest = match result {
            Ok(checked) => {
                state.update.latest = checked.latest;
                checked.offer
            }
            Err(_) => {
                // Offline (or a manifest that isn't ours) is silent: the card
                // shows a small "Couldn't check" line; the next interval retries.
                if matches!(state.update.state, UpdateState::Checking | UpdateState::Idle) {
                    state.update.state = UpdateState::Offline { checked_at: now };
                }
                return;
            }
        };
        state.settings.update_last_checked = Some(now);
        state.mark_settings_dirty();
        let current = crate::build_info::version();
        let skipped = state.settings.update_skipped.as_deref();
        let back = back_to_stable(state.settings.update_channel, &manifest.version, current, skipped);
        if !(offer(&manifest.version, current, skipped) || back) || manifest.asset().is_none() {
            if matches!(
                state.update.state,
                UpdateState::Checking | UpdateState::Offline { .. } | UpdateState::Idle
            ) {
                state.update.state = UpdateState::UpToDate { checked_at: now };
                state.update.release = None;
            }
            return;
        }
        // Already staged, or a staged one is at least as new: nothing to fetch.
        if let Some(ready) = state.update.ready() {
            if !offer(&manifest.version, ready, None) {
                return;
            }
        }
        let version = manifest.version.clone();
        state.update.release = Some(manifest);
        state.update.back_to_stable = back;
        if state.settings.update_auto_download && !back {
            self.start_download(state);
        } else {
            state.update.state = UpdateState::Available { version };
        }
    }

    pub(super) fn start_download(&mut self, state: &mut AppState) {
        let Some(manifest) = state.update.release.clone() else {
            // Try again with nothing in memory (e.g. after a restart): check first.
            self.check_for_updates(state, true);
            return;
        };
        let Some(asset) = manifest.asset() else {
            return;
        };
        let total = asset.size;
        let done = self.services.updates.downloaded(&manifest).min(total);
        state.update.state = UpdateState::Downloading {
            version: manifest.version.clone(),
            done,
            total,
        };
        let stop = Arc::new(AtomicBool::new(false));
        state.update.stop = Some(stop.clone());
        let job = state.next_job_id();
        state.update.job = job;
        let updates = self.services.updates.clone();
        let emit = self.runtime.emitter();
        let progress_emit = emit.clone();
        // Twice a second is enough for the bar and the chip.
        let last = Arc::new(std::sync::Mutex::new(Instant::now() - Duration::from_secs(1)));
        let progress: Arc<dyn Fn(u64, u64) + Send + Sync> = Arc::new(move |done, total| {
            let mut last = last.lock().unwrap_or_else(|e| e.into_inner());
            if last.elapsed() >= Duration::from_millis(500) || done >= total {
                *last = Instant::now();
                progress_emit.emit(AppEvent::Update(UpdateEvent::Progress { job, done, total }));
            }
        });
        self.runtime.spawn(async move {
            let result = updates.download(&manifest, progress, stop).await;
            emit.emit(AppEvent::Update(UpdateEvent::Downloaded { job, result }));
        });
    }

    fn on_downloaded(&mut self, state: &mut AppState, result: Result<StagedUpdate, UpdateDownloadError>) {
        state.update.stop = None;
        let version = state.update.state.version().unwrap_or_default().to_string();
        let total = state
            .update
            .release
            .as_ref()
            .and_then(|m| m.asset())
            .map_or(0, |a| a.size);
        state.update.state = match result {
            Ok(staged) => {
                state.update.staged_notes = Some(staged.notes);
                UpdateState::Ready {
                    version: staged.version,
                }
            }
            Err(UpdateDownloadError::Stopped { done }) => UpdateState::Paused { version, done, total },
            Err(UpdateDownloadError::Network { done }) => UpdateState::Failed {
                version,
                reason: FailReason::Network,
                done,
                total,
            },
            Err(UpdateDownloadError::Damaged) => UpdateState::Failed {
                version,
                reason: FailReason::Damaged,
                done: 0,
                total,
            },
        };
    }

    pub(super) fn pause_update(&mut self, state: &mut AppState) {
        if let (Some(stop), UpdateState::Downloading { version, done, total }) =
            (&state.update.stop, &state.update.state)
        {
            stop.store(true, Ordering::Relaxed);
            state.update.state = UpdateState::Paused {
                version: version.clone(),
                done: *done,
                total: *total,
            };
        }
    }

    pub(super) fn skip_update(&mut self, state: &mut AppState) {
        let Some(version) = state.update.state.version().map(str::to_string) else {
            return;
        };
        if let Some(stop) = state.update.stop.take() {
            stop.store(true, Ordering::Relaxed);
        }
        state.update.job = state.next_job_id(); // ignore the stopped download's answer
        self.services.updates.discard();
        state.settings.update_skipped = Some(version.clone());
        state.mark_settings_dirty();
        state.update.release = None;
        state.update.restart_when_idle = false;
        state.update.state = UpdateState::UpToDate {
            checked_at: state.settings.update_last_checked.unwrap_or_else(chrono::Utc::now),
        };
        state.toast(format!(
            "Skipped Funnel {version}. You'll be told about the next version."
        ));
    }

    /// Save the session, start the installer, quit. The installer swaps the
    /// app once Funnel has exited and opens it again.
    pub(super) fn restart_to_update(&mut self, state: &mut AppState) {
        if let Some(why) = state.update.blocked.clone() {
            state.toast_error(why);
            return;
        }
        let Some(staged) = self.services.updates.staged() else {
            state.toast_error("The update isn't there any more. Check for updates again.");
            state.update.state = UpdateState::Idle;
            return;
        };
        if !self.flush_or_stop(state) {
            return;
        }
        if let Err(e) = self.save_session(state) {
            state.toast_error(format!("Couldn't keep your tabs for the restart: {e}"));
            return;
        }
        state.settings.update_installing = Some(staged.version.clone());
        let _ = self.services.settings.save(&state.settings);
        self.keep_installed_notes(&staged.notes);
        match self.services.updates.install_on_exit(&staged) {
            Ok(()) => self.runtime.ctx().send_viewport_cmd(egui::ViewportCommand::Close),
            Err(e) => {
                state.settings.update_installing = None;
                state.mark_settings_dirty();
                state.toast_error(format!("Couldn't restart into the update: {e}"));
            }
        }
    }

    pub(super) fn copy_version_info(&mut self, state: &mut AppState) {
        let text = crate::build_info::copy_text(state.settings.update_channel, &self.services.updates.endpoint_host());
        self.runtime.ctx().copy_text(text);
        state.toast("Version info copied");
    }

    pub(super) fn set_update_channel(&mut self, state: &mut AppState, channel: funnel_domain::update::Channel) {
        if state.settings.update_channel == channel {
            return;
        }
        state.settings.update_channel = channel;
        state.mark_settings_dirty();
        // A download of the other channel's version is no longer wanted;
        // neither is going back to Stable once Beta is chosen again.
        if state.update.back_to_stable && matches!(state.update.state, UpdateState::Ready { .. }) {
            self.services.updates.discard();
            state.update.state = UpdateState::Idle;
        }
        state.update.back_to_stable = false;
        if !matches!(state.update.state, UpdateState::Ready { .. }) {
            if let Some(stop) = state.update.stop.take() {
                stop.store(true, Ordering::Relaxed);
            }
            state.update.release = None;
            state.update.state = UpdateState::Idle;
        }
        self.check_for_updates(state, true);
    }

    pub(super) fn set_update_auto_download(&mut self, state: &mut AppState, on: bool) {
        state.settings.update_auto_download = on;
        state.mark_settings_dirty();
        if on && !state.update.back_to_stable && matches!(state.update.state, UpdateState::Available { .. }) {
            self.start_download(state);
        }
    }

    pub(super) fn set_update_auto_check(&mut self, state: &mut AppState, on: bool) {
        state.settings.update_auto_check = on;
        state.mark_settings_dirty();
        state.update.next_check = on.then(|| Instant::now() + FIRST_CHECK_AFTER);
    }

    pub(super) fn open_running_job(&mut self, state: &mut AppState) {
        match &state.tests.load.running {
            Some(r) if update_jobs(state).len() == 1 => {
                let id = r.test;
                self.select_load_test(state, id);
            }
            _ => state.section = Section::Tests,
        }
    }

    /// At quit: keep the open tabs for the next launch (Settings › General).
    /// A restart into an update has already saved them.
    pub(super) fn keep_tabs_for_next_launch(&mut self, state: &AppState) {
        if state.settings.update_installing.is_some() {
            return;
        }
        if let Err(e) = self.keep_tabs(state) {
            eprintln!("funnel: couldn't keep the open tabs: {e}");
        }
    }

    /// While Funnel runs, the open tabs are kept too (at most once a second,
    /// only when they changed): after a crash, a power cut or Windows
    /// restarting for an update, the next launch still has them. Edits are
    /// on disk already (autosave); this is the list of tabs.
    pub(super) fn keep_tabs_meanwhile(&mut self, state: &AppState) {
        if self
            .session_checked
            .is_some_and(|t| t.elapsed() < Duration::from_secs(1))
        {
            return;
        }
        self.session_checked = Some(Instant::now());
        // A restart into an update has saved them for the update.
        if state.settings.update_installing.is_some() {
            return;
        }
        let _ = self.keep_tabs(state);
    }

    /// Write session.json if what it should hold changed (or remove it).
    fn keep_tabs(&mut self, state: &AppState) -> std::io::Result<()> {
        let json = if !state.settings.reopen_tabs || state.tabs.is_empty() {
            String::new()
        } else {
            self.session_json(state)?
        };
        if self.session_written.as_deref() == Some(json.as_str()) {
            return Ok(());
        }
        if json.is_empty() {
            match std::fs::remove_file(self.session_file()) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        } else {
            self.write_session(&json)?;
        }
        self.session_written = Some(json);
        Ok(())
    }

    fn session_file(&self) -> std::path::PathBuf {
        self.services.paths.data_dir.join("session.json")
    }

    fn notes_file(&self) -> std::path::PathBuf {
        self.services.paths.data_dir.join("update-notes.md")
    }

    fn save_session(&self, state: &AppState) -> std::io::Result<()> {
        self.write_session(&self.session_json(state)?)
    }

    /// A temp file then a rename: a crash while writing leaves the last
    /// whole session, never half of one. Windows can hold the file open for
    /// a moment (an antivirus scan): a few tries.
    fn write_session(&self, json: &str) -> std::io::Result<()> {
        let path = self.session_file();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, json)?;
        let mut tries = 0;
        loop {
            match std::fs::rename(&tmp, &path) {
                Ok(()) => return Ok(()),
                Err(e) if tries < 4 && e.kind() == std::io::ErrorKind::PermissionDenied => {
                    tries += 1;
                    std::thread::sleep(Duration::from_millis(40 * tries));
                }
                Err(e) => {
                    let _ = std::fs::remove_file(&tmp);
                    return Err(e);
                }
            }
        }
    }

    fn session_json(&self, state: &AppState) -> std::io::Result<String> {
        // Quitting during a merge said "Quit again to leave without them":
        // those edits don't come back at the next launch either.
        let leave_edits = state.git.merging() && state.quit_asked.is_some();
        let session = Session {
            tabs: state
                .tabs
                .iter()
                .map(|t| SessionTab {
                    collection: t.collection,
                    draft: if leave_edits { t.saved.clone() } else { t.draft.clone() },
                    saved: Some(t.saved.clone()),
                    preview: t.preview,
                })
                .collect(),
            active: state.active,
        };
        serde_json::to_string(&session).map_err(std::io::Error::other)
    }

    /// Reopen the tabs from before the update restart; drafts that weren't
    /// saved come back unsaved. Returns whether there was anything to restore.
    fn restore_session(&self, state: &mut AppState) -> bool {
        let path = self.session_file();
        let Ok(text) = std::fs::read_to_string(&path) else {
            return false;
        };
        let _ = std::fs::remove_file(&path);
        let Ok(session) = serde_json::from_str::<Session>(&text) else {
            return false;
        };
        let mut left_out = Vec::new();
        for t in session.tabs {
            let saved = state
                .collections
                .iter()
                .find(|c| c.id == t.collection)
                .and_then(|c| c.find_request(t.draft.id).cloned());
            let Some(saved) = saved else {
                continue; // the request is gone (deleted by a pull meanwhile)
            };
            let id = state.next_tab_id();
            let name = saved.name.clone();
            let mut tab = crate::state::Tab::new(id, t.collection, saved, t.preview);
            // The file may have changed while Funnel was closed (a pull, a
            // teammate, an editor): an old draft must not be saved over it.
            match t.saved {
                // No edits when it closed: open what's there now.
                Some(then) if t.draft == then => {}
                // Edits, and the file is as it was: they come back.
                Some(then) if then == tab.saved => tab.draft = t.draft,
                // Edits, but the file changed since: the file wins, and says so.
                Some(_) => left_out.push(name),
                // Kept by an older build: as before.
                None => tab.draft = t.draft,
            }
            state.tabs.push(tab);
        }
        if !left_out.is_empty() {
            state.toast(format!(
                "Edits from last time left out: {} changed while Funnel was closed.",
                left_out.join(", ")
            ));
        }
        if !state.tabs.is_empty() {
            state.active = Some(session.active.unwrap_or(0).min(state.tabs.len() - 1));
        }
        true
    }

    fn keep_installed_notes(&self, notes: &str) {
        let _ = std::fs::write(self.notes_file(), notes);
    }

    fn take_installed_notes(&self) -> Option<String> {
        let path = self.notes_file();
        let notes = std::fs::read_to_string(&path).ok();
        let _ = std::fs::remove_file(&path);
        notes.filter(|n| !n.trim().is_empty())
    }
}

/// Work a restart would stop: `(what, which)`, e.g. `("load test", "Checkout")`.
pub fn update_jobs(state: &AppState) -> Vec<(String, String)> {
    let mut jobs = Vec::new();
    if let Some(r) = &state.tests.load.running {
        let name = state
            .tests
            .load
            .test(r.test)
            .map(|t| t.name.clone())
            .unwrap_or_default();
        jobs.push(("load test".to_string(), name));
    }
    if let Some(r) = &state.tests.running {
        let name = state
            .tests
            .suites
            .iter()
            .find(|s| s.id == r.suite)
            .map(|s| s.name.clone())
            .unwrap_or_default();
        jobs.push(("test run".to_string(), name));
    }
    jobs
}
