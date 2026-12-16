//! Updates over HTTPS: a signed `latest.json`, a resumable download (HTTP
//! Range), a sha256 check, unpacking next to the app's data, and a small
//! helper script that swaps the app once Funnel has quit and opens it again.
//!
//! Where updates come from is set at build time (`FUNNEL_UPDATE_URL`,
//! `FUNNEL_UPDATE_PUBKEY`); the same variables at run time override it
//! (tests, a self-hosted mirror).

use async_trait::async_trait;
use base64::Engine as _;
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use funnel_application::ports::{StagedUpdate, UpdateCheckError, UpdateDownloadError, Updates};
use funnel_domain::update::{signed_payload, Channel, Checked, Latest, Manifest};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// The public update endpoint (a folder holding `latest.json`).
const DEFAULT_URL: &str = "https://funnel.app/updates/";

/// Base64 ed25519 public key that release manifests are signed with
/// (`funnel-release keygen`). Empty: this build can't verify updates, so it
/// doesn't install any.
const DEFAULT_PUBLIC_KEY: &str = "";

pub struct HttpUpdates {
    base: String,
    key: Option<VerifyingKey>,
    /// `<data>/updates`: partial downloads, the archive, the unpacked app.
    dir: PathBuf,
    client: reqwest::Client,
    /// One download at a time: Resume right after Pause waits for the
    /// stopped one to let go of the partial file.
    downloading: tokio::sync::Mutex<()>,
}

impl HttpUpdates {
    pub fn new(data_dir: &Path) -> Self {
        let base = std::env::var("FUNNEL_UPDATE_URL")
            .ok()
            .or(option_env!("FUNNEL_UPDATE_URL").map(str::to_string))
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_URL.to_string());
        let key = std::env::var("FUNNEL_UPDATE_PUBKEY")
            .ok()
            .or(option_env!("FUNNEL_UPDATE_PUBKEY").map(str::to_string))
            .unwrap_or_else(|| DEFAULT_PUBLIC_KEY.to_string());
        Self {
            base: if base.ends_with('/') { base } else { format!("{base}/") },
            key: parse_public_key(&key),
            dir: data_dir.join("updates"),
            client: crate::tls::http_client(|| {
                reqwest::Client::builder()
                    .connect_timeout(Duration::from_secs(15))
                    // A stalled download stops instead of hanging (Try again resumes).
                    .read_timeout(Duration::from_secs(30))
                    .user_agent(concat!("Funnel/", env!("CARGO_PKG_VERSION")))
            }),
            downloading: tokio::sync::Mutex::new(()),
        }
    }

    fn part_path(&self, version: &str) -> PathBuf {
        self.dir.join(format!("funnel-{}.part", safe(version)))
    }

    fn stage_dir(&self, version: &str) -> PathBuf {
        self.dir.join(format!("staged-{}", safe(version)))
    }

    fn staged_file(&self) -> PathBuf {
        self.dir.join("staged.json")
    }

    /// Only what Funnel unpacked into its updates folder is ever installed:
    /// `staged.json` is a file anything can write, and the installer moves
    /// what it names. Real paths, so `..` and links don't pass.
    fn unpacked_here(&self, payload: &Path) -> bool {
        match (payload.canonicalize(), self.dir.canonicalize()) {
            (Ok(payload), Ok(dir)) => payload.starts_with(dir),
            _ => false,
        }
    }

    /// The manifest, when it is signed and written for `channel`.
    fn verify(&self, raw: &str, channel: Channel) -> Result<Manifest, UpdateCheckError> {
        let key = self.key.as_ref().ok_or(UpdateCheckError::BadSignature)?;
        let (payload, signature) = signed_payload(raw).map_err(UpdateCheckError::Other)?;
        let sig = base64::engine::general_purpose::STANDARD
            .decode(signature.trim())
            .ok()
            .and_then(|b| Signature::from_slice(&b).ok())
            .ok_or(UpdateCheckError::BadSignature)?;
        key.verify(payload.as_bytes(), &sig)
            .map_err(|_| UpdateCheckError::BadSignature)?;
        let manifest: Manifest = serde_json::from_str(raw)
            .map_err(|e| UpdateCheckError::Other(format!("The update file can't be read: {e}")))?;
        // Signed, but for the other channel: a beta put under the stable name.
        if manifest.channel != channel {
            return Err(UpdateCheckError::Other(format!(
                "The update file is for the {} channel.",
                manifest.channel.label()
            )));
        }
        Ok(manifest)
    }

    /// One channel's manifest, its signature checked.
    async fn fetch(&self, channel: Channel) -> Result<Manifest, UpdateCheckError> {
        let url = format!("{}{}", self.base, channel.manifest_file());
        let resp = self
            .client
            .get(&url)
            .timeout(Duration::from_secs(20))
            .send()
            .await
            .map_err(|e| {
                if e.is_connect() || e.is_timeout() || e.is_request() {
                    UpdateCheckError::Offline
                } else {
                    UpdateCheckError::Other(e.to_string())
                }
            })?;
        if !resp.status().is_success() {
            return Err(UpdateCheckError::Other(format!(
                "The update server answered {}.",
                resp.status().as_u16()
            )));
        }
        let raw = resp.text().await.map_err(|_| UpdateCheckError::Offline)?;
        self.verify(&raw, channel)
    }

    /// Unpack the archive and find the app inside it.
    fn unpack(&self, version: &str, archive: &Path) -> Result<PathBuf, String> {
        let dest = self.stage_dir(version);
        let _ = std::fs::remove_dir_all(&dest);
        std::fs::create_dir_all(&dest).map_err(|e| e.to_string())?;
        let ok = if cfg!(target_os = "macos") {
            // ditto keeps the app's signature, symlinks and permissions.
            std::process::Command::new("ditto")
                .arg("-x")
                .arg("-k")
                .arg(archive)
                .arg(&dest)
                .status()
        } else if cfg!(windows) {
            let mut c = std::process::Command::new("powershell");
            // No console window flashing up behind the app.
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                c.creation_flags(CREATE_NO_WINDOW);
            }
            c.args(["-NoProfile", "-NonInteractive", "-Command"])
                .arg(format!(
                    "Expand-Archive -LiteralPath '{}' -DestinationPath '{}' -Force",
                    archive.display().to_string().replace('\'', "''"),
                    dest.display().to_string().replace('\'', "''")
                ))
                .status()
        } else {
            std::process::Command::new("unzip")
                .arg("-q")
                .arg("-o")
                .arg(archive)
                .arg("-d")
                .arg(&dest)
                .status()
        };
        match ok {
            Ok(s) if s.success() => {}
            Ok(_) | Err(_) => return Err("The update couldn't be unpacked.".into()),
        }
        find_payload(&dest).ok_or_else(|| "The update doesn't contain Funnel.".into())
    }
}

