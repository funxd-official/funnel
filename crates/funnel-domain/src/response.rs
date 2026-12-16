use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ResponseStatus {
    Http { code: u16, reason: String },
    Grpc { code: i32, name: String, message: String },
}

impl ResponseStatus {
    pub fn is_success(&self) -> bool {
        match self {
            ResponseStatus::Http { code, .. } => (200..400).contains(code),
            ResponseStatus::Grpc { code, .. } => *code == 0,
        }
    }

    pub fn is_unauthenticated(&self) -> bool {
        match self {
            ResponseStatus::Http { code, .. } => *code == 401,
            ResponseStatus::Grpc { code, .. } => *code == 16,
        }
    }

    /// `201 Created`, `OK`, `UNAVAILABLE`.
    pub fn label(&self) -> String {
        match self {
            ResponseStatus::Http { code, reason } => format!("{code} {reason}").trim().to_string(),
            ResponseStatus::Grpc { name, .. } => name.clone(),
        }
    }

    /// Short code for history rows: `201`, `OK`.
    pub fn short(&self) -> String {
        match self {
            ResponseStatus::Http { code, .. } => code.to_string(),
            ResponseStatus::Grpc { name, .. } => name.clone(),
        }
    }
}

/// Named phases with durations, shown in the Timing tab.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Timing {
    pub total_ms: f64,
    pub phases: Vec<(String, f64)>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Response {
    pub status: ResponseStatus,
    pub headers: Vec<(String, String)>,
    #[serde(default)]
    pub trailers: Vec<(String, String)>,
    /// Body as text (pretty-printed when it is JSON). Very large bodies are
    /// cut at the display limit; `size_bytes` keeps the real size.
    pub body: String,
    /// Body exactly as received (HTTP), for Save response to file. Not kept in History.
    #[serde(skip)]
    pub raw: Arc<Vec<u8>>,
    pub size_bytes: usize,
    #[serde(default)]
    pub truncated: bool,
    pub timing: Timing,
}

/// The timing phase of a gRPC call that the server didn't take as normal
/// gRPC, before it was sent again over gRPC-Web.
pub const GRPC_FIRST_TRY: &str = "First try · normal gRPC (rejected)";

impl Response {
    /// It came over gRPC-Web (a gRPC answer otherwise has no HTTP headers).
    pub fn grpc_web(&self) -> bool {
        self.headers
            .iter()
            .any(|(k, v)| k.eq_ignore_ascii_case("content-type") && v.starts_with("application/grpc-web"))
    }

    /// Normal gRPC was tried first and the server didn't take it.
    pub fn switched_to_grpc_web(&self) -> bool {
        self.grpc_web()
            && self
                .timing
                .phases
                .first()
                .is_some_and(|(name, _)| name == GRPC_FIRST_TRY)
    }

    /// The body as JSON, from the received bytes when the shown text is cut.
    /// A number of more than 15 digits comes as text, digit for digit: as a
    /// number, a 30-digit id is checked and captured as `1.2345678901234568e29`.
    pub fn json(&self) -> Option<serde_json::Value> {
        let text = if self.truncated && !self.raw.is_empty() {
            std::str::from_utf8(&self.raw).ok()?
        } else {
            &self.body
        };
        let json = serde_json::from_str(text).ok()?;
        match long_numbers_as_text(text) {
            Some(exact) => serde_json::from_str(&exact).ok(),
            None => Some(json),
        }
    }
}

/// Valid JSON with every number of more than 15 digits in quotes; `None`
/// when it has none.
fn long_numbers_as_text(json: &str) -> Option<String> {
    let mut out = String::new();
    let (mut rest, mut seen) = (json, 0);
    while let Some(at) = rest[seen..].find(|c: char| c == '"' || c == '-' || c.is_ascii_digit()) {
        let at = seen + at;
        if rest[at..].starts_with('"') {
            seen = at + crate::masking::string_len(&rest[at..]);
            continue;
        }
        let end = rest[at..]
            .find(|c: char| !(c.is_ascii_digit() || matches!(c, '-' | '+' | '.' | 'e' | 'E')))
            .map_or(rest.len(), |len| at + len);
        if rest[at..end].bytes().filter(u8::is_ascii_digit).count() > 15 {
            out.push_str(&rest[..at]);
            out.push('"');
            out.push_str(&rest[at..end]);
            out.push('"');
            (rest, seen) = (&rest[end..], 0);
        } else {
            seen = end;
        }
    }
    (!out.is_empty()).then(|| out + rest)
}

/// Why a request produced no response. Each variant maps to one status banner.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum RequestError {
    Unreachable { host: String, detail: String },
    Offline { host: String },
    Timeout { after_secs: u32 },
    Tls { host: String, detail: String },
    InvalidTarget(String),
    UnresolvedVariables(Vec<String>),
    Schema { line: usize, message: String },
    Proto(String),
    Cancelled,
    Other(String),
}

