//! Environments to and from files: Export (.env or JSON, secrets in or
//! out, values optionally locked with a password) and importing a locked
//! `.env`, which asks for its password first.

use super::Controller;
use crate::actions::Action;
use crate::state::{AppState, Dialog, ExportEnvDialog, Toast, UnlockDialog, UnlockTarget};
use funnel_domain::environment::{is_locked, unlock_dotenv, ExportFormat};
use funnel_domain::EnvironmentId;
use std::path::PathBuf;
use std::time::{Duration, Instant};

impl Controller {
    pub(super) fn ask_export_env(&mut self, state: &mut AppState, env: EnvironmentId) {
        if state.envs.get(env).is_some() {
            state.dialog = Some(Dialog::ExportEnv(ExportEnvDialog::new(env)));
        }
    }

    pub(super) fn confirm_export_env(&mut self, state: &mut AppState) {
        let Some(Dialog::ExportEnv(d)) = &state.dialog else {
            return;
        };
        if d.problem().is_some() {
            return; // the dialog says what's missing
        }
        let Some(env) = state.envs.get(d.env) else {
            state.dialog = None;
            return;
        };
        let name = env.name.clone();
        let (content, skipped) = match d.format {
            ExportFormat::DotEnv => {
                let lock = d.locks().then(|| self.services.sealer.lock_with(&d.password));
                state.envs.to_dotenv_locked(d.env, d.with_secrets, lock.as_deref())
            }
            ExportFormat::Json => (
                serde_json::to_string_pretty(&state.envs.to_json(d.env, d.with_secrets)).unwrap_or_default(),
                Vec::new(),
            ),
        };
        let file_name = format!("{}.{}", safe_file_name(&name), d.format.extension());
        let path = match d.path.clone() {
            Some(p) => p,
            None => match rfd::FileDialog::new().set_file_name(&file_name).save_file() {
                Some(p) => p,
                None => return, // cancelled: the dialog stays
            },
        };
        let count = state.envs.export_values(d.env, true).len() - skipped.len();
        let locked = d.locks();
        if let Err(e) = std::fs::write(&path, content) {
            state.toast_error(format!("Couldn't save {}: {e}", path.display()));
            return;
        }
        state.dialog = None;
        let mut detail = Vec::new();
        if locked {
            detail.push("Values are locked: importing asks for the password.".to_string());
        }
        if !skipped.is_empty() {
            detail.push(format!(
                "Left out (a .env can't hold these names): {}.",
                skipped.join(", ")
            ));
        }
        state.toasts.push(Toast {
            title: format!("Exported {name} · {}", crate::ui::kit::plural(count, "variable")),
            detail: (!detail.is_empty()).then(|| detail.join(" ")),
            undo: None,
            action: Some((crate::platform::show_file_label().into(), Action::RevealPath(path))),
            created: Instant::now(),
            ttl: Duration::from_secs(8),
            error: false,
            links: Vec::new(),
            note: None,
        });
    }

    /// Env › Import .env file…: a locked file asks for its password first.
    pub(super) fn import_dotenv_from(&mut self, state: &mut AppState, env: EnvironmentId, path: PathBuf) {
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) => {
                state.toast_error(format!("Can't read {}: {e}", path.display()));
                return;
            }
        };
        let file = path
            .file_name()
            .map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned());
        if is_locked(&text) {
            state.dialog = Some(Dialog::Unlock(UnlockDialog {
                target: UnlockTarget::Env(env),
                file,
                text,
                password: String::new(),
                error: None,
            }));
            return;
        }
        self.import_dotenv_text(state, env, &text);
    }

    fn import_dotenv_text(&mut self, state: &mut AppState, env: EnvironmentId, text: &str) {
        let n = state.envs.import_dotenv(env, text);
        let name = state.envs.get(env).map(|e| e.name.clone()).unwrap_or_default();
        state.mark_envs_dirty();
        state.toast(format!(
            "Imported {} into {name}",
            crate::ui::kit::plural(n, "variable")
        ));
    }

    /// Import…: a locked `.env` among the files stops here for its password.
    /// Returns true when the import should wait.
    pub(super) fn import_needs_password(&mut self, state: &mut AppState) -> bool {
        let Some(Dialog::Import(d)) = &state.dialog else {
            return false;
        };
        let Some(file) = d.sources.iter().find(|s| s.is_locked()).map(|s| s.title.clone()) else {
            return false;
        };
        let Some(Dialog::Import(d)) = state.dialog.take() else {
            return false;
        };
        state.dialog = Some(Dialog::Unlock(UnlockDialog {
            target: UnlockTarget::Import(Box::new(d)),
            file,
            text: String::new(),
            password: String::new(),
            error: None,
        }));
        true
    }

    pub(super) fn unlock_file(&mut self, state: &mut AppState) {
        let Some(Dialog::Unlock(d)) = &mut state.dialog else {
            return;
        };
        let mut open = self.services.sealer.unlock_with(&d.password);
        match &mut d.target {
            UnlockTarget::Env(env) => {
                let env = *env;
                let Some(plain) = unlock_dotenv(&d.text, &mut *open) else {
                    d.error = Some("Wrong password. Nothing was imported.".into());
                    return;
                };
                state.dialog = None;
                self.import_dotenv_text(state, env, &plain);
            }
            UnlockTarget::Import(import) => {
                // Every locked file must open, or none is changed.
                if !funnel_application::import::unlock_sources(&mut import.sources, &mut *open) {
                    d.error = Some("Wrong password. Nothing was imported.".into());
                    return;
                }
                let Some(Dialog::Unlock(UnlockDialog {
                    target: UnlockTarget::Import(import),
                    ..
                })) = state.dialog.take()
                else {
                    return;
                };
                state.dialog = Some(Dialog::Import(*import));
                self.apply_import(state);
            }
        }
    }
}

/// An environment name as a file name: no slashes or other characters
/// file systems refuse.
fn safe_file_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() {
                '-'
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.');
    if trimmed.is_empty() {
        "environment".into()
    } else if funnel_domain::file_names::reserved_on_windows(trimmed) {
        format!("{trimmed} environment")
    } else {
        trimmed.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::safe_file_name;

    #[test]
    fn environment_names_make_safe_file_names() {
        assert_eq!(safe_file_name("Staging"), "Staging");
        assert_eq!(safe_file_name("prod/eu: main"), "prod-eu- main");
        assert_eq!(safe_file_name("..."), "environment");
        assert_eq!(safe_file_name("CON"), "CON environment");
        assert_eq!(safe_file_name("Ünïcode 🚀"), "Ünïcode 🚀");
    }
}