#[async_trait]
impl Updates for HttpUpdates {
    fn endpoint_host(&self) -> String {
        reqwest::Url::parse(&self.base)
            .ok()
            .and_then(|u| {
                u.host_str().map(|h| match u.port() {
                    Some(p) => format!("{h}:{p}"),
                    None => h.to_string(),
                })
            })
            .unwrap_or_else(|| self.base.clone())
    }

    async fn check(&self, channel: Channel) -> Result<Checked, UpdateCheckError> {
        // Both are read on either channel, so About can show what each has.
        let (stable, beta) = tokio::join!(self.fetch(Channel::Stable), self.fetch(Channel::Beta));
        let latest = Latest {
            stable: stable.as_ref().ok().map(|m| m.version.clone()),
            beta: beta.as_ref().ok().map(|m| m.version.clone()),
        };
        let offer = match (channel, stable, beta) {
            (Channel::Stable, stable, _) => stable?,
            // Beta gets a stable release newer than the last beta too. Either
            // one alone is enough when the other fails.
            (Channel::Beta, Ok(stable), Ok(beta)) => funnel_domain::update::newest(stable, beta),
            (Channel::Beta, Ok(one), Err(_)) | (Channel::Beta, Err(_), Ok(one)) => one,
            (Channel::Beta, Err(_), Err(e)) => return Err(e),
        };
        Ok(Checked { offer, latest })
    }

    fn downloaded(&self, manifest: &Manifest) -> u64 {
        std::fs::metadata(self.part_path(&manifest.version)).map_or(0, |m| m.len())
    }

