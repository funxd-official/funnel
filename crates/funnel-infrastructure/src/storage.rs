//! File-backed repositories. Collections are YAML (readable diffs in Git);
//! local state is JSON.

use funnel_application::ports::{
    CollectionRepository, EnvironmentRepository, HistoryRepository, SettingsRepository, StorageError, StorageResult,
    TestRepository,
};
use funnel_domain::testing::SuiteId;
use funnel_domain::{Collection, CollectionId, EnvironmentSet, HistoryEntry, Settings, TestRun, TestSuite};
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

fn err(context: &str, e: impl std::fmt::Display) -> StorageError {
    StorageError(format!("{context}: {e}"))
}

/// Write via a temp file + rename so a crash never leaves half a file.
fn write_atomic(path: &Path, bytes: &[u8]) -> StorageResult<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| err("Can't create folder", e))?;
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, bytes).map_err(|e| err("Can't write file", e))?;
    fs::rename(&tmp, path).map_err(|e| err("Can't replace file", e))
}

fn read_json<T: DeserializeOwned + Default>(path: &Path) -> StorageResult<T> {
    match fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text).map_err(|e| err(&path.display().to_string(), e)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(err("Can't read file", e)),
    }
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> StorageResult<()> {
    let bytes = serde_json::to_vec_pretty(value).map_err(|e| err("Can't encode", e))?;
    write_atomic(path, &bytes)
}

// ------------------------------------------------------------ collections

pub struct YamlCollectionRepository {
    root: PathBuf,
}

impl YamlCollectionRepository {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    fn dir(&self) -> PathBuf {
        self.root.join("collections")
    }

    /// `shop-backend.3f9a1c2e.yaml`: readable name plus a stable id suffix.
    fn file_for(&self, c: &Collection) -> PathBuf {
        self.dir().join(format!("{}.{}.yaml", slug(&c.name), short_id(c.id)))
    }

    fn files_with_id(&self, id: CollectionId) -> Vec<PathBuf> {
        let suffix = format!(".{}.yaml", short_id(id));
        fs::read_dir(self.dir())
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.to_string_lossy().ends_with(&suffix))
            .collect()
    }
}

impl CollectionRepository for YamlCollectionRepository {
    fn load_all(&self) -> StorageResult<Vec<Collection>> {
        let mut out = Vec::new();
        let Ok(entries) = fs::read_dir(self.dir()) else {
            return Ok(out);
        };
        let mut paths: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "yaml" || e == "yml"))
            .collect();
        paths.sort();
        for path in paths {
            let text = fs::read_to_string(&path).map_err(|e| err("Can't read collection", e))?;
            let collection: Collection =
                serde_yaml::from_str(&text).map_err(|e| err(&path.display().to_string(), e))?;
            out.push(collection);
        }
        Ok(out)
    }

    fn save(&self, collection: &Collection) -> StorageResult<()> {
        let target = self.file_for(collection);
        // A rename changes the file name; drop the old one.
        for old in self.files_with_id(collection.id) {
            if old != target {
                let _ = fs::remove_file(old);
            }
        }
        let yaml = serde_yaml::to_string(collection).map_err(|e| err("Can't encode collection", e))?;
        let header = "# Funnel collection. Environment values and secrets are never stored here.\n";
        write_atomic(&target, format!("{header}{yaml}").as_bytes())
    }

    fn delete(&self, id: CollectionId) -> StorageResult<()> {
        for path in self.files_with_id(id) {
            fs::remove_file(path).map_err(|e| err("Can't delete collection", e))?;
        }
        Ok(())
    }

    fn store_proto(&self, file_name: &str, contents: &[u8]) -> StorageResult<PathBuf> {
        let path = self.root.join("protos").join(file_name);
        write_atomic(&path, contents)?;
        Ok(path)
    }

    fn root(&self) -> &Path {
        &self.root
    }
}

fn slug(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let s = s.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
    if s.is_empty() {
        "collection".into()
    } else {
        s
    }
}

fn short_id(id: impl std::fmt::Display) -> String {
    id.to_string().chars().take(8).collect()
}

// ------------------------------------------------------------ tests

/// Suites as `workspace/tests/<name>.<id>.yaml` (shared through Git like
/// collections); run reports as JSON lines in the local data folder.
pub struct FileTestRepository {
    suites_dir: PathBuf,
    runs_file: PathBuf,
}

impl FileTestRepository {
    pub fn new(workspace: PathBuf, runs_file: PathBuf) -> Self {
        Self {
            suites_dir: workspace.join("tests"),
            runs_file,
        }
    }

