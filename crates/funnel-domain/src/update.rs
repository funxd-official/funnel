//! App updates (37.1–37.6): the release channel, the signed `latest.json`
//! manifest, version rules and the states the About & updates page shows.
//! Fetching, checking signatures and installing live in the infrastructure.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Stable is tested; Beta gets new features first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Channel {
    #[default]
    Stable,
    Beta,
}

impl Channel {
    pub fn label(self) -> &'static str {
        match self {
            Channel::Stable => "Stable",
            Channel::Beta => "Beta",
        }
    }

    /// The manifest file this channel reads at the update endpoint.
    pub fn manifest_file(self) -> &'static str {
        match self {
            Channel::Stable => "latest.json",
            Channel::Beta => "latest-beta.json",
        }
    }
}

/// One installer in a release.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asset {
    pub url: String,
    pub sha256: String,
    pub size: u64,
}

/// `latest.json` / `latest-beta.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub version: String,
    #[serde(default)]
    pub channel: Channel,
    /// `2026-10-28`.
    #[serde(default)]
    pub date: String,
    /// Release notes, Markdown.
    #[serde(default)]
    pub notes: String,
    /// By `platform_key()`: `macos-arm64`, `windows-x64`, …
    #[serde(default)]
    pub platforms: BTreeMap<String, Asset>,
    /// Base64 ed25519 signature of `signed_payload` (the file without this field).
    #[serde(default)]
    pub signature: String,
}

impl Manifest {
    pub fn parsed_version(&self) -> Option<semver::Version> {
        parse_version(&self.version)
    }

    /// The installer for this computer.
    pub fn asset(&self) -> Option<&Asset> {
        self.platforms.get(platform_key())
    }

    /// Bullet lines of the release notes, for "What's new".
    pub fn note_lines(&self) -> Vec<String> {
        notes_to_lines(&self.notes)
    }
}

/// `1.2.4`, `v1.3.0-beta.1`.
pub fn parse_version(text: &str) -> Option<semver::Version> {
    semver::Version::parse(text.trim().trim_start_matches('v')).ok()
}

/// Whether `manifest` should be offered over `current`: it is newer and not
/// the version the user chose to skip.
pub fn offer(manifest: &str, current: &str, skipped: Option<&str>) -> bool {
    let (Some(m), Some(c)) = (parse_version(manifest), parse_version(current)) else {
        return false;
    };
    if skipped.and_then(parse_version).is_some_and(|s| s == m) {
        return false;
    }
    m > c
}

/// A beta is installed, the channel is Stable and Stable has nothing newer:
/// the Stable release can be installed instead, but only when asked.
pub fn back_to_stable(channel: Channel, manifest: &str, current: &str, skipped: Option<&str>) -> bool {
    let (Some(m), Some(c)) = (parse_version(manifest), parse_version(current)) else {
        return false;
    };
    channel == Channel::Stable
        && !c.pre.is_empty()
        && m.pre.is_empty()
        && m < c
        && skipped.and_then(parse_version) != Some(m)
}

/// The newest version on each channel, as last read (None: couldn't be read).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Latest {
    pub stable: Option<String>,
    pub beta: Option<String>,
}

/// A check's answer: what to offer on the chosen channel, and what each
/// channel has (shown in About).
#[derive(Clone, Debug, PartialEq)]
pub struct Checked {
    pub offer: Manifest,
    pub latest: Latest,
}

/// The Beta channel gets Stable releases too: of the two manifests, the
/// newer one (Stable on a tie, and when a version can't be read).
pub fn newest(stable: Manifest, beta: Manifest) -> Manifest {
    match (stable.parsed_version(), beta.parsed_version()) {
        (Some(s), Some(b)) if b > s => beta,
        _ => stable,
    }
}

/// Which installer a build takes from the manifest.
pub fn platform_key() -> &'static str {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => "macos-arm64",
        ("macos", _) => "macos-x64",
        ("windows", "aarch64") => "windows-arm64",
        ("windows", _) => "windows-x64",
        (_, "aarch64") => "linux-arm64",
        _ => "linux-x64",
    }
}

/// What is signed: the manifest without `signature`, keys sorted, no spaces.
/// The release tool builds the same text before signing.
pub fn signed_payload(raw: &str) -> Result<(String, String), String> {
    let mut value: serde_json::Value = serde_json::from_str(raw).map_err(|e| e.to_string())?;
    let obj = value.as_object_mut().ok_or("The manifest isn't a JSON object.")?;
    let signature = match obj.remove("signature") {
        Some(serde_json::Value::String(s)) => s,
        _ => String::new(),
    };
    Ok((canonical_json(&value), signature))
}