    async fn download(
        &self,
        manifest: &Manifest,
        progress: Arc<dyn Fn(u64, u64) + Send + Sync>,
        stop: Arc<AtomicBool>,
    ) -> Result<StagedUpdate, UpdateDownloadError> {
        let _one_at_a_time = self.downloading.lock().await;
        if stop.load(Ordering::Relaxed) {
            return Err(UpdateDownloadError::Stopped {
                done: self.downloaded(manifest),
            });
        }
        let asset = manifest.asset().ok_or(UpdateDownloadError::Damaged)?.clone();
        std::fs::create_dir_all(&self.dir).map_err(|_| UpdateDownloadError::Network { done: 0 })?;
        let part = self.part_path(&manifest.version);
        let mut done = self.downloaded(manifest);
        if done > asset.size {
            let _ = std::fs::remove_file(&part);
            done = 0;
        }
        progress(done, asset.size);
        if done < asset.size {
            let mut req = self.client.get(&asset.url);
            if done > 0 {
                req = req.header(reqwest::header::RANGE, format!("bytes={done}-"));
            }
            let mut resp = req.send().await.map_err(|_| UpdateDownloadError::Network { done })?;
            let status = resp.status();
            if status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE {
                // What's on disk is already everything (or wrong): the check below says which.
            } else if !status.is_success() {
                return Err(UpdateDownloadError::Network { done });
            } else {
                // 200 instead of 206: the server ignored Range, start over.
                let resumed = status == reqwest::StatusCode::PARTIAL_CONTENT;
                if !resumed {
                    done = 0;
                }
                let mut file = std::fs::OpenOptions::new()
                    .create(true)
                    .write(true)
                    .append(resumed)
                    .truncate(!resumed)
                    .open(&part)
                    .map_err(|_| UpdateDownloadError::Network { done })?;
                loop {
                    if stop.load(Ordering::Relaxed) {
                        let _ = file.flush();
                        return Err(UpdateDownloadError::Stopped { done });
                    }
                    match resp.chunk().await {
                        Ok(Some(bytes)) => {
                            if file.write_all(&bytes).is_err() {
                                return Err(UpdateDownloadError::Network { done });
                            }
                            done += bytes.len() as u64;
                            if done > asset.size {
                                break; // more than promised: damaged, checked below
                            }
                            progress(done, asset.size);
                        }
                        Ok(None) => break,
                        Err(_) => {
                            let _ = file.flush();
                            return Err(UpdateDownloadError::Network { done });
                        }
                    }
                }
                let _ = file.flush();
                if done < asset.size {
                    return Err(UpdateDownloadError::Network { done });
                }
            }
        }
        // Size and checksum, then unpack. A mismatch removes the file.
        let damaged = || {
            let _ = std::fs::remove_file(&part);
            UpdateDownloadError::Damaged
        };
        if std::fs::metadata(&part).map_or(0, |m| m.len()) != asset.size {
            return Err(damaged());
        }
        if !sha256_file(&part).is_some_and(|h| h.eq_ignore_ascii_case(asset.sha256.trim())) {
            return Err(damaged());
        }
        let archive = self.dir.join(format!("funnel-{}.zip", safe(&manifest.version)));
        std::fs::rename(&part, &archive).map_err(|_| damaged())?;
        let payload = match self.unpack(&manifest.version, &archive) {
            Ok(p) => p,
            Err(_) => {
                let _ = std::fs::remove_file(&archive);
                return Err(UpdateDownloadError::Damaged);
            }
        };
        let _ = std::fs::remove_file(&archive);
        let staged = StagedUpdate {
            version: manifest.version.clone(),
            payload,
            notes: manifest.notes.clone(),
        };
        let json = serde_json::to_string_pretty(&staged).unwrap_or_default();
        std::fs::write(self.staged_file(), json).map_err(|_| UpdateDownloadError::Damaged)?;
        progress(asset.size, asset.size);
        Ok(staged)
    }

    fn staged(&self) -> Option<StagedUpdate> {
        let text = std::fs::read_to_string(self.staged_file()).ok()?;
        let staged: StagedUpdate = serde_json::from_str(&text).ok()?;
        self.unpacked_here(&staged.payload).then_some(staged)
    }

    fn discard(&self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }

    fn install_blocked(&self) -> Option<String> {
        blocked_at(&install_target()?)
    }

