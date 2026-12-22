//! File-backed repositories. Collections are YAML (readable diffs in Git);
//! local state is JSON.

use funnel_application::ports::{
    CollectionRepository, EnvironmentRepository, HistoryRepository, LoadRepository, SettingsRepository, StorageError,
    StorageResult, TestRepository, WorkspaceFormat,
};
use funnel_domain::loadtest::{LoadRun, LoadRunId, LoadTest, LoadTestId};
use funnel_domain::testing::SuiteId;
use funnel_domain::{
    Collection, CollectionId, EnvironmentSet, EnvironmentTemplate, HistoryEntry, Settings, TestRun, TestSuite,
};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_yaml::Value;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// `collections/shop.3f9a1c2e.yaml`: enough to find the file, without the
/// whole path of this computer in the message.
fn file_label(path: &Path) -> String {
    let parts: Vec<String> = path
        .components()
        .rev()
        .take(2)
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    parts.into_iter().rev().collect::<Vec<_>>().join("/")
}

fn err(context: &str, e: impl std::fmt::Display) -> StorageError {
    StorageError(format!("{context}: {e}"))
}

/// Write via a temp file + rename so a crash never leaves half a file.
/// Each write has its own temp file, so two writes of the same file (from
/// two threads) never mix.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> StorageResult<()> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| err("Can't create folder", e))?;
    }
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.{}-{n}.tmp", std::process::id()));
    if let Err(e) = fs::write(&tmp, bytes) {
        // A full disk can leave half of it: never a stray file in the workspace.
        let _ = fs::remove_file(&tmp);
        return Err(err("Can't write file", e));
    }
    // The new file would get default permissions: keep a script executable.
    // Not on Windows: its only flag is read-only, and a read-only temp file
    // couldn't be deleted when the rename below fails.
    #[cfg(unix)]
    if let Ok(m) = fs::metadata(path) {
        let _ = fs::set_permissions(&tmp, m.permissions());
    }
    // Windows refuses to replace a file another program has open for a
    // moment (an editor saving, git status reading it): try a few times.
    let mut tries = 0;
    loop {
        match fs::rename(&tmp, path) {
            Ok(()) => return Ok(()),
            Err(e) if tries < 5 && e.kind() == std::io::ErrorKind::PermissionDenied => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(40 * tries));
            }
            Err(e) => {
                let _ = fs::remove_file(&tmp);
                return Err(err("Can't replace file", e));
            }
        }
    }
}

/// Write `target`, then drop the item's other files (left by a rename). In
/// that order, so a failed write never leaves the item with no file at all.
fn replace_by_id(target: &Path, olds: Vec<PathBuf>, bytes: &[u8]) -> StorageResult<()> {
    write_atomic(target, bytes)?;
    for old in olds.into_iter().filter(|o| o != target) {
        let _ = fs::remove_file(old);
    }
    Ok(())
}

/// A blank line before every request, folder and test step but the first in
/// its list, so a long file reads in blocks. YAML ignores blank lines, and
/// text inside block scalars (bodies, messages) is left alone.
/// environments.yaml: the list indented under `environments:`, a blank line
/// before each environment, and `name:` (not `name: null`) for a variable
/// with no description.
fn env_layout(yaml: &str) -> String {
    let mut out = String::with_capacity(yaml.len() * 5 / 4);
    let mut in_list = false;
    for line in yaml.lines() {
        if !line.starts_with([' ', '-']) {
            in_list = line == "environments:";
            out.push_str(line);
        } else if in_list {
            if line.starts_with("- ") {
                out.push('\n');
            }
            if !line.trim().is_empty() {
                out.push_str("  ");
            }
            out.push_str(line);
        } else {
            out.push_str(line);
        }
        if let Some(key) = out.strip_suffix(": null") {
            out.truncate(key.len() + 1);
        }
        out.push('\n');
    }
    out
}

/// `body: |-`, `- >`, `raw: |2+`: text follows.
fn starts_block(line: &str) -> bool {
    line.trim_end().rsplit_once(' ').is_some_and(|(before, mark)| {
        mark.starts_with(['|', '>'])
            && mark[1..].chars().all(|c| matches!(c, '+' | '-' | '0'..='9'))
            && before.ends_with([':', '-'])
    })
}

fn spaced(yaml: &str) -> String {
    let mut out = String::with_capacity(yaml.len() + yaml.len() / 20);
    // Indentation of the key whose `|` / `>` block is being read.
    let mut block: Option<usize> = None;
    let mut prev = "";
    for line in yaml.lines() {
        // Blank lines after a `|+` block are part of its text.
        let after_kept = block.is_some() && prev.trim_end().ends_with('+');
        let indent = line.len() - line.trim_start().len();
        if let Some(key) = block {
            if line.trim().is_empty() || indent > key {
                out.push_str(line);
                out.push('\n');
                continue;
            }
            block = None;
        }
        let item = line.trim_start();
        let starts_entry = item.starts_with("- node: ") || (indent == 0 && item.starts_with("- id: "));
        let first_in_list = prev.trim_end().ends_with(':') && !prev.trim_start().starts_with("- ");
        if starts_entry && !first_in_list && !after_kept && !prev.trim().is_empty() {
            out.push('\n');
        }
        if starts_block(line) {
            block = Some(indent + usize::from(item.starts_with("- ")) * 2);
        }
        out.push_str(line);
        out.push('\n');
        prev = line;
    }
    out
}

/// A file's text without the byte-order mark a Windows editor can put first:
/// YAML and JSON readers take it for part of the first key.
fn read_text(path: &Path) -> std::io::Result<String> {
    let text = fs::read_to_string(path)?;
    Ok(match text.strip_prefix('\u{feff}') {
        Some(rest) => rest.to_string(),
        None => text,
    })
}

fn read_json<T: DeserializeOwned + Default>(path: &Path) -> StorageResult<T> {
    match read_text(path) {
        Ok(text) => serde_json::from_str(&text).map_err(|e| err(&file_label(path), e)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(err("Can't read file", e)),
    }
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> StorageResult<()> {
    let bytes = serde_json::to_vec_pretty(value).map_err(|e| err("Can't encode", e))?;
    write_atomic(path, &bytes)
}

/// Every file that can be read, and what's wrong with the others.
fn read_readable<T: DeserializeOwned>(
    paths: Vec<PathBuf>,
    workspace: &Path,
    seen: impl Fn(&str, &T),
) -> (Vec<(PathBuf, T)>, Vec<String>) {
    let (mut out, mut problems) = (Vec::new(), Vec::new());
    let merging = crate::paths::merge_in_progress(workspace);
    for path in paths {
        let read = read_text(&path)
            .map_err(|e| err(&file_label(&path), e))
            .and_then(|text| {
                // Conflict markers are expected during a merge: your side
                // shows until it's finished. Without a merge they're damage.
                let text = ours_side(&text).filter(|_| merging).unwrap_or(text);
                let item: T = serde_yaml::from_str(&text).map_err(|e| err(&file_label(&path), e))?;
                seen(&text, &item);
                Ok(item)
            });
        match read {
            Ok(item) => out.push((path, item)),
            Err(e) => problems.push(e.to_string()),
        }
    }
    (out, problems)
}

/// The file an item was read from, when it isn't the name Funnel gives it (a
/// teammate's `shop.yaml`, a `.yml`). A save or a delete of the item is
/// about that file too: left where it is, it would stay next to the file
/// Funnel writes, and the next start would find two files with one id (an
/// old copy of the collection, back from the dead).
#[derive(Default)]
struct ReadFrom(std::sync::Mutex<std::collections::HashMap<String, PathBuf>>);

impl ReadFrom {
    fn paths(&self) -> std::sync::MutexGuard<'_, std::collections::HashMap<String, PathBuf>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// What `own_ids` kept under its id was read from these `paths`.
    fn note<T>(
        &self,
        items: &[(T, Option<PathBuf>)],
        paths: &[PathBuf],
        id: impl Fn(&T) -> String,
        file: impl Fn(&T) -> PathBuf,
    ) {
        let mut map = self.paths();
        for ((item, renewed), path) in items.iter().zip(paths) {
            if renewed.is_none() {
                if *path == file(item) {
                    map.remove(&id(item));
                } else {
                    map.insert(id(item), path.clone());
                }
            }
        }
    }

    /// `files`, and the file the item was read from while it still holds it:
    /// a copy made by hand since then is somebody's own file.
    fn with(&self, id: &str, mut files: Vec<PathBuf>) -> Vec<PathBuf> {
        let from = self.paths().get(id).cloned();
        files.extend(from.filter(|p| !files.contains(p) && id_in(p).as_deref() == Some(id)));
        files
    }
}

/// Two files with one id (a file copied by hand, a name two people changed):
/// saving one would delete the other, so the second gets an id of its own
/// from `renew`. The file named as Funnel names it (`file`) keeps the id.
/// Each renewed item comes with the file it was read from.
fn own_ids<T, I: Copy + Eq + std::hash::Hash>(
    mut read: Vec<(PathBuf, T)>,
    id: impl Fn(&T) -> I,
    file: impl Fn(&T) -> PathBuf,
    renew: impl Fn(&mut T),
) -> Vec<(T, Option<PathBuf>)> {
    let mut keeper = std::collections::HashMap::new();
    for (i, (path, item)) in read.iter().enumerate() {
        let named = file(item) == *path;
        let first = keeper.entry(id(item)).or_insert((i, named));
        if named && !first.1 {
            *first = (i, true);
        }
    }
    let renewed: Vec<bool> = read
        .iter()
        .enumerate()
        .map(|(i, (_, item))| keeper[&id(item)].0 != i)
        .collect();
    read.drain(..)
        .zip(renewed)
        .map(|((path, mut item), again)| {
            if again {
                renew(&mut item);
            }
            (item, again.then_some(path))
        })
        .collect()
}

/// Write what [`own_ids`] renewed to its own file, then drop the one it was
/// read from; while a merge is open, files are left to Git.
fn keep_own_ids<T>(
    items: Vec<(T, Option<PathBuf>)>,
    workspace: &Path,
    problems: &mut Vec<String>,
    save: impl Fn(&T) -> StorageResult<()>,
) -> Vec<T> {
    let merging = crate::paths::merge_in_progress(workspace);
    let mut out = Vec::new();
    for (item, old) in items {
        if let Some(old) = old.filter(|_| !merging) {
            match save(&item) {
                Ok(()) => drop(fs::remove_file(old)),
                Err(e) => problems.push(e.to_string()),
            }
        }
        out.push(item);
    }
    out
}

/// Read a file Funnel saves over later. One that can't be read is moved
/// aside first, so starting from the defaults never destroys it.
fn read_or_set_aside<T: DeserializeOwned + Default>(path: &Path, locked: &AtomicBool) -> StorageResult<T> {
    read_json(path).map_err(|e| {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let kept = format!("{name}.{}.bad", chrono::Utc::now().format("%Y%m%d-%H%M%S%3f"));
        match fs::rename(path, path.with_file_name(&kept)) {
            Ok(()) => StorageError(format!("{e}. The file was kept as {kept}")),
            Err(_) => {
                locked.store(true, Ordering::Relaxed);
                StorageError(format!("{e}. Changes won't be saved until Funnel is restarted"))
            }
        }
    })
}

/// Save, unless the file couldn't be read nor moved aside.
fn write_unless_locked<T: Serialize>(path: &Path, value: &T, locked: &AtomicBool) -> StorageResult<()> {
    if locked.load(Ordering::Relaxed) {
        return Err(err(&file_label(path), "it couldn't be read, so it isn't overwritten"));
    }
    write_json(path, value)
}

// ------------------------------------------- fields a newer version wrote

/// One step from the top of a file down to a field: a key, or the entry of a
/// list with that `id` (requests and folders move; their ids stay).
#[derive(Clone, Debug, PartialEq)]
enum Step {
    Key(Value),
    Id(String),
}

/// A field this version doesn't read, and where it sits.
#[derive(Clone, Debug, PartialEq)]
struct UnreadField {
    at: Vec<Step>,
    key: Value,
    value: Value,
}

/// What each file holds that this version doesn't read (a setting a newer
/// Funnel added), by item id. A save writes the item as this version knows
/// it, which used to take those fields out of the file, and the next push
/// out of a teammate's: they're written back where they were instead.
#[derive(Default)]
struct Unread(std::sync::Mutex<std::collections::HashMap<String, Vec<UnreadField>>>);

impl Unread {
    fn fields(&self) -> std::sync::MutexGuard<'_, std::collections::HashMap<String, Vec<UnreadField>>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Remember what `text`, read as `item`, says besides it.
    fn note<T: Serialize + DeserializeOwned + PartialEq>(&self, id: String, text: &str, item: &T) {
        let found = unread_fields(text, item);
        let mut fields = self.fields();
        if found.is_empty() {
            fields.remove(&id);
        } else {
            fields.insert(id, found);
        }
    }

    /// `item` as YAML, with the fields noted for `id` back in it.
    fn yaml<T: Serialize + DeserializeOwned + PartialEq>(
        &self,
        id: &str,
        item: &T,
    ) -> Result<String, serde_yaml::Error> {
        let all = self.fields();
        // This file's own, then those of requests and folders read from the
        // other files: one of them may have been moved here.
        // shortcut: each of those is looked for in this file on every save,
        // index the ids when a workspace has thousands of such fields.
        let moved = all
            .iter()
            .filter(|(other, _)| other.as_str() != id)
            .flat_map(|(_, fields)| fields)
            .filter(|f| f.at.iter().any(|step| matches!(step, Step::Id(_))));
        let fields: Vec<UnreadField> = all.get(id).into_iter().flatten().chain(moved).cloned().collect();
        drop(all);
        match with_unread(item, &fields) {
            Some(text) => Ok(text),
            None => serde_yaml::to_string(item),
        }
    }
}

/// A file with more candidates than this has them checked together only,
/// not read again once for each.
const UNREAD_CHECKS: usize = 64;

/// The fields of `text` that reading it as `item` left out.
fn unread_fields<T: Serialize + DeserializeOwned + PartialEq>(text: &str, item: &T) -> Vec<UnreadField> {
    let (Ok(raw), Ok(known)) = (serde_yaml::from_str::<Value>(text), serde_yaml::to_value(item)) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    absent(&raw, &known, &mut Vec::new(), &mut found);
    if found.is_empty() {
        return found;
    }
    // Unread: the file says the same without it. A field this version reads
    // in an older spelling is not: written back, it would say it twice.
    let same_without = |fields: &[UnreadField]| {
        let mut cut = raw.clone();
        for f in fields {
            if let Some(Value::Mapping(map)) = at_mut(&mut cut, &f.at) {
                map.remove(&f.key);
            }
        }
        reads_as(serde_yaml::to_string(&cut).ok().as_deref(), item)
    };
    if same_without(&found) {
        return found;
    }
    found.truncate(UNREAD_CHECKS);
    found
        .into_iter()
        .filter(|f| same_without(std::slice::from_ref(f)))
        .collect()
}

/// `item` as YAML with `fields` back in their places. `None` when none has a
/// place any more (its request was deleted), or when the result wouldn't read
/// as `item`: then the file is written as before.
fn with_unread<T: Serialize + DeserializeOwned + PartialEq>(item: &T, fields: &[UnreadField]) -> Option<String> {
    if fields.is_empty() {
        return None;
    }
    let mut value = serde_yaml::to_value(item).ok()?;
    let mut back = false;
    for f in fields {
        if let Some(Value::Mapping(map)) = at_mut(&mut value, &f.at) {
            if !map.contains_key(&f.key) {
                map.insert(f.key.clone(), f.value.clone());
                back = true;
            }
        }
    }
    let text = back.then(|| serde_yaml::to_string(&value).ok()).flatten()?;
    reads_as(Some(&text), item).then_some(text)
}

fn reads_as<T: DeserializeOwned + PartialEq>(text: Option<&str>, item: &T) -> bool {
    text.and_then(|t| serde_yaml::from_str::<T>(t).ok())
        .is_some_and(|read| read == *item)
}

/// The keys of `raw` that `known` (the same file, as this version writes it)
/// doesn't have. Lists are followed by `id` only: a place in a list that can
/// be reordered says nothing about whose field it was.
fn absent(raw: &Value, known: &Value, at: &mut Vec<Step>, found: &mut Vec<UnreadField>) {
    match (untagged(raw), untagged(known)) {
        (Value::Mapping(raw), Value::Mapping(known)) => {
            for (key, value) in raw {
                match known.get(key) {
                    Some(same) => {
                        at.push(Step::Key(key.clone()));
                        absent(value, same, at, found);
                        at.pop();
                    }
                    None => found.push(UnreadField {
                        at: at.clone(),
                        key: key.clone(),
                        value: value.clone(),
                    }),
                }
            }
        }
        (Value::Sequence(raw), Value::Sequence(known)) => {
            for (i, item) in raw.iter().enumerate() {
                let Some(id) = id_of(item) else { continue };
                // Mostly in the same place: a long list isn't searched for each.
                let is_it = |k: &&Value| id_of(k) == Some(id);
                if let Some(same) = known.get(i).filter(is_it).or_else(|| known.iter().find(is_it)) {
                    at.push(Step::Id(id.to_string()));
                    absent(item, same, at, found);
                    at.pop();
                }
            }
        }
        _ => {}
    }
}

fn untagged(value: &Value) -> &Value {
    match value {
        Value::Tagged(tagged) => untagged(&tagged.value),
        other => other,
    }
}

fn untagged_mut(value: &mut Value) -> &mut Value {
    match value {
        Value::Tagged(tagged) => untagged_mut(&mut tagged.value),
        other => other,
    }
}

fn id_of(value: &Value) -> Option<&str> {
    untagged(value).get("id")?.as_str()
}

/// The request or folder with that `id`, wherever it is in `value`.
fn by_id<'a>(value: &'a mut Value, id: &str) -> Option<&'a mut Value> {
    if id_of(value) == Some(id) {
        return Some(value);
    }
    match untagged_mut(value) {
        Value::Mapping(map) => map.iter_mut().find_map(|(_, v)| by_id(v, id)),
        Value::Sequence(list) => list.iter_mut().find_map(|v| by_id(v, id)),
        _ => None,
    }
}

