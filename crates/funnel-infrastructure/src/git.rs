//! Git through the `git` command installed on this computer, so push and
//! pull use the same sign-in as the terminal (SSH keys, credential manager).
//! Nothing ever waits for a password prompt: Git is told not to ask.

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use chrono::{DateTime, TimeZone, Utc};
use funnel_application::ports::{
    BranchInfo, ChangedFile, CommitInfo, FileState, GitCredentials, GitError, GitPort, GitResult, MergeInfo, Merged,
    PullOutcome, Remote, RepoState, Version, GIT_REJECTED, GIT_SIGN_IN_FAILED, GIT_UNREACHABLE,
};
use funnel_domain::accounts::RemoteRepo;
use funnel_domain::merge::MergeFile;
use std::collections::HashSet;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// HTTPS remotes on a host with a signed-in account (Settings › Accounts)
/// get its token; everything else uses the computer's own Git sign-in.
#[derive(Default)]
pub struct GitCli {
    credentials: Option<Arc<dyn GitCredentials>>,
    /// "Use SSH keys from your system" is off.
    no_ssh: std::sync::atomic::AtomicBool,
    /// Replaces `STALL_LIMIT` (tests).
    stall_limit: Option<Duration>,
}

/// A network command with no output (progress included) for this long is
/// stuck — on Windows usually behind a sign-in window nobody will see — and
/// is stopped; so is a command that only reads the repository. Elsewhere Git
/// is left to finish as before.
const STALL_LIMIT: Option<Duration> = if cfg!(windows) {
    Some(Duration::from_secs(60))
} else {
    None
};

/// Funnel is closing (`stop_quiet_git_on_exit`): Git that has been quiet
/// this long is stopped so the app can exit; a transfer still reporting
/// progress is left to finish.
const CLOSING_LIMIT: Duration = Duration::from_secs(3);
static CLOSING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Call when the app closes. Without it, a push stuck behind a sign-in
/// window keeps the closed app running until `STALL_LIMIT`.
pub fn stop_quiet_git_on_exit() {
    CLOSING.store(true, Ordering::Relaxed);
}

impl GitCli {
    pub fn new(credentials: Arc<dyn GitCredentials>) -> Self {
        Self {
            credentials: Some(credentials),
            no_ssh: Default::default(),
            stall_limit: None,
        }
    }

    /// Stop push, pull and fetch after `limit` without output instead of
    /// `STALL_LIMIT`.
    pub fn with_stall_limit(mut self, limit: Duration) -> Self {
        self.stall_limit = Some(limit);
        self
    }

    fn stall_limit(&self) -> Option<Duration> {
        self.stall_limit.or(STALL_LIMIT)
    }

