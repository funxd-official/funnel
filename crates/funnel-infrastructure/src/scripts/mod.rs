//! Runs the Scripts tab's Go code: wraps it in a small program next to the
//! `pm` package, builds it with the computer's own Go, and keeps the binary
//! so the next send with the same script starts at once.

mod source;

use async_trait::async_trait;
use funnel_application::ports::{ScriptInput, ScriptOutput, ScriptRequest, ScriptRunner};
use funnel_domain::{ResponseStatus, ScriptRun, ScriptStage, ScriptTest};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

const PM: &str = include_str!("pm.go");
/// The first build also compiles the parts of Go's library it uses.
const BUILD_TIMEOUT: Duration = Duration::from_secs(180);
const RUN_TIMEOUT: Duration = Duration::from_secs(30);
/// Built scripts kept on disk, the last used ones.
const KEEP_BUILT: usize = 30;
const CONSOLE_LIMIT: u64 = 64 * 1024;
const RESULT_LIMIT: u64 = 64 * 1024 * 1024;

pub struct GoScriptRunner {
    /// Built scripts, one folder each.
    cache: PathBuf,
    /// Hashes of approved scripts. On this computer only, never in the
    /// workspace: what Git brings can't approve itself.
    trust_file: PathBuf,
    trusted: Mutex<BTreeSet<String>>,
    go: Mutex<Option<PathBuf>>,
    building: tokio::sync::Mutex<()>,
}

#[derive(Serialize)]
struct Pair<'a> {
    key: &'a str,
    value: &'a str,
}

#[derive(Serialize)]
struct WireRequest<'a> {
    method: &'a str,
    url: &'a str,
    headers: Vec<Pair<'a>>,
    body: &'a str,
}

#[derive(Serialize)]
struct WireResponse<'a> {
    code: i32,
    status: String,
    headers: Vec<Pair<'a>>,
    body: &'a str,
    time_ms: f64,
}

#[derive(Serialize)]
struct WireInput<'a> {
    name: &'a str,
    variables: BTreeMap<&'a str, &'a str>,
    request: WireRequest<'a>,
    response: Option<WireResponse<'a>>,
}

#[derive(Deserialize)]
struct Assignment {
    name: String,
    value: String,
}

#[derive(Deserialize)]
struct Header {
    key: String,
    value: String,
}

#[derive(Deserialize)]
struct ResultRequest {
    method: String,
    url: String,
    headers: Vec<Header>,
    body: String,
}

#[derive(Deserialize)]
struct WireOutput {
    error: String,
    environment: Vec<Assignment>,
    variables: Vec<Assignment>,
    request: ResultRequest,
    tests: Vec<ScriptTest>,
}

fn pairs(list: &[(String, String)]) -> Vec<Pair<'_>> {
    list.iter().map(|(key, value)| Pair { key, value }).collect()
}

fn hash(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The script's name in Go's messages.
fn file_name(stage: ScriptStage) -> &'static str {
    match stage {
        ScriptStage::PreRequest => "pre-request.go",
        ScriptStage::PostResponse => "post-response.go",
    }
}

impl GoScriptRunner {
    pub fn new(data_dir: &Path) -> Self {
        let trust_file = data_dir.join("trusted-scripts.json");
        let trusted = std::fs::read(&trust_file)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        Self {
            cache: data_dir.join("scripts"),
            trust_file,
            trusted: Mutex::new(trusted),
            go: Mutex::new(None),
            building: tokio::sync::Mutex::new(()),
        }
    }

    /// Where `go` is. A missing one is looked for again each time, so
    /// installing Go doesn't need a restart.
    fn go(&self) -> Option<PathBuf> {
        let mut known = self.go.lock().expect("go path");
        if known.is_none() {
            *known = find_go();
        }
        known.clone()
    }