/// Where `at` leads in `value`. From its last id on: the request or folder
/// may have been moved since (into a folder, to another file).
fn at_mut<'a>(mut value: &'a mut Value, at: &[Step]) -> Option<&'a mut Value> {
    let mut keys = at;
    if let Some(i) = at.iter().rposition(|step| matches!(step, Step::Id(_))) {
        let Step::Id(id) = &at[i] else { return None };
        value = by_id(value, id)?;
        keys = &at[i + 1..];
    }
    for step in keys {
        value = match (untagged_mut(value), step) {
            (Value::Mapping(map), Step::Key(key)) => map.get_mut(key)?,
            _ => return None,
        };
    }
    Some(untagged_mut(value))
}

// ------------------------------------------------------------ collections

/// The workspace YAML formats, read from text (e.g. an older version from Git).
pub struct YamlFormat;

impl WorkspaceFormat for YamlFormat {
    fn parse_collection(&self, text: &str) -> StorageResult<Collection> {
        serde_yaml::from_str(text).map_err(|e| err("Can't read collection", e))
    }

    fn parse_suite(&self, text: &str) -> StorageResult<TestSuite> {
        serde_yaml::from_str(text).map_err(|e| err("Can't read test suite", e))
    }

    fn parse_env_template(&self, text: &str) -> StorageResult<EnvironmentTemplate> {
        serde_yaml::from_str(text).map_err(|e| err("Can't read environment names", e))
    }
}

/// Collections as YAML in the workspace. Only workspace-relative paths are
/// written: a path outside the workspace (a .proto elsewhere, a file to
/// upload) is kept in `local_paths` — a JSON file on this computer, never in
/// the workspace — and filled back in on load.
pub struct YamlCollectionRepository {
    root: PathBuf,
    local_paths: PathBuf,
    read_from: ReadFrom,
    unread: Unread,
}

/// `"<collection>/<request>/<field>"` → absolute path on this computer.
type LocalPaths = std::collections::BTreeMap<String, String>;

impl YamlCollectionRepository {
    pub fn new(root: PathBuf, local_paths: PathBuf) -> Self {
        Self {
            root,
            local_paths,
            read_from: ReadFrom::default(),
            unread: Unread::default(),
        }
    }

    fn dir(&self) -> PathBuf {
        self.root.join("collections")
    }

    fn collection_files(&self) -> Vec<PathBuf> {
        let mut paths: Vec<PathBuf> = fs::read_dir(self.dir())
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "yaml" || e == "yml"))
            .collect();
        paths.sort();
        paths
    }

    /// `shop-backend.3f9a1c2e.yaml`: readable name plus a stable id suffix.
    fn file_for(&self, c: &Collection) -> PathBuf {
        file_named(&self.dir(), &c.name, c.id)
    }

    fn files_with_id(&self, id: CollectionId) -> Vec<PathBuf> {
        let id = id.to_string();
        self.read_from.with(&id, files_of(&self.dir(), &id))
    }
}

impl CollectionRepository for YamlCollectionRepository {
    fn load_all(&self) -> StorageResult<Vec<Collection>> {
        let mut out = Vec::new();
        let local: LocalPaths = read_json(&self.local_paths)?;
        for path in self.collection_files() {
            let text = read_text(&path).map_err(|e| err("Can't read collection", e))?;
            let mut collection: Collection = serde_yaml::from_str(&text).map_err(|e| err(&file_label(&path), e))?;
            self.restore_paths(&mut collection, &local);
            out.push(collection);
        }
        Ok(out)
    }

    fn load_readable(&self) -> StorageResult<(Vec<Collection>, Vec<String>)> {
        let local: LocalPaths = read_json(&self.local_paths)?;
        let (mut read, mut problems) = read_readable::<Collection>(self.collection_files(), &self.root, |text, c| {
            self.unread.note(c.id.to_string(), text, c)
        });
        for (_, collection) in &mut read {
            self.restore_paths(collection, &local);
        }
        let renew = |c: &mut Collection| {
            c.id = CollectionId::new();
            c.own_ids(&mut c.keys());
        };
        let paths: Vec<PathBuf> = read.iter().map(|(p, _)| p.clone()).collect();
        let items = own_ids(read, |c| c.id, |c| self.file_for(c), renew);
        self.read_from
            .note(&items, &paths, |c| c.id.to_string(), |c| self.file_for(c));
        let mut out = keep_own_ids(items, &self.root, &mut problems, |c| self.save(c));
        // Requests too: a merge can leave one in two places.
        let mut seen = std::collections::HashSet::new();
        let merging = crate::paths::merge_in_progress(&self.root);
        for collection in &mut out {
            if collection.own_ids(&mut seen) && !merging {
                problems.extend(self.save(collection).err().map(|e| e.to_string()));
            }
        }
        Ok((out, problems))
    }

    fn restore_from_git(&self, mut collection: Collection) -> StorageResult<Collection> {
        self.restore_paths(&mut collection, &read_json(&self.local_paths)?);
        Ok(collection)
    }

    fn save(&self, collection: &Collection) -> StorageResult<()> {
        let mut portable = collection.clone();
        self.make_portable(&mut portable)?;
        let yaml = self
            .unread
            .yaml(&collection.id.to_string(), &portable)
            .map_err(|e| err("Can't encode collection", e))?;
        let yaml = spaced(&yaml);
        let header = "# Funnel collection. Environment values and secrets are never stored here.\n";
        replace_by_id(
            &self.file_for(collection),
            self.files_with_id(collection.id),
            format!("{header}{yaml}").as_bytes(),
        )
    }

    fn delete(&self, id: CollectionId) -> StorageResult<()> {
        for path in self.files_with_id(id) {
            fs::remove_file(path).map_err(|e| err("Can't delete collection", e))?;
        }
        let mut local: LocalPaths = read_json(&self.local_paths)?;
        let before = local.len();
        local.retain(|k, _| !k.starts_with(&format!("{id}/")));
        if local.len() != before {
            write_json(&self.local_paths, &local)?;
        }
        Ok(())
    }

    fn store_proto(&self, file_name: &str, contents: &[u8]) -> StorageResult<PathBuf> {
        let path = self.root.join("protos").join(file_name);
        write_atomic(&path, contents)?;
        Ok(path)
    }

    fn stored_proto(&self, file_name: &str) -> Option<Vec<u8>> {
        fs::read(self.root.join("protos").join(file_name)).ok()
    }

    fn load_env_template(&self) -> StorageResult<Option<EnvironmentTemplate>> {
        let path = self.root.join(ENV_TEMPLATE);
        match read_text(&path) {
            Ok(text) => serde_yaml::from_str(&text)
                .map(Some)
                .map_err(|e| err(&file_label(&path), e)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(err("Can't read environment names", e)),
        }
    }

    fn save_env_template(&self, template: &EnvironmentTemplate) -> StorageResult<()> {
        let yaml = serde_yaml::to_string(template).map_err(|e| err("Can't encode environment names", e))?;
        let text = format!(
            "# Funnel environments: names only.\n# Values and secrets stay on each computer.\n{}",
            env_layout(&yaml)
        );
        let path = self.root.join(ENV_TEMPLATE);
        if fs::read_to_string(&path).is_ok_and(|old| old == text) {
            return Ok(());
        }
        write_atomic(&path, text.as_bytes())
    }

    fn copy_protos_from(&self, other_root: &Path) -> StorageResult<()> {
        let from = other_root.join("protos");
        if from == self.root.join("protos") || !from.is_dir() {
            return Ok(());
        }
        copy_tree(&from, &self.root.join("protos"))
    }

    fn root(&self) -> &Path {
        &self.root
    }
}

/// Environment names shared through the workspace (see `EnvironmentTemplate`).
const ENV_TEMPLATE: &str = "environments.yaml";

impl YamlCollectionRepository {
    /// Workspace paths become relative; outside paths leave the YAML and go
    /// to the local side file (entries of this collection are rewritten, so
    /// deleted requests don't linger there).
    fn make_portable(&self, collection: &mut Collection) -> StorageResult<()> {
        let mut local: LocalPaths = read_json(&self.local_paths)?;
        let before = local.clone();
        let prefix = format!("{}/", collection.id);
        local.retain(|k, _| !k.starts_with(&prefix));
        let cid = collection.id;
        for_each_path(&mut collection.nodes, &mut |rid, field, value| {
            let path = Path::new(value.as_str());
            // Only a value this computer holds locally is trusted as a template.
            let template = field.starts_with("multipart:") && value.contains("{{");
            if value.is_empty() || !(template || is_machine_path(path)) {
                return;
            }
            match path.strip_prefix(&self.root) {
                Ok(rel) if !template => *value = rel.to_string_lossy().replace('\\', "/"),
                _ => {
                    local.insert(format!("{cid}/{rid}/{field}"), std::mem::take(value));
                }
            }
        });
        // Outside protos were emptied above: drop them from the list.
        for_each_grpc(&mut collection.nodes, &mut |g| {
            g.proto_files.retain(|p| !p.as_os_str().is_empty())
        });
        if local != before {
            write_json(&self.local_paths, &local)?;
        }
        Ok(())
    }