/// JSON with object keys sorted at every level and no whitespace.
pub fn canonical_json(value: &serde_json::Value) -> String {
    let mut out = String::new();
    write_canonical(value, &mut out);
    out
}

fn write_canonical(value: &serde_json::Value, out: &mut String) {
    match value {
        serde_json::Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (i, k) in keys.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::Value::String((*k).clone()).to_string());
                out.push(':');
                write_canonical(&map[*k], out);
            }
            out.push('}');
        }
        serde_json::Value::Array(items) => {
            out.push('[');
            for (i, v) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_canonical(v, out);
            }
            out.push(']');
        }
        other => out.push_str(&other.to_string()),
    }
}

/// Markdown release notes → plain bullet lines (`- `, `* `, `• ` or plain
/// lines; headings and blank lines are left out).
pub fn notes_to_lines(notes: &str) -> Vec<String> {
    notes
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| {
            l.trim_start_matches(['-', '*', '•'])
                .trim()
                .replace("**", "")
                .replace('`', "")
        })
        .filter(|l| !l.is_empty())
        .collect()
}

/// Why a download didn't finish.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailReason {
    /// The connection dropped; Try again resumes.
    Network,
    /// The checksum or signature didn't match; the file was removed.
    Damaged,
}

/// What the update status card shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum UpdateState {
    /// Nothing checked yet in this session.
    #[default]
    Idle,
    Checking,
    UpToDate {
        checked_at: DateTime<Utc>,
    },
    /// The check couldn't reach the endpoint (silent, retried later).
    Offline {
        checked_at: DateTime<Utc>,
    },
    /// A newer version, not downloading (automatic download is off).
    Available {
        version: String,
    },
    Downloading {
        version: String,
        done: u64,
        total: u64,
    },
    Paused {
        version: String,
        done: u64,
        total: u64,
    },
    /// Downloaded, checked and staged: restart to finish.
    Ready {
        version: String,
    },
    Failed {
        version: String,
        reason: FailReason,
        done: u64,
        total: u64,
    },
}

impl UpdateState {
    /// The version a download is about, if any.
    pub fn version(&self) -> Option<&str> {
        match self {
            UpdateState::Available { version }
            | UpdateState::Downloading { version, .. }
            | UpdateState::Paused { version, .. }
            | UpdateState::Ready { version }
            | UpdateState::Failed { version, .. } => Some(version),
            _ => None,
        }
    }

    /// Share of the download done, 0–100.
    pub fn percent(&self) -> Option<u8> {
        match self {
            UpdateState::Downloading { done, total, .. } | UpdateState::Paused { done, total, .. } if *total > 0 => {
                Some(((*done).min(*total) * 100 / *total) as u8)
            }
            _ => None,
        }
    }
}

/// `20 / 48 MB`.
pub fn mb_progress(done: u64, total: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    let (d, t) = (done as f64 / MB, total as f64 / MB);
    if t < 10.0 {
        format!("{d:.1} / {t:.1} MB")
    } else {
        format!("{} / {} MB", d.round() as u64, t.round() as u64)
    }
}

