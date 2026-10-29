//! Git workflow against real repositories: two teammates share a workspace
//! through a bare "remote" on disk (no network needed).

use funnel_application::ports::{CollectionRepository, FileState};
use funnel_application::GitService;
use funnel_domain::changes::ChangeKind;
use funnel_domain::{Collection, HttpRequest, KeyValue, Node, Request, RequestKind};
use funnel_infrastructure::{GitCli, YamlCollectionRepository, YamlFormat};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

fn service() -> GitService {
    GitService::new(Arc::new(GitCli), Arc::new(YamlFormat))
}

fn repo(ws: &Path, base: &Path, who: &str) -> YamlCollectionRepository {
    YamlCollectionRepository::new(ws.to_path_buf(), base.join(format!("{who}-local.json")))
}

fn edit_header(repo: &YamlCollectionRepository, value: &str) {
    let mut c = repo.load_all().unwrap().remove(0);
    if let Some(Node::Request(r)) = c.nodes.first_mut() {
        if let RequestKind::Http(h) = &mut r.kind {
            h.headers = vec![KeyValue::new("X-Client", value)];
        }
    }
    repo.save(&c).unwrap();
}

#[test]
fn two_people_share_a_workspace() {
    let git = service();
    if git.version().is_none() {
        eprintln!("git not installed; skipping");
        return;
    }
    let base: PathBuf = std::env::temp_dir().join(format!("funnel-git-{}", uuid()));
    let remote = base.join("remote.git");
    std::fs::create_dir_all(&remote).unwrap();
    assert!(Command::new("git")
        .args(["init", "--quiet", "--bare"])
        .current_dir(&remote)
        .status()
        .unwrap()
        .success());
    let url = remote.to_string_lossy().to_string();

    // Imam starts: an empty folder plus the URL is a clone (of an empty repo).
    let ws_a = base.join("imam/api");
    let root_a = git.connect(&ws_a, &url, "main", true).unwrap();
    git.set_identity(&root_a, "Imam", "imam@example.com").unwrap();
    let repo_a = repo(&ws_a, &base, "a");
    let mut c = Collection::new("Shop");
    c.nodes.push(Node::Request(Request::new(
        "Create session",
        RequestKind::Http(HttpRequest {
            url: "{{api}}/sessions".into(),
            ..Default::default()
        }),
    )));
    repo_a.save(&c).unwrap();

    let snap = git.snapshot(&ws_a, &[]).unwrap().unwrap();
    assert_eq!(snap.changes.len(), 1, "{:#?}", snap.changes);
    assert_eq!(snap.changes[0].item.summary, "New collection · 1 request");
    // Raw view of a file Git doesn't know yet (uses /dev/null, also on Windows).
    let raw_new = git.raw_diff(&root_a, None, &snap.changes[0].file).unwrap();
    assert!(raw_new.contains("+name: Shop"), "{raw_new}");
    assert!(snap.state.head.is_none());

    git.commit(&root_a, &ws_a, "Add Shop collection").unwrap();
    git.push(&root_a).unwrap();
    let snap = git.snapshot(&ws_a, &[]).unwrap().unwrap();
    assert!(snap.changes.is_empty());
    assert_eq!(snap.state.upstream.as_deref(), Some("origin/main"));
    assert_eq!(snap.state.ahead, 0);
    let head = snap.state.head.clone().unwrap();
    assert!(head.pushed);
    assert_eq!(head.subject, "Add Shop collection");

    // Rina joins: clone, change a header, push.
    // Funnel already wrote its own empty files there; the team's win.
    let ws_b = base.join("rina/api");
    std::fs::create_dir_all(&ws_b).unwrap();
    std::fs::write(ws_b.join("environments.yaml"), "environments: []\n").unwrap();
    let root_b = git.connect(&ws_b, &url, "main", true).unwrap();
    git.set_identity(&root_b, "Rina", "rina@example.com").unwrap();
    let repo_b = repo(&ws_b, &base, "b");
    assert_eq!(repo_b.load_all().unwrap().len(), 1);
    edit_header(&repo_b, "funnel/0.4");
    let snap = git.snapshot(&ws_b, &[]).unwrap().unwrap();
    let change = &snap.changes[0];
    assert_eq!(change.item.kind, ChangeKind::Modified);
    assert_eq!(change.item.summary, "Header X-Client added");
    let raw = git.raw_diff(&root_b, None, &change.file).unwrap();
    assert!(raw.contains("+  - key: X-Client") || raw.contains("X-Client"), "{raw}");
    git.commit(&root_b, &ws_b, "Send X-Client").unwrap();
    git.push(&root_b).unwrap();

    // Imam fetches, sees one commit to pull, pulls it.
    git.fetch(&root_a).unwrap();
    let state = git.snapshot(&ws_a, &[]).unwrap().unwrap().state;
    assert_eq!(state.behind, 1);
    assert_eq!(git.pull(&root_a).unwrap(), 1);
    let loaded = repo_a.load_all().unwrap();
    let Node::Request(r) = &loaded[0].nodes[0] else {
        panic!()
    };
    let RequestKind::Http(h) = &r.kind else { panic!() };
    assert_eq!(h.headers[0].value, "funnel/0.4");

    // The commit can be described like the working changes.
    let log = git.log(&root_a, 10).unwrap();
    assert_eq!(log.len(), 2);
    let details = git.commit_details(&root_a, &ws_a, &log[0].hash, &[]).unwrap();
    assert_eq!(details[0].item.summary, "Header X-Client added");
    let first = git.commit_details(&root_a, &ws_a, &log[1].hash, &[]).unwrap();
    assert_eq!(first[0].item.kind, ChangeKind::Added);

    // Discard puts the committed version back.
    edit_header(&repo_a, "oops");
    assert_eq!(git.snapshot(&ws_a, &[]).unwrap().unwrap().changes.len(), 1);
    git.discard_file(&root_a, &details[0].file).unwrap();
    assert!(git.snapshot(&ws_a, &[]).unwrap().unwrap().changes.is_empty());

    // Branches: local and remote in one list.
    git.create_branch(&root_a, "feature/refresh-token").unwrap();
    git.push(&root_a).unwrap();
    git.switch(&root_a, "main", None).unwrap();
    let names: Vec<_> = git
        .branches(&root_a)
        .unwrap()
        .into_iter()
        .map(|b| (b.name, b.remote, b.current))
        .collect();
    assert_eq!(names[0], ("main".into(), None, true));
    assert!(names.contains(&("feature/refresh-token".into(), None, false)));
    git.fetch(&root_b).unwrap();
    let remote_branch = git
        .branches(&root_b)
        .unwrap()
        .into_iter()
        .find(|b| b.name == "feature/refresh-token")
        .unwrap();
    assert_eq!(remote_branch.remote.as_deref(), Some("origin"));
    git.switch(&root_b, "feature/refresh-token", Some("origin")).unwrap();
    git.switch(&root_b, "main", None).unwrap();

    // Both change the same header: pulling stops and changes nothing.
    edit_header(&repo_b, "rina");
    git.commit(&root_b, &ws_b, "Rina's header").unwrap();
    git.push(&root_b).unwrap();
    edit_header(&repo_a, "imam");
    git.commit(&root_a, &ws_a, "Imam's header").unwrap();
    let err = git.push(&root_a).unwrap_err();
    assert_eq!(
        err.0,
        "The remote has commits you don't have yet. Pull first, then push."
    );
    let err = git.pull(&root_a).unwrap_err();
    assert!(err.0.starts_with("Pull stopped:"), "{}", err.0);
    assert!(!root_a.join(".git/MERGE_HEAD").exists());
    assert!(git.snapshot(&ws_a, &[]).unwrap().unwrap().changes.is_empty());

    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn init_commits_only_the_workspace_folder() {
    let git = service();
    if git.version().is_none() {
        return;
    }
    let base = std::env::temp_dir().join(format!("funnel-git-init-{}", uuid()));
    let ws = base.join("project/api-workspace");
    std::fs::create_dir_all(&ws).unwrap();
    // Not a repo yet, not empty: "Connect" runs git init in the folder.
    std::fs::write(ws.join("environments.yaml"), "environments:\n- name: Staging\n").unwrap();
    let root = git.connect(&ws, "", "main", false).unwrap();
    assert_eq!(
        std::fs::canonicalize(&root).unwrap(),
        std::fs::canonicalize(&ws).unwrap()
    );
    git.set_identity(&root, "Imam", "imam@example.com").unwrap();
    let snap = git.snapshot(&ws, &[]).unwrap().unwrap();
    assert_eq!(snap.state.branch.as_deref(), Some("main"));
    assert_eq!(snap.changes[0].item.summary, "Staging added");
    assert!(snap.state.remote.is_none());
    git.commit(&root, &ws, "Environments").unwrap();
    assert!(git.snapshot(&ws, &[]).unwrap().unwrap().changes.is_empty());

    // A workspace in a subfolder of a bigger repo: only its files count.
    let outer = base.join("outer");
    std::fs::create_dir_all(outer.join("ws/collections")).unwrap();
    git.connect(&outer, "", "main", false).unwrap();
    std::fs::write(outer.join("README.md"), "hi").unwrap();
    std::fs::write(outer.join("ws/notes.txt"), "a\nb\n").unwrap();
    let snap = git.snapshot(&outer.join("ws"), &[]).unwrap().unwrap();
    assert_eq!(snap.changes.len(), 1);
    assert_eq!(snap.changes[0].item.name, "notes.txt");
    assert_eq!(snap.changes[0].file, "ws/notes.txt");
    let files = funnel_infrastructure::GitCli;
    let changed = funnel_application::ports::GitPort::working_changes(&files, &root, &ws).unwrap();
    assert!(changed.iter().all(|f| f.state != FileState::Deleted));

    let _ = std::fs::remove_dir_all(base);
}

fn uuid() -> String {
    funnel_domain::CollectionId::new().to_string()
}
