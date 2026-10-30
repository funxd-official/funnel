//! Closing Funnel while Git works (Windows). Its own test binary: closing is
//! process-wide, and the other tests must not see it.
#![cfg(target_os = "windows")]

use funnel_application::ports::GitPort;
use funnel_infrastructure::GitCli;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// A repository whose `ssh` is `script`, with one commit to push.
fn repo_with_ssh(name: &str, script: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("funnel-exit-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let git = |args: &[&str]| {
        assert!(std::process::Command::new("git")
            .args(args)
            .current_dir(&dir)
            .status()
            .unwrap()
            .success())
    };
    git(&["init", "--quiet", "--initial-branch=main"]);
    git(&["config", "core.sshCommand", script]);
    // Otherwise git first runs `script -G` (silently) to learn what ssh it is.
    git(&["config", "ssh.variant", "ssh"]);
    git(&["remote", "add", "origin", "ssh://git@example.invalid/team/api.git"]);
    std::fs::write(dir.join("a.txt"), "a").unwrap();
    git(&["add", "a.txt"]);
    git(&[
        "-c",
        "user.name=T",
        "-c",
        "user.email=t@t",
        "commit",
        "--quiet",
        "-m",
        "a",
    ]);
    dir
}

/// Push in the background; closing is announced after `close_after`.
fn push_then_close(dir: PathBuf, close_after: Duration) -> (Result<(), String>, Duration) {
    let start = Instant::now();
    let push = std::thread::spawn(move || {
        let result = GitCli::default().push(&dir).map_err(|e| e.0);
        let _ = std::fs::remove_dir_all(&dir);
        result
    });
    std::thread::sleep(close_after);
    funnel_infrastructure::stop_quiet_git_on_exit();
    let result = push.join().unwrap();
    (result, start.elapsed())
}

/// A push stuck behind a sign-in nobody answers doesn't keep a closed app
/// around for the whole minute.
#[test]
fn closing_stops_a_quiet_push_and_waits_for_a_busy_one() {
    // Busy: talks every second for ~8 s, longer than the closing limit.
    let busy = repo_with_ssh(
        "busy",
        "for i in 1 2 3 4 5 6 7 8; do echo still working >&2; sleep 1; done; false",
    );
    let busy = std::thread::spawn(move || push_then_close(busy, Duration::from_secs(1)));
    // Stuck: says nothing, ever.
    let (stuck, took) = push_then_close(repo_with_ssh("stuck", "sleep 389; :"), Duration::from_secs(2));
    let err = stuck.unwrap_err();
    assert!(err.contains("stopped responding"), "{err}");
    assert!(
        took < Duration::from_secs(12),
        "closing waited {took:?} for a stuck push"
    );

    let (busy, took) = busy.join().unwrap();
    let err = busy.unwrap_err();
    assert!(!err.contains("stopped responding"), "a working push was cut off: {err}");
    assert!(took >= Duration::from_secs(7), "ended after {took:?}");
}
