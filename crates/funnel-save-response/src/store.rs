//! Examples on disk. One YAML file per example, in a folder next to the
//! request file, so Git diffs stay small and two people saving examples
//! on the same request don't conflict:
//!
//! ```text
//! public-api/
//!   create-session.yaml
//!   create-session.examples/
//!     201-created.yaml
//!     wrong-password-401.yaml
//! ```

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use chrono::Utc;
use thiserror::Error;

use crate::model::{Example, RequestSnapshot, ResponseSnapshot};
use crate::naming;

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("could not read or write {}: {source}", label(path))]
    Io { path: PathBuf, source: io::Error },
    #[error("{} is not a valid example file: {source}", label(path))]
    Parse { path: PathBuf, source: serde_yaml::Error },
    #[error("example not found: {0}")]
    NotFound(String),
}

/// `<request>.examples/201-created.yaml`: enough to find the file, without
/// the whole path of this computer in a message.
fn label(path: &Path) -> String {
    let mut parts: Vec<_> = path.components().rev().take(2).collect();
    parts.reverse();
    let parts: Vec<_> = parts.iter().map(|c| c.as_os_str().to_string_lossy()).collect();
    parts.join("/")
}

fn io_err(path: &Path) -> impl FnOnce(io::Error) -> StoreError + '_ {
    move |source| StoreError::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// `…/create-session.yaml` → `…/create-session.examples/`
pub fn examples_dir(request_file: &Path) -> PathBuf {
    let stem = request_file.file_stem().and_then(|s| s.to_str()).unwrap_or("request");
    request_file.with_file_name(format!("{stem}.examples"))
}

/// The examples that can be read, oldest first (sidebar order).
pub fn list(request_file: &Path) -> Result<Vec<Example>, StoreError> {
    list_readable(request_file).map(|(list, _)| list)
}

/// Like [`list`], and what's wrong with the files that can't be read.
pub fn list_readable(request_file: &Path) -> Result<(Vec<Example>, Vec<StoreError>), StoreError> {
    let dir = examples_dir(request_file);
    let entries = match fs::read_dir(&dir) {
        Ok(e) => e,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Default::default()),
        Err(e) => return Err(io_err(&dir)(e)),
    };
    let (mut out, mut problems) = (Vec::new(), Vec::new());
    for entry in entries {
        let path = entry.map_err(io_err(&dir))?.path();
        if path.extension().and_then(|e| e.to_str()) != Some("yaml") {
            continue;
        }
        let read = fs::read_to_string(&path).map_err(io_err(&path)).and_then(|text| {
            // A byte-order mark (an editor on Windows) isn't part of the YAML.
            serde_yaml::from_str::<Example>(text.trim_start_matches('\u{feff}')).map_err(|source| StoreError::Parse {
                path: path.clone(),
                source,
            })
        });
        match read {
            // The file's own name, never the one written in it: that could
            // point at another file (`../…`), to be overwritten or deleted.
            Ok(mut ex) => {
                ex.id = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                out.push(ex);
            }
            Err(e) => problems.push(e),
        }
    }
    out.sort_by(|a, b| a.created_at.cmp(&b.created_at).then_with(|| a.name.cmp(&b.name)));
    Ok((out, problems))
}

/// "Save as example": builds the example with a default name and writes it.
/// Returns the new example so the caller can select it in the sidebar and
/// open it in a tab.
pub fn save_as_example(
    request_file: &Path,
    request: RequestSnapshot,
    response: ResponseSnapshot,
) -> Result<Example, StoreError> {
    let existing = list(request_file)?;
    let names: Vec<String> = existing.iter().map(|e| e.name.clone()).collect();
    let name = naming::default_example_name(&response, &names);
    let ex = Example {
        id: free_id(request_file, &name),
        name,
        created_at: Utc::now(),
        request,
        response,
    };
    write(request_file, &ex)?;
    Ok(ex)
}

/// Writes (creates or overwrites) one example.
pub fn write(request_file: &Path, ex: &Example) -> Result<PathBuf, StoreError> {
    let dir = examples_dir(request_file);
    fs::create_dir_all(&dir).map_err(io_err(&dir))?;
    let path = dir.join(format!("{}.yaml", ex.id));
    let text = serde_yaml::to_string(ex).expect("Example always serializes");
    // Write to a temp file first so a crash never leaves half a file in Git.
    // As funnel-infrastructure's `write_atomic` (this crate stands alone): a
    // temp name per write, and a few tries while Windows holds the file open
    // for a moment (an editor, `git status`).
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = dir.join(format!(".{}.yaml.{}-{n}.tmp", ex.id, std::process::id()));
    if let Err(e) = fs::write(&tmp, text) {
        // A full disk can leave half of it: never a stray file in the workspace.
        let _ = fs::remove_file(&tmp);
        return Err(io_err(&tmp)(e));
    }
    for tries in 1.. {
        match fs::rename(&tmp, &path) {
            Ok(()) => break,
            Err(e) if tries <= 5 && e.kind() == io::ErrorKind::PermissionDenied => {
                std::thread::sleep(std::time::Duration::from_millis(40 * tries));
            }
            Err(e) => {
                let _ = fs::remove_file(&tmp);
                return Err(io_err(&path)(e));
            }
        }
    }
    Ok(path)
}

