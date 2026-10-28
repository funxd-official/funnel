//! Git through the `git` command installed on this computer, so push and
//! pull use the same sign-in as the terminal (SSH keys, credential manager).
//! Nothing ever waits for a password prompt: Git is told not to ask.

use chrono::{DateTime, TimeZone, Utc};
use funnel_application::ports::{
    BranchInfo, ChangedFile, CommitInfo, FileState, GitError, GitPort, GitResult, Remote, RepoState, Version,
};
use std::collections::HashSet;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

#[derive(Default)]
pub struct GitCli;

/// Fields and records in `--format` output.
const FS: char = '\u{1f}';
const RS: char = '\u{1e}';
const LOG_FORMAT: &str = "--format=%H%x1f%h%x1f%s%x1f%an%x1f%at%x1e";

fn command(dir: &Path) -> Command {
    let mut c = Command::new("git");
    c.current_dir(dir)
        .stdin(Stdio::null())
        // Fail instead of asking for a password nobody can type.
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        // English messages, so errors can be explained.
        .env("LANGUAGE", "en")
        .env("LC_MESSAGES", "C");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    c
}

fn output(dir: &Path, args: &[&str]) -> GitResult<Output> {
    command(dir).args(args).output().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => GitError("Git isn't installed on this computer.".into()),
        _ => GitError(format!("Can't run git: {e}")),
    })
}

/// Run git; stdout on success, an explained error otherwise.
fn run(dir: &Path, args: &[&str]) -> GitResult<String> {
    let out = output(dir, args)?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_string())
    } else {
        Err(explain(
            &String::from_utf8_lossy(&out.stderr),
            &String::from_utf8_lossy(&out.stdout),
        ))
    }
}

/// Like `run`, for commands that reach a remote: SSH is told not to prompt.
fn run_remote(dir: &Path, args: &[&str]) -> GitResult<String> {
    let mut c = command(dir);
    // Respect an ssh command the user configured; otherwise never prompt.
    let configured = std::env::var_os("GIT_SSH_COMMAND").is_some()
        || run(dir, &["config", "--get", "core.sshCommand"]).is_ok_and(|s| !s.is_empty());
    if !configured {
        c.env(
            "GIT_SSH_COMMAND",
            "ssh -o BatchMode=yes -o StrictHostKeyChecking=accept-new",
        );
    }
    let out = c
        .args(args)
        .output()
        .map_err(|e| GitError(format!("Can't run git: {e}")))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_string())
    } else {
        Err(explain(
            &String::from_utf8_lossy(&out.stderr),
            &String::from_utf8_lossy(&out.stdout),
        ))
    }
}

/// Git's message in plain words where we know it; its own words otherwise.
fn explain(stderr: &str, stdout: &str) -> GitError {
    let all = format!("{stderr}\n{stdout}");
    let has = |s: &str| all.contains(s);
    let msg = if has("Permission denied (publickey")
        || has("Authentication failed")
        || has("could not read Username")
        || has("could not read Password")
        || has("terminal prompts disabled")
        || has("Host key verification failed")
    {
        "Git couldn't sign in to the remote. Funnel uses this computer's Git sign-in: set up an SSH key, \
         or run git push once in a terminal to sign in, then try again."
            .to_string()
    } else if has("Could not resolve host") || has("unable to access") && has("resolve") {
        "Can't reach the remote. Check the internet connection and the repository URL.".into()
    } else if has("Repository not found") || has("does not appear to be a git repository") {
        "The remote repository wasn't found. Check the URL and that you have access to it.".into()
    } else if has("[rejected]") || has("non-fast-forward") || has("fetch first") {
        "The remote has commits you don't have yet. Pull first, then push.".into()
    } else if has("Please tell me who you are") || has("empty ident") {
        "Git needs your name and email for commits.".into()
    } else if has("would be overwritten by merge") || has("would be overwritten by checkout") {
        "Commit or discard your changes first — Git would overwrite them.".into()
    } else if has("nothing to commit") || has("no changes added to commit") {
        "Nothing to commit.".into()
    } else {
        let lines: Vec<&str> = stderr
            .lines()
            .chain(stdout.lines())
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with("hint:"))
            .map(|l| {
                l.trim_start_matches("fatal: ")
                    .trim_start_matches("error: ")
                    .trim_start_matches("remote: ")
            })
            .take(3)
            .collect();
        if lines.is_empty() {
            "Git failed without saying why.".into()
        } else {
            lines.join(" ")
        }
    };
    GitError(msg)
}

