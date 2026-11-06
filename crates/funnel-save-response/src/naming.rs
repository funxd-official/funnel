//! Default names and file-safe slugs.

use crate::model::ResponseSnapshot;

/// Default name for a new example, like Postman: the status.
/// REST → "201 Created", gRPC → "OK" / "INVALID_ARGUMENT".
/// If the name is taken under this request, "(2)", "(3)"… is appended.
pub fn default_example_name(resp: &ResponseSnapshot, existing: &[String]) -> String {
    let base = match resp {
        ResponseSnapshot::Rest { .. } => resp.status_label(),
        ResponseSnapshot::Grpc { code, .. } => crate::model::grpc_code_name(*code).to_string(),
    };
    unique(&base, existing)
}

pub fn unique(base: &str, existing: &[String]) -> String {
    if !existing.iter().any(|e| e.eq_ignore_ascii_case(base)) {
        return base.to_string();
    }
    (2..)
        .map(|n| format!("{base} ({n})"))
        .find(|c| !existing.iter().any(|e| e.eq_ignore_ascii_case(c)))
        .expect("infinite iterator")
}

/// Lowercase, ASCII, dash-separated; never empty. Used for file names.
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        "example".into()
    } else {
        out.chars().take(60).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rest(status: u16) -> ResponseSnapshot {
        ResponseSnapshot::Rest {
            status,
            headers: vec![],
            body: String::new(),
        }
    }

    #[test]
    fn rest_name_is_status_line() {
        assert_eq!(default_example_name(&rest(201), &[]), "201 Created");
        assert_eq!(default_example_name(&rest(599), &[]), "599");
    }

    #[test]
    fn grpc_name_is_code_name() {
        let r = ResponseSnapshot::Grpc {
            code: 3,
            message: "{}".into(),
            metadata: vec![],
            trailers: vec![],
        };
        assert_eq!(default_example_name(&r, &[]), "INVALID_ARGUMENT");
    }

    #[test]
    fn duplicates_get_a_number() {
        let taken = vec!["201 Created".to_string(), "201 created (2)".to_string()];
        assert_eq!(default_example_name(&rest(201), &taken), "201 Created (3)");
    }

    #[test]
    fn slugs() {
        assert_eq!(slug("Wrong password · 401"), "wrong-password-401");
        assert_eq!(slug("  ··  "), "example");
    }
}
