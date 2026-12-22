//! Git workflow against real repositories: two teammates share a workspace
//! through a bare "remote" on disk (no network needed).

use funnel_application::ports::{CollectionRepository, FileState};
use funnel_application::ports::{GitErrorKind, PullOutcome};
use funnel_application::services::git::SwitchMode;
use funnel_application::GitService;
use funnel_domain::changes::ChangeKind;
use funnel_domain::merge::Choice;
use funnel_domain::{Collection, HttpRequest, KeyValue, Node, Request, RequestKind};
use funnel_infrastructure::{GitCli, YamlCollectionRepository, YamlFormat};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

fn service() -> GitService {
    GitService::new(Arc::new(GitCli::default()), Arc::new(YamlFormat))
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
    assert_eq!(git.pull(&root_a).unwrap(), PullOutcome::Merged(1));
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

    // Both change the same header: the push is rejected, the pull stops on
    // a conflict that is resolved here (screens 22.1, 26–28).
    edit_header(&repo_b, "rina");
    git.commit(&root_b, &ws_b, "Rina's header").unwrap();
    git.push(&root_b).unwrap();
    edit_header(&repo_a, "imam");
    git.commit(&root_a, &ws_a, "Imam's header").unwrap();
    let err = git.push(&root_a).unwrap_err();
    assert_eq!(err.kind(), GitErrorKind::Rejected);
    git.fetch(&root_a).unwrap();
    let state = git.snapshot(&ws_a, &[]).unwrap().unwrap().state;
    assert_eq!((state.ahead, state.behind), (1, 1));
    assert_eq!(state.incoming_by, ["Rina"]);
    let PullOutcome::Conflicts(files) = git.pull(&root_a).unwrap() else {
        panic!("expected a conflict")
    };
    assert_eq!(files.len(), 1);
    let snap = git.snapshot(&ws_a, &[]).unwrap().unwrap();
    let merging = snap.state.merging.clone().expect("merge in progress");
    assert_eq!(merging.theirs_author, "Rina");
    assert!(snap.changes.is_empty(), "conflicted files aren't listed as changes");
    let mut merge = git.merge_files(&root_a, &merging).unwrap();
    assert_eq!(merge[0].total(), 1);
    let conflict = merge[0].conflicts().next().unwrap().clone();
    assert!(conflict.ours.iter().any(|l| l.contains("imam")), "{conflict:?}");
    assert!(conflict.theirs.iter().any(|l| l.contains("rina")), "{conflict:?}");
    assert!(git.finish_merge(&root_a, &merge).is_err(), "unresolved");
    merge[0].conflict_mut(0).unwrap().choice = Some(Choice::Custom("broken: [".into()));
    assert!(git
        .finish_merge(&root_a, &merge)
        .unwrap_err()
        .0
        .contains("isn't a valid collection"));
    merge[0].conflict_mut(0).unwrap().choice = Some(Choice::Theirs);
    git.finish_merge(&root_a, &merge).unwrap();
    let state = git.snapshot(&ws_a, &[]).unwrap().unwrap().state;
    assert!(state.merging.is_none());
    assert_eq!((state.ahead, state.behind), (2, 0));
    git.push(&root_a).unwrap();

    // Abort puts everything back as it was before the pull.
    edit_header(&repo_b, "rina-2");
    git.commit(&root_b, &ws_b, "Rina again").unwrap();
    git.pull(&root_b).unwrap();
    git.push(&root_b).unwrap();
    edit_header(&repo_a, "imam-2");
    git.commit(&root_a, &ws_a, "Imam again").unwrap();
    assert!(matches!(git.pull(&root_a).unwrap(), PullOutcome::Conflicts(_)));
    git.abort_merge(&root_a).unwrap();
    let snap = git.snapshot(&ws_a, &[]).unwrap().unwrap();
    assert!(snap.state.merging.is_none());
    assert!(snap.changes.is_empty());

    // Switching with changes: set aside, and back when returning (screen 25).
    git.switch(&root_a, "feature/refresh-token", None).unwrap();
    git.switch(&root_a, "main", None).unwrap();
    std::fs::write(ws_a.join("notes.txt"), "draft").unwrap();
    let back = git
        .switch_with(&root_a, &ws_a, "feature/refresh-token", None, SwitchMode::Stash)
        .unwrap();
    assert!(!back);
    assert!(!ws_a.join("notes.txt").exists());
    let back = git
        .switch_with(&root_a, &ws_a, "main", None, SwitchMode::Bring)
        .unwrap();
    assert!(back, "the changes left on main come back");
    assert_eq!(std::fs::read_to_string(ws_a.join("notes.txt")).unwrap(), "draft");
    // Discard: gone.
    git.switch_with(&root_a, &ws_a, "feature/refresh-token", None, SwitchMode::Discard)
        .unwrap();
    assert!(!ws_a.join("notes.txt").exists());
    git.switch(&root_a, "main", None).unwrap();

    // New branch from a start point, leaving the changes on main (24.1).
    std::fs::write(ws_a.join("notes.txt"), "keep on main").unwrap();
    git.create_branch_with(&root_a, &ws_a, "feature/order-retry", Some("origin/main"), true, true)
        .unwrap();
    let state = git.snapshot(&ws_a, &[]).unwrap().unwrap().state;
    assert_eq!(state.branch.as_deref(), Some("feature/order-retry"));
    assert!(state.published, "published right away");
    assert!(!ws_a.join("notes.txt").exists());
    git.create_branch_with(&root_a, &ws_a, "local-only", None, false, false)
        .unwrap();
    assert!(!git.snapshot(&ws_a, &[]).unwrap().unwrap().state.published);
    assert!(git
        .switch_with(&root_a, &ws_a, "main", None, SwitchMode::Bring)
        .unwrap());
    assert!(ws_a.join("notes.txt").exists());
    std::fs::remove_file(ws_a.join("notes.txt")).unwrap();

    // Restore this version (23): the item comes back as an uncommitted change.
    let log = git.log(&root_a, 20).unwrap();
    let first = log.last().unwrap().hash.clone();
    let before = git.restore_version(&root_a, &ws_a, &log[0].hash).unwrap();
    assert!(!before.is_empty());
    let compare = git.compare_with_now(&root_a, &ws_a, &first, &[]).unwrap();
    assert!(!compare.is_empty(), "the header changed since the first commit");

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
    let env = snap.changes.iter().find(|c| c.item.name == "Staging").expect("Staging");
    assert_eq!(env.item.summary, "New environment · no variables");
    assert!(env.new_file);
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
    let files = funnel_infrastructure::GitCli::default();
    let changed = funnel_application::ports::GitPort::working_changes(&files, &root, &ws).unwrap();
    assert!(changed.iter().all(|f| f.state != FileState::Deleted));

    let _ = std::fs::remove_dir_all(base);
}