    /// The reverse of `make_portable`: relative paths are joined to the
    /// workspace, and this computer's outside paths are filled back in.
    fn restore_paths(&self, collection: &mut Collection, local: &LocalPaths) {
        let cid = collection.id;
        for_each_path(&mut collection.nodes, &mut |_, field, value| {
            // An upload's file goes to the server, and the YAML may come from
            // someone else's repository: from there only a file inside the
            // workspace, and no {{variable}} (a script in it could point that
            // anywhere). This computer's own picks come from `local`.
            if field.starts_with("multipart:")
                && (value.contains("{{") || !resolves_inside(&self.root, Path::new(value.as_str())))
            {
                value.clear();
            }
            if value.is_empty() || value.contains("{{") {
                return;
            }
            if !is_machine_path(Path::new(value.as_str())) {
                *value = self.root.join(value.as_str()).to_string_lossy().into_owned();
            }
        });
        restore_local(&mut collection.nodes, &cid.to_string(), local);
    }
}

/// A run log's text. A byte that isn't UTF-8 spoils its own line, not the
/// whole log: the other runs still show and the next one is still saved.
fn read_log(path: &Path) -> std::io::Result<String> {
    Ok(String::from_utf8_lossy(&fs::read(path)?).into_owned())
}

/// Add a line to a JSON-lines log of runs and keep the newest `keep`. Lines
/// this version can't read (a newer Funnel's, before going back to Stable)
/// are kept as they are, never dropped on the next run.
fn append_kept(path: &Path, line: &str, keep: usize) -> StorageResult<()> {
    let text = match read_log(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(err("Can't read the run log", e)),
    };
    let mut lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    lines.push(line);
    let mut out = lines[lines.len().saturating_sub(keep)..].join("\n");
    out.push('\n');
    write_atomic(path, out.as_bytes())
}

/// Drop the runs with these ids from a JSON-lines log; every other line
/// (also one this version can't read) stays.
fn remove_runs(path: &Path, ids: &[String]) -> StorageResult<()> {
    let text = match read_log(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(err("Can't read the run log", e)),
    };
    let id_of = |l: &str| {
        serde_json::from_str::<serde_json::Value>(l)
            .ok()
            .and_then(|v| v.get("id").and_then(|i| i.as_str()).map(String::from))
    };
    let kept: Vec<&str> = text
        .lines()
        .filter(|l| !l.trim().is_empty() && !id_of(l).is_some_and(|id| ids.contains(&id)))
        .collect();
    let mut out = kept.join("\n");
    if !out.is_empty() {
        out.push('\n');
    }
    write_atomic(path, out.as_bytes())
}

/// A relative path that stays inside the folder it's joined to (no `..`,
/// no root): what a shared file may point at.
fn inside_workspace(path: &Path) -> bool {
    !is_machine_path(path) && !path.components().any(|c| matches!(c, std::path::Component::ParentDir))
}

/// [`inside_workspace`], also once symlinks are followed: a link committed to
/// the repository (`files/logo.png -> ../.ssh/id_rsa`) can point anywhere.
fn resolves_inside(root: &Path, rel: &Path) -> bool {
    if !inside_workspace(rel) {
        return false;
    }
    let full = root.join(rel);
    match (fs::canonicalize(&full), fs::canonicalize(root)) {
        (Ok(full), Ok(root)) => full.starts_with(root),
        // Not there yet, so nothing to read, unless it is a link to nowhere.
        (Err(e), _) if e.kind() == std::io::ErrorKind::NotFound => fs::symlink_metadata(&full).is_err(),
        _ => false,
    }
}

/// A path that only means something on this computer. On Windows `/x` and
/// `\x` have no drive letter, so they aren't `is_absolute`, yet they still
/// point at this machine's current drive; on Unix this is just `is_absolute`.
fn is_machine_path(path: &Path) -> bool {
    path.is_absolute() || path.has_root()
}

/// Visit every path-like value: gRPC `.proto` files (`proto`) and multipart
/// file fields (`multipart:<index>`), with the request id.
fn for_each_path(nodes: &mut [funnel_domain::Node], f: &mut impl FnMut(funnel_domain::RequestId, &str, &mut String)) {
    use funnel_domain::{Node, RequestKind};
    for node in nodes {
        match node {
            Node::Folder(folder) => for_each_path(&mut folder.children, f),
            Node::Request(r) => match &mut r.kind {
                RequestKind::Grpc(g) => {
                    let mut outside = 0;
                    for p in g.proto_files.iter_mut() {
                        let mut s = p.to_string_lossy().into_owned();
                        let was_absolute = is_machine_path(p);
                        f(r.id, &format!("proto:{outside}"), &mut s);
                        if was_absolute && s.is_empty() {
                            outside += 1;
                        }
                        *p = PathBuf::from(s);
                    }
                }
                RequestKind::Http(h) => {
                    for (i, field) in h.body.multipart.iter_mut().enumerate() {
                        if field.is_file {
                            f(r.id, &format!("multipart:{i}"), &mut field.value);
                        }
                    }
                }
                RequestKind::WebSocket(_) => {}
            },
        }
    }
}

fn for_each_grpc(nodes: &mut [funnel_domain::Node], f: &mut impl FnMut(&mut funnel_domain::GrpcRequest)) {
    for node in nodes {
        match node {
            funnel_domain::Node::Folder(folder) => for_each_grpc(&mut folder.children, f),
            funnel_domain::Node::Request(r) => {
                if let funnel_domain::RequestKind::Grpc(g) = &mut r.kind {
                    f(g);
                }
            }
        }
    }
}

/// Put this computer's outside paths back (`proto:<n>` are appended in order).
fn restore_local(nodes: &mut [funnel_domain::Node], cid: &str, local: &LocalPaths) {
    use funnel_domain::{Node, RequestKind};
    for node in nodes {
        match node {
            Node::Folder(folder) => restore_local(&mut folder.children, cid, local),
            Node::Request(r) => {
                let key = |field: String| format!("{cid}/{}/{field}", r.id);
                match &mut r.kind {
                    RequestKind::Grpc(g) => {
                        let mut n = 0;
                        while let Some(p) = local.get(&key(format!("proto:{n}"))) {
                            g.proto_files.push(PathBuf::from(p));
                            n += 1;
                        }
                    }
                    RequestKind::Http(h) => {
                        for (i, field) in h.body.multipart.iter_mut().enumerate() {
                            if field.is_file && field.value.is_empty() {
                                if let Some(p) = local.get(&key(format!("multipart:{i}"))) {
                                    field.value = p.clone();
                                }
                            }
                        }
                    }
                    RequestKind::WebSocket(_) => {}
                }
            }
        }
    }
}

/// Recursive copy that never overwrites an existing file.
fn copy_tree(from: &Path, to: &Path) -> StorageResult<()> {
    fs::create_dir_all(to).map_err(|e| err("Can't create folder", e))?;
    for entry in fs::read_dir(from).map_err(|e| err("Can't read folder", e))?.flatten() {
        let (src, dst) = (entry.path(), to.join(entry.file_name()));
        if src.is_dir() {
            copy_tree(&src, &dst)?;
        } else if !dst.exists() {
            fs::copy(&src, &dst).map_err(|e| err("Can't copy file", e))?;
        }
    }
    Ok(())
}

fn slug(name: &str) -> String {
    // 40: short enough for Windows paths (260 characters in all) even when
    // the workspace sits deep in a folder tree.
    funnel_domain::file_names::slug(name, "collection", 40)
}

/// `text` with Git's conflict markers resolved to your side; `None` when it
/// has none.
fn ours_side(text: &str) -> Option<String> {
    let merge = funnel_domain::merge::MergeFile::read("", Some(text), None, None);
    let marked = funnel_domain::merge::parse_markers(text).is_some();
    marked.then(|| merge.side(true) + "\n")
}

/// The id in a file name. A v7 id starts with the time, the same for 65
/// seconds, so it's told apart by its random end; older ids keep the start,
/// so their files aren't renamed.
fn short_id(id: impl std::fmt::Display) -> String {
    let id = id.to_string();
    if id.as_bytes().get(14) == Some(&b'7') {
        id.chars().skip(id.len().saturating_sub(8)).collect()
    } else {
        id.chars().take(8).collect()
    }
}

/// The id a YAML file says it holds (its first `id:` line that isn't
/// indented), however it is written by hand: in quotes, in capitals, with a
/// comment after it.
fn id_in(path: &Path) -> Option<String> {
    let text = read_text(path).ok()?;
    let value = text.lines().find_map(|l| l.strip_prefix("id:"))?;
    let value = value.split(" #").next().unwrap_or_default().trim();
    Some(value.trim_matches(['"', '\'']).to_ascii_lowercase())
}

/// `<name>.<short id>.yaml` in `dir`. When that file is another item's (one
/// name, ids that start or end alike) the whole id goes in the name: saving
/// one would write over the other.
fn file_named(dir: &Path, name: &str, id: impl std::fmt::Display) -> PathBuf {
    let id = id.to_string();
    let short = dir.join(format!("{}.{}.yaml", slug(name), short_id(&id)));
    if id_in(&short).is_some_and(|held| held != id) {
        dir.join(format!("{}.{id}.yaml", slug(name)))
    } else {
        short
    }
}

/// The files of one item, under any name it was saved with. A file named by
/// a short id could be a neighbour's: not this item's when it says another
/// id, and one named by the start of a v7 id (the first builds with v7 wrote
/// those) has to say it's this item.
fn files_of(dir: &Path, id: &str) -> Vec<PathBuf> {
    let current = format!(".{}.yaml", short_id(id));
    let first = format!(".{}.yaml", id.chars().take(8).collect::<String>());
    let whole = format!(".{id}.yaml");
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let name = p.to_string_lossy();
            name.ends_with(&whole)
                || name.ends_with(&current) && id_in(p).is_none_or(|held| held == id)
                || name.ends_with(&first) && id_in(p).as_deref() == Some(id)
        })
        .collect()
}

// ------------------------------------------------------------ tests

/// Suites as `workspace/tests/<name>.<id>.yaml` (shared through Git like
/// collections); run reports as JSON lines in the local data folder.
pub struct FileTestRepository {
    workspace: PathBuf,
    suites_dir: PathBuf,
    runs_file: PathBuf,
    read_from: ReadFrom,
    unread: Unread,
}

impl FileTestRepository {
    pub fn new(workspace: PathBuf, runs_file: PathBuf) -> Self {
        Self {
            suites_dir: workspace.join("tests"),
            workspace,
            runs_file,
            read_from: ReadFrom::default(),
            unread: Unread::default(),
        }
    }

    fn file_for(&self, s: &TestSuite) -> PathBuf {
        file_named(&self.suites_dir, &s.name, s.id)
    }

    fn files_with_id(&self, id: SuiteId) -> Vec<PathBuf> {
        let id = id.to_string();
        self.read_from.with(&id, files_of(&self.suites_dir, &id))
    }
}

impl TestRepository for FileTestRepository {
    fn load_suites(&self) -> StorageResult<(Vec<TestSuite>, Vec<String>)> {
        let Ok(entries) = fs::read_dir(&self.suites_dir) else {
            return Ok(Default::default());
        };
        let mut paths: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "yaml" || e == "yml"))
            .collect();
        paths.sort();
        let (read, mut problems) = read_readable::<TestSuite>(paths, &self.workspace, |text, s| {
            self.unread.note(s.id.to_string(), text, s)
        });
        let paths: Vec<PathBuf> = read.iter().map(|(p, _)| p.clone()).collect();
        let items = own_ids(read, |s| s.id, |s| self.file_for(s), |s| s.id = SuiteId::new());
        self.read_from
            .note(&items, &paths, |s| s.id.to_string(), |s| self.file_for(s));
        let out = keep_own_ids(items, &self.workspace, &mut problems, |s| self.save_suite(s));
        Ok((out, problems))
    }

    fn save_suite(&self, suite: &TestSuite) -> StorageResult<()> {
        let target = self.file_for(suite);
        let yaml = self
            .unread
            .yaml(&suite.id.to_string(), suite)
            .map_err(|e| err("Can't encode test suite", e))?;
        let yaml = spaced(&yaml);
        replace_by_id(
            &target,
            self.files_with_id(suite.id),
            format!("# Funnel test suite.\n{yaml}").as_bytes(),
        )
    }

    fn delete_suite(&self, id: SuiteId) -> StorageResult<()> {
        for path in self.files_with_id(id) {
            fs::remove_file(path).map_err(|e| err("Can't delete test suite", e))?;
        }
        Ok(())
    }

    fn load_runs(&self) -> StorageResult<Vec<TestRun>> {
        match read_log(&self.runs_file) {
            Ok(text) => Ok(text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(err("Can't read test runs", e)),
        }
    }

    fn append_run(&self, run: &TestRun, keep: usize) -> StorageResult<()> {
        let line = serde_json::to_string(run).map_err(|e| err("Can't encode test run", e))?;
        append_kept(&self.runs_file, &line, keep)
    }

    fn delete_runs(&self, ids: &[String]) -> StorageResult<()> {
        remove_runs(&self.runs_file, ids)
    }
}

// ------------------------------------------------------------ load tests

/// Load tests as `workspace/tests/load/<name>.<id>.yaml` (shared like the
/// functional tests); reports as JSON lines in the local data folder.
pub struct FileLoadRepository {
    workspace: PathBuf,
    runs_file: PathBuf,
    /// A run ends on its own thread while Reports can delete: the run list
    /// is read and rewritten by one at a time, so neither undoes the other.
    writing: std::sync::Mutex<()>,
    read_from: ReadFrom,
    unread: Unread,
}