    /// The built program for a script.
    async fn build(&self, input: &ScriptInput) -> Result<PathBuf, String> {
        let file = file_name(input.stage);
        let main = source::wrap(&input.code, file);
        let dir = self.cache.join(&hash(&format!("{main}\0{PM}"))[..32]);
        let exe = dir.join(format!("script{}", std::env::consts::EXE_SUFFIX));
        let _one_at_a_time = self.building.lock().await;
        let io = |e: std::io::Error| format!("Couldn't prepare the script: {e}");
        if exe.is_file() {
            let _ = std::fs::write(dir.join("used"), "");
            return Ok(exe);
        }
        let go = self
            .go()
            .ok_or("Go isn't installed on this computer. Install it from https://go.dev/dl and send again.")?;
        std::fs::create_dir_all(dir.join("pm")).map_err(io)?;
        std::fs::write(dir.join("go.mod"), "module funnelscript\n\ngo 1.21\n").map_err(io)?;
        std::fs::write(dir.join("pm").join("pm.go"), PM).map_err(io)?;
        std::fs::write(dir.join("main.go"), main).map_err(io)?;
        // Under another name first: a build that is cut off isn't used later.
        let partial = dir.join(format!("partial{}", std::env::consts::EXE_SUFFIX));
        let mut cmd = quiet(&go);
        cmd.args(["build", "-ldflags=-s -w", "-o"])
            .arg(&partial)
            .arg(".")
            .current_dir(&dir)
            .env("GO111MODULE", "on")
            .env("GOWORK", "off")
            .env("GOFLAGS", "")
            .env("GOTOOLCHAIN", "local")
            .env("CGO_ENABLED", "0")
            .env_remove("GOOS")
            .env_remove("GOARCH")
            .stdin(Stdio::null());
        let built = tokio::time::timeout(BUILD_TIMEOUT, cmd.output())
            .await
            .map_err(|_| format!("Building the script took over {} s.", BUILD_TIMEOUT.as_secs()))?
            .map_err(|e| format!("Couldn't start Go: {e}"))?;
        if !built.status.success() {
            return Err(source::build_error(&String::from_utf8_lossy(&built.stderr), file));
        }
        std::fs::rename(&partial, &exe).map_err(io)?;
        let _ = std::fs::write(dir.join("used"), "");
        prune(&self.cache);
        Ok(exe)
    }

    async fn execute(&self, input: &ScriptInput) -> Result<ScriptOutput, (String, String)> {
        let exe = self.build(input).await.map_err(|e| (e, String::new()))?;
        let wire = WireInput {
            name: &input.request_name,
            variables: input.variables.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect(),
            request: WireRequest {
                method: &input.request.method,
                url: &input.request.url,
                headers: pairs(&input.request.headers),
                body: &input.request.body,
            },
            response: input.response.as_ref().map(|r| WireResponse {
                code: match &r.status {
                    ResponseStatus::Http { code, .. } => i32::from(*code),
                    ResponseStatus::Grpc { code, .. } => *code,
                },
                status: r.status.label(),
                headers: pairs(&r.headers).into_iter().chain(pairs(&r.trailers)).collect(),
                body: &r.body,
                time_ms: r.timing.total_ms,
            }),
        };
        let plain = |e: String| (e, String::new());
        // Values go through stdin, so secrets are never in a file or in the
        // process list.
        let stdin = serde_json::to_vec(&wire).map_err(|e| plain(e.to_string()))?;
        let mut child = quiet(&exe)
            .current_dir(exe.parent().unwrap_or(Path::new(".")))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| plain(format!("Couldn't start the script: {e}")))?;
        let mut to = child.stdin.take().expect("piped");
        let (out, err) = (child.stdout.take().expect("piped"), child.stderr.take().expect("piped"));
        let (mut result, mut console) = (Vec::new(), Vec::new());
        let finished = tokio::time::timeout(RUN_TIMEOUT, async {
            let feed = async {
                // A script that ends early closes its side; its exit says more.
                let _ = to.write_all(&stdin).await;
                drop(to);
            };
            tokio::join!(
                feed,
                read_up_to(out, RESULT_LIMIT, &mut result),
                read_up_to(err, CONSOLE_LIMIT, &mut console)
            );
            child.wait().await
        })
        .await;
        let mut text = String::from_utf8_lossy(&console).into_owned();
        if console.len() as u64 == CONSOLE_LIMIT {
            text.push_str("\n… the rest isn't shown");
        }
        let status = match finished {
            Err(_) => {
                return Err((
                    format!("The script was stopped after {} s.", RUN_TIMEOUT.as_secs()),
                    text,
                ))
            }
            Ok(Err(e)) => return Err((e.to_string(), text)),
            Ok(Ok(status)) => status,
        };
        let Ok(out) = serde_json::from_slice::<WireOutput>(&result) else {
            return Err((format!("The script ended before it finished ({status})."), text));
        };
        let list = |a: Vec<Assignment>| a.into_iter().map(|a| (a.name, a.value)).collect();
        Ok(ScriptOutput {
            run: ScriptRun {
                error: Some(out.error).filter(|e| !e.is_empty()),
                console: text,
                tests: out.tests,
                duration_ms: 0.0,
            },
            environment: list(out.environment),
            variables: list(out.variables),
            request: ScriptRequest {
                method: out.request.method,
                url: out.request.url,
                headers: out.request.headers.into_iter().map(|h| (h.key, h.value)).collect(),
                body: out.request.body,
            },
        })
    }
}