    /// Like `run`, for commands that reach `url`: SSH is told not to prompt,
    /// and an account token is sent to its HTTPS server.
    fn run_remote(&self, dir: &Path, url: Option<&str>, args: &[&str]) -> GitResult<String> {
        let mut c = command(dir);
        // Respect an ssh command the user configured; otherwise never prompt.
        let configured = std::env::var_os("GIT_SSH_COMMAND").is_some()
            || run(dir, &["config", "--get", "core.sshCommand"]).is_ok_and(|s| !s.is_empty());
        if !configured {
            c.env(
                "GIT_SSH_COMMAND",
                "ssh -o BatchMode=yes -o StrictHostKeyChecking=accept-new -o ConnectTimeout=30 \
                 -o ServerAliveInterval=15 -o ServerAliveCountMax=4",
            );
        }
        let parsed = url.and_then(RemoteRepo::parse);
        if parsed.as_ref().is_some_and(|r| !r.is_https()) && self.no_ssh.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(GitError(
                "SSH keys are turned off in Settings › Accounts. Turn them on, or use the HTTPS address.".into(),
            ));
        }
        let repo = parsed.filter(RemoteRepo::is_https);
        if let (Some(repo), Some(creds)) = (repo, &self.credentials) {
            if creds.blocked(&repo.host) {
                // Signed out in Funnel: no password saved on this computer
                // (Keychain, Credential Manager) may push or pull instead.
                c.env("GIT_CONFIG_COUNT", "1")
                    .env("GIT_CONFIG_KEY_0", "credential.helper")
                    .env("GIT_CONFIG_VALUE_0", "")
                    .env("GCM_INTERACTIVE", "never");
            } else if let Some((user, token)) = creds.for_host(&repo.host) {
                // Through the environment, so the token never shows in a process list.
                let scheme = repo.scheme.as_deref().unwrap_or("https");
                c.env("GIT_CONFIG_COUNT", "1")
                    .env(
                        "GIT_CONFIG_KEY_0",
                        format!("http.{scheme}://{}/.extraHeader", repo.host),
                    )
                    .env(
                        "GIT_CONFIG_VALUE_0",
                        if user.is_empty() {
                            format!("Authorization: Bearer {token}")
                        } else {
                            format!("Authorization: Basic {}", BASE64.encode(format!("{user}:{token}")))
                        },
                    );
            }
        }
        // A server that stops answering (or never does) makes Git give up
        // instead of waiting forever; a slow but moving transfer goes on.
        // Push sends the current branch: `matching` would send the others too,
        // and `nothing` none.
        if run(dir, &["config", "--get", "push.default"]).is_ok_and(|s| s == "matching" || s == "nothing") {
            c.args(["-c", "push.default=simple"]);
        }
        c.args(["-c", "http.lowSpeedLimit=1", "-c"])
            .arg(format!("http.lowSpeedTime={}", http_stall_secs()));
        let out = match self.stall_limit() {
            Some(limit) => output_unless_stalled(c, args, limit)?,
            None => c
                .args(args)
                .output()
                .map_err(|e| GitError(format!("Can't run git: {e}")))?,
        };
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_string())
        } else {
            Err(explain(
                &String::from_utf8_lossy(&out.stderr),
                &String::from_utf8_lossy(&out.stdout),
            ))
        }
    }

    fn remote_url(root: &Path, remote: &str) -> Option<String> {
        run(root, &["remote", "get-url", "--", remote]).ok()
    }

    /// `clone_repo` after the folder is there: init, fetch, check out.
    fn fetch_into(&self, url: &str, dir: &Path, wanted: Option<&str>) -> GitResult<()> {
        run(dir, &["init", "--quiet"])?;
        self.set_remote(dir, url)?;
        self.run_remote(dir, Some(url), &["fetch", "--quiet", "origin"])?;
        let _ = run(dir, &["remote", "set-head", "origin", "--auto"]);
        let branch = match wanted {
            Some(b) if run(dir, &["rev-parse", "--verify", "--quiet", &format!("origin/{b}")]).is_ok() => {
                Some(b.to_string())
            }
            Some(b) => return Err(GitError(format!("The repository has no branch named {b}."))),
            None => run(dir, &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"])
                .ok()
                .and_then(|s| s.strip_prefix("origin/").map(str::to_string))
                // The remote's HEAD can name a branch nobody pushed (a bare
                // repo made by an older Git points at `master`): pick from
                // the branches it does have.
                .or_else(|| fetched_default_branch(dir)),
        };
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
}

/// Run a push or fetch, stopping it (with its credential helper or ssh) when
/// it shows no sign of life for `limit`. `--progress` keeps a big clone
/// talking, so only a stuck one is stopped; the progress lines are dropped
/// from stderr afterwards. Commands that only read the repository
/// (`only_reads`) are watched the same way.
fn output_unless_stalled(mut c: Command, args: &[&str], limit: Duration) -> GitResult<Output> {
    let mut args = args.to_vec();
    // Only these report progress; `ls-remote` refuses the option.
    let progress = matches!(args.first(), Some(&"push" | &"fetch"));
    if progress {
        args.insert(1, "--progress");
    }
    let local = only_reads(&args);
    let mut child = c
        .args(&args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(cant_run)?;
    let tree = ProcessTree::adopt(&child);
    let start = Instant::now();
    // Milliseconds after `start` of the last output.
    let last = Arc::new(AtomicU64::new(0));
    let pump = |mut from: Box<dyn Read + Send>| {
        let (last, got) = (last.clone(), Arc::new(Mutex::new(Vec::new())));
        let sink = got.clone();
        let reader = std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n @ 1..) = from.read(&mut buf) {
                sink.lock().expect("git output").extend_from_slice(&buf[..n]);
                last.store(start.elapsed().as_millis() as u64, Ordering::Relaxed);
            }
        });
        (reader, got)
    };
    let (out_reader, stdout) = pump(Box::new(child.stdout.take().expect("piped stdout")));
    let (err_reader, stderr) = pump(Box::new(child.stderr.take().expect("piped stderr")));
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| GitError(format!("Can't run git: {e}")))? {
            break status;
        }
        let quiet = start
            .elapsed()
            .saturating_sub(Duration::from_millis(last.load(Ordering::Relaxed)));
        let limit = if CLOSING.load(Ordering::Relaxed) {
            limit.min(CLOSING_LIMIT)
        } else {
            limit
        };
        if quiet >= limit {
            tree.kill(&mut child);
            let _ = child.wait();
            return Err(GitError(format!(
                "Git stopped responding for {} seconds, so Funnel stopped it. {}",
                limit.as_secs(),
                if local {
                    "Nothing was changed. Try again."
                } else {
                    "Check the internet connection and this computer's Git sign-in, then try again."
                }
            )));
        }
        // Most local commands end within milliseconds: look often at first,
        // so the Git page isn't slower for being watched.
        let nap = if start.elapsed() < Duration::from_millis(500) {
            2
        } else {
            100
        };
        std::thread::sleep(Duration::from_millis(nap));
    };
    // Something git started (an ssh connection kept open) can hold the pipes
    // after git is gone: don't wait on it for long.
    let until = Instant::now() + Duration::from_secs(1);
    while !(out_reader.is_finished() && err_reader.is_finished()) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(1));
    }
    let take = |v: &Mutex<Vec<u8>>| std::mem::take(&mut *v.lock().expect("git output"));
    let stderr = take(&stderr);
    Ok(Output {
        status,
        stdout: take(&stdout),
        stderr: if progress { without_progress(&stderr) } else { stderr },
    })
}