fn parse_commit(record: &str, unpushed: &HashSet<String>) -> Option<CommitInfo> {
    let mut f = record.trim_matches(['\n', '\r']).split(FS);
    let hash = f.next()?.to_string();
    if hash.is_empty() {
        return None;
    }
    Some(CommitInfo {
        short: f.next()?.to_string(),
        subject: f.next()?.to_string(),
        author: f.next()?.to_string(),
        when: unix(f.next()?),
        pushed: !unpushed.contains(&hash),
        hash,
    })
}

fn unix(s: &str) -> DateTime<Utc> {
    Utc.timestamp_opt(s.trim().parse().unwrap_or(0), 0)
        .single()
        .unwrap_or_default()
}

fn remotes(root: &Path) -> Vec<String> {
    run(root, &["remote"])
        .map(|s| s.lines().map(str::to_string).collect())
        .unwrap_or_default()
}

/// `origin` if there is one, else the first remote.
fn main_remote(root: &Path) -> Option<String> {
    let all = remotes(root);
    all.iter().find(|r| *r == "origin").or(all.first()).cloned()
}

fn current_branch(root: &Path) -> Option<String> {
    run(root, &["symbolic-ref", "--quiet", "--short", "HEAD"])
        .ok()
        .filter(|s| !s.is_empty())
}

fn upstream(root: &Path) -> Option<String> {
    run(
        root,
        &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{upstream}"],
    )
    .ok()
    .filter(|s| !s.is_empty())
}

fn has_head(root: &Path) -> bool {
    run(root, &["rev-parse", "--verify", "--quiet", "HEAD"]).is_ok()
}

/// Commits reachable from `rev` that no remote has.
fn unpushed(root: &Path, rev: &str) -> HashSet<String> {
    run(root, &["rev-list", rev, "--not", "--remotes"])
        .map(|s| s.lines().map(str::to_string).collect())
        .unwrap_or_default()
}

/// Where `within` sits in the repository: `""` or `"sub/dir/"`.
fn prefix(within: &Path) -> GitResult<String> {
    run(within, &["rev-parse", "--show-prefix"])
}

fn pathspec(prefix: &str) -> &str {
    if prefix.is_empty() {
        "."
    } else {
        prefix
    }
}

fn changed(path: String, prefix: &str, state: FileState) -> Option<ChangedFile> {
    let local = path.strip_prefix(prefix)?.to_string();
    Some(ChangedFile { path, local, state })
}

/// `M\0path\0A\0path\0…` from `--name-status -z`.
fn parse_name_status(text: &str, prefix: &str) -> Vec<ChangedFile> {
    let parts: Vec<&str> = text.split('\0').filter(|s| !s.is_empty()).collect();
    parts
        .chunks(2)
        .filter_map(|pair| {
            let [status, path] = pair else { return None };
            let state = match status.chars().next()? {
                'A' => FileState::Added,
                'D' => FileState::Deleted,
                _ => FileState::Modified,
            };
            changed(path.to_string(), prefix, state)
        })
        .collect()
}

impl GitPort for GitCli {
    fn version(&self) -> Option<String> {
        run(&std::env::temp_dir(), &["--version"]).ok()
    }

    fn discover(&self, dir: &Path) -> Option<PathBuf> {
        if !dir.is_dir() {
            return None;
        }
        run(dir, &["rev-parse", "--show-toplevel"])
            .ok()
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
    }