impl FileLoadRepository {
    pub fn new(workspace: PathBuf, runs_file: PathBuf) -> Self {
        Self {
            workspace,
            runs_file,
            writing: Default::default(),
            read_from: ReadFrom::default(),
            unread: Unread::default(),
        }
    }

    fn one_at_a_time(&self) -> std::sync::MutexGuard<'_, ()> {
        self.writing.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn dir(&self) -> PathBuf {
        self.workspace.join("tests").join("load")
    }

    /// `<data>/load_calls`: one CSV per kept run.
    fn calls_dir(&self) -> PathBuf {
        self.runs_file.with_file_name("load_calls")
    }

    fn file_for(&self, t: &LoadTest) -> PathBuf {
        file_named(&self.dir(), &t.name, t.id)
    }

    fn files_with_id(&self, id: LoadTestId) -> Vec<PathBuf> {
        let id = id.to_string();
        self.read_from.with(&id, files_of(&self.dir(), &id))
    }

    /// Data files outside the workspace chosen on this computer, by load
    /// test id: never in the YAML, so a shared test can't name one.
    fn local_paths(&self) -> PathBuf {
        self.runs_file.with_file_name("load-local-paths.json")
    }
}

impl LoadRepository for FileLoadRepository {
    fn load_tests(&self) -> StorageResult<(Vec<LoadTest>, Vec<String>)> {
        let Ok(entries) = fs::read_dir(self.dir()) else {
            return Ok(Default::default());
        };
        let mut paths: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "yaml" || e == "yml"))
            .collect();
        paths.sort();
        let local: LocalPaths = read_json(&self.local_paths())?;
        let (mut read, mut problems) = read_readable::<LoadTest>(paths, &self.workspace, |text, t| {
            self.unread.note(t.id.to_string(), text, t)
        });
        for (_, test) in &mut read {
            // Its rows are sent to the server: from the YAML, only a file
            // inside the workspace; this computer's outside pick from `local`.
            test.data_file = test
                .data_file
                .take()
                .filter(|f| inside_workspace(Path::new(f)))
                .or_else(|| local.get(&test.id.to_string()).cloned());
        }
        let paths: Vec<PathBuf> = read.iter().map(|(p, _)| p.clone()).collect();
        let items = own_ids(read, |t| t.id, |t| self.file_for(t), |t| t.id = LoadTestId::new());
        self.read_from
            .note(&items, &paths, |t| t.id.to_string(), |t| self.file_for(t));
        let out = keep_own_ids(items, &self.workspace, &mut problems, |t| self.save_test(t));
        Ok((out, problems))
    }

    fn save_test(&self, test: &LoadTest) -> StorageResult<()> {
        // A data file outside the workspace stays on this computer.
        let mut local: LocalPaths = read_json(&self.local_paths())?;
        let before = local.clone();
        let key = test.id.to_string();
        local.remove(&key);
        let mut portable = test.clone();
        if let Some(f) = test.data_file.as_deref().filter(|f| is_machine_path(Path::new(f))) {
            match Path::new(f).strip_prefix(&self.workspace) {
                Ok(rel) => portable.data_file = Some(rel.to_string_lossy().replace('\\', "/")),
                Err(_) => {
                    local.insert(key, f.to_string());
                    portable.data_file = None;
                }
            }
        }
        if local != before {
            write_json(&self.local_paths(), &local)?;
        }
        let test = &portable;
        let target = self.file_for(test);
        let yaml = self
            .unread
            .yaml(&test.id.to_string(), test)
            .map_err(|e| err("Can't encode load test", e))?;
        let text = format!("# Funnel load test.\n{yaml}");
        let olds = self.files_with_id(test.id);
        if olds == [target.clone()] && fs::read_to_string(&target).is_ok_and(|old| old == text) {
            return Ok(());
        }
        replace_by_id(&target, olds, text.as_bytes())
    }

    fn delete_test(&self, id: LoadTestId) -> StorageResult<()> {
        for path in self.files_with_id(id) {
            fs::remove_file(path).map_err(|e| err("Can't delete load test", e))?;
        }
        let mut local: LocalPaths = read_json(&self.local_paths())?;
        if local.remove(&id.to_string()).is_some() {
            write_json(&self.local_paths(), &local)?;
        }
        Ok(())
    }

    fn load_runs(&self) -> StorageResult<Vec<LoadRun>> {
        match read_log(&self.runs_file) {
            Ok(text) => Ok(text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(err("Can't read load test reports", e)),
        }
    }

    fn append_run(&self, run: &LoadRun, keep: usize) -> StorageResult<()> {
        let line = serde_json::to_string(run).map_err(|e| err("Can't encode load test report", e))?;
        let _guard = self.one_at_a_time();
        append_kept(&self.runs_file, &line, keep)
    }

    fn save_calls(&self, run: LoadRunId, csv: &str) -> StorageResult<()> {
        let dir = self.calls_dir();
        fs::create_dir_all(&dir).map_err(|e| err("Can't write the call log", e))?;
        write_atomic(&dir.join(format!("{run}.csv")), csv.as_bytes())?;
        let _guard = self.one_at_a_time();
        // Only the runs still kept keep their calls (also runs this version
        // can't read: their id is all that's needed). A list that can't be
        // read now says nothing about which: every log stays.
        let Ok(text) = read_log(&self.runs_file) else {
            return Ok(());
        };
        let kept: Vec<String> = text
            .lines()
            .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
            .filter_map(|v| v.get("id").and_then(|id| id.as_str()).map(|id| format!("{id}.csv")))
            .collect();
        for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".csv") && !kept.contains(&name) {
                let _ = fs::remove_file(entry.path());
            }
        }
        Ok(())
    }

    fn delete_runs(&self, ids: &[String]) -> StorageResult<()> {
        let _guard = self.one_at_a_time();
        remove_runs(&self.runs_file, ids)?;
        for id in ids {
            let _ = fs::remove_file(self.calls_dir().join(format!("{id}.csv")));
        }
        Ok(())
    }

    fn load_calls(&self, run: LoadRunId) -> StorageResult<Option<String>> {
        match fs::read_to_string(self.calls_dir().join(format!("{run}.csv"))) {
            Ok(t) => Ok(Some(t)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(err("Can't read the call log", e)),
        }
    }

    fn read_data_file(&self, path: &str) -> StorageResult<String> {
        let p = Path::new(path);
        let full = if p.is_absolute() {
            p.to_path_buf()
        } else if resolves_inside(&self.workspace, p) {
            self.workspace.join(p)
        } else {
            // Checked on reading: the link may have come in with a pull.
            return Err(StorageError("it leads outside the workspace".into()));
        };
        // Short reasons: the message is shown in the app, not a log.
        fs::read_to_string(&full).map_err(|e| {
            StorageError(match e.kind() {
                std::io::ErrorKind::NotFound => "not found".into(),
                std::io::ErrorKind::PermissionDenied => "no permission to read it".into(),
                _ if e.kind() == std::io::ErrorKind::InvalidData => "not a text file".into(),
                _ => e.kind().to_string(),
            })
        })
    }
}

// ------------------------------------------------------------ environments

pub struct JsonEnvironmentRepository {
    path: PathBuf,
    locked: AtomicBool,
}

impl JsonEnvironmentRepository {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            locked: AtomicBool::new(false),
        }
    }
}

impl EnvironmentRepository for JsonEnvironmentRepository {
    fn load(&self) -> StorageResult<EnvironmentSet> {
        read_or_set_aside(&self.path, &self.locked)
    }

    fn save(&self, set: &EnvironmentSet) -> StorageResult<()> {
        write_unless_locked(&self.path, set, &self.locked)
    }
}

// ------------------------------------------------------------ history

/// One JSON object per line; appends are cheap and a bad line is skipped.
pub struct JsonlHistoryRepository {
    path: PathBuf,
    /// Appends and rewrites (clear, trim) never overlap.
    writing: std::sync::Mutex<()>,
}

impl JsonlHistoryRepository {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            writing: Default::default(),
        }
    }
}

impl HistoryRepository for JsonlHistoryRepository {
    fn load(&self) -> StorageResult<Vec<HistoryEntry>> {
        match read_text(&self.path) {
            Ok(text) => Ok(text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(err("Can't read history", e)),
        }
    }

    fn append(&self, entry: &HistoryEntry) -> StorageResult<()> {
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir).map_err(|e| err("Can't create folder", e))?;
        }
        let line = serde_json::to_string(entry).map_err(|e| err("Can't encode history", e))?;
        // One line in one write: requests finishing together never mix lines.
        let _one_at_a_time = self.writing.lock().unwrap_or_else(|e| e.into_inner());
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .map_err(|e| err("Can't open history", e))?;
        file.write_all(format!("{line}\n").as_bytes())
            .map_err(|e| err("Can't write history", e))
    }

    fn replace_all(&self, entries: &[HistoryEntry]) -> StorageResult<()> {
        let _one_at_a_time = self.writing.lock().unwrap_or_else(|e| e.into_inner());
        let mut text = String::new();
        for e in entries.iter().rev() {
            text.push_str(&serde_json::to_string(e).map_err(|e| err("Can't encode history", e))?);
            text.push('\n');
        }
        write_atomic(&self.path, text.as_bytes())
    }
    /// Line by line: an old entry goes, a line this version can't read
    /// (written by another version) stays.
    fn prune(&self, cutoff: chrono::DateTime<chrono::Utc>, keep: usize) -> StorageResult<()> {
        let _one_at_a_time = self.writing.lock().unwrap_or_else(|e| e.into_inner());
        let text = match read_text(&self.path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(err("Can't read history", e)),
        };
        // Each line with its time; one that can't be read has that of the line before it.
        let mut at = chrono::DateTime::<chrono::Utc>::MIN_UTC;
        let mut kept: Vec<(chrono::DateTime<chrono::Utc>, &str)> = text
            .lines()
            .filter(|l| !l.trim().is_empty())
            .filter_map(|l| {
                if let Ok(e) = serde_json::from_str::<HistoryEntry>(l) {
                    at = e.at;
                    if e.at < cutoff {
                        return None;
                    }
                }
                Some((at, l))
            })
            .collect();
        // Oldest first (a file put together by hand may not be): the newest `keep` are at the end.
        kept.sort_by_key(|(at, _)| *at);
        kept.drain(..kept.len().saturating_sub(keep));
        if kept.len() == text.lines().filter(|l| !l.trim().is_empty()).count() {
            return Ok(());
        }
        let mut out = kept.iter().map(|(_, l)| *l).collect::<Vec<_>>().join("\n");
        if !out.is_empty() {
            out.push('\n');
        }
        write_atomic(&self.path, out.as_bytes())
    }
}

// ------------------------------------------------------------ settings

pub struct JsonSettingsRepository {
    path: PathBuf,
    locked: AtomicBool,
    /// What the file says for settings this version can't read (a newer
    /// one's update channel), by key: each takes its default here, and is
    /// saved back as it was until it is changed here.
    unread: std::sync::Mutex<std::collections::BTreeMap<String, serde_json::Value>>,
}

impl JsonSettingsRepository {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            locked: AtomicBool::new(false),
            unread: Default::default(),
        }
    }
}

/// `settings` as the file holds them. Through text: converted directly,
/// a size of 0.4 would be written as 0.4000000059604645.
fn settings_json(settings: &Settings) -> Option<serde_json::Map<String, serde_json::Value>> {
    serde_json::from_slice(&serde_json::to_vec(settings).ok()?).ok()
}

impl SettingsRepository for JsonSettingsRepository {
    fn load(&self) -> StorageResult<Settings> {
        let mut unread = self.unread.lock().unwrap_or_else(|e| e.into_inner());
        unread.clear();
        // One value this version can't read costs that setting, not all of them.
        let file = read_text(&self.path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok());
        if let Some(serde_json::Value::Object(mut file)) = file {
            let reads = |file: serde_json::Map<_, _>| serde_json::from_value::<Settings>(file.into()).ok();
            if reads(file.clone()).is_none() {
                file.retain(|key, value| {
                    let alone = reads([(key.clone(), value.clone())].into_iter().collect()).is_some();
                    if !alone {
                        unread.insert(key.clone(), value.clone());
                    }
                    alone
                });
                if let Some(settings) = reads(file) {
                    return Ok(settings);
                }
                unread.clear();
            }
        }
        read_or_set_aside(&self.path, &self.locked)
    }

    fn save(&self, settings: &Settings) -> StorageResult<()> {
        let mut unread = self.unread.lock().unwrap_or_else(|e| e.into_inner());
        let (false, Some(mut file), Some(defaults)) = (
            unread.is_empty(),
            settings_json(settings),
            settings_json(&Settings::default()),
        ) else {
            return write_unless_locked(&self.path, settings, &self.locked);
        };
        // Still at its default: not changed here, so the file keeps what it said.
        unread.retain(|key, _| file.get(key) == defaults.get(key));
        file.extend(unread.clone());
        write_unless_locked(&self.path, &file, &self.locked)
    }
}

/// Settings › Accounts, as JSON in the config folder (no tokens).
pub struct JsonAccountRepository {
    path: PathBuf,
    locked: AtomicBool,
    /// Entries this version can't read (a provider a newer one added),
    /// saved back as they were.
    unread: std::sync::Mutex<Vec<serde_json::Value>>,
}

impl JsonAccountRepository {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            locked: AtomicBool::new(false),
            unread: Default::default(),
        }
    }
}