/// A teammate whose Git keeps CRLF (Windows, `core.autocrlf=false`) commits
/// the YAML with CRLF endings: the conflict is still one field, not every line.
#[test]
fn crlf_from_a_teammate_conflicts_per_field() {
    let git = service();
    if git.version().is_none() {
        return;
    }
    let base = std::env::temp_dir().join(format!("funnel-git-crlf-{}", uuid()));
    let remote = base.join("remote.git");
    std::fs::create_dir_all(&remote).unwrap();
    assert!(Command::new("git")
        .args(["init", "--quiet", "--bare", "--initial-branch=main"])
        .current_dir(&remote)
        .status()
        .unwrap()
        .success());
    let url = remote.to_string_lossy().to_string();

    let ws_a = base.join("imam");
    let root_a = git.connect(&ws_a, &url, "main", true).unwrap();
    git.set_identity(&root_a, "Imam", "imam@example.com").unwrap();
    let repo_a = repo(&ws_a, &base, "a");
    let mut c = Collection::new("Shop");
    c.nodes.push(Node::Request(Request::new(
        "Create session",
        RequestKind::Http(HttpRequest::default()),
    )));
    repo_a.save(&c).unwrap();
    edit_header(&repo_a, "start");
    git.commit(&root_a, &ws_a, "Add Shop").unwrap();
    git.push(&root_a).unwrap();

    let ws_b = base.join("rina");
    let root_b = git.connect(&ws_b, &url, "main", true).unwrap();
    git.set_identity(&root_b, "Rina", "rina@example.com").unwrap();
    assert!(Command::new("git")
        .args(["config", "core.autocrlf", "false"])
        .current_dir(&root_b)
        .status()
        .unwrap()
        .success());
    let repo_b = repo(&ws_b, &base, "b");
    edit_header(&repo_b, "rina");
    for entry in std::fs::read_dir(ws_b.join("collections")).unwrap() {
        let p = entry.unwrap().path();
        let text = std::fs::read_to_string(&p).unwrap().replace("\r\n", "\n");
        std::fs::write(&p, text.replace('\n', "\r\n")).unwrap();
    }
    git.commit(&root_b, &ws_b, "Rina's header, CRLF").unwrap();
    git.push(&root_b).unwrap();

    edit_header(&repo_a, "imam");
    git.commit(&root_a, &ws_a, "Imam's header").unwrap();
    git.fetch(&root_a).unwrap();
    let PullOutcome::Conflicts(files) = git.pull(&root_a).unwrap() else {
        panic!("expected a conflict")
    };
    assert_eq!(files.len(), 1);
    let merging = git.snapshot(&ws_a, &[]).unwrap().unwrap().state.merging.unwrap();
    let mut merge = git.merge_files(&root_a, &merging).unwrap();
    assert_eq!(merge[0].total(), 1, "one field, not the whole file");
    merge[0].conflict_mut(0).unwrap().choice = Some(Choice::Theirs);
    git.finish_merge(&root_a, &merge).unwrap();
    let loaded = repo_a.load_all().unwrap();
    let Node::Request(r) = &loaded[0].nodes[0] else {
        panic!()
    };
    let RequestKind::Http(h) = &r.kind else { panic!() };
    assert_eq!(h.headers[0].value, "rina");
    assert!(git.snapshot(&ws_a, &[]).unwrap().unwrap().changes.is_empty());
    let _ = std::fs::remove_dir_all(base);
}

