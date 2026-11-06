//! Windows builds get the F-corong icon and version info embedded in the exe
//! (Explorer, taskbar, Alt-Tab). Regenerate the icon with `make icons`.

fn main() {
    build_info();
    println!("cargo:rerun-if-changed=../../packaging/windows/funnel.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon("../../packaging/windows/funnel.ico")
        .set("ProductName", "Funnel")
        .set("FileDescription", "Funnel — API client for gRPC, REST and WebSocket")
        .set("CompanyName", "FUNXD OFFICIAL");
    if let Err(e) = res.compile() {
        // On Windows (and CI) a missing icon is a real error; elsewhere it only
        // means the resource compiler isn't installed (e.g. a quick type-check).
        if cfg!(windows) {
            panic!("Couldn't embed the app icon: {e}");
        }
        println!("cargo:warning=Funnel.exe built without its icon: {e}");
    }
}

/// Commit and build date for Settings › About & updates (Version details).
fn build_info() {
    let commit = std::process::Command::new("git")
        .args(["rev-parse", "--short=7", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    println!("cargo:rustc-env=FUNNEL_COMMIT={commit}");
    let days = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() / 86_400) as i64;
    let (y, m, d) = civil_from_days(days);
    println!("cargo:rustc-env=FUNNEL_BUILD_DATE={y:04}-{m:02}-{d:02}");
    println!("cargo:rerun-if-changed=../../.git/HEAD");
    println!("cargo:rerun-if-env-changed=FUNNEL_UPDATE_URL");
    println!("cargo:rerun-if-env-changed=FUNNEL_UPDATE_PUBKEY");
}

/// Days since 1970-01-01 → (year, month, day), proleptic Gregorian.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}