#[async_trait]
impl ScriptRunner for GoScriptRunner {
    async fn run(&self, input: ScriptInput) -> ScriptOutput {
        match self.execute(&input).await {
            Ok(out) => out,
            Err((error, console)) => ScriptOutput {
                run: ScriptRun {
                    error: Some(error),
                    console,
                    ..Default::default()
                },
                request: input.request,
                ..Default::default()
            },
        }
    }

    fn is_trusted(&self, code: &str) -> bool {
        self.trusted.lock().expect("trusted scripts").contains(&hash(code))
    }

    fn trust(&self, code: &str) {
        let mut trusted = self.trusted.lock().expect("trusted scripts");
        if !trusted.insert(hash(code)) {
            return;
        }
        // Not written: it is asked again after a restart, nothing worse.
        if let Ok(json) = serde_json::to_vec_pretty(&*trusted) {
            if let Some(dir) = self.trust_file.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(&self.trust_file, json);
        }
    }

    fn toolchain(&self) -> Option<String> {
        let mut cmd = std::process::Command::new(self.go()?);
        cmd.args(["env", "GOVERSION"]).env("GOTOOLCHAIN", "local");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let out = cmd.output().ok()?;
        let version = String::from_utf8_lossy(&out.stdout).trim().to_string();
        (out.status.success() && !version.is_empty()).then_some(version)
    }
}

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// A command that dies with the send it belongs to and opens no console.
fn quiet(program: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

/// Keep the first `limit` bytes and throw the rest away, so a script that
/// prints without end neither fills the memory nor blocks.
async fn read_up_to(mut from: impl AsyncRead + Unpin, limit: u64, into: &mut Vec<u8>) {
    let _ = (&mut from).take(limit).read_to_end(into).await;
    let _ = tokio::io::copy(&mut from, &mut tokio::io::sink()).await;
}

/// `go` from PATH, or where installers put it: an app started from the
/// desktop often has a shorter PATH than a terminal.
fn find_go() -> Option<PathBuf> {
    let name = format!("go{}", std::env::consts::EXE_SUFFIX);
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
    if let Some(root) = std::env::var_os("GOROOT") {
        dirs.push(PathBuf::from(root).join("bin"));
    }
    dirs.extend(
        [
            "/usr/local/go/bin",
            "/opt/homebrew/bin",
            "/usr/local/bin",
            "/usr/lib/go/bin",
            "/snap/bin",
            r"C:\Program Files\Go\bin",
        ]
        .map(PathBuf::from),
    );
    if let Some(base) = directories::BaseDirs::new() {
        dirs.push(base.home_dir().join("go").join("bin"));
        dirs.push(base.home_dir().join(".local").join("go").join("bin"));
    }
    dirs.into_iter()
        .filter(|d| d.is_absolute())
        .map(|d| d.join(&name))
        .find(|p| p.is_file())
}

/// Keep the scripts used last.
fn prune(cache: &Path) {
    let Ok(entries) = std::fs::read_dir(cache) else { return };
    let mut dirs: Vec<_> = entries
        .flatten()
        .map(|e| {
            let used = std::fs::metadata(e.path().join("used")).and_then(|m| m.modified()).ok();
            (used, e.path())
        })
        .collect();
    dirs.sort();
    let extra = dirs.len().saturating_sub(KEEP_BUILT);
    for (_, dir) in dirs.into_iter().take(extra) {
        let _ = std::fs::remove_dir_all(dir);
    }
}