    fn files_with_id(&self, id: SuiteId) -> Vec<PathBuf> {
        let suffix = format!(".{}.yaml", short_id(id));
        fs::read_dir(&self.suites_dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.to_string_lossy().ends_with(&suffix))
            .collect()
    }
}

impl TestRepository for FileTestRepository {
    fn load_suites(&self) -> StorageResult<Vec<TestSuite>> {
        let Ok(entries) = fs::read_dir(&self.suites_dir) else {
            return Ok(Vec::new());
        };
        let mut paths: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "yaml" || e == "yml"))
            .collect();
        paths.sort();
        let mut out = Vec::new();
        for path in paths {
            let text = fs::read_to_string(&path).map_err(|e| err("Can't read test suite", e))?;
            out.push(serde_yaml::from_str(&text).map_err(|e| err(&path.display().to_string(), e))?);
        }
        Ok(out)
    }

    fn save_suite(&self, suite: &TestSuite) -> StorageResult<()> {
        let target = self
            .suites_dir
            .join(format!("{}.{}.yaml", slug(&suite.name), short_id(suite.id)));
        for old in self.files_with_id(suite.id) {
            if old != target {
                let _ = fs::remove_file(old);
            }
        }
        let yaml = serde_yaml::to_string(suite).map_err(|e| err("Can't encode test suite", e))?;
        write_atomic(&target, format!("# Funnel test suite.\n{yaml}").as_bytes())
    }

    fn delete_suite(&self, id: SuiteId) -> StorageResult<()> {
        for path in self.files_with_id(id) {
            fs::remove_file(path).map_err(|e| err("Can't delete test suite", e))?;
        }
        Ok(())
    }

    fn load_runs(&self) -> StorageResult<Vec<TestRun>> {
        match fs::read_to_string(&self.runs_file) {
            Ok(text) => Ok(text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(err("Can't read test runs", e)),
        }
    }

    fn append_run(&self, run: &TestRun, keep: usize) -> StorageResult<()> {
        let mut runs = self.load_runs()?;
        runs.push(run.clone());
        let drop = runs.len().saturating_sub(keep);
        let mut text = String::new();
        for r in &runs[drop..] {
            text.push_str(&serde_json::to_string(r).map_err(|e| err("Can't encode test run", e))?);
            text.push('\n');
        }
        write_atomic(&self.runs_file, text.as_bytes())
    }
}

// ------------------------------------------------------------ environments

pub struct JsonEnvironmentRepository {
    path: PathBuf,
}

impl JsonEnvironmentRepository {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }
}

impl EnvironmentRepository for JsonEnvironmentRepository {
    fn load(&self) -> StorageResult<EnvironmentSet> {
        read_json(&self.path)
    }

    fn save(&self, set: &EnvironmentSet) -> StorageResult<()> {
        write_json(&self.path, set)
    }
}

// ------------------------------------------------------------ history

/// One JSON object per line; appends are cheap and a bad line is skipped.
pub struct JsonlHistoryRepository {
    path: PathBuf,
}

impl JsonlHistoryRepository {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }
}

impl HistoryRepository for JsonlHistoryRepository {
    fn load(&self) -> StorageResult<Vec<HistoryEntry>> {
        match fs::read_to_string(&self.path) {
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
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .map_err(|e| err("Can't open history", e))?;
        writeln!(file, "{line}").map_err(|e| err("Can't write history", e))
    }

    fn replace_all(&self, entries: &[HistoryEntry]) -> StorageResult<()> {
        let mut text = String::new();
        for e in entries.iter().rev() {
            text.push_str(&serde_json::to_string(e).map_err(|e| err("Can't encode history", e))?);
            text.push('\n');
        }
        write_atomic(&self.path, text.as_bytes())
    }
}

// ------------------------------------------------------------ settings

pub struct JsonSettingsRepository {
    path: PathBuf,
}

impl JsonSettingsRepository {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }
}

impl SettingsRepository for JsonSettingsRepository {
    fn load(&self) -> StorageResult<Settings> {
        read_json(&self.path)
    }

    fn save(&self, settings: &Settings) -> StorageResult<()> {
        write_json(&self.path, settings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use funnel_domain::{HttpRequest, Node, Request, RequestKind};

    #[test]
    fn collection_round_trips_and_renames() {
        let root = std::env::temp_dir().join(format!("funnel-test-{}", CollectionId::new()));
        let repo = YamlCollectionRepository::new(root.clone());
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
        assert_eq!(repo.load_suites().unwrap(), vec![suite.clone()]);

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
        assert!(repo.load_suites().unwrap().is_empty());
        let _ = fs::remove_dir_all(root);
    }
}
