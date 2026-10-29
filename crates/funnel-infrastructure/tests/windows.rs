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
