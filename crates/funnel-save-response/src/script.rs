//! Save Response from Scripts (screens 06.13–06.14).
//!
//! JS API, available in **After response** scripts only (REST and gRPC):
//!
//! ```js
//! funnel.response.saveAsExample(name?, { overwrite?: false })  // → example id
//! funnel.response.saveToFile(path)                              // → path written
//! ```
//!
//! This module is the host side and does not depend on a JS engine. The
//! engine binding only converts arguments and forwards to [`ScriptHost`];
//! each successful call returns a [`ConsoleEntry`] for the Console tab.
//!
//! Binding sketch for rquickjs (adapt to the engine Funnel already uses):
//!
//! ```ignore
//! let host = Rc::new(RefCell::new(ScriptHost::new(project_root, request_file, req_snapshot, &live, Phase::AfterResponse)));
//! let h = host.clone();
//! response_obj.set("saveAsExample", Func::from(move |name: Opt<String>, opts: Opt<Object>| {
//!     let overwrite = opts.0.and_then(|o| o.get::<_, bool>("overwrite").ok()).unwrap_or(false);
//!     h.borrow_mut().save_as_example(name.0.as_deref(), SaveOptions { overwrite })
//!         .map(|e| { console.push(e.clone()); e.example_id().unwrap().to_string() })
//!         .map_err(|e| throw(e.to_string()))   // shows as a red line in Console
//! }))?;
//! ```

use std::fs;
use std::path::{Component, Path, PathBuf};

use chrono::Utc;
use thiserror::Error;

use crate::export;
use crate::model::{Example, LiveResponse, RequestSnapshot};
use crate::naming;
use crate::store::{self, StoreError};

/// Saves allowed per Send, so a script in a loop can't fill the disk or Git.
pub const MAX_SAVES_PER_RUN: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    BeforeRequest,
    AfterResponse,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SaveOptions {
    /// Replace an existing example with the same name instead of adding "(2)".
    pub overwrite: bool,
}

/// One line in the Console tab (★ saved example / ↓ saved file).
#[derive(Debug, Clone, PartialEq)]
pub enum ConsoleEntry {
    SavedExample { id: String, name: String, replaced: bool },
    SavedFile { path: PathBuf, bytes: usize },
}

impl ConsoleEntry {
    pub fn example_id(&self) -> Option<&str> {
        match self {
            ConsoleEntry::SavedExample { id, .. } => Some(id),
            _ => None,
        }
    }
}

/// Error messages are shown as-is in the Console, so they say what to do.
#[derive(Debug, Error)]
pub enum ScriptSaveError {
    #[error("saveAsExample / saveToFile only work in After response scripts")]
    WrongPhase,
    #[error("binary response can't be an example; use funnel.response.saveToFile()")]
    BinaryResponse,
    #[error("path must be relative to the project folder, e.g. \"responses/out.json\"")]
    AbsolutePath,
    #[error("path must stay inside the project folder (no \"..\")")]
    OutsideProject,
    #[error("path is empty")]
    EmptyPath,
    #[error("\"{0}\" can't be a file name on Windows")]
    WindowsName(String),
    #[error("name is empty")]
    EmptyName,
    #[error("too many saves in one run (max {MAX_SAVES_PER_RUN})")]
    TooManySaves,
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("could not write {path}: {source}")]
    Io { path: PathBuf, source: std::io::Error },
}

pub struct ScriptHost<'a> {
    project_root: PathBuf,
    request_file: PathBuf,
    request: RequestSnapshot,
    live: &'a LiveResponse,
    phase: Phase,
    saves: usize,
}

impl<'a> ScriptHost<'a> {
    /// `request` must be the snapshot with `{{variables}}` unresolved,
    /// same as the Save Response button uses.
    pub fn new(
        project_root: impl Into<PathBuf>,
        request_file: impl Into<PathBuf>,
        request: RequestSnapshot,
        live: &'a LiveResponse,
        phase: Phase,
    ) -> Self {
        Self {
            project_root: project_root.into(),
            request_file: request_file.into(),
            request,
            live,
            phase,
            saves: 0,
        }
    }