/// Git and everything it starts, to stop together. On Windows `Child::kill`
/// would leave the credential helper (and its window) or ssh running, and
/// `taskkill /T` misses what Git's own shell starts (MSYS processes don't
/// keep their Windows parent): a job object holds them all.
#[cfg(windows)]
struct ProcessTree(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl ProcessTree {
    /// Right after spawning, before git has started anything.
    fn adopt(child: &Child) -> Self {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::JobObjects::{AssignProcessToJobObject, CreateJobObjectW};
        // SAFETY: plain Win32 calls on a handle we own and the child's live handle.
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if !job.is_null() && AssignProcessToJobObject(job, child.as_raw_handle() as _) == 0 {
                CloseHandle(job);
                return Self(std::ptr::null_mut());
            }
            Self(job)
        }
    }

    fn kill(&self, child: &mut Child) {
        use std::os::windows::process::CommandExt;
        // What git started before it joined the job, while the parent links still hold.
        let _ = Command::new("taskkill")
            .args(["/T", "/F", "/PID", &child.id().to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(0x0800_0000)
            .status();
        if !self.0.is_null() {
            // SAFETY: our job handle, still open until drop.
            unsafe { windows_sys::Win32::System::JobObjects::TerminateJobObject(self.0, 1) };
        }
        let _ = child.kill();
    }
}

#[cfg(windows)]
impl Drop for ProcessTree {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: closed once; the processes keep running unless killed.
            unsafe { windows_sys::Win32::Foundation::CloseHandle(self.0) };
        }
    }
}

#[cfg(not(windows))]
struct ProcessTree;

#[cfg(not(windows))]
impl ProcessTree {
    fn adopt(_: &Child) -> Self {
        Self
    }

    fn kill(&self, child: &mut Child) {
        let _ = child.kill();
    }
}

/// stderr of a `--progress` run without the progress, so errors read as
/// they do with `--quiet`.
fn without_progress(stderr: &[u8]) -> Vec<u8> {
    const PROGRESS: [&str; 11] = [
        "Enumerating objects",
        "Counting objects",
        "Compressing objects",
        "Writing objects",
        "Receiving objects",
        "Resolving deltas",
        "Unpacking objects",
        "Delta compression",
        "Checking connectivity",
        "Checking objects",
        "Total ",
    ];
    String::from_utf8_lossy(stderr)
        .split(['\r', '\n'])
        .filter(|l| {
            let l = l.trim_start_matches("remote: ").trim_start();
            !l.is_empty() && !PROGRESS.iter().any(|p| l.starts_with(p))
        })
        .collect::<Vec<_>>()
        .join("\n")
        .into_bytes()
}

/// Written by "Connect" when it starts a new repository.
const GIT_ATTRIBUTES: &str = "# Written by Funnel: the workspace files use LF on every computer.\n\
*.yaml text eol=lf\n\
*.yml text eol=lf\n\
*.proto text eol=lf\n\
*.csv text eol=lf\n\
*.binpb binary\n";

/// Fields and records in `--format` output.
const FS: char = '\u{1f}';
const RS: char = '\u{1e}';
/// The subject comes last: it may hold a field separator of its own.
const LOG_FORMAT: &str = "--format=%H%x1f%h%x1f%an%x1f%at%x1f%s%x1e";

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
        // Git Credential Manager 2.0 (Git for Windows 2.36) still opens its
        // GitHub/GitLab sign-in window with GCM_INTERACTIVE=never, and git
        // waits on it forever. Saved credentials keep working without it.
        c.env("GCM_GUI_PROMPT", "false")
            // An askpass helper (VS Code's, from its terminal) is asked even
            // with terminal prompts off; empty means none.
            .env("GIT_ASKPASS", "");
        // Git's file watcher (`core.fsmonitor`, built in since Git for Windows
        // 2.36) is for huge repositories. Its daemon can stop answering, and
        // then `git status` waits on it forever; one also stays behind for
        // every workspace. Funnel's own commands don't ask it (empty is "off"
        // in every Git version; `false` would name a hook before 2.36).
        c.args(["-c", "core.fsmonitor="]);
    }
    c
}

/// Commands that only read the repository, so stopping one loses nothing
/// (`output` runs them without the lock `git status` would take to save its
/// own notes). The others (commit, checkout, merge, stash…) are left to
/// finish as before: stopped half-way they could leave a lock behind.
fn only_reads(args: &[&str]) -> bool {
    const READS: [&str; 12] = [
        "status",
        "log",
        "rev-parse",
        "rev-list",
        "for-each-ref",
        "diff",
        "diff-tree",
        "ls-files",
        "ls-tree",
        "cat-file",
        "show",
        "merge-base",
    ];
    args.first().is_some_and(|a| READS.contains(a))
}

fn output(dir: &Path, args: &[&str]) -> GitResult<Output> {
    // A command that only reads and never comes back (seen with `git status`
    // waiting on Git's file watcher) left the Git page empty for good and
    // kept a closed Funnel running: it is stopped like a stuck push.
    if let Some(limit) = STALL_LIMIT.filter(|_| only_reads(args)) {
        let mut c = command(dir);
        // `git status` keeps `index.lock` while it looks around, only to save
        // what it learnt on the way. Stopped then, the lock stayed behind and
        // Git refused every later commit: a watched command doesn't take it.
        c.env("GIT_OPTIONAL_LOCKS", "0");
        return output_unless_stalled(c, args, limit);
    }
    command(dir).args(args).output().map_err(cant_run)
}

fn cant_run(e: std::io::Error) -> GitError {
    match e.kind() {
        std::io::ErrorKind::NotFound => GitError("Git isn't installed on this computer.".into()),
        _ => GitError(format!("Can't run git: {e}")),
    }
}