    fn install_on_exit(&self, staged: &StagedUpdate) -> Result<(), String> {
        let target = install_target().ok_or("Funnel can't find where it is installed.")?;
        let relaunch = std::env::var_os("FUNNEL_UPDATE_NO_RELAUNCH").is_none();
        std::fs::create_dir_all(&self.dir).map_err(|e| e.to_string())?;
        if !self.unpacked_here(&staged.payload) {
            return Err("The downloaded update is damaged. Check for updates again.".into());
        }
        spawn_installer(&self.dir, std::process::id(), &staged.payload, &target, relaunch)
    }
}

/// Where the running app lives: the `.app` bundle on macOS, otherwise the
/// executable. `FUNNEL_UPDATE_TARGET` overrides it (tests). An unmoved
/// download that macOS runs from a read-only copy is updated where it really
/// is: the new app carries no quarantine, so it opens from there as it is.
pub fn install_target() -> Option<PathBuf> {
    if let Some(t) = std::env::var_os("FUNNEL_UPDATE_TARGET") {
        return Some(PathBuf::from(t));
    }
    let exe = std::env::current_exe().ok()?;
    let bundle = exe.parent()?.parent()?.parent()?;
    if cfg!(target_os = "macos") && bundle.extension().is_some_and(|e| e == "app") {
        return Some(translocated_from(bundle).unwrap_or_else(|| bundle.to_path_buf()));
    }
    Some(exe)
}

/// The app a read-only App Translocation copy was made from: the copy is a
/// mount whose source is the original bundle.
#[cfg(target_os = "macos")]
fn translocated_from(bundle: &Path) -> Option<PathBuf> {
    use std::ffi::{CStr, CString, OsStr};
    use std::os::unix::ffi::OsStrExt;

    if !bundle.components().any(|c| c.as_os_str() == "AppTranslocation") {
        return None;
    }
    let path = CString::new(bundle.as_os_str().as_bytes()).ok()?;
    // SAFETY: `path` is a valid C string and `fs` a zeroed struct statfs fills in.
    let mut fs: libc::statfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statfs(path.as_ptr(), &mut fs) } != 0 {
        return None;
    }
    // SAFETY: statfs ends f_mntfromname with a NUL.
    let from = unsafe { CStr::from_ptr(fs.f_mntfromname.as_ptr()) };
    let from = PathBuf::from(OsStr::from_bytes(from.to_bytes()));
    (from.extension().is_some_and(|e| e == "app") && from.is_dir()).then_some(from)
}

#[cfg(not(target_os = "macos"))]
fn translocated_from(_: &Path) -> Option<PathBuf> {
    None
}

/// Places the swap would fail in, or vanish from, after the restart: a
/// read-only copy macOS made of an app whose original can't be found, a disk
/// image and Program Files can't be written, and Windows opens a program
/// inside a zip from a temporary folder named after it.
fn blocked_at(target: &Path) -> Option<String> {
    let temporary = target.components().any(|c| {
        let name = c.as_os_str().to_string_lossy().to_ascii_lowercase();
        name == "apptranslocation" || name.ends_with(".zip")
    });
    let writable = || {
        let probe = target
            .parent()
            .map(|p| p.join(format!(".funnel-update-check-{}", std::process::id())));
        probe.is_some_and(|p| std::fs::write(&p, b"").is_ok() && std::fs::remove_file(&p).is_ok())
    };
    (temporary || !writable()).then(|| {
        if cfg!(target_os = "macos") {
            "Funnel can't replace itself where it's running. Move it to Applications and open it from there.".into()
        } else {
            "Funnel can't replace itself where it's running. Extract it to a folder you can write to, like Documents, and open it from there."
                .into()
        }
    })
}