fn uuid() -> String {
    funnel_domain::CollectionId::new().to_string()
}

/// Git writes `"\303\234ber.md"` for such a name unless told not to.
#[test]
fn a_conflict_in_a_file_with_a_non_ascii_name_can_be_settled() {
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
    let file = "Über.md";
    let commit = |ws: &Path, text: &str| {
        std::fs::write(ws.join(file), text).unwrap();
        git.commit(ws, ws, text.trim()).unwrap();
    };
    let a = git.connect(&base.join("a"), &url, "main", true).unwrap();
    git.set_identity(&a, "Imam", "imam@example.com").unwrap();
    commit(&a, "start\n");
    git.push(&a).unwrap();
    let b = git.connect(&base.join("b"), &url, "main", true).unwrap();
    git.set_identity(&b, "Rina", "rina@example.com").unwrap();
    commit(&b, "rina\n");
    git.push(&b).unwrap();
    commit(&a, "imam\n");

    let PullOutcome::Conflicts(files) = git.pull(&a).unwrap() else {
        panic!("a conflict");
    };
    assert_eq!(files, [file]);
    let merging = git.snapshot(&a, &[]).unwrap().unwrap().state.merging.unwrap();
    let mut merge = git.merge_files(&a, &merging).unwrap();
    merge[0].conflict_mut(0).unwrap().choice = Some(Choice::Theirs);
    git.finish_merge(&a, &merge).unwrap();
    assert_eq!(std::fs::read_to_string(a.join(file)).unwrap().trim(), "rina");
    let _ = std::fs::remove_dir_all(base);
}