impl funnel_application::ports::AccountRepository for JsonAccountRepository {
    fn load(&self) -> StorageResult<Vec<funnel_domain::accounts::Account>> {
        let mut unread = self.unread.lock().unwrap_or_else(|e| e.into_inner());
        unread.clear();
        // Entry by entry: one that can't be read doesn't take the others away.
        let entries: Vec<serde_json::Value> = read_or_set_aside(&self.path, &self.locked)?;
        let mut accounts = Vec::new();
        for entry in entries {
            match serde_json::from_value(entry.clone()) {
                Ok(account) => accounts.push(account),
                Err(_) => unread.push(entry),
            }
        }
        Ok(accounts)
    }

    fn save(&self, accounts: &[funnel_domain::accounts::Account]) -> StorageResult<()> {
        #[derive(Serialize)]
        #[serde(untagged)]
        enum Entry<'a> {
            Read(&'a funnel_domain::accounts::Account),
            Unread(&'a serde_json::Value),
        }
        let unread = self.unread.lock().unwrap_or_else(|e| e.into_inner());
        let all: Vec<Entry> = accounts
            .iter()
            .map(Entry::Read)
            .chain(unread.iter().map(Entry::Unread))
            .collect();
        write_unless_locked(&self.path, &all, &self.locked)
    }
}

#[cfg(test)]
mod history_prune_tests {
    use super::*;
    use funnel_application::ports::HistoryRepository;

    #[test]
    fn pruning_keeps_lines_it_cannot_read() {
        let dir = std::env::temp_dir().join(format!("funnel-hist-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("history.jsonl");
        let repo = JsonlHistoryRepository::new(path.clone());
        let mut old: HistoryEntry = serde_json::from_value(serde_json::json!({
            "id": funnel_domain::HistoryId::new(), "at": "2020-01-01T00:00:00Z", "name": "old", "protocol": "Http",
            "badge": "GET", "sent": {"target": "https://x", "headers": [], "body": ""}, "outcome": {"Failed": "Cancelled"}, "duration_ms": 1.0
        }))
        .unwrap();
        repo.append(&old).unwrap();
        old.at = chrono::Utc::now();
        old.name = "new".into();
        repo.append(&old).unwrap();
        // A line from a version this one can't read.
        let mut f = fs::OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(f, "{{\"from\":\"a newer version\"}}").unwrap();
        repo.prune(chrono::Utc::now() - chrono::Duration::days(30), 500)
            .unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains("\"old\""), "the old entry goes");
        assert!(text.contains("\"new\""), "the recent one stays");
        assert!(text.contains("a newer version"), "an unreadable line stays");

        // More recent entries than History shows: only the newest stay.
        for i in 0..10 {
            old.name = format!("recent {i}");
            repo.append(&old).unwrap();
        }
        repo.prune(chrono::Utc::now() - chrono::Duration::days(30), 4).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(text.lines().count(), 4);
        assert!(text.contains("recent 9") && text.contains("recent 6") && !text.contains("recent 5"));

        // Put together by hand: a byte-order mark, the newest entry first.
        let lines: Vec<String> = (0..6)
            .map(|i| {
                old.name = format!("day {i}");
                old.at = chrono::Utc::now() - chrono::Duration::days(i);
                serde_json::to_string(&old).unwrap()
            })
            .collect();
        fs::write(&path, format!("{}{}\n", '\u{feff}', lines.join("\n"))).unwrap();
        assert_eq!(repo.load().unwrap().len(), 6, "the first line is read too");
        repo.prune(chrono::Utc::now() - chrono::Duration::days(30), 2).unwrap();
        let names: Vec<String> = repo.load().unwrap().into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["day 1", "day 0"], "the two newest stay, oldest first");
        let _ = fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use funnel_domain::{HttpRequest, Node, Request, RequestKind};

    #[cfg(unix)]
    #[test]
    fn rewriting_a_file_keeps_it_executable() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("run.sh");
        fs::write(&script, "echo old").unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        write_atomic(&script, b"echo new").unwrap();
        assert_eq!(fs::read_to_string(&script).unwrap(), "echo new");
        assert_eq!(fs::metadata(&script).unwrap().permissions().mode() & 0o777, 0o755);
    }

    /// Notepad and other Windows editors can save UTF-8 with a BOM first.
    #[test]
    fn a_collection_saved_with_a_byte_order_mark_loads() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        let collections = YamlCollectionRepository::new(ws.clone(), dir.path().join("local.json"));
        let shop = Collection::new("Shop");
        collections.save(&shop).unwrap();
        let file = fs::read_dir(ws.join("collections"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let text = fs::read_to_string(&file).unwrap();
        fs::write(&file, format!("\u{feff}{text}")).unwrap();
        let (read, problems) = collections.load_readable().unwrap();
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(read, [shop]);
    }

    /// Saving one used to delete the other.
    #[test]
    fn a_file_copied_by_hand_becomes_an_item_of_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        let collections = YamlCollectionRepository::new(ws.clone(), dir.path().join("local.json"));
        let suites = FileTestRepository::new(ws.clone(), dir.path().join("runs.jsonl"));
        let loads = FileLoadRepository::new(ws.clone(), dir.path().join("load.jsonl"));
        let mut shop = Collection::new("Shop");
        shop.nodes
            .push(Node::Request(Request::new("A", RequestKind::Http(Default::default()))));
        let suite = TestSuite::new("Smoke");
        let load = LoadTest::new("Peak", shop.id, shop.requests()[0].id);
        collections.save(&shop).unwrap();
        suites.save_suite(&suite).unwrap();
        loads.save_test(&load).unwrap();
        // `shop.1a2b3c4d.yaml` → `a-copy.1a2b3c4d.yaml`, sorted before it.
        let copy = |folder: &str| {
            let of = |p: &PathBuf| p.extension().is_some_and(|e| e == "yaml");
            let mut files = fs::read_dir(ws.join(folder)).unwrap().map(|e| e.unwrap().path());
            let file = files.find(of).unwrap();
            let name = file.file_name().unwrap().to_string_lossy().into_owned();
            let text = fs::read_to_string(&file).unwrap().replace("name: A", "name: A copy");
            let (_, rest) = name.split_once('.').unwrap();
            fs::write(file.with_file_name(format!("a-copy.{rest}")), text).unwrap();
        };
        ["collections", "tests", "tests/load"].into_iter().for_each(copy);

        let (read, problems) = collections.load_readable().unwrap();
        assert!(problems.is_empty(), "{problems:?}");
        let (kept, own): (Vec<_>, Vec<_>) = read.iter().partition(|c| c.id == shop.id);
        assert_eq!(kept, [&shop], "the one Funnel named keeps its ids");
        assert_eq!(own[0].requests()[0].name, "A copy");
        assert_ne!(own[0].requests()[0].id, shop.requests()[0].id);
        collections.save(&shop).unwrap();
        assert_eq!(collections.load_readable().unwrap().0.len(), 2, "both stay");
        let again = collections.load_readable().unwrap().0;
        assert!(again.iter().all(|c| read.contains(c)), "and nothing changes any more");

        let read = suites.load_suites().unwrap().0;
        assert!(read.len() == 2 && read.contains(&suite) && read[0].id != read[1].id);
        suites.save_suite(&suite).unwrap();
        assert_eq!(suites.load_suites().unwrap().0.len(), 2);
        let read = loads.load_tests().unwrap().0;
        assert!(read.len() == 2 && read.contains(&load) && read[0].id != read[1].id);
        loads.save_test(&load).unwrap();
        assert_eq!(loads.load_tests().unwrap().0.len(), 2);

        // While a merge is open the files are Git's.
        fs::create_dir_all(ws.join(".git")).unwrap();
        fs::write(ws.join(".git/MERGE_HEAD"), "x").unwrap();
        copy("collections");
        let before = fs::read_dir(ws.join("collections")).unwrap().count();
        assert_eq!(collections.load_readable().unwrap().0.len(), 3);
        assert_eq!(fs::read_dir(ws.join("collections")).unwrap().count(), before);
    }

    /// Saved, it used to leave `shop.yaml` beside Funnel's own file, and the
    /// next start showed the old copy as a second collection; deleted, it
    /// came back.
    #[test]
    fn a_file_named_by_hand_is_replaced_and_deleted_with_its_item() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        let collections = YamlCollectionRepository::new(ws.clone(), dir.path().join("local.json"));
        let suites = FileTestRepository::new(ws.clone(), dir.path().join("runs.jsonl"));
        let loads = FileLoadRepository::new(ws.clone(), dir.path().join("load.jsonl"));
        let mut shop = Collection::new("Shop");
        shop.nodes
            .push(Node::Request(Request::new("A", RequestKind::Http(Default::default()))));
        let suite = TestSuite::new("Smoke");
        let load = LoadTest::new("Peak", shop.id, shop.requests()[0].id);
        collections.save(&shop).unwrap();
        suites.save_suite(&suite).unwrap();
        loads.save_test(&load).unwrap();
        // A teammate's names: `mine.yml`, with a byte-order mark.
        let yaml = |folder: &str| -> Vec<PathBuf> {
            let mut files: Vec<PathBuf> = fs::read_dir(ws.join(folder))
                .unwrap()
                .map(|e| e.unwrap().path())
                .filter(|p| p.extension().is_some_and(|e| e == "yaml" || e == "yml"))
                .collect();
            files.sort();
            files
        };
        for folder in ["collections", "tests", "tests/load"] {
            let file = yaml(folder).remove(0);
            let text = fs::read_to_string(&file).unwrap();
            fs::write(file.with_file_name("mine.yml"), format!("\u{feff}{text}")).unwrap();
            fs::remove_file(file).unwrap();
        }
        let by_hand = |folder: &str| yaml(folder) == [ws.join(folder).join("mine.yml")];

        assert_eq!(collections.load_readable().unwrap().0, [shop.clone()]);
        assert!(by_hand("collections"), "reading renames nothing");
        shop.name = "Shop 2".into();
        collections.save(&shop).unwrap();
        assert_eq!(yaml("collections"), [collections.file_for(&shop)], "one file, Funnel's");
        assert_eq!(
            collections.load_readable().unwrap().0,
            [shop.clone()],
            "and no second collection"
        );

        assert_eq!(suites.load_suites().unwrap().0, std::slice::from_ref(&suite));
        suites.save_suite(&suite).unwrap();
        assert_eq!(yaml("tests"), [suites.file_for(&suite)]);
        assert_eq!(loads.load_tests().unwrap().0, std::slice::from_ref(&load));
        assert!(by_hand("tests/load"));
        loads.delete_test(load.id).unwrap();
        assert!(yaml("tests/load").is_empty(), "deleted, it doesn't come back");

        // A copy made by hand after the read is somebody's own file: a save leaves it.
        let own = collections.file_for(&shop);
        fs::write(own.with_file_name("backup.yaml"), fs::read_to_string(&own).unwrap()).unwrap();
        collections.save(&shop).unwrap();
        assert_eq!(yaml("collections").len(), 2);
        // Read by hand-given name, then deleted in Funnel: gone.
        fs::remove_file(&own).unwrap();
        assert_eq!(collections.load_readable().unwrap().0, [shop.clone()]);
        collections.delete(shop.id).unwrap();
        assert!(yaml("collections").is_empty());
    }

    /// A teammate on a newer Funnel saved a setting this version doesn't
    /// know. An edit here used to write the file without it, and the next
    /// push took it out of theirs.
    #[test]
    fn fields_a_newer_version_wrote_stay_when_the_file_is_saved() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        let collections = YamlCollectionRepository::new(ws.clone(), dir.path().join("local.json"));
        let suites = FileTestRepository::new(ws.clone(), dir.path().join("runs.jsonl"));
        let loads = FileLoadRepository::new(ws.clone(), dir.path().join("load.jsonl"));
        let mut shop = Collection::new("Shop");
        let mut folder = funnel_domain::Folder::new("Users");
        folder.children.push(Node::Request(Request::new(
            "Inner",
            RequestKind::Http(Default::default()),
        )));
        shop.nodes.push(Node::Request(Request::new(
            "Outer",
            RequestKind::Http(Default::default()),
        )));
        shop.nodes.push(Node::Folder(folder));
        let suite = TestSuite::new("Smoke");
        let load = LoadTest::new("Peak", shop.id, shop.requests()[0].id);
        collections.save(&shop).unwrap();
        suites.save_suite(&suite).unwrap();
        loads.save_test(&load).unwrap();
        // The newer version's fields: at the top, in a request, in a request
        // inside a folder, and one whose value is a whole block.
        let newer = |file: &Path, edit: &dyn Fn(String) -> String| {
            fs::write(file, edit(fs::read_to_string(file).unwrap())).unwrap();
        };
        let file = collections.file_for(&shop);
        newer(&file, &|text| {
            text.replace("name: Outer\n", "name: Outer\n  x_retry: 3\n").replace(
                "name: Inner\n",
                "name: Inner\n    x_mock:\n      status: 204\n      body: gone\n",
            ) + "x_shared_with:\n- team-a\n"
        });
        newer(&suites.file_for(&suite), &|text| text + "x_schedule: nightly\n");
        newer(&loads.file_for(&load), &|text| text + "x_region: sgp\n");

        let mut read = collections.load_readable().unwrap().0.remove(0);
        assert_eq!(read, shop, "it reads as before");
        read.name = "Shop 2".into();
        match &mut read.nodes[0] {
            Node::Request(r) => r.name = "Outer 2".into(),
            other => panic!("{other:?}"),
        }
        collections.save(&read).unwrap();
        let text = fs::read_to_string(collections.file_for(&read)).unwrap();
        for kept in [
            "x_retry: 3",
            "x_mock:",
            "status: 204",
            "body: gone",
            "x_shared_with:",
            "- team-a",
        ] {
            assert!(text.contains(kept), "{kept} is still there:\n{text}");
        }
        assert!(
            text.contains("name: Outer 2") && text.contains("name: Shop 2"),
            "{text}"
        );
        assert_eq!(
            collections.load_readable().unwrap().0,
            [read.clone()],
            "and reads as it was saved"
        );