    fn guard(&mut self) -> Result<(), ScriptSaveError> {
        if self.phase != Phase::AfterResponse {
            return Err(ScriptSaveError::WrongPhase);
        }
        if self.saves >= MAX_SAVES_PER_RUN {
            return Err(ScriptSaveError::TooManySaves);
        }
        self.saves += 1;
        Ok(())
    }

    /// `funnel.response.saveAsExample(name?, { overwrite })`
    pub fn save_as_example(&mut self, name: Option<&str>, opts: SaveOptions) -> Result<ConsoleEntry, ScriptSaveError> {
        if !self.live.can_save_as_example() {
            return Err(ScriptSaveError::BinaryResponse);
        }
        let name = match name.map(str::trim) {
            Some("") => return Err(ScriptSaveError::EmptyName),
            other => other,
        };
        self.guard()?;

        let snapshot = self.live.snapshot.clone();
        let Some(name) = name else {
            // No name: same as the button (status as name, numbered).
            let ex = store::save_as_example(&self.request_file, self.request.clone(), snapshot)?;
            return Ok(ConsoleEntry::SavedExample {
                id: ex.id,
                name: ex.name,
                replaced: false,
            });
        };

        let existing = store::list(&self.request_file)?;
        if opts.overwrite {
            if let Some(mut ex) = existing.into_iter().find(|e| e.name.eq_ignore_ascii_case(name)) {
                ex.request = self.request.clone();
                ex.response = snapshot;
                ex.created_at = Utc::now();
                store::write(&self.request_file, &ex)?;
                return Ok(ConsoleEntry::SavedExample {
                    id: ex.id,
                    name: ex.name,
                    replaced: true,
                });
            }
            let ex = self.new_example(name.to_string(), &[])?;
            return Ok(ConsoleEntry::SavedExample {
                id: ex.id,
                name: ex.name,
                replaced: false,
            });
        }
        let names: Vec<String> = existing.iter().map(|e| e.name.clone()).collect();
        let ex = self.new_example(naming::unique(name, &names), &existing)?;
        Ok(ConsoleEntry::SavedExample {
            id: ex.id,
            name: ex.name,
            replaced: false,
        })
    }

    fn new_example(&self, name: String, existing: &[Example]) -> Result<Example, ScriptSaveError> {
        let base = naming::slug(&name);
        let taken = |id: &str| {
            existing.iter().any(|e| e.id == id)
                || store::examples_dir(&self.request_file)
                    .join(format!("{id}.yaml"))
                    .exists()
        };
        let id = if !taken(&base) {
            base
        } else {
            (2..).map(|n| format!("{base}-{n}")).find(|id| !taken(id)).unwrap()
        };
        let ex = Example {
            id,
            name,
            created_at: Utc::now(),
            request: self.request.clone(),
            response: self.live.snapshot.clone(),
        };
        store::write(&self.request_file, &ex)?;
        Ok(ex)
    }

    /// `funnel.response.saveToFile(path)` — same bytes as the
    /// "Save response to file" menu item. Overwrites an existing file.
    pub fn save_to_file(&mut self, rel_path: &str) -> Result<ConsoleEntry, ScriptSaveError> {
        let path = resolve_in_project(&self.project_root, rel_path)?;
        self.guard()?;
        let bytes = export::file_bytes(self.live);
        let io = |source| ScriptSaveError::Io {
            path: path.clone(),
            source,
        };
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(io)?;
            // Symlinked folders could point outside the project: check the real path.
            let real_parent = parent.canonicalize().map_err(io)?;
            let real_root = self.project_root.canonicalize().map_err(io)?;
            if !real_parent.starts_with(&real_root) {
                return Err(ScriptSaveError::OutsideProject);
            }
        }
        fs::write(&path, &bytes).map_err(io)?;
        Ok(ConsoleEntry::SavedFile {
            path,
            bytes: bytes.len(),
        })
    }
}

