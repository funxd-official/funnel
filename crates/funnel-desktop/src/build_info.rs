//! What this build is, for Settings › About & updates (Version details,
//! Copy version info) and for comparing against update manifests.

use std::sync::OnceLock;

pub const COMMIT: &str = env!("FUNNEL_COMMIT");
pub const BUILD_DATE: &str = env!("FUNNEL_BUILD_DATE");

/// The installed version. Scripted test runs may pretend to be another one
/// (`FUNNEL_VERSION`), to check what happens after an update.
pub fn version() -> &'static str {
    static V: OnceLock<String> = OnceLock::new();
    V.get_or_init(|| {
        let env = cfg!(feature = "screenshot")
            .then(|| std::env::var("FUNNEL_VERSION").ok())
            .flatten();
        env.unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string())
    })
}

/// A pre-release version (`1.3.0-beta.1`) is a Beta build.
pub fn is_beta() -> bool {
    funnel_domain::update::parse_version(version()).is_some_and(|v| !v.pre.is_empty())
}

/// `7 Oct 2026`.
pub fn build_date_label() -> String {
    chrono::NaiveDate::parse_from_str(BUILD_DATE, "%Y-%m-%d")
        .map(|d| d.format("%-d %b %Y").to_string())
        .unwrap_or_else(|_| BUILD_DATE.to_string())
}

/// `macOS 15 (Apple silicon)`, `Windows (x64)`.
pub fn os_label() -> &'static str {
    static OS: OnceLock<String> = OnceLock::new();
    OS.get_or_init(|| {
        let arch = std::env::consts::ARCH;
        if cfg!(target_os = "macos") {
            let version = std::process::Command::new("sw_vers")
                .arg("-productVersion")
                .output()
                .ok()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .filter(|v| !v.is_empty());
            let major = version.as_deref().map(|v| v.split('.').next().unwrap_or(v).to_string());
            let chip = if arch == "aarch64" { "Apple silicon" } else { "Intel" };
            match major {
                Some(m) => format!("macOS {m} ({chip})"),
                None => format!("macOS ({chip})"),
            }
        } else if cfg!(windows) {
            format!("Windows ({})", if arch == "aarch64" { "Arm64" } else { "x64" })
        } else {
            format!("{} ({arch})", std::env::consts::OS)
        }
    })
}

/// `1.2.4 · a91f3c2 · 7 Oct 2026 · macOS 15 (Apple silicon)`.
pub fn details() -> String {
    let mut parts = vec![version().to_string()];
    if !COMMIT.is_empty() {
        parts.push(COMMIT.to_string());
    }
    parts.push(build_date_label());
    parts.push(os_label().to_string());
    parts.join(" · ")
}

/// What Copy puts on the clipboard: version, commit, build date, channel,
/// OS + arch and the update endpoint host (the only place it is shown).
pub fn copy_text(channel: funnel_domain::update::Channel, endpoint: &str) -> String {
    format!(
        "Funnel {}\nCommit: {}\nBuilt: {}\nChannel: {}\nOS: {} · {}\nUpdates from: {}",
        version(),
        if COMMIT.is_empty() { "unknown" } else { COMMIT },
        BUILD_DATE,
        channel.label(),
        os_label(),
        funnel_domain::update::platform_key(),
        endpoint
    )
}
