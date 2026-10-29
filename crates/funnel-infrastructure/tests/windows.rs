//! Windows-only checks (WINDOWS.md acceptance list). They run on the
//! `windows-latest` CI runner; on other systems this file is empty.
#![cfg(target_os = "windows")]

use funnel_application::ports::SecretStore;
use funnel_infrastructure::{AppPaths, KeyringSecretStore};

/// A secret saved in Windows Credential Manager is still there for a new
/// store, as after restarting Funnel (the in-memory cache is gone).
#[test]
fn secrets_survive_a_restart() {
    let key = format!("funnel-ci-{}", std::process::id());
    let first = KeyringSecretStore::new();
    first.set(&key, "token-3f1a").expect("save to Credential Manager");
    drop(first);

    let after_restart = KeyringSecretStore::new();
    assert_eq!(after_restart.get(&key).as_deref(), Some("token-3f1a"));
    after_restart.delete(&key);
    assert_eq!(KeyringSecretStore::new().get(&key), None);
}

/// `%APPDATA%\Funnel` for data, `%USERPROFILE%\funnel-workspace` for the workspace.
#[test]
fn folders_follow_windows_conventions() {
    std::env::remove_var("FUNNEL_HOME");
    std::env::remove_var("FUNNEL_WORKSPACE");
    let paths = AppPaths::resolve();
    let appdata = std::env::var("APPDATA").expect("APPDATA");
    let profile = std::env::var("USERPROFILE").expect("USERPROFILE");
    // A machine with data from an older build keeps using it.
    let legacy = std::path::Path::new(&appdata)
        .join("Funnel")
        .join("Funnel")
        .join("data");
    if legacy.is_dir() {
        assert_eq!(paths.data_dir, legacy);
        return;
    }
    assert_eq!(paths.data_dir, std::path::Path::new(&appdata).join("Funnel"));
    assert_eq!(
        paths.workspace_dir,
        std::path::Path::new(&profile).join("funnel-workspace")
    );
    assert!(paths.workspace_dir.display().to_string().contains('\\'));
}

/// Autosave while another program has the YAML open without letting others
/// replace it (an editor, an antivirus scan): the save waits a moment and
/// goes through once the file is let go.
#[test]
fn autosave_waits_for_a_file_another_program_holds() {
    use funnel_application::ports::CollectionRepository;
    use funnel_infrastructure::YamlCollectionRepository;
    use std::os::windows::fs::OpenOptionsExt;

    let base = std::env::temp_dir().join(format!("funnel-lock-{}", std::process::id()));
    let repo = YamlCollectionRepository::new(base.join("ws"), base.join("local-paths.json"));
    let mut c = funnel_domain::Collection::new("Locked");
    repo.save(&c).expect("first save");
    let file = std::fs::read_dir(base.join("ws").join("collections"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().is_some_and(|x| x == "yaml"))
        .expect("collection file");

    // FILE_SHARE_READ only: no one may delete or replace it while it's open.
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&file)
        .unwrap();
    let release = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(250));
        drop(held);
    });
    c.nodes.push(funnel_domain::Node::Request(funnel_domain::Request::new(
        "Unlocked",
        funnel_domain::RequestKind::Http(Default::default()),
    )));
    repo.save(&c).expect("save while the file is held");
    release.join().unwrap();
    assert!(std::fs::read_to_string(&file).unwrap().contains("Unlocked"));
    let leftovers = std::fs::read_dir(base.join("ws").join("collections"))
        .unwrap()
        .filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().ends_with(".tmp"))
        .count();
    assert_eq!(leftovers, 0, "no temporary files left behind");
    let _ = std::fs::remove_dir_all(base);
}

/// A repository whose `ssh` is `script`, with one commit to push.
fn repo_with_ssh(name: &str, script: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("funnel-{name}-{}", std::process::id()));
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

/// How many `sleep` processes with these exact arguments are running.
fn sleeping(seconds: &str) -> usize {
    let query = format!(
        "@(Get-CimInstance Win32_Process -Filter \"Name='sleep.exe'\" | Where-Object {{ $_.CommandLine -match ' {seconds}\\s*$' }}).Count"
    );
    let out = std::process::Command::new("powershell")
        .args(["-NoProfile", "-Command", &query])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim().parse().unwrap_or(0)
}

/// A push stuck behind something that never answers (a sign-in window
/// nobody sees, a dead connection) is stopped, and so is what it started.
#[test]
fn a_stuck_push_is_stopped_with_everything_it_started() {
    use funnel_application::ports::GitPort;
    use std::time::{Duration, Instant};

    let dir = repo_with_ssh("stall", "sleep 317; :");
    let git = funnel_infrastructure::GitCli::default().with_stall_limit(Duration::from_secs(3));
    let start = Instant::now();
    let err = git.push(&dir).unwrap_err();
    assert!(err.0.contains("stopped responding"), "{err}");
    assert!(start.elapsed() < Duration::from_secs(15), "took {:?}", start.elapsed());
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(sleeping("317"), 0, "the ssh stand-in was left running");
    let _ = std::fs::remove_dir_all(dir);
}

/// Slow is not stuck: as long as Git keeps saying something it may take
/// longer than the limit (here ~18 s of output against 10 s).
#[test]
fn a_slow_push_that_keeps_talking_is_not_stopped() {
    use funnel_application::ports::GitPort;
    use std::time::Duration;

    let dir = repo_with_ssh(
        "slow",
        "for i in 1 2 3 4 5 6 7 8 9; do echo still working >&2; sleep 2; done; false",
    );
    let git = funnel_infrastructure::GitCli::default().with_stall_limit(Duration::from_secs(10));
    let err = git.push(&dir).unwrap_err();
    assert!(!err.0.contains("stopped responding"), "{err}");
    let _ = std::fs::remove_dir_all(dir);
}
