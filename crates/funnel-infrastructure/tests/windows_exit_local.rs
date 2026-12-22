//! Closing Funnel while Git only reads the repository (Windows). Its own test
//! binary: closing is process-wide, and the other tests must not see it.
#![cfg(target_os = "windows")]

use funnel_application::ports::GitPort;
use funnel_infrastructure::GitCli;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn git(dir: &Path, args: &[&str]) {
    let done = std::process::Command::new("git")
        .args(["-c", "core.fsmonitor=", "-c", "user.name=T", "-c", "user.email=t@t"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        done.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&done.stderr)
    );
}

/// A new repository with `a.txt` committed.
fn repo(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("funnel-exit-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    commit_a(&dir);
    dir
}

fn commit_a(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "--quiet", "--initial-branch=main"]);
    std::fs::write(dir.join("a.txt"), "a").unwrap();
    git(dir, &["add", "a.txt"]);
    git(dir, &["commit", "--quiet", "-m", "a"]);
}

/// From now on `git status` in `dir` never comes back: looking at `a.txt`
/// again goes through a filter that never ends (in real life it was Git's
/// file watcher that stopped answering).
fn never_answers(dir: &Path) {
    git(dir, &["config", "filter.stuck.clean", "sleep 389"]);
    std::fs::create_dir_all(dir.join(".git/info")).unwrap();
    std::fs::write(dir.join(".git/info/attributes"), "a.txt filter=stuck\n").unwrap();
    // Same size, so Git has to read the file (through the filter) to compare.
    std::fs::write(dir.join("a.txt"), "b").unwrap();
}

/// Ask for the changes, close Funnel two seconds later, and give the answer.
fn status_stopped_by_closing(dir: &Path) -> String {
    let status = {
        let dir = dir.to_path_buf();
        std::thread::spawn(move || GitCli::default().working_changes(&dir, &dir).map_err(|e| e.0))
    };
    std::thread::sleep(Duration::from_secs(2));
    assert!(!status.is_finished(), "the status was meant to hang");
    funnel_infrastructure::stop_quiet_git_on_exit();
    status.join().unwrap().unwrap_err()
}

/// Before, only push, pull and fetch were watched: a `git status` that hung
/// left the Git page empty and kept a closed Funnel running for good.
#[test]
fn closing_stops_a_status_that_never_comes_back() {
    let dir = repo("status");
    never_answers(&dir);
    let start = Instant::now();
    let err = status_stopped_by_closing(&dir);
    let took = start.elapsed();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(err.contains("stopped responding"), "{err}");
    assert!(
        took < Duration::from_secs(12),
        "closing waited {took:?} for a stuck status"
    );
}

/// `git status` keeps `index.lock` while it looks around, here into a
/// repository inside this one whose own status hangs. Stopped then, the lock
/// stayed behind and Git refused every later commit.
#[test]
fn a_status_stopped_while_it_looks_around_leaves_no_lock() {
    let dir = repo("lock");
    let inner = dir.join("inner");
    commit_a(&inner);
    git(&dir, &["add", "inner"]);
    git(&dir, &["commit", "--quiet", "-m", "inner"]);
    never_answers(&inner);
    let err = status_stopped_by_closing(&dir);
    let locked = dir.join(".git/index.lock").exists();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(err.contains("stopped responding"), "{err}");
    assert!(!locked, "index.lock was left in the repository");
}