    fn init(&self, dir: &Path, branch: &str) -> GitResult<()> {
        std::fs::create_dir_all(dir).map_err(|e| GitError(format!("Can't create the folder: {e}")))?;
        run(dir, &["init", "--quiet"])?;
        // `git init -b` needs Git 2.28; this works everywhere.
        run(dir, &["symbolic-ref", "HEAD", &format!("refs/heads/{branch}")])?;
        Ok(())
    }

    fn clone_repo(&self, url: &str, dir: &Path) -> GitResult<()> {
        // Not `git clone`: the folder may already hold Funnel's own files
        // (e.g. environments.yaml), which clone refuses. Same result.
        std::fs::create_dir_all(dir).map_err(|e| GitError(format!("Can't create the folder: {e}")))?;
        run(dir, &["init", "--quiet"])?;
        self.set_remote(dir, url)?;
        run_remote(dir, &["fetch", "--quiet", "origin"])?;
        let _ = run(dir, &["remote", "set-head", "origin", "--auto"]);
        let branch = run(dir, &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"])
            .ok()
            .and_then(|s| s.strip_prefix("origin/").map(str::to_string));
        match branch {
            // The team's files win over the ones Funnel created here.
            Some(b) => run(
                dir,
                &[
                    "checkout",
                    "--quiet",
                    "--force",
                    "-B",
                    &b,
                    "--track",
                    &format!("origin/{b}"),
                ],
            )?,
            // An empty repository: start `main`, the first push fills it.
            None => run(dir, &["symbolic-ref", "HEAD", "refs/heads/main"])?,
        };
        Ok(())
    }

    fn set_remote(&self, root: &Path, url: &str) -> GitResult<()> {
        match run(root, &["remote", "get-url", "origin"]) {
            Ok(current) if current == url => Ok(()),
            Ok(_) => run(root, &["remote", "set-url", "origin", url]).map(drop),
            Err(_) => run(root, &["remote", "add", "origin", url]).map(drop),
        }
    }

    fn state(&self, root: &Path) -> GitResult<RepoState> {
        let head = if has_head(root) {
            let unpushed = unpushed(root, "HEAD");
            run(root, &["log", "-1", LOG_FORMAT])
                .ok()
                .and_then(|s| parse_commit(s.trim_end_matches(RS), &unpushed))
        } else {
            None
        };
        let remote = main_remote(root).map(|name| Remote {
            url: run(root, &["remote", "get-url", &name]).unwrap_or_default(),
            name,
        });
        let upstream = upstream(root);
        let (mut ahead, mut behind) = (0, 0);
        if upstream.is_some() {
            if let Ok(counts) = run(root, &["rev-list", "--left-right", "--count", "@{upstream}...HEAD"]) {
                let mut n = counts.split_whitespace().map(|x| x.parse().unwrap_or(0));
                behind = n.next().unwrap_or(0);
                ahead = n.next().unwrap_or(0);
            }
        } else if remote.is_some() && head.is_some() {
            ahead = unpushed(root, "HEAD").len();
        }
        Ok(RepoState {
            root: root.to_path_buf(),
            branch: current_branch(root),
            head,
            upstream,
            ahead,
            behind,
            remote,
        })
    }

    fn working_changes(&self, root: &Path, within: &Path) -> GitResult<Vec<ChangedFile>> {
        if !within.is_dir() {
            return Ok(Vec::new());
        }
        let prefix = prefix(within)?;
        let text = run(
            root,
            &[
                "status",
                "--porcelain=v1",
                "-z",
                "--untracked-files=all",
                "--no-renames",
                "--",
                pathspec(&prefix),
            ],
        )?;
        let mut out = Vec::new();
        for entry in text.split('\0').filter(|e| e.len() > 3) {
            let (xy, path) = entry.split_at(3);
            let (x, y) = (xy.as_bytes()[0], xy.as_bytes()[1]);
            let state = match (x, y) {
                (b'?', b'?') => FileState::Added,
                // Added, then deleted again before committing: nothing to show.
                (b'A', b'D') => continue,
                (_, b'D') | (b'D', _) => FileState::Deleted,
                (b'A', _) => FileState::Added,
                _ => FileState::Modified,
            };
            out.extend(changed(path.to_string(), &prefix, state));
        }
        out.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(out)
    }

    fn commit_changes(&self, root: &Path, rev: &str, within: &Path) -> GitResult<Vec<ChangedFile>> {
        let prefix = if within.is_dir() {
            prefix(within)?
        } else {
            String::new()
        };
        let parent = format!("{rev}~1");
        let has_parent = run(root, &["rev-parse", "--verify", "--quiet", &parent]).is_ok();
        let text = if has_parent {
            run(
                root,
                &[
                    "diff",
                    "--name-status",
                    "-z",
                    "--no-renames",
                    &parent,
                    rev,
                    "--",
                    pathspec(&prefix),
                ],
            )?
        } else {
            run(
                root,
                &[
                    "diff-tree",
                    "--no-commit-id",
                    "-r",
                    "--root",
                    "--name-status",
                    "-z",
                    "--no-renames",
                    rev,
                    "--",
                    pathspec(&prefix),
                ],
            )?
        };
        Ok(parse_name_status(&text, &prefix))
    }

    fn read_files(&self, root: &Path, version: Version<'_>, paths: &[String]) -> GitResult<Vec<Option<Vec<u8>>>> {
        let rev = match version {
            Version::WorkingTree => {
                return Ok(paths.iter().map(|p| std::fs::read(root.join(p)).ok()).collect());
            }
            Version::Commit(rev) => rev,
        };
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        // One `git cat-file --batch` for all files instead of one process each.
        let mut child = command(root)
            .args(["cat-file", "--batch"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| GitError(format!("Can't run git: {e}")))?;
        let input: String = paths.iter().map(|p| format!("{rev}:{p}\n")).collect();
        let mut stdin = child.stdin.take().expect("piped stdin");
        let writer = std::thread::spawn(move || {
            let _ = stdin.write_all(input.as_bytes());
        });
        let mut bytes = Vec::new();
        child
            .stdout
            .take()
            .expect("piped stdout")
            .read_to_end(&mut bytes)
            .map_err(|e| GitError(format!("Can't read from git: {e}")))?;
        let _ = writer.join();
        let _ = child.wait();

        let mut out = Vec::with_capacity(paths.len());
        let mut at = 0;
        for _ in paths {
            let Some(end) = bytes[at..].iter().position(|b| *b == b'\n') else {
                out.push(None);
                continue;
            };
            let header = String::from_utf8_lossy(&bytes[at..at + end]).to_string();
            at += end + 1;
            if header.ends_with(" missing") || header.ends_with(" ambiguous") {
                out.push(None);
                continue;
            }
            let size: usize = header.rsplit(' ').next().and_then(|s| s.parse().ok()).unwrap_or(0);
            let content = bytes.get(at..at + size).map(<[u8]>::to_vec);
            at += size + 1;
            out.push(content);
        }
        Ok(out)
    }

    fn raw_diff(&self, root: &Path, version: Version<'_>, path: &str) -> GitResult<String> {
        let common = ["--no-color", "--no-ext-diff"];
        match version {
            Version::Commit(rev) => {
                let mut args = vec!["show", "--format="];
                args.extend(common);
                args.extend([rev, "--", path]);
                run(root, &args)
            }
            Version::WorkingTree => {
                let tracked = has_head(root) && run(root, &["cat-file", "-e", &format!("HEAD:{path}")]).is_ok();
                if tracked {
                    let mut args = vec!["diff"];
                    args.extend(common);
                    args.extend(["HEAD", "--", path]);
                    run(root, &args)
                } else {
                    // A new file: the whole file as added. Exit code 1 means "differs".
                    let out = output(root, &["diff", "--no-color", "--no-index", "--", "/dev/null", path])?;
                    Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_string())
                }
            }
        }
    }

    fn commit(&self, root: &Path, within: &Path, message: &str) -> GitResult<()> {
        let prefix = prefix(within)?;
        let spec = pathspec(&prefix);
        run(root, &["add", "--all", "--", spec])?;
        // Only the workspace, even if other files are staged.
        run(root, &["commit", "--quiet", "--message", message, "--", spec])?;
        Ok(())
    }

    fn push(&self, root: &Path) -> GitResult<()> {
        let branch = current_branch(root)
            .ok_or_else(|| GitError("You're not on a branch. Switch to one before pushing.".into()))?;
        if upstream(root).is_some() {
            run_remote(root, &["push", "--quiet"])?;
        } else {
            let remote = main_remote(root)
                .ok_or_else(|| GitError("There's no remote to push to. Add one with Connect…".into()))?;
            run_remote(root, &["push", "--quiet", "--set-upstream", &remote, &branch])?;
        }
        Ok(())
    }

    fn pull(&self, root: &Path) -> GitResult<usize> {
        let remote = main_remote(root).ok_or_else(|| GitError("There's no remote to pull from.".into()))?;
        let branch = current_branch(root)
            .ok_or_else(|| GitError("You're not on a branch. Switch to one before pulling.".into()))?;
        run_remote(root, &["fetch", "--quiet", "--prune", &remote])?;
        if upstream(root).is_none() {
            let tracking = format!("{remote}/{branch}");
            if run(root, &["rev-parse", "--verify", "--quiet", &tracking]).is_err() {
                return Err(GitError(format!(
                    "{branch} isn't on {remote} yet, so there's nothing to pull. Push it first."
                )));
            }
            if has_head(root) {
                run(root, &["branch", "--quiet", "--set-upstream-to", &tracking])?;
            }
        }
        let before = run(root, &["rev-parse", "--verify", "--quiet", "HEAD"]).ok();
        let result = if before.is_some() {
            run(root, &["merge", "--no-edit", "--quiet", "@{upstream}"])
        } else {
            // Nothing committed here yet: take the remote branch as it is.
            run(
                root,
                &[
                    "checkout",
                    "--quiet",
                    "-B",
                    &branch,
                    "--track",
                    &format!("{remote}/{branch}"),
                ],
            )
        };
        if let Err(e) = result {
            let conflicted = run(root, &["diff", "--name-only", "--diff-filter=U"]).unwrap_or_default();
            if !conflicted.is_empty() {
                let _ = run(root, &["merge", "--abort"]);
                let files: Vec<&str> = conflicted.lines().take(3).collect();
                return Err(GitError(format!(
                    "Pull stopped: {} changed both here and on {remote}. Nothing was changed. \
                     Commit your work, then pull in a terminal to resolve it.",
                    files.join(", ")
                )));
            }
            return Err(e);
        }
        Ok(match before {
            // The teammates' commits, not the merge commit that joins them.
            Some(b) => run(root, &["rev-list", "--count", "--no-merges", &format!("{b}..HEAD")])
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(0),
            None => run(root, &["rev-list", "--count", "HEAD"])
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(0),
        })
    }

    fn fetch(&self, root: &Path) -> GitResult<()> {
        match main_remote(root) {
            Some(remote) => run_remote(root, &["fetch", "--quiet", "--prune", &remote]).map(drop),
            None => Ok(()),
        }
    }

    fn log(&self, root: &Path, limit: usize) -> GitResult<Vec<CommitInfo>> {
        if !has_head(root) {
            return Ok(Vec::new());
        }
        let unpushed = unpushed(root, "HEAD");
        let text = run(root, &["log", &format!("--max-count={limit}"), LOG_FORMAT])?;
        Ok(text.split(RS).filter_map(|r| parse_commit(r, &unpushed)).collect())
    }

    fn branches(&self, root: &Path) -> GitResult<Vec<BranchInfo>> {
        let format = "--format=%(refname:short)%1f%(upstream:short)%1f%(upstream:track)%1f%(committerdate:unix)%1f%(authorname)%1f%(HEAD)";
        let has_remote = main_remote(root).is_some();
        let mut out = Vec::new();
        let mut local_names = HashSet::new();
        for line in run(root, &["for-each-ref", "--sort=-committerdate", format, "refs/heads"])?.lines() {
            let f: Vec<&str> = line.split(FS).collect();
            let [name, up, track, when, author, head] = f[..] else {
                continue;
            };
            local_names.insert(name.to_string());
            let commits = if !up.is_empty() {
                track
                    .split("ahead ")
                    .nth(1)
                    .and_then(|s| s.split([',', ']']).next())
                    .and_then(|s| s.trim().parse().ok())
                    .unwrap_or(0)
            } else if has_remote {
                unpushed(root, name).len()
            } else {
                0
            };
            out.push(BranchInfo {
                name: name.to_string(),
                remote: None,
                current: head == "*",
                commits,
                when: Some(unix(when)),
                author: author.to_string(),
            });
        }
        // The current branch first, then the most recent.
        out.sort_by_key(|b| !b.current);

        let has_head = has_head(root);
        let remote_lines = run(root, &["for-each-ref", "--sort=-committerdate", format, "refs/remotes"])?;
        for (i, line) in remote_lines.lines().enumerate() {
            let f: Vec<&str> = line.split(FS).collect();
            let [full, _, _, when, author, _] = f[..] else { continue };
            let Some((remote, name)) = full.split_once('/') else {
                continue;
            };
            if name == "HEAD" || local_names.contains(name) {
                continue;
            }
            // Counting is a git call per branch; the 30 most recent are enough.
            let commits = if has_head && i < 30 {
                run(root, &["rev-list", "--count", &format!("HEAD..{full}")])
                    .ok()
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0)
            } else {
                0
            };
            out.push(BranchInfo {
                name: name.to_string(),
                remote: Some(remote.to_string()),
                current: false,
                commits,
                when: Some(unix(when)),
                author: author.to_string(),
            });
        }
        Ok(out)
    }

