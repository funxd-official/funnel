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

#[cfg(test)]
mod tests {
    use super::reserved_on_windows;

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