impl RequestError {
    /// Status-coloured label of the banner (mono, 600).
    pub fn label(&self) -> String {
        match self {
            RequestError::Unreachable { .. } => "Can't connect".into(),
            RequestError::Offline { .. } => "Offline".into(),
            RequestError::Timeout { .. } => "DEADLINE_EXCEEDED".into(),
            RequestError::Tls { .. } => "TLS".into(),
            RequestError::InvalidTarget(_) => "Invalid URL".into(),
            RequestError::UnresolvedVariables(_) => "Missing".into(),
            RequestError::Schema { line, .. } => format!("Line {line}"),
            RequestError::Proto(_) => "Proto".into(),
            RequestError::Cancelled => "Cancelled".into(),
            RequestError::Other(_) => "Error".into(),
        }
    }

    /// Plain sentence explaining what happened.
    pub fn sentence(&self) -> String {
        match self {
            RequestError::Unreachable { host, detail } => {
                let detail = detail.to_ascii_lowercase();
                let has = |words: &[&str]| words.iter().any(|w| detail.contains(w));
                if has(&["refused"]) {
                    format!("{host} refused the connection.")
                } else if has(&["reset", "closed", "broken pipe"]) {
                    format!("{host} closed the connection.")
                } else if has(&["dns error", "failed to lookup"]) {
                    format!("{host} wasn't found.")
                } else {
                    format!("Can't connect to {host}.")
                }
            }
            RequestError::Offline { host } => {
                format!("No internet connection. Requests to {host} are paused.")
            }
            RequestError::Timeout { after_secs } => format!("No response after {after_secs} s."),
            RequestError::Tls { host, detail } => {
                format!("The TLS handshake with {host} failed: {detail}")
            }
            RequestError::InvalidTarget(d) => d.clone(),
            RequestError::UnresolvedVariables(names) => format!(
                "{} {} no value in the active environment.",
                names
                    .iter()
                    .map(|n| format!("{{{{{n}}}}}"))
                    .collect::<Vec<_>>()
                    .join(", "),
                if names.len() == 1 { "has" } else { "have" }
            ),
            RequestError::Schema { message, .. } => message.clone(),
            RequestError::Proto(m) => m.clone(),
            RequestError::Cancelled => "The request was cancelled.".into(),
            RequestError::Other(m) => m.clone(),
        }
    }
}

/// Human byte size: `318 B`, `1.2 KB`, `48.2 MB`.
pub fn format_bytes(n: usize) -> String {
    const KB: f64 = 1024.0;
    let n = n as f64;
    if n < KB {
        format!("{n} B")
    } else if n < KB * KB {
        format!("{:.1} KB", n / KB)
    } else {
        format!("{:.1} MB", n / (KB * KB))
    }
}

/// `42 ms`, `1.2 s`.
pub fn format_ms(ms: f64) -> String {
    if ms < 1000.0 {
        format!("{} ms", ms.round() as i64)
    } else {
        format!("{:.1} s", ms / 1000.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_too_long_for_f64_is_kept_digit_for_digit() {
        let body = r#"{"big":123456789012345678901234567890,"n":5,"s":"12345678901234567890 \" 1234567890123456","f":-0.12345678901234567e3}"#;
        assert_eq!(
            long_numbers_as_text(body).unwrap(),
            r#"{"big":"123456789012345678901234567890","n":5,"s":"12345678901234567890 \" 1234567890123456","f":"-0.12345678901234567e3"}"#
        );
        assert_eq!(
            long_numbers_as_text(r#"{"n":123456789012345,"s":"1234567890123456"}"#),
            None
        );
        let mut r = Response {
            status: ResponseStatus::Http {
                code: 200,
                reason: String::new(),
            },
            headers: Vec::new(),
            trailers: Vec::new(),
            body: body.into(),
            raw: Default::default(),
            size_bytes: 0,
            truncated: false,
            timing: Default::default(),
        };
        assert_eq!(r.json().unwrap()["big"], "123456789012345678901234567890");
        // Not JSON stays not JSON, whatever the quotes would make of it.
        r.body = "01234567890123456789".into();
        assert_eq!(r.json(), None);
    }

    #[test]
    fn a_failed_connection_says_what_happened() {
        for (detail, sentence) in [
            (
                "tcp connect error: Connection refused (os error 61)",
                "h refused the connection.",
            ),
            (
                "the target machine actively refused it. (os error 10061)",
                "h refused the connection.",
            ),
            ("Connection reset by peer (os error 54)", "h closed the connection."),
            ("dns error: failed to lookup address information", "h wasn't found."),
            ("Connection timed out (os error 60)", "Can't connect to h."),
        ] {
            let error = RequestError::Unreachable {
                host: "h".into(),
                detail: detail.into(),
            };
            assert_eq!(error.sentence(), sentence);
        }
    }
}
