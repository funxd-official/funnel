//! Release tooling for app updates.
//!
//! ```text
//! funnel-release keygen <secret-key-file>
//!     New signing key. Prints the public key for FUNNEL_UPDATE_PUBKEY.
//! funnel-release manifest --version 1.3.0 [--channel stable|beta] [--date 2026-10-28]
//!     [--notes notes.md] --asset macos-arm64=dist/Funnel.zip=https://…/Funnel.zip … --out latest.json
//!     Writes an unsigned manifest with each installer's sha256 and size.
//! funnel-release sign <manifest.json> [<secret-key-file>]
//!     Signs the manifest in place (or with FUNNEL_UPDATE_SECRET).
//! ```

use funnel_infrastructure::updater::{describe_file, generate_keypair, sign_manifest};
use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("keygen") => keygen(&args[1..]),
        Some("manifest") => manifest(&args[1..]),
        Some("sign") => sign(&args[1..]),
        _ => Err(
            "Usage: funnel-release keygen <key-file> | manifest … --out <file> | sign <manifest> [<key-file>]".into(),
        ),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("funnel-release: {e}");
            ExitCode::FAILURE
        }
    }
}

fn keygen(args: &[String]) -> Result<(), String> {
    let path = args.first().ok_or("Give the file to keep the secret key in.")?;
    if Path::new(path).exists() {
        return Err(format!("{path} already exists; not replacing a signing key."));
    }
    let (secret, public) = generate_keypair()?;
    std::fs::write(path, format!("{secret}\n")).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    println!("{public}");
    eprintln!("Secret key written to {path}. Keep it out of Git; put it in the CI secret FUNNEL_UPDATE_SECRET.");
    eprintln!("Build with FUNNEL_UPDATE_PUBKEY set to the line above.");
    Ok(())
}

fn manifest(args: &[String]) -> Result<(), String> {
    let mut version = None;
    let mut channel = "stable".to_string();
    let mut date = chrono::Utc::now().format("%Y-%m-%d").to_string();
    let mut notes = String::new();
    let mut out = None;
    let mut platforms = serde_json::Map::new();
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        let mut value = || it.next().cloned().ok_or(format!("{flag} needs a value"));
        match flag.as_str() {
            "--version" => version = Some(value()?),
            "--channel" => channel = value()?,
            "--date" => date = value()?,
            "--notes" => notes = std::fs::read_to_string(value()?).map_err(|e| e.to_string())?,
            "--out" => out = Some(value()?),
            "--asset" => {
                let spec = value()?;
                let mut parts = spec.splitn(3, '=');
                let (Some(key), Some(file), Some(url)) = (parts.next(), parts.next(), parts.next()) else {
                    return Err(format!("--asset wants platform=file=url, got {spec}"));
                };
                let (sha256, size) = describe_file(Path::new(file))?;
                platforms.insert(
                    key.into(),
                    serde_json::json!({ "url": url, "sha256": sha256, "size": size }),
                );
            }
            other => return Err(format!("Unknown option {other}")),
        }
    }
    let version = version.ok_or("--version is required")?;
    if funnel_domain::update::parse_version(&version).is_none() {
        return Err(format!("{version} isn't a version like 1.3.0"));
    }
    if !matches!(channel.as_str(), "stable" | "beta") {
        return Err("--channel is stable or beta".into());
    }
    let json = serde_json::json!({
        "version": version.trim_start_matches('v'),
        "channel": channel,
        "date": date,
        "notes": notes,
        "platforms": platforms,
    });
    let out = out.ok_or("--out is required")?;
    std::fs::write(&out, serde_json::to_string_pretty(&json).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    Ok(())
}

fn sign(args: &[String]) -> Result<(), String> {
    let file = args.first().ok_or("Give the manifest to sign.")?;
    let secret = match args.get(1) {
        Some(path) => std::fs::read_to_string(path).map_err(|e| e.to_string())?,
        None => std::env::var("FUNNEL_UPDATE_SECRET").map_err(|_| "Give the key file or set FUNNEL_UPDATE_SECRET.")?,
    };
    let raw = std::fs::read_to_string(file).map_err(|e| e.to_string())?;
    let signed = sign_manifest(&raw, &secret)?;
    std::fs::write(file, signed).map_err(|e| e.to_string())?;
    Ok(())
}