/// Rename keeps the id (and file name) so Git sees a one-line change.
pub fn rename(request_file: &Path, id: &str, new_name: &str) -> Result<Example, StoreError> {
    let mut ex = list(request_file)?
        .into_iter()
        .find(|e| e.id == id)
        .ok_or_else(|| StoreError::NotFound(id.to_string()))?;
    ex.name = new_name.trim().to_string();
    write(request_file, &ex)?;
    Ok(ex)
}

/// Delete returns the removed example so the UI can offer Undo
/// (call `write` with it again).
pub fn delete(request_file: &Path, id: &str) -> Result<Example, StoreError> {
    let ex = list(request_file)?
        .into_iter()
        .find(|e| e.id == id)
        .ok_or_else(|| StoreError::NotFound(id.to_string()))?;
    let path = examples_dir(request_file).join(format!("{id}.yaml"));
    fs::remove_file(&path).map_err(io_err(&path))?;
    Ok(ex)
}

fn free_id(request_file: &Path, name: &str) -> String {
    let dir = examples_dir(request_file);
    let base = naming::slug(name);
    if !dir.join(format!("{base}.yaml")).exists() {
        return base;
    }
    (2..)
        .map(|n| format!("{base}-{n}"))
        .find(|id| !dir.join(format!("{id}.yaml")).exists())
        .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req() -> RequestSnapshot {
        RequestSnapshot::Rest {
            method: "POST".into(),
            url: "{{api}}/v2/sessions?remember=true".into(),
            headers: vec![("Content-Type".into(), "application/json".into())],
            body: Some(r#"{"email":"a@b.c"}"#.into()),
        }
    }
    fn resp(status: u16) -> ResponseSnapshot {
        ResponseSnapshot::Rest {
            status,
            headers: vec![],
            body: r#"{"token":"x"}"#.into(),
        }
    }

    #[test]
    fn save_list_rename_delete() {
        let tmp = tempfile::tempdir().unwrap();
        let rf = tmp.path().join("create-session.yaml");
        fs::write(&rf, "name: Create session\n").unwrap();

        let a = save_as_example(&rf, req(), resp(201)).unwrap();
        let b = save_as_example(&rf, req(), resp(201)).unwrap();
        assert_eq!(a.name, "201 Created");
        assert_eq!(b.name, "201 Created (2)");
        assert_ne!(a.id, b.id);
        assert!(examples_dir(&rf).join("201-created.yaml").exists());

        let r = rename(&rf, &b.id, "Session created").unwrap();
        assert_eq!(r.id, b.id);
        let names: Vec<_> = list(&rf).unwrap().into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["201 Created", "Session created"]);

        let gone = delete(&rf, &a.id).unwrap();
        assert_eq!(list(&rf).unwrap().len(), 1);
        write(&rf, &gone).unwrap(); // Undo
        assert_eq!(list(&rf).unwrap().len(), 2);
    }

    #[test]
    fn an_id_in_the_file_cant_reach_another_file_and_a_bad_file_hides_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let rf = tmp.path().join("a/b/r.yaml");
        fs::create_dir_all(rf.parent().unwrap()).unwrap();
        let victim = tmp.path().join("victim.yaml");
        fs::write(&victim, "precious").unwrap();
        let ex = save_as_example(&rf, req(), resp(201)).unwrap();
        let file = examples_dir(&rf).join(format!("{}.yaml", ex.id));
        let text = fs::read_to_string(&file).unwrap();
        fs::write(&file, text.replace(&format!("id: {}", ex.id), "id: ../../../victim")).unwrap();
        fs::write(examples_dir(&rf).join("bad.yaml"), "<<<<<<< HEAD\n").unwrap();

        let (all, problems) = list_readable(&rf).unwrap();
        assert_eq!(all[0].id, ex.id);
        assert_eq!(problems.len(), 1);
        assert!(delete(&rf, "../../../victim").is_err());
        delete(&rf, &ex.id).unwrap();
        assert_eq!(fs::read_to_string(&victim).unwrap(), "precious");
    }

    #[test]
    fn grpc_roundtrip_yaml() {
        let tmp = tempfile::tempdir().unwrap();
        let rf = tmp.path().join("create-order.yaml");
        let ex = save_as_example(
            &rf,
            RequestSnapshot::Grpc {
                service: "orders.v1.OrderService".into(),
                method: "CreateOrder".into(),
                message: r#"{"customer_id":"cus_8F2kd91"}"#.into(),
                metadata: vec![("authorization".into(), "Bearer {{token}}".into())],
            },
            ResponseSnapshot::Grpc {
                code: 0,
                message: r#"{"order_id":"ord_1"}"#.into(),
                metadata: vec![],
                trailers: vec![],
            },
        )
        .unwrap();
        assert_eq!(ex.name, "OK");
        assert_eq!(list(&rf).unwrap()[0], ex);
    }

    #[test]
    fn no_folder_means_no_examples() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(list(&tmp.path().join("x.yaml")).unwrap().is_empty());
    }
}
