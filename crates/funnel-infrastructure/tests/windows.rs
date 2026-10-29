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