/// Relative path inside the project, no `..`, no absolute paths.
pub fn resolve_in_project(root: &Path, rel: &str) -> Result<PathBuf, ScriptSaveError> {
    let rel = rel.trim();
    if rel.is_empty() {
        return Err(ScriptSaveError::EmptyPath);
    }
    let p = Path::new(rel);
    let mut out = root.to_path_buf();
    for comp in p.components() {
        match comp {
            Component::Normal(c) => {
                // A device name (con.json) writes nowhere, `:` writes a hidden
                // stream of another file, a trailing dot or space is dropped.
                #[cfg(windows)]
                {
                    let name = c.to_string_lossy();
                    if funnel_domain::file_names::reserved_on_windows(&name)
                        || name.contains(':')
                        || name.ends_with(['.', ' '])
                    {
                        return Err(ScriptSaveError::WindowsName(name.into_owned()));
                    }
                }
                out.push(c)
            }
            Component::CurDir => {}
            Component::ParentDir => return Err(ScriptSaveError::OutsideProject),
            Component::RootDir | Component::Prefix(_) => return Err(ScriptSaveError::AbsolutePath),
        }
    }
    if out == root {
        return Err(ScriptSaveError::EmptyPath);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ResponseSnapshot;

    fn req() -> RequestSnapshot {
        RequestSnapshot::Rest {
            method: "POST".into(),
            url: "{{api}}/v2/sessions".into(),
            headers: vec![],
            body: None,
        }
    }
    fn live(status: u16, body: &str) -> LiveResponse {
        LiveResponse {
            snapshot: ResponseSnapshot::Rest {
                status,
                headers: vec![],
                body: body.into(),
            },
            raw: body.as_bytes().to_vec(),
            content_type: Some("application/json".into()),
        }
    }

    #[test]
    fn save_with_and_without_name() {
        let dir = tempfile::tempdir().unwrap();
        let rf = dir.path().join("create-session.yaml");
        let l = live(503, r#"{"code":"UPSTREAM_TIMEOUT"}"#);
        let mut h = ScriptHost::new(dir.path(), &rf, req(), &l, Phase::AfterResponse);

        let a = h.save_as_example(None, SaveOptions::default()).unwrap();
        assert!(matches!(&a, ConsoleEntry::SavedExample { name, .. } if name == "503 Service Unavailable"));

        let b = h.save_as_example(Some("Server error"), SaveOptions::default()).unwrap();
        let c = h.save_as_example(Some("Server error"), SaveOptions::default()).unwrap();
        assert!(matches!(&c, ConsoleEntry::SavedExample { name, .. } if name == "Server error (2)"));
        assert_ne!(b.example_id(), c.example_id());
        assert_eq!(store::list(&rf).unwrap().len(), 3);
    }

    #[test]
    fn overwrite_replaces_same_name() {
        let dir = tempfile::tempdir().unwrap();
        let rf = dir.path().join("create-session.yaml");
        let first = live(503, "{}");
        ScriptHost::new(dir.path(), &rf, req(), &first, Phase::AfterResponse)
            .save_as_example(Some("Last"), SaveOptions { overwrite: true })
            .unwrap();
        let second = live(200, r#"{"ok":true}"#);
        let e = ScriptHost::new(dir.path(), &rf, req(), &second, Phase::AfterResponse)
            .save_as_example(Some("last"), SaveOptions { overwrite: true })
            .unwrap();
        assert!(matches!(e, ConsoleEntry::SavedExample { replaced: true, .. }));
        let all = store::list(&rf).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].response.status_label(), "200 OK");
    }

    #[test]
    fn only_after_response_and_limited() {
        let dir = tempfile::tempdir().unwrap();
        let rf = dir.path().join("r.yaml");
        let l = live(200, "{}");
        let mut before = ScriptHost::new(dir.path(), &rf, req(), &l, Phase::BeforeRequest);
        assert!(matches!(
            before.save_to_file("a.json"),
            Err(ScriptSaveError::WrongPhase)
        ));

        let mut h = ScriptHost::new(dir.path(), &rf, req(), &l, Phase::AfterResponse);
        for i in 0..MAX_SAVES_PER_RUN {
            h.save_to_file(&format!("out/{i}.json")).unwrap();
        }
        assert!(matches!(
            h.save_to_file("out/x.json"),
            Err(ScriptSaveError::TooManySaves)
        ));
    }

    #[test]
    fn file_paths_stay_in_project() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert!(matches!(
            resolve_in_project(root, "../x.json"),
            Err(ScriptSaveError::OutsideProject)
        ));
        assert!(matches!(
            resolve_in_project(root, "a/../../x"),
            Err(ScriptSaveError::OutsideProject)
        ));
        assert!(matches!(
            resolve_in_project(root, "/etc/passwd"),
            Err(ScriptSaveError::AbsolutePath)
        ));
        assert!(matches!(resolve_in_project(root, " "), Err(ScriptSaveError::EmptyPath)));
        assert_eq!(
            resolve_in_project(root, "./responses/a.json").unwrap(),
            root.join("responses/a.json")
        );

        let l = live(200, r#"{"a":1}"#);
        let mut h = ScriptHost::new(root, root.join("r.yaml"), req(), &l, Phase::AfterResponse);
        let e = h.save_to_file("responses/last.json").unwrap();
        assert_eq!(
            e,
            ConsoleEntry::SavedFile {
                path: root.join("responses/last.json"),
                bytes: 7
            }
        );
        assert_eq!(
            fs::read_to_string(root.join("responses/last.json")).unwrap(),
            r#"{"a":1}"#
        );
    }

    #[cfg(windows)]
    #[test]
    fn names_windows_cant_keep_are_refused() {
        let root = Path::new("C:\\proj");
        // (The whole path is trimmed first, so a trailing space is tried mid-path.)
        for bad in ["con.json", "out/NUL.txt", "a.json:hidden", "report.", "dir /x.json"] {
            assert!(
                matches!(resolve_in_project(root, bad), Err(ScriptSaveError::WindowsName(_))),
                "{bad}"
            );
        }
        for bad in ["C:\\other\\x.json", "C:x.json", "\\\\server\\share\\x.json", "\\x.json"] {
            assert!(
                matches!(resolve_in_project(root, bad), Err(ScriptSaveError::AbsolutePath)),
                "{bad}"
            );
        }
        assert!(matches!(
            resolve_in_project(root, "a\\..\\..\\x.json"),
            Err(ScriptSaveError::OutsideProject)
        ));
        assert!(resolve_in_project(root, "responses\\console.json").is_ok());
    }

    /// A junction is Windows' folder link: it mustn't lead out either.
    #[cfg(windows)]
    #[test]
    fn junction_out_of_project_is_blocked() {
        let outside = tempfile::tempdir().unwrap();
        let proj = tempfile::tempdir().unwrap();
        let link = proj.path().join("link");
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(outside.path())
            .output()
            .unwrap();
        assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
        let l = live(200, "{}");
        let mut h = ScriptHost::new(proj.path(), proj.path().join("r.yaml"), req(), &l, Phase::AfterResponse);
        assert!(matches!(
            h.save_to_file("link/x.json"),
            Err(ScriptSaveError::OutsideProject)
        ));
        assert!(!outside.path().join("x.json").exists());
    }

    #[cfg(unix)]
    #[test]
    fn symlink_out_of_project_is_blocked() {
        let outside = tempfile::tempdir().unwrap();
        let proj = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), proj.path().join("link")).unwrap();
        let l = live(200, "{}");
        let mut h = ScriptHost::new(proj.path(), proj.path().join("r.yaml"), req(), &l, Phase::AfterResponse);
        assert!(matches!(
            h.save_to_file("link/x.json"),
            Err(ScriptSaveError::OutsideProject)
        ));
        assert!(!outside.path().join("x.json").exists());
    }

    #[test]
    fn binary_cannot_be_example() {
        let dir = tempfile::tempdir().unwrap();
        let l = LiveResponse {
            snapshot: ResponseSnapshot::Rest {
                status: 200,
                headers: vec![],
                body: String::new(),
            },
            raw: vec![0x89, 0xff, 0x00],
            content_type: Some("image/png".into()),
        };
        let mut h = ScriptHost::new(dir.path(), dir.path().join("r.yaml"), req(), &l, Phase::AfterResponse);
        assert!(matches!(
            h.save_as_example(None, SaveOptions::default()),
            Err(ScriptSaveError::BinaryResponse)
        ));
    }
}