/// The app inside an unpacked archive: `Funnel.app` (macOS) or the
/// `funnel` / `funnel.exe` executable, at most two folders deep.
fn find_payload(dir: &Path) -> Option<PathBuf> {
    let wanted = |p: &Path| {
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        if cfg!(target_os = "macos") {
            name.ends_with(".app") && p.is_dir()
        } else if cfg!(windows) {
            name.eq_ignore_ascii_case("funnel.exe") && p.is_file()
        } else {
            name == "funnel" && p.is_file()
        }
    };
    let mut level = vec![dir.to_path_buf()];
    for _ in 0..3 {
        let mut next = Vec::new();
        for d in &level {
            let Ok(entries) = std::fs::read_dir(d) else { continue };
            let mut entries: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
            entries.sort();
            if let Some(p) = entries.iter().find(|p| wanted(p)) {
                return Some(p.clone());
            }
            next.extend(entries.into_iter().filter(|p| p.is_dir()));
        }
        level = next;
    }
    None
}

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Write and start the script that waits for `pid` to exit, swaps
/// `payload` into `target` (putting the old one back if that fails), and
/// opens Funnel again.
fn spawn_installer(dir: &Path, pid: u32, payload: &Path, target: &Path, relaunch: bool) -> Result<(), String> {
    if cfg!(windows) {
        let script = dir.join("install-update.cmd");
        let q = |p: &Path| p.display().to_string().replace('%', "%%");
        // UTF-8 from the second line on: a Windows code page would garble a
        // name like C:\Users\Müller, and the swap would fail unnoticed.
        // System32 by full path: Git's `find` and `timeout` can come first in
        // the PATH, and they are different programs. `timeout` also refuses
        // to run without a console, so `ping` is the one-second wait.
        let text = format!(
            "@echo off\r\n\
             \"%SystemRoot%\\System32\\chcp.com\" 65001 >nul\r\n\
             :wait\r\n\
             \"%SystemRoot%\\System32\\tasklist.exe\" /FI \"PID eq {pid}\" /NH 2>nul | \
             \"%SystemRoot%\\System32\\find.exe\" \"{pid}\" >nul && \
             (\"%SystemRoot%\\System32\\ping.exe\" -n 2 127.0.0.1 >nul & goto wait)\r\n\
             if exist \"{t}.old\" del /f /q \"{t}.old\"\r\n\
             move /y \"{t}\" \"{t}.old\" >nul || goto end\r\n\
             move /y \"{p}\" \"{t}\" >nul || move /y \"{t}.old\" \"{t}\" >nul\r\n\
             del /f /q \"{t}.old\" >nul 2>nul\r\n\
             :end\r\n\
             {launch}\r\n",
            t = q(target),
            p = q(payload),
            launch = if relaunch {
                format!("start \"\" \"{}\"", q(target))
            } else {
                String::new()
            },
        );
        std::fs::write(&script, text).map_err(|e| e.to_string())?;
        let mut cmd = std::process::Command::new("cmd");
        cmd.stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        // One hidden console for the script and all it runs (DETACHED_PROCESS
        // would give each of them a window of its own), and the name always
        // quoted: `&` in a user folder would otherwise end the command.
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(CREATE_NO_WINDOW)
                .raw_arg(format!("/C \"\"{}\"\"", script.display()));
        }
        cmd.spawn().map(|_| ()).map_err(|e| e.to_string())
    } else {
        let script = dir.join("install-update.sh");
        let q = |p: &Path| format!("'{}'", p.display().to_string().replace('\'', r"'\''"));
        let launch = match (
            relaunch,
            cfg!(target_os = "macos") && target.extension().is_some_and(|e| e == "app"),
        ) {
            (false, _) => String::new(),
            (true, true) => format!("open {}", q(target)),
            (true, false) => format!("nohup {} >/dev/null 2>&1 &", q(target)),
        };
        let text = format!(
            "#!/bin/sh\n\
             while kill -0 {pid} 2>/dev/null; do sleep 0.2; done\n\
             OLD={old}\n\
             rm -rf \"$OLD\"\n\
             if mv {t} \"$OLD\"; then\n\
             \x20 if mv {p} {t}; then rm -rf \"$OLD\"; else mv \"$OLD\" {t}; fi\n\
             fi\n\
             {launch}\n",
            old = q(&target.with_extension("old-funnel")),
            t = q(target),
            p = q(payload),
        );
        std::fs::write(&script, text).map_err(|e| e.to_string())?;
        std::process::Command::new("/bin/sh")
            .arg(&script)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

fn sha256_file(path: &Path) -> Option<String> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Some(hex(&hasher.finalize()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A version as part of a file name (no slashes or dots tricks).
fn safe(version: &str) -> String {
    version
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+') {
                c
            } else {
                '_'
            }
        })
        .collect::<String>()
        .replace("..", "_")
}

fn parse_public_key(text: &str) -> Option<VerifyingKey> {
    let bytes = base64::engine::general_purpose::STANDARD.decode(text.trim()).ok()?;
    VerifyingKey::from_bytes(&bytes.try_into().ok()?).ok()
}

// ---- release tooling (funnel-release) -------------------------------------

