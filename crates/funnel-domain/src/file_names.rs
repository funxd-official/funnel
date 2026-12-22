//! Rules for names that become files.

/// Windows keeps these for devices, with any extension: `con.yaml` writes to
/// the console and leaves no file. Checked on every system, because the
/// workspace is shared through Git and such a file can't be checked out there.
pub fn reserved_on_windows(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end().to_ascii_lowercase();
    match stem.as_str() {
        "con" | "prn" | "aux" | "nul" | "conin$" | "conout$" => true,
        _ => {
            let digit = stem.strip_prefix("com").or_else(|| stem.strip_prefix("lpt"));
            digit.is_some_and(|d| d.len() == 1 && d.as_bytes()[0].is_ascii_digit())
        }
    }
}

/// `name` as a file name: lowercase ASCII words joined by dashes, at most
/// `max` characters, never a Windows device name; `fallback` when nothing
/// is left.
pub fn slug(name: &str, fallback: &str, max: usize) -> String {
    let mut out = String::new();
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    // ASCII only, so cutting at a byte is cutting at a character.
    out.truncate(max);
    let out = out.trim_end_matches('-');
    if out.is_empty() {
        fallback.into()
    } else if reserved_on_windows(out) {
        format!("{out}-file")
    } else {
        out.into()
    }
}

#[cfg(test)]
mod tests {
    use super::{reserved_on_windows, slug};

    #[test]
    fn slugs_are_plain_short_and_safe_on_windows() {
        assert_eq!(slug("Wrong password · 401", "x", 60), "wrong-password-401");
        assert_eq!(slug("支付 💳", "collection", 40), "collection");
        assert_eq!(slug("Con", "example", 60), "con-file");
        assert_eq!(slug("ab cd", "x", 3), "ab");
    }

    #[test]
    fn device_names_are_found_in_any_case_and_with_any_extension() {
        for name in [
            "con",
            "CON",
            "Nul.env",
            "aux.3f9a1c2e.yaml",
            "COM1.pdf",
            "lpt9",
            "conin$",
        ] {
            assert!(reserved_on_windows(name), "{name}");
        }
        for name in ["console", "com", "com10", "lpt", "null.yaml", "Staging"] {
            assert!(!reserved_on_windows(name), "{name}");
        }
    }
}