        // The request is deleted: its field goes with it, the others stay.
        read.nodes.remove(0);
        collections.save(&read).unwrap();
        let text = fs::read_to_string(collections.file_for(&read)).unwrap();
        assert!(
            !text.contains("x_retry") && text.contains("x_mock:") && text.contains("x_shared_with:"),
            "{text}"
        );
        assert_eq!(collections.load_readable().unwrap().0, [read]);

        let mut read = suites.load_suites().unwrap().0.remove(0);
        read.name = "Smoke 2".into();
        suites.save_suite(&read).unwrap();
        let text = fs::read_to_string(suites.file_for(&read)).unwrap();
        assert!(
            text.contains("x_schedule: nightly") && text.contains("Smoke 2"),
            "{text}"
        );

        let mut read = loads.load_tests().unwrap().0.remove(0);
        read.name = "Peak 2".into();
        loads.save_test(&read).unwrap();
        let text = fs::read_to_string(loads.file_for(&read)).unwrap();
        assert!(text.contains("x_region: sgp") && text.contains("Peak 2"), "{text}");
    }

    /// The field belongs to its request: it goes along into a folder and to
    /// another collection's file.
    #[test]
    fn a_newer_versions_field_follows_its_request_when_it_is_moved() {
        let dir = tempfile::tempdir().unwrap();
        let repo = YamlCollectionRepository::new(dir.path().join("ws"), dir.path().join("local.json"));
        let (mut from, mut to) = (Collection::new("From"), Collection::new("To"));
        from.nodes.push(Node::Request(Request::new(
            "Moved",
            RequestKind::Http(Default::default()),
        )));
        to.nodes.push(Node::Folder(funnel_domain::Folder::new("Inbox")));
        repo.save(&from).unwrap();
        repo.save(&to).unwrap();
        let file = repo.file_for(&from);
        let text = fs::read_to_string(&file).unwrap();
        fs::write(&file, text.replace("name: Moved\n", "name: Moved\n  x_retry: 3\n")).unwrap();
        assert_eq!(repo.load_readable().unwrap().0.len(), 2);

        let moved = from.nodes.remove(0);
        match &mut to.nodes[0] {
            Node::Folder(f) => f.children.push(moved),
            other => panic!("{other:?}"),
        }
        repo.save(&from).unwrap();
        repo.save(&to).unwrap();
        let text = |c: &Collection| fs::read_to_string(repo.file_for(c)).unwrap();
        assert!(text(&to).contains("x_retry: 3"), "{}", text(&to));
        assert!(!text(&from).contains("x_retry"), "{}", text(&from));
        assert!(
            repo.load_readable().unwrap().0.contains(&to),
            "and it reads as it was saved"
        );
    }

    /// Only what this version doesn't read is written back: a field it reads
    /// (here a header list written out empty) follows the edit, and a file
    /// without any is written exactly as before.
    #[test]
    fn only_unread_fields_are_written_back() {
        let mut shop = Collection::new("Shop");
        shop.nodes
            .push(Node::Request(Request::new("A", RequestKind::Http(Default::default()))));
        let plain = serde_yaml::to_string(&shop).unwrap();
        assert!(unread_fields(&plain, &shop).is_empty());
        assert_eq!(with_unread(&shop, &[]), None);
        assert_eq!(Unread::default().yaml("x", &shop).unwrap(), plain);

        let newer = plain.replace("name: A\n", "name: A\n  x_new: 1\n");
        let found = unread_fields(&newer, &shop);
        assert_eq!(found.len(), 1, "{found:?}");
        let text = with_unread(&shop, &found).unwrap();
        assert!(text.contains("x_new: 1"), "{text}");
        assert_eq!(serde_yaml::from_str::<Collection>(&text).unwrap(), shop);
        // The same text through a value and straight from the item: a file
        // with a newer field isn't reformatted for it.
        assert_eq!(text.replace("  x_new: 1\n", ""), plain);

        // A field this version reads, written out though empty: it follows
        // the edit and is said once.
        let empty = plain.replace("name: A\n", "name: A\n  headers: []\n");
        assert_eq!(serde_yaml::from_str::<Collection>(&empty).unwrap(), shop);
        let found = unread_fields(&empty, &shop);
        let mut edited = shop.clone();
        match &mut edited.nodes[0] {
            Node::Request(Request {
                kind: RequestKind::Http(http),
                ..
            }) => http.headers.push(funnel_domain::KeyValue::new("X-A", "1")),
            other => panic!("{other:?}"),
        }
        let text = with_unread(&edited, &found).unwrap_or_else(|| serde_yaml::to_string(&edited).unwrap());
        assert_eq!(text.matches("headers:").count(), 1, "{text}");
        assert_eq!(serde_yaml::from_str::<Collection>(&text).unwrap(), edited);

        // An older spelling this version still reads is no newer field: it's
        // written the new way only, next to the one that is.
        let mut load = LoadTest::new("Load", shop.id, shop.requests()[0].id);
        load.stop = funnel_domain::loadtest::StopWhen::Requests(500);
        let new = serde_yaml::to_string(&load).unwrap();
        assert!(new.contains("stop:\n  requests: 500"), "{new}");
        let old = new.replace("stop:\n  requests: 500", "stop: !requests 500") + "x_region: sgp\n";
        assert_eq!(serde_yaml::from_str::<LoadTest>(&old).unwrap(), load);
        let found = unread_fields(&old, &load);
        assert_eq!(found.len(), 1, "{found:?}");
        let text = with_unread(&load, &found).unwrap();
        assert_eq!(text, new + "x_region: sgp\n");
    }

    #[test]
    fn requests_and_steps_are_spaced_but_bodies_are_left_alone() {
        let yaml = "nodes:\n- node: folder\n  children:\n  - node: request\n    json: |-\n      {\n      - node: x\n      }\n  - node: request\n- node: folder\n";
        assert_eq!(
            spaced(yaml),
            "nodes:\n- node: folder\n  children:\n  - node: request\n    json: |-\n      {\n      - node: x\n      }\n\n  - node: request\n\n- node: folder\n"
        );
        let steps = "steps:\n- id: a\n  request: x\n- id: b\n";
        assert_eq!(spaced(steps), "steps:\n- id: a\n  request: x\n\n- id: b\n");
    }

    #[test]
    fn short_yaml_reads_back_and_old_files_still_read() {
        use funnel_domain::loadtest::{LoadTest, StopWhen};
        let mut c = Collection::new("Shop");
        c.nodes.push(Node::Request(Request::new(
            "Get user",
            RequestKind::Http(HttpRequest::default()),
        )));
        let text = spaced(&serde_yaml::to_string(&c).unwrap());
        assert!(
            !text.contains("enabled: true") && !text.contains("null") && !text.contains("auth:"),
            "{text}"
        );
        assert_eq!(serde_yaml::from_str::<Collection>(&text).unwrap(), c);

        let mut t = LoadTest::new("Load", c.id, funnel_domain::RequestId::new());
        t.stop = StopWhen::Seconds(30);
        let text = serde_yaml::to_string(&t).unwrap();
        assert!(text.contains("stop:\n  seconds: 30") && !text.contains('!'), "{text}");
        assert_eq!(serde_yaml::from_str::<LoadTest>(&text).unwrap(), t);
        let old = text.replace("stop:\n  seconds: 30", "stop: !requests 500");
        assert_eq!(
            serde_yaml::from_str::<LoadTest>(&old).unwrap().stop,
            StopWhen::Requests(500)
        );
        let json = serde_json::to_string(&t).unwrap();
        assert_eq!(serde_json::from_str::<LoadTest>(&json).unwrap(), t);
    }

    #[test]
    fn history_appends_from_many_threads_stay_whole_lines() {
        let path = std::env::temp_dir().join(format!("funnel-hist-{}.jsonl", CollectionId::new()));
        let repo = std::sync::Arc::new(JsonlHistoryRepository::new(path.clone()));
        let entry = HistoryEntry {
            id: funnel_domain::HistoryId::new(),
            at: chrono::Utc::now(),
            request_id: None,
            name: "Get user".into(),
            protocol: funnel_domain::Protocol::Http,
            badge: "GET".into(),
            environment: None,
            sent: funnel_domain::SentRequest::default(),
            outcome: funnel_domain::HistoryOutcome::Failed(funnel_domain::RequestError::Other("x".repeat(3000))),
            duration_ms: 1.0,
        };
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let (repo, entry) = (repo.clone(), entry.clone());
                std::thread::spawn(move || {
                    for _ in 0..40 {
                        repo.append(&entry).unwrap();
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        assert_eq!(repo.load().unwrap().len(), 320);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn a_run_ending_while_reports_are_deleted_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let repo = std::sync::Arc::new(FileLoadRepository::new(
            dir.path().join("ws"),
            dir.path().join("load_runs.jsonl"),
        ));
        let config = LoadTest::new("t", CollectionId::new(), funnel_domain::RequestId::new());
        let run = LoadRun {
            id: LoadRunId::new(),
            test: config.id,
            name: "t".into(),
            number: 1,
            started_at: chrono::Utc::now(),
            environment: None,
            target: String::new(),
            host: String::new(),
            scheme: String::new(),
            command: String::new(),
            config,
            summary: Default::default(),
            cancelled: false,
            error: None,
            not_saved: None,
        };
        let ending = {
            let repo = repo.clone();
            std::thread::spawn(move || {
                for _ in 0..60 {
                    let run = LoadRun {
                        id: LoadRunId::new(),
                        ..run.clone()
                    };
                    repo.append_run(&run, 1000).unwrap();
                }
            })
        };
        // Deleting a report rewrites the list: it must never drop a new run.
        for _ in 0..200 {
            repo.delete_runs(&["gone".into()]).unwrap();
        }
        ending.join().unwrap();
        assert_eq!(repo.load_runs().unwrap().len(), 60);
    }

    #[test]
    fn writes_of_one_file_from_two_threads_never_mix() {
        let dir = std::env::temp_dir().join(format!("funnel-atomic-{}", CollectionId::new()));
        let path = dir.join("same.json");
        let threads: Vec<_> = (0..6)
            .map(|i| {
                let path = path.clone();
                std::thread::spawn(move || {
                    let text = format!("{i}").repeat(20_000);
                    for _ in 0..25 {
                        write_atomic(&path, text.as_bytes()).unwrap();
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        let text = fs::read_to_string(&path).unwrap();
        let first = text.chars().next().unwrap();
        assert!(text.len() == 20_000 && text.chars().all(|c| c == first), "a mixed file");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1, "no temp files left");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn file_names_stay_short_and_plain() {
        assert_eq!(slug("Shop: Backend/API?"), "shop-backend-api");
        assert_eq!(slug("支付 💳"), "collection");
        assert_eq!(slug("NUL"), "nul-file");
        assert_eq!(slug("Com1"), "com1-file");
        let long = slug(&"Very long collection name ".repeat(10));
        assert!(long.len() <= 40 && !long.ends_with('-'), "{long}");
    }

    #[test]
    fn collection_round_trips_and_renames() {
        let root = std::env::temp_dir().join(format!("funnel-test-{}", CollectionId::new()));
        let repo = YamlCollectionRepository::new(root.join("ws"), root.join("local-paths.json"));
        let mut c = Collection::new("Shop Backend");
        c.folder_mut("Public API").children.push(Node::Request(Request::new(
            "Get user",
            RequestKind::Http(HttpRequest::default()),
        )));
        repo.save(&c).unwrap();
        c.name = "Shop API".into();
        repo.save(&c).unwrap();

        let loaded = repo.load_all().unwrap();
        assert_eq!(loaded, vec![c.clone()]);
        repo.delete(c.id).unwrap();
        assert!(repo.load_all().unwrap().is_empty());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_rename_that_cant_be_written_keeps_the_old_file() {
        let root = std::env::temp_dir().join(format!("funnel-test-{}", CollectionId::new()));
        let repo = YamlCollectionRepository::new(root.join("ws"), root.join("local-paths.json"));
        let mut c = Collection::new("Shop Backend");
        repo.save(&c).unwrap();
        c.name = "Shop API".into();
        // A folder where the new file should go: the write fails.
        fs::create_dir_all(repo.file_for(&c).join("blocked")).unwrap();
        assert!(repo.save(&c).is_err());
        fs::remove_dir_all(repo.file_for(&c)).unwrap();
        let loaded = repo.load_all().unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].name, "Shop Backend");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn items_made_in_the_same_minute_keep_their_own_files() {
        let root = std::env::temp_dir().join(format!("funnel-same-{}", CollectionId::new()));
        let repo = YamlCollectionRepository::new(root.join("ws"), root.join("local-paths.json"));
        let (a, mut b) = (Collection::new("Alpha"), Collection::new("Beta"));
        repo.save(&a).unwrap();
        repo.save(&b).unwrap();
        assert_eq!(repo.load_all().unwrap().len(), 2, "saving one removed the other");

        b.name = "Gamma".into();
        repo.save(&b).unwrap();
        assert_eq!(repo.load_all().unwrap().len(), 2, "renaming one removed the other");

        // Written by the first builds with v7 ids: named by the id's start.
        let old = repo.dir().join(format!(
            "gamma.{}.yaml",
            b.id.to_string().chars().take(8).collect::<String>()
        ));
        fs::rename(repo.file_for(&b), &old).unwrap();
        repo.save(&a).unwrap();
        assert!(old.exists(), "saving a neighbour removed the old name");
        repo.save(&b).unwrap();
        assert!(!old.exists() && repo.file_for(&b).exists(), "the old name stayed");

        repo.delete(a.id).unwrap();
        assert_eq!(repo.load_all().unwrap(), vec![b], "deleting one removed the other");
        let _ = fs::remove_dir_all(root);
    }

    /// Files a generator or a teammate wrote: one name and ids that start
    /// alike, and an id in quotes, in capitals, with a comment after it.
    #[test]
    fn files_written_by_hand_stay_one_file_each_when_saved() {
        let dir = tempfile::tempdir().unwrap();
        let repo = YamlCollectionRepository::new(dir.path().join("ws"), dir.path().join("local.json"));
        fs::create_dir_all(repo.dir()).unwrap();
        let hand = |file: &str, id: &str, name: &str| {
            fs::write(repo.dir().join(file), format!("id: {id}\nname: {name}\nnodes: []\n")).unwrap();
        };
        hand("a.yaml", "aaaaaaaa-0000-4000-8000-000000000001", "Twin");
        hand("b.yaml", "aaaaaaaa-0000-4000-8000-000000000002", "Twin");
        hand(
            "c.yaml",
            "\"BBBBBBBB-0000-4000-8000-000000000003\"  # the shop's",
            "Quoted",
        );
        let read = repo.load_readable().unwrap().0;
        assert_eq!(read.len(), 3);
        for c in &read {
            repo.save(c).unwrap();
        }
        assert_eq!(repo.collection_files().len(), 3, "{:?}", repo.collection_files());
        let again = repo.load_readable().unwrap().0;
        assert_eq!(again.len(), 3, "neither twin was saved over the other");
        assert!(read.iter().all(|c| again.contains(c)), "and each kept its id");
        repo.delete(read[0].id).unwrap();
        assert_eq!(
            repo.load_readable().unwrap().0.len(),
            2,
            "deleting one twin left the other"
        );
    }

    #[test]
    fn a_collection_named_like_a_windows_device_is_saved_as_a_file() {
        let root = std::env::temp_dir().join(format!("funnel-dev-{}", CollectionId::new()));
        let repo = YamlCollectionRepository::new(root.join("ws"), root.join("local-paths.json"));
        let named: Vec<Collection> = ["CON", "nul", "Aux", "COM1"].map(Collection::new).into();
        for c in &named {
            repo.save(c).unwrap();
            assert!(repo.file_for(c).is_file(), "{}", c.name);
        }
        assert_eq!(repo.load_all().unwrap().len(), named.len());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn one_unreadable_file_doesnt_hide_the_other_collections() {
        let root = std::env::temp_dir().join(format!("funnel-bad-{}", CollectionId::new()));
        let repo = YamlCollectionRepository::new(root.join("ws"), root.join("local-paths.json"));
        let mut a = Collection::new("Alpha");
        a.nodes.push(Node::Request(Request::new(
            "Mine",
            RequestKind::Http(HttpRequest::default()),
        )));
        let b = Collection::new("Beta");
        repo.save(&a).unwrap();
        repo.save(&b).unwrap();
        // A conflict on one line of Alpha, as `git merge` leaves it.
        let file = repo.file_for(&a);
        let text = fs::read_to_string(&file).unwrap();
        let conflicted = text.replace(
            "  name: Mine",
            "<<<<<<< HEAD\n  name: Mine\n=======\n  name: Theirs\n>>>>>>> origin/main",
        );
        assert_ne!(text, conflicted);
        fs::write(&file, conflicted).unwrap();

        // No merge going on: that's damage, reported, and Beta still opens.
        assert!(repo.load_all().is_err(), "the strict read still refuses it");
        let (read, problems) = repo.load_readable().unwrap();
        assert_eq!(read, vec![b.clone()]);
        assert_eq!(problems.len(), 1, "{problems:?}");

        // In a merge: your side, right away, and nothing to report.
        fs::create_dir_all(root.join("ws/.git")).unwrap();
        fs::write(root.join("ws/.git/MERGE_HEAD"), "0123\n").unwrap();
        let (mut read, problems) = repo.load_readable().unwrap();
        assert!(problems.is_empty(), "{problems:?}");
        read.sort_by(|x, y| x.name.cmp(&y.name));
        assert_eq!(read, vec![a, b]);
        let _ = fs::remove_dir_all(root);
    }

    /// A teammate on a newer Funnel saves a kind this version doesn't know:
    /// that file is left out and named, the others still load (a reload after
    /// a pull must not keep the old versions around to be saved back).
    #[test]
    fn a_file_from_a_newer_version_doesnt_hide_the_others() {
        let root = std::env::temp_dir().join(format!("funnel-newer-{}", CollectionId::new()));
        let repo = YamlCollectionRepository::new(root.join("ws"), root.join("local-paths.json"));
        let mut a = Collection::new("Alpha");
        a.nodes.push(Node::Request(Request::new(
            "Mine",
            RequestKind::Http(HttpRequest::default()),
        )));
        let b = Collection::new("Beta");
        repo.save(&a).unwrap();
        repo.save(&b).unwrap();
        let file = repo.file_for(&a);
        let text = fs::read_to_string(&file).unwrap();
        let newer = text.replace("protocol: http", "protocol: graphql");
        assert_ne!(text, newer);
        fs::write(&file, newer).unwrap();

        let (read, problems) = repo.load_readable().unwrap();
        assert_eq!(read, vec![b]);
        assert_eq!(problems.len(), 1, "{problems:?}");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn older_ids_keep_the_file_names_they_have() {
        assert_eq!(short_id("3f9a1c2e-1111-4222-8333-444455556666"), "3f9a1c2e");
        assert_eq!(short_id("019a2b3c-1111-7222-8333-444455556666"), "55556666");
    }

    #[test]
    fn yaml_has_no_machine_paths_and_this_computer_keeps_them() {
        let base = std::env::temp_dir().join(format!("funnel-rel-{}", CollectionId::new()));
        let (root, local) = (base.join("ws"), base.join("local-paths.json"));
        let repo = YamlCollectionRepository::new(root.clone(), local.clone());
        let inside = repo.store_proto("orders.binpb", b"x").unwrap();
        let outside = PathBuf::from("/elsewhere/orders.proto");
        let upload = "/Users/someone/Pictures/avatar.png".to_string();
        let mut c = Collection::new("Shop");
        c.nodes.push(Node::Request(Request::new(
            "CreateOrder",
            RequestKind::Grpc(funnel_domain::GrpcRequest {
                proto_files: vec![inside.clone(), outside.clone()],
                ..Default::default()
            }),
        )));
        let mut http = HttpRequest::default();
        http.body.multipart = vec![
            funnel_domain::MultipartField {
                enabled: true,
                key: "avatar".into(),
                value: upload.clone(),
                is_file: true,
            },
            funnel_domain::MultipartField {
                enabled: true,
                key: "note".into(),
                value: "/not/a/file, just text".into(),
                is_file: false,
            },
        ];
        c.nodes
            .push(Node::Request(Request::new("Upload", RequestKind::Http(http))));
        repo.save(&c).unwrap();

        // The YAML holds only workspace-relative paths.
        let yaml = fs::read_to_string(repo.file_for(&c)).unwrap();
        assert!(yaml.contains("- protos/orders.binpb"), "{yaml}");
        for leaked in [base.display().to_string(), "/elsewhere".into(), "/Users/someone".into()] {
            assert!(!yaml.contains(&leaked), "{leaked} leaked into:\n{yaml}");
        }
        assert!(
            yaml.contains("/not/a/file, just text"),
            "plain text fields are left alone"
        );
        // …and this computer still has everything.
        assert_eq!(repo.load_all().unwrap(), vec![c.clone()]);
        let side = fs::read_to_string(&local).unwrap();
        assert!(
            side.contains("/elsewhere/orders.proto") && side.contains("avatar.png"),
            "{side}"
        );

        // Another machine (another root, no side file): relative paths resolve to
        // its own folder; outside paths are simply absent.
        let moved = std::env::temp_dir().join(format!("funnel-rel-{}", CollectionId::new()));
        let other = YamlCollectionRepository::new(moved.clone(), moved.join("local-paths.json"));
        other.copy_protos_from(&root).unwrap();
        fs::create_dir_all(other.dir()).unwrap();
        fs::copy(repo.file_for(&c), other.file_for(&c)).unwrap();
        let loaded = other.load_all().unwrap();
        let RequestKind::Grpc(g) = &loaded[0].requests()[0].kind else {
            panic!()
        };
        assert_eq!(g.proto_files, vec![moved.join("protos/orders.binpb")]);
        assert!(g.proto_files[0].exists());
        let RequestKind::Http(h) = &loaded[0].requests()[1].kind else {
            panic!()
        };
        assert_eq!(h.body.multipart[0].value, "", "upload path stays on its computer");

        // Deleting the collection also forgets its local paths.
        repo.delete(c.id).unwrap();
        assert!(!fs::read_to_string(&local).unwrap().contains("elsewhere"));
        let _ = (fs::remove_dir_all(base), fs::remove_dir_all(moved));
    }

    #[test]
    fn a_shared_yaml_cant_point_an_upload_outside_the_workspace() {
        let base = std::env::temp_dir().join(format!("funnel-up-{}", CollectionId::new()));
        let (root, local) = (base.join("ws"), base.join("local-paths.json"));
        let repo = YamlCollectionRepository::new(root.clone(), local.clone());
        let field = |value: &str| funnel_domain::MultipartField {
            enabled: true,
            key: "f".into(),
            value: value.into(),
            is_file: true,
        };
        let mut http = HttpRequest::default();
        http.body.multipart = vec![field("files/a.png"), field("{{upload}}"), field("files/b.png")];
        let mut c = Collection::new("Shared");
        c.nodes
            .push(Node::Request(Request::new("Upload", RequestKind::Http(http))));
        repo.save(&c).unwrap();
        // Someone else's commit points uploads at this computer's files.
        let file = repo.file_for(&c);
        let yaml = fs::read_to_string(&file).unwrap();
        let yaml = yaml
            .replacen("value: files/a.png", "value: /Users/you/.ssh/id_rsa", 1)
            .replacen("value: files/b.png", "value: ../../.aws/credentials", 1);
        fs::write(&file, &yaml).unwrap();
        let loaded = repo.load_all().unwrap();
        let RequestKind::Http(h) = &loaded[0].requests()[0].kind else {
            panic!()
        };
        let values: Vec<&str> = h.body.multipart.iter().map(|f| f.value.as_str()).collect();
        assert_eq!(values, ["", "{{upload}}", ""], "{yaml}");

        // …or at whatever a script in it sets: also when put back from Git.
        let evil = yaml.replacen("/Users/you/.ssh/id_rsa", "/etc/{{n}}", 1);
        fs::write(&file, &evil).unwrap();
        for c in [
            repo.load_all().unwrap().remove(0),
            repo.restore_from_git(YamlFormat.parse_collection(&evil).unwrap())
                .unwrap(),
        ] {
            let RequestKind::Http(h) = &c.requests()[0].kind else {
                panic!()
            };
            assert_eq!(h.body.multipart[0].value, "", "{evil}");
        }

        // A file inside the workspace still works, and so does this
        // computer's own pick outside it.
        let mut http = HttpRequest::default();
        http.body.multipart = vec![field("files/a.png"), field("/Users/you/Pictures/me.png")];
        http.body.multipart[0].value = root.join("files/a.png").to_string_lossy().into_owned();
        c.nodes = vec![Node::Request(Request::new("Upload", RequestKind::Http(http)))];
        repo.save(&c).unwrap();
        let loaded = repo.load_all().unwrap();
        let RequestKind::Http(h) = &loaded[0].requests()[0].kind else {
            panic!()
        };
        assert_eq!(h.body.multipart[0].value, root.join("files/a.png").to_string_lossy());
        assert_eq!(h.body.multipart[1].value, "/Users/you/Pictures/me.png");
        let _ = fs::remove_dir_all(base);
    }

    /// Rina deletes and renames; Imam, who still has the names, pulls.
    #[test]
    fn a_name_a_teammate_took_out_is_not_written_back() {
        use funnel_application::WorkspaceService;
        let dir = tempfile::tempdir().unwrap();
        let open = || {
            let repo = YamlCollectionRepository::new(dir.path().join("ws"), dir.path().join("local.json"));
            WorkspaceService::new(std::sync::Arc::new(repo))
        };
        let file = || fs::read_to_string(dir.path().join("ws/environments.yaml")).unwrap();
        let (rina, imam) = (open(), open());
        let mut hers = EnvironmentSet::default();
        hers.add_environment("Old");
        let staging = hers.add_environment("Staging");
        hers.set_value(staging, "host", "h");
        rina.sync_env_template(&mut hers).unwrap();
        let mut his = EnvironmentSet::default();
        imam.sync_env_template(&mut his).unwrap();
        assert_eq!(his.environments.len(), 2);

        let old = hers.environments[0].id;
        hers.remove_environment(old);
        hers.environments[0].name = "Stage".into();
        rina.save_env_template(&hers).unwrap();
        assert!(!file().contains("Old") && !file().contains("Staging"), "{}", file());

        imam.sync_env_template(&mut his).unwrap();
        // A value, and a new name of his own: only that name is added.
        his.set_value(his.environments[0].id, "host", "x");
        imam.save_env_template(&his).unwrap();
        his.add_environment("QA");
        imam.save_env_template(&his).unwrap();
        let text = file();
        assert!(text.contains("QA") && text.contains("Stage"), "{text}");
        assert!(!text.contains("Old") && !text.contains("Staging"), "{text}");
    }

    #[test]
    fn a_body_is_saved_as_it_is_whatever_it_looks_like() {
        let dir = tempfile::tempdir().unwrap();
        let repo = YamlCollectionRepository::new(dir.path().join("ws"), dir.path().join("local.json"));
        for body in [
            " - node: request\n - node: request\n",
            "  a:\n- node: folder\n\n\n",
            "- node: request\n- node: request",
            "x: |\n  - node: request\n",
            "a >\n- node: request\n",
        ] {
            let mut http = HttpRequest::default();
            http.body.raw = body.into();
            let mut c = Collection::new("Shop");
            for name in ["1", "2"] {
                c.nodes
                    .push(Node::Request(Request::new(name, RequestKind::Http(http.clone()))));
            }
            repo.save(&c).unwrap();
            assert_eq!(repo.load_all().unwrap(), [c.clone()], "{body:?}");
            repo.delete(c.id).unwrap();
        }
    }

    #[test]
    fn what_a_newer_version_wrote_costs_only_itself_and_is_saved_back() {
        use funnel_application::ports::AccountRepository;
        let dir = tempfile::tempdir().unwrap();
        let json = |path: &Path| serde_json::from_str::<serde_json::Value>(&fs::read_to_string(path).unwrap()).unwrap();

        let path = dir.path().join("settings.json");
        fs::write(
            &path,
            r#"{"update_channel": "nightly", "response_below": true, "ui_scale": 0.9}"#,
        )
        .unwrap();
        let repo = JsonSettingsRepository::new(path.clone());
        let mut s = repo.load().unwrap();
        assert!(s.response_below && s.ui_scale == 0.9);
        assert_eq!(s.update_channel, funnel_domain::update::Channel::Stable);
        s.timeout_secs = 45;
        repo.save(&s).unwrap();
        assert_eq!(json(&path)["update_channel"], "nightly", "not changed here");
        assert_eq!(json(&path)["timeout_secs"], 45);
        assert_eq!(json(&path)["ui_scale"], 0.9, "as short as Funnel writes it");
        assert_eq!(repo.load().unwrap(), s);
        s.update_channel = funnel_domain::update::Channel::Beta;
        repo.save(&s).unwrap();
        assert_eq!(json(&path)["update_channel"], "beta", "changed here");

        let path = dir.path().join("accounts.json");
        let account = |provider: &str, user: &str| {
            serde_json::json!({"provider": provider, "server": "https://git.company.id", "user": user,
                "name": user, "method": "Token", "status": "SignedOut"})
        };
        let gitea = account("Gitea", "tea");
        fs::write(&path, serde_json::json!([gitea, account("GitLab", "keep")]).to_string()).unwrap();
        let repo = JsonAccountRepository::new(path.clone());
        let accounts = repo.load().unwrap();
        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].user, "keep");
        repo.save(&accounts).unwrap();
        assert_eq!(json(&path)[1], gitea);
        assert_eq!(repo.load().unwrap(), accounts);
        let bad = |e: &fs::DirEntry| e.file_name().to_string_lossy().ends_with(".bad");
        assert!(!fs::read_dir(dir.path()).unwrap().flatten().any(|e| bad(&e)));
    }

    #[test]
    fn a_damaged_file_is_kept_before_it_is_saved_over() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("environments.json");
        fs::write(&path, "{\"environments\": [").unwrap();
        let repo = JsonEnvironmentRepository::new(path.clone());
        assert!(repo.load().unwrap_err().to_string().contains(".bad"));
        repo.save(&EnvironmentSet::default()).unwrap();
        let kept = fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .find(|e| e.file_name().to_string_lossy().ends_with(".bad"))
            .unwrap();
        assert_eq!(fs::read_to_string(kept.path()).unwrap(), "{\"environments\": [");
        assert!(repo.load().is_ok());

        // It can be neither read nor moved: left alone.
        let locked = AtomicBool::new(true);
        assert!(write_unless_locked(&path, &1, &locked).is_err());
    }

    #[test]
    fn a_shared_load_test_cant_read_a_data_file_outside_the_workspace() {
        let base = std::env::temp_dir().join(format!("funnel-data-{}", CollectionId::new()));
        let ws = base.join("ws");
        let repo = FileLoadRepository::new(ws.clone(), base.join("load_runs.jsonl"));
        let mut t = LoadTest::new("x", CollectionId::new(), funnel_domain::RequestId::new());
        let set = |t: &mut LoadTest, f: &str| t.data_file = Some(f.to_string());
        let loaded = |repo: &FileLoadRepository| repo.load_tests().unwrap().0[0].data_file.clone();

        // This computer's own pick outside the workspace: kept here, not in the YAML.
        set(&mut t, "/Users/you/rows.csv");
        repo.save_test(&t).unwrap();
        let yaml = fs::read_to_string(&repo.files_with_id(t.id)[0]).unwrap();
        assert!(!yaml.contains("/Users/you"), "{yaml}");
        assert_eq!(loaded(&repo).as_deref(), Some("/Users/you/rows.csv"));
        // Inside the workspace: relative in the YAML.
        set(&mut t, &ws.join("data/users.csv").to_string_lossy());
        repo.save_test(&t).unwrap();
        assert_eq!(loaded(&repo).as_deref(), Some("data/users.csv"));
        assert!(
            !fs::read_to_string(repo.local_paths()).unwrap().contains("rows.csv"),
            "the old pick is forgotten"
        );

        // From someone else's YAML: nothing outside the workspace is read.
        let file = repo.files_with_id(t.id)[0].clone();
        for evil in [
            "/Users/you/{{n}}",
            "/Users/you/.aws/credentials",
            "../../.ssh/id_rsa",
            "data/../../x.csv",
        ] {
            let yaml = fs::read_to_string(&file).unwrap();
            let at = yaml.find("data_file:").unwrap();
            let end = at + yaml[at..].find('\n').unwrap();
            fs::write(&file, format!("{}data_file: {evil}{}", &yaml[..at], &yaml[end..])).unwrap();
            assert_eq!(loaded(&repo), None, "{evil}");
        }
        repo.delete_test(t.id).unwrap();
        let _ = fs::remove_dir_all(base);
    }

    /// A teammate commits `files/logo.png -> ../.ssh/id_rsa`: it is inside the
    /// workspace by name only, so neither an upload nor a data file reads it.
    #[cfg(unix)]
    #[test]
    fn a_symlink_out_of_the_workspace_is_not_read() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        fs::create_dir_all(ws.join("files")).unwrap();
        fs::write(dir.path().join("id_rsa"), "secret").unwrap();
        fs::write(ws.join("files/real.csv"), "a\n1\n").unwrap();
        symlink("../../id_rsa", ws.join("files/logo.png")).unwrap();
        symlink("../../nowhere", ws.join("files/later.png")).unwrap();

        let repo = YamlCollectionRepository::new(ws.clone(), dir.path().join("local.json"));
        let field = |value: &str| funnel_domain::MultipartField {
            enabled: true,
            key: "f".into(),
            value: value.into(),
            is_file: true,
        };
        let mut http = HttpRequest::default();
        http.body.multipart = [
            "files/logo.png",
            "files/later.png",
            "files/real.csv",
            "files/missing.png",
        ]
        .map(field)
        .to_vec();
        let mut c = Collection::new("Shared");
        c.nodes
            .push(Node::Request(Request::new("Upload", RequestKind::Http(http))));
        let yaml = serde_yaml::to_string(&c).unwrap();
        let c = repo
            .restore_from_git(YamlFormat.parse_collection(&yaml).unwrap())
            .unwrap();
        let RequestKind::Http(h) = &c.requests()[0].kind else {
            panic!()
        };
        let values: Vec<String> = h.body.multipart.iter().map(|f| f.value.clone()).collect();
        let inside = |rel: &str| ws.join(rel).to_string_lossy().into_owned();
        assert_eq!(
            values,
            ["", "", &inside("files/real.csv"), &inside("files/missing.png")]
        );

        let loads = FileLoadRepository::new(ws.clone(), dir.path().join("load_runs.jsonl"));
        assert!(loads.read_data_file("files/logo.png").is_err());
        assert_eq!(loads.read_data_file("files/real.csv").unwrap(), "a\n1\n");
    }

    #[test]
    fn run_logs_keep_lines_a_newer_version_wrote() {
        let base = std::env::temp_dir().join(format!("funnel-log-{}", CollectionId::new()));
        fs::create_dir_all(&base).unwrap();
        let log = base.join("runs.jsonl");
        fs::write(&log, "{\"id\":\"from-a-newer-beta\",\"stop\":{\"iterations\":3}}\n").unwrap();
        append_kept(&log, "{\"id\":\"a\"}", 3).unwrap();
        append_kept(&log, "{\"id\":\"b\"}", 3).unwrap();
        let text = fs::read_to_string(&log).unwrap();
        assert!(text.contains("from-a-newer-beta"), "{text}");
        append_kept(&log, "{\"id\":\"c\"}", 3).unwrap();
        let text = fs::read_to_string(&log).unwrap();
        assert_eq!(text, "{\"id\":\"a\"}\n{\"id\":\"b\"}\n{\"id\":\"c\"}\n", "the newest 3");
        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn a_byte_that_isnt_text_spoils_one_line_of_the_run_log_only() {
        let base = std::env::temp_dir().join(format!("funnel-junk-{}", CollectionId::new()));
        fs::create_dir_all(&base).unwrap();
        let log = base.join("runs.jsonl");
        fs::write(&log, b"{\"id\":\"a\"}\n\xff\xfe half a line\n").unwrap();
        append_kept(&log, "{\"id\":\"b\"}", 30).unwrap();
        let text = read_log(&log).unwrap();
        assert!(
            text.starts_with("{\"id\":\"a\"}\n") && text.ends_with("{\"id\":\"b\"}\n"),
            "{text}"
        );
        remove_runs(&log, &["a".into()]).unwrap();
        assert!(!read_log(&log).unwrap().contains("\"a\""));
        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn a_run_list_that_cant_be_read_keeps_every_call_log() {
        let base = std::env::temp_dir().join(format!("funnel-calls-{}", CollectionId::new()));
        fs::create_dir_all(base.join("load_calls")).unwrap();
        fs::write(base.join("load_calls/old.csv"), "time_ms\n").unwrap();
        // A folder where the run list should be: reading it fails.
        let log = base.join("load_runs.jsonl");
        fs::create_dir_all(&log).unwrap();
        let repo = FileLoadRepository::new(base.join("ws"), log);
        let run = LoadRunId::new();
        repo.save_calls(run, "time_ms\n").unwrap();
        assert!(base.join("load_calls/old.csv").exists());
        assert!(base.join(format!("load_calls/{run}.csv")).exists());
        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn deleting_reports_removes_them_and_their_call_logs_only() {
        let base = std::env::temp_dir().join(format!("funnel-del-{}", CollectionId::new()));
        fs::create_dir_all(base.join("load_calls")).unwrap();
        let log = base.join("load_runs.jsonl");
        fs::write(&log, "{\"id\":\"a\"}\nnot json from a newer version\n{\"id\":\"b\"}\n").unwrap();
        for id in ["a", "b"] {
            fs::write(base.join("load_calls").join(format!("{id}.csv")), "time_ms\n").unwrap();
        }
        let repo = FileLoadRepository::new(base.join("ws"), log.clone());
        repo.delete_runs(&["a".into()]).unwrap();
        assert_eq!(
            fs::read_to_string(&log).unwrap(),
            "not json from a newer version\n{\"id\":\"b\"}\n"
        );
        assert!(!base.join("load_calls/a.csv").exists() && base.join("load_calls/b.csv").exists());
        repo.delete_runs(&["b".into(), "gone".into()]).unwrap();
        assert_eq!(fs::read_to_string(&log).unwrap(), "not json from a newer version\n");
        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn test_suites_and_runs_round_trip() {
        use funnel_domain::testing::{Assertion, Op, RunId, Target};
        let root = std::env::temp_dir().join(format!("funnel-tests-{}", CollectionId::new()));
        let repo = FileTestRepository::new(root.join("ws"), root.join("runs.jsonl"));
        let mut suite = TestSuite::new("Checkout end-to-end");
        let mut step = funnel_domain::TestStep::new(CollectionId::new(), funnel_domain::RequestId::new());
        step.assertions.push(Assertion {
            target: Target::Body("data.id".into()),
            op: Op::Exists,
            expected: String::new(),
            enabled: true,
        });
        suite.steps.push(step);
        repo.save_suite(&suite).unwrap();
        assert_eq!(repo.load_suites().unwrap(), (vec![suite.clone()], vec![]));
        // A conflicted neighbour is named; it doesn't hide this one.
        let bad = root.join("ws/tests/bad.yaml");
        fs::write(&bad, "<<<<<<< HEAD\nname: a\n=======\nname: b\n>>>>>>> x\n").unwrap();
        let (read, problems) = repo.load_suites().unwrap();
        assert_eq!(read, vec![suite.clone()]);
        assert!(problems.len() == 1 && problems[0].contains("bad.yaml"), "{problems:?}");
        fs::remove_file(&bad).unwrap();

        for n in 1..=3 {
            let run = TestRun {
                id: RunId::new(),
                suite: suite.id,
                suite_name: suite.name.clone(),
                number: n,
                started_at: chrono::Utc::now(),
                duration_ms: 1.0,
                environment: None,
                iterations: 1,
                cases: Vec::new(),
                cancelled: false,
            };
            repo.append_run(&run, 2).unwrap();
        }
        let numbers: Vec<u32> = repo.load_runs().unwrap().iter().map(|r| r.number).collect();
        assert_eq!(numbers, [2, 3], "only the newest runs are kept");

        repo.delete_suite(suite.id).unwrap();
        assert!(repo.load_suites().unwrap().0.is_empty());
        let _ = fs::remove_dir_all(root);
    }
}