/// A new signing key: `(secret, public)`, both base64.
pub fn generate_keypair() -> Result<(String, String), String> {
    let mut seed = [0u8; 32];
    getrandom::getrandom(&mut seed).map_err(|e| e.to_string())?;
    let key = SigningKey::from_bytes(&seed);
    let b64 = base64::engine::general_purpose::STANDARD;
    Ok((b64.encode(key.to_bytes()), b64.encode(key.verifying_key().to_bytes())))
}

/// Put the signature into a manifest's JSON (replacing any old one).
pub fn sign_manifest(raw: &str, secret: &str) -> Result<String, String> {
    let b64 = base64::engine::general_purpose::STANDARD;
    let bytes: [u8; 32] = b64
        .decode(secret.trim())
        .map_err(|_| "The secret key isn't base64.")?
        .try_into()
        .map_err(|_| "The secret key isn't 32 bytes.")?;
    let key = SigningKey::from_bytes(&bytes);
    let (payload, _) = signed_payload(raw)?;
    let signature = b64.encode(key.sign(payload.as_bytes()).to_bytes());
    let mut value: serde_json::Value = serde_json::from_str(raw).map_err(|e| e.to_string())?;
    value["signature"] = serde_json::Value::String(signature);
    serde_json::to_string_pretty(&value).map_err(|e| e.to_string())
}