/// `main`, else `master`, else the first branch fetched from origin; `None`
/// when the remote has no branches (an empty repository).
fn fetched_default_branch(dir: &Path) -> Option<String> {
    let list = run(
        dir,
        &["for-each-ref", "--format=%(refname:strip=3)", "refs/remotes/origin"],
    )
    .ok()?;
    let branches: Vec<&str> = list
        .lines()
        .map(str::trim)
        .filter(|b| !b.is_empty() && *b != "HEAD")
        .collect();
    ["main", "master"]
        .into_iter()
        .find(|b| branches.contains(b))
        .or(branches.first().copied())
        .map(str::to_string)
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

/// `core.autocrlf` chatter ("LF will be replaced by CRLF in …"), printed for
/// every touched file on Windows; it would crowd out the real error.
fn is_line_ending_note(line: &str) -> bool {
    line.starts_with("warning:") && line.contains("LF will be replaced by")
        || line.starts_with("The file will have its original line endings")
}

/// Git's message in plain words where we know it; its own words otherwise.
/// Seconds without a byte from an HTTPS server before Git gives up
/// (`FUNNEL_GIT_STALL_SECS` makes it shorter in tests).
fn http_stall_secs() -> u32 {
    std::env::var("FUNNEL_GIT_STALL_SECS")
        .ok()
        .and_then(|s| s.parse().ok())
        .filter(|s| *s > 0)
        .unwrap_or(60)
}

fn explain(stderr: &str, stdout: &str) -> GitError {
    let all = format!("{stderr}\n{stdout}");
    let has = |s: &str| all.contains(s);
    let msg = if has("Operation too slow") {
        format!(
            "The server sent nothing for {} seconds, so Git gave up. Check the internet or your VPN, \
             then try again.",
            http_stall_secs()
        )
    } else if has("Permission denied (publickey")
        || has("Authentication failed")
        || has("could not read Username")
        || has("could not read Password")
        || has("terminal prompts disabled")
        || has("user interactivity has been disabled")
        || has("Host key verification failed")
    {
        format!(
            "{GIT_SIGN_IN_FAILED} Sign in under Settings › Accounts, or set up an SSH key or this \
             computer's Git sign-in, then try again."
        )
    } else if has("Could not resolve host")
        || has("unable to access") && (has("resolve") || has("connect") || has("timed out"))
        || has("Could not connect")
        || has("Connection refused")
        || has("Network is unreachable")
        || has("Operation timed out")
    {
        GIT_UNREACHABLE.into()
    } else if has("Repository not found") || has("does not appear to be a git repository") {
        "The remote repository wasn't found. Check the URL and that you have access to it.".into()
    } else if has("[rejected]") || has("non-fast-forward") || has("fetch first") {
        GIT_REJECTED.into()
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
            .filter(|l| !l.is_empty() && !l.starts_with("hint:") && !is_line_ending_note(l))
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
    let mut f = record.trim_matches(['\n', '\r']).splitn(5, FS);
    let hash = f.next()?.to_string();
    if hash.is_empty() {
        return None;
    }
    Some(CommitInfo {
        short: f.next()?.to_string(),
        author: f.next()?.to_string(),
        when: unix(f.next()?),
        subject: f.next()?.to_string(),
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
        // Not one Git would read as an option where `--` can't go (`-x/main`).
        .map(|s| s.lines().filter(|r| !r.starts_with('-')).map(str::to_string).collect())
        .unwrap_or_default()
}

/// `origin` if there is one, else the first remote.
fn main_remote(root: &Path) -> Option<String> {
    let all = remotes(root);
    all.iter().find(|r| *r == "origin").or(all.first()).cloned()
}

fn current_branch(root: &Path) -> Option<String> {
    // Not `--short`: that says `heads/v1` when a tag is named `v1` too.
    run(root, &["symbolic-ref", "--quiet", "HEAD"])
        .ok()
        .and_then(|s| s.strip_prefix("refs/heads/").map(str::to_string))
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

/// Files a merge stopped on. `-z`: names as they are, not `"\303\234ber.md"`.
fn conflicted(root: &Path) -> Vec<String> {
    let hidden = renamed_twice(root);
    run(root, &["diff", "--name-only", "--diff-filter=U", "-z"])
        .unwrap_or_default()
        .split('\0')
        .filter(|p| !p.is_empty() && !hidden.iter().any(|h| h == p))
        .map(str::to_string)
        .collect()
}

/// When both sides renamed a file, Git stops on three names: the old one,
/// yours and theirs, the last two holding the same merged text. It is settled
/// as yours; these are the others.
fn renamed_twice(root: &Path) -> Vec<String> {
    let text = run(root, &["ls-files", "--unmerged", "-z"]).unwrap_or_default();
    // `<mode> <blob> <stage>\t<path>`
    let mut stages: std::collections::BTreeMap<&str, Vec<(&str, &str)>> = Default::default();
    for entry in text.split('\0') {
        if let Some((info, path)) = entry.split_once('\t') {
            let mut info = info.split(' ').skip(1);
            let (blob, stage) = (info.next().unwrap_or_default(), info.next().unwrap_or_default());
            stages.entry(path).or_default().push((stage, blob));
        }
    }
    let only = |stage: &str| {
        let alone = move |s: &&Vec<(&str, &str)>| matches!(s[..], [(at, _)] if at == stage);
        stages
            .iter()
            .filter(move |(_, s)| alone(s))
            .map(|(path, s)| (*path, s[0].1))
            .collect::<Vec<_>>()
    };
    let ours = only("2");
    let theirs: Vec<_> = only("3")
        .into_iter()
        .filter(|(_, blob)| ours.iter().any(|(_, b)| b == blob))
        .collect();
    if theirs.is_empty() {
        return Vec::new();
    }
    theirs
        .into_iter()
        .chain(only("1"))
        .map(|(path, _)| path.to_string())
        .collect()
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

/// That file only: `a[b].proto` isn't a pattern for `ab.proto` too.
fn literal(path: &str) -> String {
    format!(":(literal){path}")
}

/// The stash kept under `message`, e.g. `stash@{1}`.
fn stash_named(root: &Path, message: &str) -> Option<String> {
    let list = run(root, &["stash", "list", "--format=%gd%x1f%s"]).unwrap_or_default();
    // "On main: funnel: left on main"
    list.lines().find_map(|l| {
        let (name, subject) = l.split_once(FS)?;
        subject.ends_with(message).then(|| name.to_string())
    })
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
        // Same line endings on every computer: a teammate on Windows with
        // core.autocrlf doesn't turn every line of the YAML into a change.
        let attributes = dir.join(".gitattributes");
        if !attributes.exists() {
            std::fs::write(&attributes, GIT_ATTRIBUTES)
                .map_err(|e| GitError(format!("Can't write .gitattributes: {e}")))?;
        }
        Ok(())
    }

    fn remote_branches(&self, url: &str) -> GitResult<funnel_application::ports::RemoteBranches> {
        // ls-remote needs no repository; it runs from the temp folder.
        let out = self.run_remote(
            &std::env::temp_dir(),
            Some(url),
            // `--`: an address like `--upload-pack=…` is never an option.
            &["ls-remote", "--symref", "--", url, "HEAD", "refs/heads/*"],
        )?;
        Ok(funnel_application::ports::RemoteBranches::parse(&out))
    }

    fn clone_repo(&self, url: &str, dir: &Path, wanted: Option<&str>) -> GitResult<()> {
        // Not `git clone`: the folder may already hold Funnel's own files
        // (e.g. environments.yaml), which clone refuses. Same result.
        std::fs::create_dir_all(dir).map_err(|e| GitError(format!("Can't create the folder: {e}")))?;
        // Anything already there (a folder, a file, a broken link) isn't this attempt's.
        let git_dir = dir.join(".git");
        let made_here = git_dir.symlink_metadata().is_err();
        let result = self.fetch_into(url, dir, wanted);
        if result.is_err() && made_here {
            // Half a repository would pass for a connected one: the next
            // Connect would only set the address, and Pull has nothing to join.
            let _ = std::fs::remove_dir_all(&git_dir);
        }
        result
    }

    fn set_remote(&self, root: &Path, url: &str) -> GitResult<()> {
        match run(root, &["remote", "get-url", "origin"]) {
            Ok(current) if current == url => Ok(()),
            Ok(_) => run(root, &["remote", "set-url", "--", "origin", url]).map(drop),
            Err(_) => run(root, &["remote", "add", "--", "origin", url]).map(drop),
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
            url: run(root, &["remote", "get-url", "--", &name]).unwrap_or_default(),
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
        let branch = current_branch(root);
        let published = upstream.is_some()
            || match (&remote, &branch) {
                (Some(r), Some(b)) => run(
                    root,
                    &[
                        "rev-parse",
                        "--verify",
                        "--quiet",
                        &format!("refs/remotes/{}/{b}", r.name),
                    ],
                )
                .is_ok(),
                _ => false,
            };
        let mut incoming_by = Vec::new();
        if behind > 0 {
            for name in run(root, &["log", "--format=%an", "HEAD..@{upstream}"])
                .unwrap_or_default()
                .lines()
            {
                if !incoming_by.iter().any(|n| n == name) {
                    incoming_by.push(name.to_string());
                }
            }
        }
        let merging = run(root, &["rev-parse", "--verify", "--quiet", "MERGE_HEAD"])
            .is_ok()
            .then(|| MergeInfo {
                files: conflicted(root),
                theirs: upstream.clone().unwrap_or_else(|| "the remote".into()),
                theirs_author: run(root, &["log", "-1", "--format=%an", "MERGE_HEAD"]).unwrap_or_default(),
            });
        Ok(RepoState {
            root: root.to_path_buf(),
            branch,
            head,
            upstream,
            ahead,
            behind,
            remote,
            published,
            incoming_by,
            merging,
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
            // Funnel's own half-written temp files (`.name.123-4.tmp`) aren't changes.
            let name = path.rsplit('/').next().unwrap_or(path);
            if name.starts_with('.') && name.ends_with(".tmp") {
                continue;
            }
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
        // A name with a line break would read as two requests there (and
        // `-z` needs Git 2.38): those few are asked for one by one below.
        let mut child = command(root)
            .args(["cat-file", "--batch"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| GitError(format!("Can't run git: {e}")))?;
        let batched = |p: &&String| !p.contains('\n');
        let input: String = paths.iter().filter(batched).map(|p| format!("{rev}:{p}\n")).collect();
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
        for path in paths {
            if !batched(&path) {
                let one = output(root, &["cat-file", "blob", &format!("{rev}:{path}")]);
                out.push(one.ok().filter(|o| o.status.success()).map(|o| o.stdout));
                continue;
            }
            // Short output (git stopped early) leaves the rest unknown, not a crash.
            let Some(end) = bytes.get(at..).and_then(|rest| rest.iter().position(|b| *b == b'\n')) else {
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
        let spec = literal(path);
        match version {
            Version::Commit(rev) => {
                let mut args = vec!["show", "--format="];
                args.extend(common);
                args.extend([rev, "--", &spec]);
                run(root, &args)
            }
            Version::WorkingTree => {
                let tracked = has_head(root) && run(root, &["cat-file", "-e", &format!("HEAD:{path}")]).is_ok();
                if tracked {
                    let mut args = vec!["diff"];
                    args.extend(common);
                    args.extend(["HEAD", "--", &spec]);
                    run(root, &args)
                } else {
                    // A new file: the whole file as added. Exit code 1 means "differs".
                    let out = output(
                        root,
                        &[
                            "diff",
                            "--no-color",
                            "--no-ext-diff",
                            "--no-index",
                            "--",
                            "/dev/null",
                            path,
                        ],
                    )?;
                    Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_string())
                }
            }
        }
    }

    fn commit(&self, root: &Path, within: &Path, message: &str) -> GitResult<()> {
        // `add` would call them settled, conflict markers and all.
        let conflicted = conflicted(root);
        if !conflicted.is_empty() {
            return Err(GitError(format!(
                "Not committed: {} still has conflicts. Settle or discard them first.",
                conflicted.join(", ")
            )));
        }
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
        let remote =
            main_remote(root).ok_or_else(|| GitError("There's no remote to push to. Add one with Connect…".into()))?;
        if upstream(root).is_some() {
            // The branch's own remote, not `remote.pushDefault`.
            let remote = run(root, &["config", "--get", &format!("branch.{branch}.remote")]).unwrap_or(remote);
            let url = Self::remote_url(root, &remote);
            self.run_remote(root, url.as_deref(), &["push", "--quiet", "--", &remote])?;
        } else {
            let url = Self::remote_url(root, &remote);
            self.run_remote(
                root,
                url.as_deref(),
                &[
                    "push",
                    "--quiet",
                    "--set-upstream",
                    "--",
                    &remote,
                    &format!("refs/heads/{branch}"),
                ],
            )?;
        }
        Ok(())
    }

    fn pull(&self, root: &Path) -> GitResult<PullOutcome> {
        let remote = main_remote(root).ok_or_else(|| GitError("There's no remote to pull from.".into()))?;
        let branch = current_branch(root)
            .ok_or_else(|| GitError("You're not on a branch. Switch to one before pulling.".into()))?;
        let url = Self::remote_url(root, &remote);
        self.run_remote(root, url.as_deref(), &["fetch", "--quiet", "--prune", "--", &remote])?;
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
            // Plain markers, whatever the user's diff3 / zdiff3 setting.
            run(
                root,
                &[
                    "-c",
                    "merge.conflictStyle=merge",
                    "merge",
                    // Whatever `merge.ff` says: `only` could never join two sides.
                    "--ff",
                    "--no-edit",
                    "--quiet",
                    "@{upstream}",
                ],
            )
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
            let conflicted = conflicted(root);
            if !conflicted.is_empty() {
                // The merge stays open: the conflicts are resolved in Funnel (26–28).
                return Ok(PullOutcome::Conflicts(conflicted));
            }
            return Err(e);
        }
        Ok(PullOutcome::Merged(match before {
            // The teammates' commits, not the merge commit that joins them.
            Some(b) => run(root, &["rev-list", "--count", "--no-merges", &format!("{b}..HEAD")])
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(0),
            None => run(root, &["rev-list", "--count", "HEAD"])
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(0),
        }))
    }

    fn fetch(&self, root: &Path) -> GitResult<()> {
        match main_remote(root) {
            Some(remote) => {
                let url = Self::remote_url(root, &remote);
                self.run_remote(root, url.as_deref(), &["fetch", "--quiet", "--prune", "--", &remote])
                    .map(drop)
            }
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
        let format = "--format=%(refname:lstrip=2)%1f%(upstream:short)%1f%(upstream:track)%1f%(committerdate:unix)%1f%(authorname)%1f%(HEAD)";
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
                unpushed(root, &format!("refs/heads/{name}")).len()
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

    fn create_branch(&self, root: &Path, name: &str, start: Option<&str>) -> GitResult<()> {
        match start {
            // Not tracking the start: the new branch is published under its own name.
            Some(start) => run(root, &["checkout", "--quiet", "--no-track", "-b", name, start]).map(drop),
            None => run(root, &["checkout", "--quiet", "-b", name]).map(drop),
        }
    }

    fn identity(&self, root: &Path) -> Option<(String, String)> {
        let name = run(root, &["config", "user.name"]).ok().filter(|s| !s.is_empty())?;
        let email = run(root, &["config", "user.email"]).ok().filter(|s| !s.is_empty())?;
        Some((name, email))
    }

    fn set_identity(&self, root: &Path, name: &str, email: &str) -> GitResult<()> {
        run(root, &["config", "--", "user.name", name])?;
        run(root, &["config", "--", "user.email", email])?;
        Ok(())
    }

    fn discard(&self, root: &Path, path: &str) -> GitResult<()> {
        let in_head = has_head(root) && run(root, &["cat-file", "-e", &format!("HEAD:{path}")]).is_ok();
        if in_head {
            // As committed, like Funnel writes it: with core.autocrlf=true
            // (Git for Windows) a CRLF copy would read as changed on the next save.
            run(
                root,
                &["-c", "core.autocrlf=false", "checkout", "HEAD", "--", &literal(path)],
            )?;
        } else {
            run(
                root,
                &["rm", "--cached", "--quiet", "--ignore-unmatch", "--", &literal(path)],
            )?;
            match std::fs::remove_file(root.join(path)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    return Err(GitError(format!("Can't remove {path}: {e}")));
                }
                _ => {}
            }
        }
        Ok(())
    }
    fn discard_all(&self, root: &Path, within: &Path) -> GitResult<()> {
        let prefix = prefix(within)?;
        let spec = pathspec(&prefix);
        if has_head(root) {
            // What's staged too: a new file would stay, known to Git.
            run(root, &["reset", "--quiet", "HEAD", "--", spec])?;
            // As committed, like Funnel writes it (see `discard`).
            run(root, &["-c", "core.autocrlf=false", "checkout", "HEAD", "--", spec])?;
        } else {
            run(
                root,
                &["rm", "-r", "--cached", "--quiet", "--ignore-unmatch", "--", spec],
            )?;
        }
        // New files Git doesn't ignore.
        run(root, &["clean", "-fdq", "--", spec])?;
        Ok(())
    }

    fn stash(&self, root: &Path, within: &Path, message: &str) -> GitResult<()> {
        let prefix = prefix(within)?;
        run(
            root,
            &[
                "stash",
                "push",
                "--quiet",
                "--include-untracked",
                "--message",
                message,
                "--",
                pathspec(&prefix),
            ],
        )
        .map(drop)
    }

    fn unstash(&self, root: &Path, message: &str) -> GitResult<bool> {
        let Some(name) = stash_named(root, message) else {
            return Ok(false);
        };
        run(root, &["stash", "pop", "--quiet", &name]).map_err(|e| {
            GitError(format!(
                "Your changes set aside earlier couldn't come back on their own ({e}). They're kept in Git's stash."
            ))
        })?;
        Ok(true)
    }

    fn same_item(&self, root: &Path, path: &str) -> Vec<String> {
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
        let id = match name.rsplitn(3, '.').collect::<Vec<_>>()[..] {
            ["yaml", id, _] if id.len() == 8 && id.chars().all(|c| c.is_ascii_hexdigit()) => id,
            _ => return Vec::new(),
        };
        let end = format!(".{id}.yaml");
        std::fs::read_dir(root.join(folder))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| n != name && n.ends_with(&end) && !n.starts_with('.'))
            .map(|n| if folder.is_empty() { n } else { format!("{folder}/{n}") })
            .collect()
    }

    fn stashed(&self, root: &Path, message: &str) -> Vec<String> {
        let Some(name) = stash_named(root, message) else {
            return Vec::new();
        };
        // Files Git didn't know are in a third parent, if there were any.
        let (base, new) = (format!("{name}^1"), format!("{name}^3"));
        let changed = run(root, &["diff", "--name-only", "-z", "--no-renames", &base, &name]);
        let added = run(root, &["ls-tree", "-r", "--name-only", "-z", &new]);
        let both = [changed.unwrap_or_default(), added.unwrap_or_default()];
        both.iter()
            .flat_map(|text| text.split('\0'))
            .filter(|p| !p.is_empty())
            .map(str::to_string)
            .collect()
    }

    fn changed_between(&self, root: &Path, a: &str, b: &str, within: &Path) -> GitResult<Vec<String>> {
        let prefix = prefix(within)?;
        let text = run(root, &["diff", "--name-only", "-z", a, b, "--", pathspec(&prefix)])?;
        Ok(text.split('\0').filter(|s| !s.is_empty()).map(str::to_string).collect())
    }

    fn changed_since(&self, root: &Path, rev: &str, within: &Path) -> GitResult<Vec<ChangedFile>> {
        let prefix = prefix(within)?;
        let spec = pathspec(&prefix);
        let text = run(root, &["diff", "--name-status", "-z", "--no-renames", rev, "--", spec])?;
        let mut out = parse_name_status(&text, &prefix);
        let untracked = run(root, &["ls-files", "--others", "--exclude-standard", "-z", "--", spec])?;
        for path in untracked.split('\0').filter(|s| !s.is_empty()) {
            out.extend(changed(path.to_string(), &prefix, FileState::Added));
        }
        out.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(out)
    }

    fn restore(&self, root: &Path, rev: &str, paths: &[String]) -> GitResult<()> {
        let versions = self.read_files(root, Version::Commit(rev), paths)?;
        for (path, bytes) in paths.iter().zip(versions) {
            let full = root.join(path);
            let result = match bytes {
                Some(b) => full
                    .parent()
                    .map_or(Ok(()), std::fs::create_dir_all)
                    .and_then(|()| std::fs::write(&full, b)),
                None => match std::fs::remove_file(&full) {
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                    r => r,
                },
            };
            result.map_err(|e| GitError(format!("Can't write {path}: {e}")))?;
        }
        Ok(())
    }

    fn conflict(&self, root: &Path, path: &str) -> GitResult<MergeFile> {
        let paths = [path.to_string()];
        let ours = self.read_files(root, Version::Commit(":2"), &paths)?.pop().flatten();
        let mut theirs = self.read_files(root, Version::Commit(":3"), &paths)?.pop().flatten();
        if theirs.is_none()
            && !renamed_twice(root).is_empty()
            && self.read_files(root, Version::Commit(":1"), &paths)? == [None]
        {
            // Renamed by both: theirs is under their name, with the same text.
            theirs = ours.clone();
        }
        let is_text = |b: &Option<Vec<u8>>| b.as_ref().is_none_or(|b| std::str::from_utf8(b).is_ok());
        if !is_text(&ours) || !is_text(&theirs) {
            return Ok(MergeFile::of_binary(path, ours.is_none(), theirs.is_none()));
        }
        let text = |b: Option<Vec<u8>>| b.and_then(|b| String::from_utf8(b).ok());
        let working = text(std::fs::read(root.join(path)).ok());
        Ok(MergeFile::read(
            path,
            working.as_deref(),
            text(ours).as_deref(),
            text(theirs).as_deref(),
        ))
    }

    fn finish_merge(&self, root: &Path, files: &[(String, Merged)]) -> GitResult<()> {
        let renamed = renamed_twice(root);
        for (path, merged) in files {
            let full = root.join(path);
            match merged {
                Merged::Text(t) => {
                    std::fs::write(&full, t).map_err(|e| GitError(format!("Can't write {path}: {e}")))?
                }
                // Not deleted (a file another program holds, on Windows): `git add`
                // would keep it, and the merge would say otherwise.
                Merged::Deleted => match std::fs::remove_file(&full) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                        return Err(GitError(format!("Can't delete {path}: {e}")))
                    }
                    _ => {}
                },
                Merged::Ours => drop(run(root, &["checkout", "--quiet", "--ours", "--", &literal(path)])?),
                Merged::Theirs => drop(run(root, &["checkout", "--quiet", "--theirs", "--", &literal(path)])?),
            }
            run(root, &["add", "--all", "--", &literal(path)])?;
        }
        for path in renamed {
            run(
                root,
                &["rm", "--quiet", "--force", "--ignore-unmatch", "--", &literal(&path)],
            )?;
        }
        run(root, &["commit", "--no-edit", "--quiet"])?;
        Ok(())
    }

    fn abort_merge(&self, root: &Path) -> GitResult<()> {
        run(root, &["merge", "--abort"]).map(drop)
    }

    fn set_system_ssh(&self, on: bool) {
        self.no_ssh.store(!on, std::sync::atomic::Ordering::Relaxed);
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
        assert_eq!(e.kind(), funnel_application::ports::GitErrorKind::SignIn);
        // Git Credential Manager on Windows, with its prompts turned off.
        let e = explain(
            "fatal: Cannot prompt because user interactivity has been disabled.\n   at GitCredentialManager...",
            "",
        );
        assert_eq!(e.kind(), funnel_application::ports::GitErrorKind::SignIn);
        let e = explain(" ! [rejected]        main -> main (fetch first)", "");
        assert_eq!(e.0, "The remote has commits you don't have yet. Pull first, then push.");
        let e = explain("fatal: something odd\nhint: try this", "");
        assert_eq!(e.0, "something odd");
        // http.lowSpeedTime: a server that stopped answering.
        let e = explain(
            "fatal: unable to access 'https://git.company.id/team/shop.git/': Operation too slow. \
             Less than 1 bytes/sec transferred the last 60 seconds",
            "",
        );
        assert!(e.0.starts_with("The server sent nothing for 60 seconds"), "{}", e.0);
        // core.autocrlf=true warns about every file first (old and new wording).
        let e = explain(
            "warning: LF will be replaced by CRLF in collections/a.yaml.\n\
             The file will have its original line endings in your working directory\n\
             warning: in the working copy of 'b.yaml', LF will be replaced by CRLF the next time Git touches it\n\
             fatal: something odd",
            "",
        );
        assert_eq!(e.0, "something odd");
    }

    #[test]
    fn progress_is_left_out_of_errors() {
        let stderr =
            "Enumerating objects: 3, done.\nCounting objects:  33% (1/3)\rCounting objects: 100% (3/3), done.\n\
                      remote: Resolving deltas:  50% (1/2)        \rWriting objects: 100% (3/3)\n\
                      Total 3 (delta 0), reused 0 (delta 0)\nfatal: the remote end hung up unexpectedly\n";
        let left = String::from_utf8(without_progress(stderr.as_bytes())).unwrap();
        assert_eq!(left, "fatal: the remote end hung up unexpectedly");
    }

    #[test]
    fn only_commands_that_read_are_stopped_when_stuck() {
        assert!(only_reads(&["status", "--porcelain=v1"]));
        assert!(only_reads(&["log", "-1"]));
        // Stopped half-way these could leave a lock or half a change behind.
        for writes in [
            "commit", "checkout", "merge", "stash", "add", "reset", "config", "remote",
        ] {
            assert!(!only_reads(&[writes]), "{writes}");
        }
        assert!(!only_reads(&[]));
    }

    #[test]
    fn a_subject_with_a_separator_in_it_is_read_whole() {
        let c = parse_commit("abc\u{1f}ab\u{1f}Imam\u{1f}0\u{1f}left\u{1f}right\n", &HashSet::new()).unwrap();
        assert_eq!((c.subject.as_str(), c.author.as_str()), ("left\u{1f}right", "Imam"));
    }

    #[test]
    fn name_status_is_read_relative_to_the_workspace() {
        let files = parse_name_status("M\0ws/collections/a.yaml\0A\0other/x\0D\0ws/b\0", "ws/");
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].local, "collections/a.yaml");
        assert_eq!(files[1].state, FileState::Deleted);
    }
}