    fn switch(&self, root: &Path, branch: &str, remote: Option<&str>) -> GitResult<()> {
        match remote {
            Some(r) => run(
                root,
                &["checkout", "--quiet", "-b", branch, "--track", &format!("{r}/{branch}")],
            )?,
            None => run(root, &["checkout", "--quiet", branch, "--"])?,
        };
        Ok(())
    }

    fn create_branch(&self, root: &Path, name: &str) -> GitResult<()> {
        run(root, &["checkout", "--quiet", "-b", name]).map(drop)
    }

    fn identity(&self, root: &Path) -> Option<(String, String)> {
        let name = run(root, &["config", "user.name"]).ok().filter(|s| !s.is_empty())?;
        let email = run(root, &["config", "user.email"]).ok().filter(|s| !s.is_empty())?;
        Some((name, email))
    }

    fn set_identity(&self, root: &Path, name: &str, email: &str) -> GitResult<()> {
        run(root, &["config", "user.name", name])?;
        run(root, &["config", "user.email", email])?;
        Ok(())
    }

    fn discard(&self, root: &Path, path: &str) -> GitResult<()> {
        let in_head = has_head(root) && run(root, &["cat-file", "-e", &format!("HEAD:{path}")]).is_ok();
        if in_head {
            run(root, &["checkout", "HEAD", "--", path])?;
        } else {
            run(root, &["rm", "--cached", "--quiet", "--ignore-unmatch", "--", path])?;
            match std::fs::remove_file(root.join(path)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    return Err(GitError(format!("Can't remove {path}: {e}")));
                }
                _ => {}
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_are_explained() {
        let e = explain(
            "git@github.com: Permission denied (publickey).\nfatal: Could not read",
            "",
        );
        assert!(e.0.starts_with("Git couldn't sign in"));
        let e = explain(" ! [rejected]        main -> main (fetch first)", "");
        assert_eq!(e.0, "The remote has commits you don't have yet. Pull first, then push.");
        let e = explain("fatal: something odd\nhint: try this", "");
        assert_eq!(e.0, "something odd");
    }

    #[test]
    fn name_status_is_read_relative_to_the_workspace() {
        let files = parse_name_status("M\0ws/collections/a.yaml\0A\0other/x\0D\0ws/b\0", "ws/");
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].local, "collections/a.yaml");
        assert_eq!(files[1].state, FileState::Deleted);
    }
}