/// `sha256` and size of an installer, for the manifest.
pub fn describe_file(path: &Path) -> Result<(String, u64), String> {
    let size = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    let sha = sha256_file(path).ok_or("The file can't be read.")?;
    Ok((sha, size))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_translocated_mount_points_elsewhere() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("Funnel.app");
        std::fs::create_dir_all(&app).unwrap();
        // A real folder: not a copy, nothing to look up.
        assert_eq!(translocated_from(&app), None);
        // Named like a copy but not mounted from an app: kept as it is.
        let fake = dir.path().join("AppTranslocation/x/d/Funnel.app");
        std::fs::create_dir_all(&fake).unwrap();
        assert_eq!(translocated_from(&fake), None);
    }

    #[test]
    fn a_read_only_copy_cant_be_updated_in_place() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(blocked_at(&dir.path().join("Funnel.app")), None);
        let copy = dir.path().join("AppTranslocation/6535FCCD/d/Funnel.app");
        assert!(blocked_at(&copy).is_some_and(|why| why.contains("open it from there")));
        let in_zip = dir.path().join("Temp1_Funnel-1.0.0-windows-x64.ZIP/Funnel/funnel.exe");
        assert!(blocked_at(&in_zip).is_some());
        assert!(blocked_at(&dir.path().join("gone/Funnel.app")).is_some());
        assert_eq!(
            std::fs::read_dir(dir.path()).unwrap().count(),
            0,
            "the probe is removed"
        );
    }

    /// The real script in a folder with everything Windows names can throw
    /// at it: it waits for the app to exit, then swaps the file.
    #[cfg(windows)]
    #[test]
    fn the_windows_install_script_survives_odd_folder_names() {
        let dir = std::env::temp_dir().join(format!("funnel-Müller & Söhne 100% 東京 {}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (target, payload) = (dir.join("Funnel.exe"), dir.join("new.exe"));
        std::fs::write(&target, "old").unwrap();
        std::fs::write(&payload, "new").unwrap();
        // Stands in for the running app for about two seconds.
        let mut app = std::process::Command::new("ping")
            .args(["-n", "3", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        spawn_installer(&dir, app.id(), &payload, &target, false).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(700));
        assert_eq!(
            std::fs::read_to_string(&target).unwrap(),
            "old",
            "swapped while the app ran"
        );
        app.wait().unwrap();
        let start = std::time::Instant::now();
        while std::fs::read_to_string(&target).ok().as_deref() != Some("new") {
            assert!(start.elapsed().as_secs() < 15, "the update was never swapped in");
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        assert!(!payload.exists());
        assert!(!dir.join("Funnel.exe.old").exists(), "the old copy stayed behind");
        let _ = std::fs::remove_dir_all(dir);
    }

    fn updates_with(dir: &Path, base: &str, public: &str) -> HttpUpdates {
        let mut u = HttpUpdates::new(dir);
        u.base = base.into();
        u.key = parse_public_key(public);
        u
    }

    #[test]
    fn a_staged_payload_outside_the_updates_folder_is_not_an_update() {
        let tmp = std::env::temp_dir().join(format!("funnel-updater-test-outside-{}", std::process::id()));
        let u = updates_with(&tmp, "https://x/", "");
        let (inside, outside) = (u.stage_dir("9.9.9").join("Funnel.app"), tmp.join("precious"));
        std::fs::create_dir_all(&inside).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        // (offered at launch, taken by the installer)
        let staged = |payload: PathBuf| {
            let staged = StagedUpdate {
                version: "9.9.9".into(),
                payload,
                notes: String::new(),
            };
            std::fs::write(u.staged_file(), serde_json::to_string(&staged).unwrap()).unwrap();
            (u.staged().is_some(), u.unpacked_here(&staged.payload))
        };
        assert_eq!(staged(inside), (true, true));
        assert_eq!(staged(outside.clone()), (false, false));
        assert_eq!(staged(u.dir.join("../precious")), (false, false));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, u.dir.join("link")).unwrap();
            assert_eq!(staged(u.dir.join("link")), (false, false));
        }
        assert!(outside.exists());
        let _ = std::fs::remove_dir_all(tmp);
    }

    #[test]
    fn a_signed_manifest_is_accepted_and_a_changed_one_is_not() {
        let (secret, public) = generate_keypair().unwrap();
        let raw = r#"{"version":"1.3.0","channel":"stable","notes":"- a","platforms":{}}"#;
        let signed = sign_manifest(raw, &secret).unwrap();
        let tmp = std::env::temp_dir().join("funnel-updater-test-1");
        let u = updates_with(&tmp, "https://x/", &public);
        assert_eq!(u.verify(&signed, Channel::Stable).unwrap().version, "1.3.0");
        // Changing anything signed breaks it.
        let tampered = signed.replace("1.3.0", "6.6.6");
        assert_eq!(
            u.verify(&tampered, Channel::Stable),
            Err(UpdateCheckError::BadSignature)
        );
        // Another key, no key, or no signature: refused.
        let (_, other) = generate_keypair().unwrap();
        assert_eq!(
            updates_with(&tmp, "https://x/", &other).verify(&signed, Channel::Stable),
            Err(UpdateCheckError::BadSignature)
        );
        assert_eq!(
            updates_with(&tmp, "https://x/", "").verify(&signed, Channel::Stable),
            Err(UpdateCheckError::BadSignature)
        );
        assert_eq!(u.verify(raw, Channel::Stable), Err(UpdateCheckError::BadSignature));
        // A real release, but not this channel's.
        assert!(matches!(
            u.verify(&signed, Channel::Beta),
            Err(UpdateCheckError::Other(_))
        ));
    }

    #[test]
    fn the_endpoint_host_is_short() {
        let tmp = std::env::temp_dir();
        assert_eq!(
            updates_with(&tmp, "https://funnel.app/updates/", "").endpoint_host(),
            "funnel.app"
        );
        assert_eq!(
            updates_with(&tmp, "http://127.0.0.1:8080/u/", "").endpoint_host(),
            "127.0.0.1:8080"
        );
    }

    #[test]
    fn file_names_from_versions_stay_inside_the_folder() {
        assert_eq!(safe("1.3.0-beta.1"), "1.3.0-beta.1");
        assert_eq!(safe("../../etc"), "____etc");
        assert!(!safe("a/../b").contains('/'));
    }

    #[test]
    fn the_app_is_found_inside_the_archive_folder() {
        let tmp = std::env::temp_dir().join(format!("funnel-payload-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let inner = tmp.join("Funnel");
        std::fs::create_dir_all(&inner).unwrap();
        std::fs::write(inner.join("Read me first.txt"), "hi").unwrap();
        let expected = if cfg!(target_os = "macos") {
            let app = inner.join("Funnel.app");
            std::fs::create_dir_all(app.join("Contents")).unwrap();
            app
        } else {
            let exe = inner.join(if cfg!(windows) { "funnel.exe" } else { "funnel" });
            std::fs::write(&exe, "bin").unwrap();
            exe
        };
        assert_eq!(find_payload(&tmp), Some(expected));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn checksums_are_hex_sha256() {
        let tmp = std::env::temp_dir().join(format!("funnel-sha-{}", std::process::id()));
        std::fs::write(&tmp, b"abc").unwrap();
        assert_eq!(
            describe_file(&tmp).unwrap(),
            (
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".to_string(),
                3
            )
        );
        let _ = std::fs::remove_file(&tmp);
    }
}