/// A person's own Git settings don't change what Push, Pull and the raw diff do.
#[test]
fn personal_git_settings_do_not_get_in_the_way() {
    let git = service();
    if git.version().is_none() {
        eprintln!("git not installed; skipping");
        return;
    }
    let base: PathBuf = std::env::temp_dir().join(format!("funnel-git-{}", uuid()));
    let remote = base.join("remote.git");
    std::fs::create_dir_all(&remote).unwrap();
    let run = |dir: &Path, args: &[&str]| {
        let out = Command::new("git").args(args).current_dir(dir).output().unwrap();
        assert!(
            out.status.success(),
            "{args:?} {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    };
    run(&remote, &["init", "--quiet", "--bare"]);
    let url = remote.to_string_lossy().to_string();
    let commit = |ws: &Path, file: &str| {
        std::fs::write(ws.join(file), file).unwrap();
        git.commit(ws, ws, file).unwrap();
    };
    let a = git.connect(&base.join("a"), &url, "main", true).unwrap();
    git.set_identity(&a, "Imam", "imam@example.com").unwrap();
    commit(&a, "start");
    git.push(&a).unwrap();
    // Another branch with a commit that isn't ready.
    run(&a, &["checkout", "--quiet", "-b", "draft"]);
    git.push(&a).unwrap();
    commit(&a, "unfinished");
    let on_remote = |branch: &str| run(&remote, &["log", "-1", "--format=%s", branch]);
    run(&a, &["checkout", "--quiet", "main"]);
    run(&a, &["config", "remote.pushDefault", "elsewhere"]);
    run(&a, &["config", "merge.ff", "only"]);
    run(&a, &["config", "diff.external", "git --version"]);
    let b = git.connect(&base.join("b"), &url, "main", true).unwrap();
    git.set_identity(&b, "Rina", "rina@example.com").unwrap();
    for setting in ["matching", "nothing"] {
        run(&a, &["config", "push.default", setting]);
        let file = format!("{setting}.md");
        std::fs::write(a.join(&file), "new").unwrap();
        assert!(git.raw_diff(&a, None, &file).unwrap().contains("+new"));
        // Both have commits the other doesn't.
        commit(&a, &file);
        git.pull(&b).unwrap();
        commit(&b, &format!("rina-{setting}"));
        git.push(&b).unwrap();
        assert!(matches!(git.pull(&a).unwrap(), PullOutcome::Merged(1)));
        git.push(&a).unwrap();
        assert!(on_remote("main").starts_with("Merge"));
        assert_eq!(on_remote("draft"), "start");
    }
    let _ = std::fs::remove_dir_all(base);
}

/// Odd names, and a rebase stopped in the terminal.
#[test]
fn only_the_named_file_and_branch_are_touched_and_conflicts_stay_out() {
    let git = service();
    if git.version().is_none() {
        eprintln!("git not installed; skipping");
        return;
    }
    let base: PathBuf = std::env::temp_dir().join(format!("funnel-git-{}", uuid()));
    let remote = base.join("remote.git");
    std::fs::create_dir_all(&remote).unwrap();
    let run = |dir: &Path, args: &[&str]| {
        let out = Command::new("git").args(args).current_dir(dir).output().unwrap();
        (out.status.success(), String::from_utf8(out.stdout).unwrap())
    };
    run(&remote, &["init", "--quiet", "--bare"]);
    let a = git
        .connect(&base.join("a"), &remote.to_string_lossy(), "main", true)
        .unwrap();
    git.set_identity(&a, "Imam", "imam@example.com").unwrap();
    let write = |file: &str, text: &str| std::fs::write(a.join(file), text).unwrap();
    let read = |file: &str| std::fs::read_to_string(a.join(file)).unwrap();
    let commit = |text: &str| {
        write("ab.proto", text);
        git.commit(&a, &a, text)
    };
    write("a[b].proto", "start");
    commit("start").unwrap();
    git.push(&a).unwrap();

    write("a[b].proto", "edit");
    write("ab.proto", "edit");
    git.discard_file(&a, "a[b].proto").unwrap();
    assert_eq!(
        (read("a[b].proto").as_str(), read("ab.proto").as_str()),
        ("start", "edit")
    );
    git.discard_file(&a, "ab.proto").unwrap();

    // A tag with the branch's name.
    run(&a, &["checkout", "--quiet", "-b", "v1"]);
    run(&a, &["tag", "v1"]);
    commit("on v1").unwrap();
    git.push(&a).unwrap();
    let current = || git.snapshot(&a, &[]).unwrap().unwrap().state.branch;
    assert_eq!(current().as_deref(), Some("v1"));
    git.switch(&a, "main", None).unwrap();
    let names: Vec<String> = git.branches(&a).unwrap().into_iter().map(|b| b.name).collect();
    assert_eq!(names, ["main", "v1"]);
    git.switch(&a, "v1", None).unwrap();
    assert_eq!(current().as_deref(), Some("v1"));
    assert_eq!(read("ab.proto"), "on v1");

    git.switch(&a, "main", None).unwrap();
    commit("on main").unwrap();
    assert!(!run(&a, &["rebase", "refs/heads/v1"]).0, "a conflict");
    let e = git.commit(&a, &a, "oops").unwrap_err();
    assert!(e.0.contains("ab.proto still has conflicts"), "{e:?}");
    git.discard_file(&a, "ab.proto").unwrap();
    assert_eq!(read("ab.proto"), "on v1");
    let _ = std::fs::remove_dir_all(base);
}

/// Both gave the collection (so its file) another name.
#[test]
fn a_collection_two_people_renamed_can_be_settled() {
    let git = service();
    if git.version().is_none() {
        eprintln!("git not installed; skipping");
        return;
    }
    for choice in [Choice::Ours, Choice::Theirs] {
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
        let a = git.connect(&base.join("a"), &url, "main", true).unwrap();
        git.set_identity(&a, "Imam", "imam@example.com").unwrap();
        let repo_a = repo(&a, &base, "a");
        let mut c = Collection::new("Shop");
        for i in 0..6 {
            let request = RequestKind::Http(HttpRequest::default());
            c.nodes.push(Node::Request(Request::new(format!("Req {i}"), request)));
        }
        repo_a.save(&c).unwrap();
        git.commit(&a, &a, "base").unwrap();
        git.push(&a).unwrap();
        let b = git.connect(&base.join("b"), &url, "main", true).unwrap();
        git.set_identity(&b, "Rina", "rina@example.com").unwrap();
        let rename = |ws: &Path, repo: &YamlCollectionRepository, name: &str, at: usize| {
            let mut c = repo.load_all().unwrap().remove(0);
            c.name = name.into();
            if let Node::Request(r) = &mut c.nodes[at] {
                r.name = format!("{} by {name}", r.name);
            }
            repo.save(&c).unwrap();
            git.commit(ws, ws, name).unwrap();
        };
        rename(&b, &repo(&b, &base, "b"), "Toko", 1);
        git.push(&b).unwrap();
        rename(&a, &repo_a, "Store", 4);

        let PullOutcome::Conflicts(files) = git.pull(&a).unwrap() else {
            panic!("a conflict");
        };
        assert_eq!(files.len(), 1, "{files:?}");
        let (shown, problems) = repo_a.load_readable().unwrap();
        assert!(
            problems.is_empty() && shown.iter().any(|c| c.name == "Store"),
            "{problems:?}"
        );
        let merging = git.snapshot(&a, &[]).unwrap().unwrap().state.merging.unwrap();
        let mut merge = git.merge_files(&a, &merging).unwrap();
        assert_eq!(merge[0].total(), 1, "only the name");
        merge[0].conflict_mut(0).unwrap().choice = Some(choice.clone());
        git.finish_merge(&a, &merge).unwrap();
        let merged = repo_a.load_all().unwrap();
        assert_eq!(merged.len(), 1);
        let name = if choice == Choice::Ours { "Store" } else { "Toko" };
        assert_eq!((merged[0].name.as_str(), merged[0].id), (name, c.id));
        let names: Vec<_> = merged[0].requests().iter().map(|r| r.name.clone()).collect();
        assert_eq!(names[1], "Req 1 by Toko", "both edits are in it");
        assert_eq!(names[4], "Req 4 by Store");
        git.push(&a).unwrap();
        let _ = std::fs::remove_dir_all(base);
    }
}

/// What was left on a branch comes back there, so it counts too.
#[test]
fn changes_left_on_a_branch_are_checked_before_bringing_others() {
    let git = service();
    if git.version().is_none() {
        eprintln!("git not installed; skipping");
        return;
    }
    let base: PathBuf = std::env::temp_dir().join(format!("funnel-git-{}", uuid()));
    std::fs::create_dir_all(&base).unwrap();
    let run = |args: &[&str]| {
        let out = Command::new("git").args(args).current_dir(&base).output().unwrap();
        assert!(
            out.status.success(),
            "{args:?} {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run(&["init", "--quiet"]);
    run(&["checkout", "--quiet", "-b", "main"]);
    git.set_identity(&base, "Imam", "imam@example.com").unwrap();
    let write = |file: &str, text: &str| std::fs::write(base.join(file), text).unwrap();
    let read = |file: &str| std::fs::read_to_string(base.join(file)).unwrap();
    write("a.yaml", "base");
    git.commit(&base, &base, "base").unwrap();
    run(&["branch", "dev"]);
    write("a.yaml", "left");
    write("new é.yaml", "left");
    git.switch_with(&base, &base, "dev", None, SwitchMode::Stash).unwrap();

    let conflicts = || git.switch_conflicts(&base, &base, "main", None);
    write("other.yaml", "mine");
    assert!(conflicts().is_empty());
    write("new é.yaml", "mine");
    assert_eq!(conflicts(), ["new é.yaml"]);
    write("a.yaml", "mine");
    assert_eq!(conflicts(), ["a.yaml", "new é.yaml"]);
    // Set aside instead: each side's come back whole.
    assert!(git.switch_with(&base, &base, "main", None, SwitchMode::Stash).unwrap());
    assert_eq!((read("a.yaml").as_str(), read("new é.yaml").as_str()), ("left", "left"));
    git.switch_with(&base, &base, "dev", None, SwitchMode::Stash).unwrap();
    assert_eq!((read("a.yaml").as_str(), read("new é.yaml").as_str()), ("mine", "mine"));
    let _ = std::fs::remove_dir_all(base);
}

/// Restore after a rename, what Changes says, and Discard.
#[test]
fn history_leaves_one_collection_and_says_what_changed() {
    let git = service();
    if git.version().is_none() {
        eprintln!("git not installed; skipping");
        return;
    }
    let base: PathBuf = std::env::temp_dir().join(format!("funnel-git-{}", uuid()));
    let ws = base.join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    let run = |args: &[&str]| {
        let out = Command::new("git").args(args).current_dir(&ws).output().unwrap();
        assert!(
            out.status.success(),
            "{args:?} {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    };
    run(&["init", "--quiet"]);
    git.set_identity(&ws, "Imam", "imam@example.com").unwrap();
    let repo = repo(&ws, &base, "a");
    let mut c = Collection::new("Shop");
    for name in ["A", "B"] {
        c.nodes
            .push(Node::Request(Request::new(name, RequestKind::Http(Default::default()))));
    }
    repo.save(&c).unwrap();
    git.commit(&ws, &ws, "one").unwrap();
    let one = run(&["rev-parse", "HEAD"]);
    let shop = c.clone();
    c.name = "Toko".into();
    repo.save(&c).unwrap();
    git.commit(&ws, &ws, "renamed").unwrap();

    let undo = git.restore_version(&ws, &ws, &one).unwrap();
    assert_eq!(repo.load_readable().unwrap().0, [shop], "one, with its ids");
    for (path, bytes) in undo {
        match bytes {
            Some(b) => std::fs::write(path, b).unwrap(),
            None => std::fs::remove_file(path).unwrap(),
        }
    }
    assert_eq!(repo.load_readable().unwrap().0, [c.clone()], "Undo");
    assert_eq!(run(&["status", "--porcelain"]), "");

    let summary = |c: &Collection| {
        let changes = git.snapshot(&ws, std::slice::from_ref(c)).unwrap().unwrap().changes;
        assert_eq!(changes.len(), 1);
        changes[0].item.summary.clone()
    };
    c.nodes.reverse();
    repo.save(&c).unwrap();
    assert_eq!(summary(&c), "Order or hidden details changed");
    c.nodes.reverse();
    repo.save(&c).unwrap();
    let file = std::fs::read_dir(ws.join("collections"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap();
    let text = std::fs::read_to_string(file.path()).unwrap();
    std::fs::write(file.path(), format!("{text}\n# a note\n")).unwrap();
    assert_eq!(summary(&c), "Reformatted · nothing in it changed");

    // Staged, as after a commit that failed.
    std::fs::write(ws.join("new.yaml"), "new").unwrap();
    run(&["add", "--all"]);
    run(&["branch", "other"]);
    git.switch_with(&ws, &ws, "other", None, SwitchMode::Discard).unwrap();
    assert!(!ws.join("new.yaml").exists());
    assert_eq!(run(&["status", "--porcelain"]), "");
    let _ = std::fs::remove_dir_all(base);
}

/// Two people reload a server's schema: the same `.binpb` on both sides.
#[test]
fn a_conflict_in_a_binary_file_keeps_the_chosen_one() {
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
    let file = "protos/x.binpb";
    let commit = |ws: &Path, bytes: &[u8]| {
        std::fs::create_dir_all(ws.join("protos")).unwrap();
        std::fs::write(ws.join(file), bytes).unwrap();
        git.commit(ws, ws, "schema").unwrap();
    };
    let a = git.connect(&base.join("a"), &url, "main", true).unwrap();
    git.set_identity(&a, "Imam", "imam@example.com").unwrap();
    commit(&a, b"\x00\xff1");
    git.push(&a).unwrap();
    let b = git.connect(&base.join("b"), &url, "main", true).unwrap();
    git.set_identity(&b, "Rina", "rina@example.com").unwrap();
    commit(&b, b"\x00\xff2");
    git.push(&b).unwrap();
    commit(&a, b"\x00\xff3");

    assert!(matches!(git.pull(&a).unwrap(), PullOutcome::Conflicts(_)));
    // Restore this version would write over the file in conflict.
    let head = git.log(&a, 1).unwrap().remove(0).hash;
    assert!(git.restore_version(&a, &a, &head).unwrap_err().0.contains("merge"));
    let merging = git.snapshot(&a, &[]).unwrap().unwrap().state.merging.unwrap();
    let mut merge = git.merge_files(&a, &merging).unwrap();
    assert_eq!(merge[0].summary(), "Changed on both sides");
    merge[0].conflict_mut(0).unwrap().choice = Some(Choice::Both);
    assert!(git.finish_merge(&a, &merge).is_err(), "two files can't be joined");
    merge[0].conflict_mut(0).unwrap().choice = Some(Choice::Theirs);
    git.finish_merge(&a, &merge).unwrap();
    assert_eq!(std::fs::read(a.join(file)).unwrap(), b"\x00\xff2");
    let _ = std::fs::remove_dir_all(base);
}

/// Chosen deleted, but the file can't be removed: the merge stops and says
/// so, instead of committing the file it was told to delete.
#[cfg(unix)]
#[test]
fn a_file_chosen_deleted_that_cant_be_removed_stops_the_merge() {
    use std::os::unix::fs::PermissionsExt;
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
    let file = "notes/x.md";
    let write = |ws: &Path, text: &str| {
        std::fs::create_dir_all(ws.join("notes")).unwrap();
        std::fs::write(ws.join(file), text).unwrap();
        git.commit(ws, ws, text.trim()).unwrap();
    };
    let a = git.connect(&base.join("a"), &url, "main", true).unwrap();
    git.set_identity(&a, "Imam", "imam@example.com").unwrap();
    write(&a, "start\n");
    std::fs::write(a.join("notes/keep.md"), "keep\n").unwrap();
    git.commit(&a, &a, "keep").unwrap();
    git.push(&a).unwrap();
    let b = git.connect(&base.join("b"), &url, "main", true).unwrap();
    git.set_identity(&b, "Rina", "rina@example.com").unwrap();
    std::fs::remove_file(b.join(file)).unwrap();
    git.commit(&b, &b, "gone").unwrap();
    git.push(&b).unwrap();
    write(&a, "imam\n");

    assert!(matches!(git.pull(&a).unwrap(), PullOutcome::Conflicts(_)));
    let merging = git.snapshot(&a, &[]).unwrap().unwrap().state.merging.unwrap();
    let mut merge = git.merge_files(&a, &merging).unwrap();
    merge[0].conflict_mut(0).unwrap().choice = Some(Choice::Theirs);
    let notes = a.join("notes");
    std::fs::set_permissions(&notes, std::fs::Permissions::from_mode(0o555)).unwrap();
    let held = git.finish_merge(&a, &merge);
    std::fs::set_permissions(&notes, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(held.is_err(), "the file couldn't be deleted");
    assert!(a.join(file).exists());

    git.finish_merge(&a, &merge).unwrap();
    assert!(!a.join(file).exists(), "deleted, as chosen");
    let _ = std::fs::remove_dir_all(base);
}

/// An address or a branch that Git would read as an option: `--upload-pack=…`
/// runs a command on this computer, `-f` forces a switch over uncommitted work.
#[cfg(unix)]
#[test]
fn nothing_typed_or_sent_by_a_server_reaches_git_as_an_option() {
    use funnel_application::ports::GitPort;
    let git = service();
    if git.version().is_none() {
        eprintln!("git not installed; skipping");
        return;
    }
    let base: PathBuf = std::env::temp_dir().join(format!("funnel-git-{}", uuid()));
    std::fs::create_dir_all(&base).unwrap();
    let pwned = base.join("pwned");
    // `exit`: Git adds the repository's name after it, which the shell would run too.
    let url = format!("--upload-pack=touch '{}'; exit;", pwned.display());
    // The service refuses in plain words; Git itself, asked directly, takes it for an address.
    assert!(git.remote_branches(&url).unwrap_err().0.contains("can't start with"));
    assert!(git.clone_repository(&url, &base.join("clone"), None).is_err());
    assert!(git.connect(&base.join("connect"), &url, "main", true).is_err());
    assert!(GitCli::default().remote_branches(&url).is_err());
    assert!(GitCli::default().clone_repo(&url, &base.join("direct"), None).is_err());
    assert!(!pwned.exists(), "the address ran as a command");

    let run = |args: &[&str]| {
        let out = Command::new("git").args(args).current_dir(&base).output().unwrap();
        assert!(
            out.status.success(),
            "{args:?} {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run(&["init", "--quiet"]);
    git.set_identity(&base, "-Imam", "imam@example.com").unwrap();
    std::fs::write(base.join("a.yaml"), "base").unwrap();
    git.commit(&base, &base, "base").unwrap();
    assert_eq!(git.log(&base, 1).unwrap()[0].author, "-Imam");
    run(&["update-ref", "refs/heads/-f", "HEAD~0"]);
    std::fs::write(base.join("a.yaml"), "edited").unwrap();
    for mode in [SwitchMode::Bring, SwitchMode::Stash] {
        assert!(git.switch_with(&base, &base, "-f", None, mode).is_err());
    }
    assert!(git.switch(&base, "-f", None).is_err());
    assert_eq!(std::fs::read_to_string(base.join("a.yaml")).unwrap(), "edited");
    let _ = std::fs::remove_dir_all(base);
}

/// The remote wasn't there (a typo, the VPN): the half-made repository goes,
/// so the next Connect fetches the team's files instead of only setting the address.
#[test]
fn a_connect_that_failed_can_be_tried_again() {
    use funnel_application::ports::GitPort;
    let git = service();
    if git.version().is_none() {
        eprintln!("git not installed; skipping");
        return;
    }
    let base: PathBuf = std::env::temp_dir().join(format!("funnel-git-{}", uuid()));
    let remote = base.join("remote.git");
    let url = remote.to_string_lossy().to_string();
    let ws = base.join("late/api");
    assert!(git.connect(&ws, &url, "main", true).is_err());
    assert!(!ws.join(".git").exists());

    std::fs::create_dir_all(&remote).unwrap();
    let init = |dir: &Path, bare: &str| {
        let out = Command::new("git")
            .args(["init", "--quiet", bare])
            .current_dir(dir)
            .output();
        assert!(out.unwrap().status.success());
    };
    init(&remote, "--bare");
    let team = git.connect(&base.join("team/api"), &url, "main", true).unwrap();
    git.set_identity(&team, "Rina", "rina@example.com").unwrap();
    std::fs::write(team.join("notes.md"), "team").unwrap();
    git.commit(&team, &team, "notes").unwrap();
    git.push(&team).unwrap();
    git.connect(&ws, &url, "main", true).unwrap();
    assert_eq!(std::fs::read_to_string(ws.join("notes.md")).unwrap(), "team");

    // A repository that was there before the attempt is never taken away.
    let own = base.join("own");
    std::fs::create_dir_all(&own).unwrap();
    init(&own, "--quiet");
    let gone = base.join("gone.git").to_string_lossy().to_string();
    assert!(GitCli::default().clone_repo(&gone, &own, None).is_err());
    assert!(own.join(".git").exists());
    let _ = std::fs::remove_dir_all(base);
}

/// A file name with a line break doesn't shift the other files' contents.
#[cfg(unix)]
#[test]
fn a_line_break_in_a_file_name_keeps_each_files_own_text() {
    let git = service();
    if git.version().is_none() {
        eprintln!("git not installed; skipping");
        return;
    }
    let base: PathBuf = std::env::temp_dir().join(format!("funnel-git-{}", uuid()));
    std::fs::create_dir_all(&base).unwrap();
    assert!(Command::new("git")
        .args(["init", "--quiet"])
        .current_dir(&base)
        .status()
        .unwrap()
        .success());
    git.set_identity(&base, "Imam", "imam@example.com").unwrap();
    let names = ["a\nb.txt", "m.txt", "z.txt"];
    for name in names {
        std::fs::write(base.join(name), format!("{name} one")).unwrap();
    }
    git.commit(&base, &base, "one").unwrap();
    let one = git.log(&base, 1).unwrap().remove(0).hash;
    for name in names {
        std::fs::write(base.join(name), "two").unwrap();
    }
    git.commit(&base, &base, "two").unwrap();
    git.restore_version(&base, &base, &one).unwrap();
    for name in names {
        assert_eq!(std::fs::read_to_string(base.join(name)).unwrap(), format!("{name} one"));
    }
    let _ = std::fs::remove_dir_all(base);
}