/// `48 MB`.
pub fn mb(size: u64) -> String {
    let m = size as f64 / (1024.0 * 1024.0);
    if m < 10.0 {
        format!("{m:.1} MB")
    } else {
        format!("{} MB", m.round() as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newer_versions_are_offered_unless_skipped() {
        assert!(offer("1.3.0", "1.2.4", None));
        assert!(offer("v1.3.0", "1.2.4", None));
        assert!(!offer("1.2.4", "1.2.4", None));
        assert!(!offer("1.2.3", "1.2.4", None));
        assert!(!offer("1.3.0", "1.2.4", Some("1.3.0")));
        assert!(offer("1.3.1", "1.2.4", Some("1.3.0")));
        // A beta is older than its release, newer than the one before.
        assert!(offer("1.3.0-beta.2", "1.2.4", None));
        assert!(!offer("1.3.0-beta.2", "1.3.0", None));
        assert!(!offer("not a version", "1.2.4", None));
    }

    #[test]
    fn a_beta_can_go_back_to_stable_only_on_the_stable_channel() {
        assert!(back_to_stable(Channel::Stable, "1.0.2", "1.0.3-beta.1", None));
        assert!(!back_to_stable(Channel::Beta, "1.0.2", "1.0.3-beta.1", None));
        // Already on a Stable build: nothing to go back to.
        assert!(!back_to_stable(Channel::Stable, "1.0.1", "1.0.2", None));
        // A newer Stable is an ordinary update, not going back.
        assert!(!back_to_stable(Channel::Stable, "1.0.3", "1.0.3-beta.1", None));
        assert!(!back_to_stable(Channel::Stable, "1.0.2", "1.0.3-beta.1", Some("1.0.2")));
        assert!(!back_to_stable(Channel::Stable, "nope", "1.0.3-beta.1", None));
    }

    #[test]
    fn the_signed_payload_leaves_out_the_signature_and_sorts_keys() {
        let raw = r#"{ "version": "1.3.0", "signature": "abc",
            "platforms": { "windows-x64": {"url": "u", "size": 2, "sha256": "s"} }, "channel": "stable" }"#;
        let (payload, sig) = signed_payload(raw).unwrap();
        assert_eq!(sig, "abc");
        assert_eq!(
            payload,
            r#"{"channel":"stable","platforms":{"windows-x64":{"sha256":"s","size":2,"url":"u"}},"version":"1.3.0"}"#
        );
        // Spacing and key order don't change what is signed.
        let other =
            r#"{"channel":"stable","version":"1.3.0","platforms":{"windows-x64":{"url":"u","sha256":"s","size":2}}}"#;
        assert_eq!(signed_payload(other).unwrap().0, payload);
        assert!(signed_payload("[1]").is_err());
        assert!(signed_payload("nope").is_err());
    }

    #[test]
    fn notes_become_bullets() {
        let notes = "## 1.3.0\n\n- **gRPC-Web** works behind Envoy\n* Bitbucket `Data Center`\n\nPlain line\n";
        assert_eq!(
            notes_to_lines(notes),
            ["gRPC-Web works behind Envoy", "Bitbucket Data Center", "Plain line"]
        );
    }

    #[test]
    fn progress_and_sizes_read_well() {
        assert_eq!(mb_progress(20 * 1024 * 1024, 48 * 1024 * 1024), "20 / 48 MB");
        assert_eq!(mb_progress(512 * 1024, 2 * 1024 * 1024), "0.5 / 2.0 MB");
        assert_eq!(mb(48 * 1024 * 1024), "48 MB");
        let s = UpdateState::Downloading {
            version: "1.3.0".into(),
            done: 21,
            total: 50,
        };
        assert_eq!(s.percent(), Some(42));
        assert_eq!(s.version(), Some("1.3.0"));
        assert_eq!(UpdateState::Idle.percent(), None);
    }

    #[test]
    fn the_manifest_reads_the_documented_shape() {
        let raw = r#"{ "version": "1.3.0", "channel": "beta", "date": "2026-10-28", "notes": "- a",
          "platforms": { "macos-arm64": { "url": "https://x/a.zip", "sha256": "ff", "size": 50331648 } },
          "signature": "sig" }"#;
        let m: Manifest = serde_json::from_str(raw).unwrap();
        assert_eq!(m.channel, Channel::Beta);
        assert_eq!(m.platforms["macos-arm64"].size, 50331648);
        assert_eq!(m.parsed_version().unwrap().minor, 3);
        assert_eq!(Channel::Beta.manifest_file(), "latest-beta.json");
    }

    #[test]
    fn beta_gets_whichever_release_is_newer() {
        let m = |v: &str, c: Channel| Manifest {
            version: v.into(),
            channel: c,
            ..Default::default()
        };
        // A stable release after the last beta: Beta users get it too.
        assert_eq!(
            newest(m("1.0.0", Channel::Stable), m("1.0.0-beta.7", Channel::Beta)).version,
            "1.0.0"
        );
        // A new beta: Beta users get it before Stable does.
        assert_eq!(
            newest(m("1.0.0", Channel::Stable), m("1.0.1-beta.1", Channel::Beta)).version,
            "1.0.1-beta.1"
        );
        // The same version in both: the Stable one.
        assert_eq!(
            newest(m("1.1.0", Channel::Stable), m("1.1.0", Channel::Beta)).channel,
            Channel::Stable
        );
        // A version that can't be read never wins.
        assert_eq!(
            newest(m("1.0.0", Channel::Stable), m("next", Channel::Beta)).version,
            "1.0.0"
        );
    }
}
