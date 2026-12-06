//! Data model for a saved example: a snapshot of the request that was sent
//! and the response that came back. Works for both REST and gRPC.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Ordered key/value list. Kept as a Vec (not a map) because HTTP headers and
/// gRPC metadata may repeat a key and order matters for display.
pub type Pairs = Vec<(String, String)>;

/// One saved example ("e.g." in the sidebar).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Example {
    /// Stable id, also used as the file name (`<slug>.yaml`).
    pub id: String,
    /// Shown in the sidebar and the tab title. Editable.
    pub name: String,
    pub created_at: DateTime<Utc>,
    pub request: RequestSnapshot,
    pub response: ResponseSnapshot,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "protocol", rename_all = "lowercase")]
pub enum RequestSnapshot {
    Rest {
        method: String,
        /// URL as written, with `{{variables}}` unresolved, so the example
        /// keeps working in other environments.
        url: String,
        #[serde(default, with = "pairs")]
        headers: Pairs,
        #[serde(default)]
        body: Option<String>,
    },
    Grpc {
        /// e.g. `orders.v1.OrderService`
        service: String,
        /// e.g. `CreateOrder`
        method: String,
        /// Message as JSON text (unresolved variables kept).
        message: String,
        #[serde(default, with = "pairs")]
        metadata: Pairs,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "protocol", rename_all = "lowercase")]
pub enum ResponseSnapshot {
    Rest {
        status: u16,
        #[serde(default, with = "pairs")]
        headers: Pairs,
        /// Body as text. Binary bodies are not saved as examples
        /// (see `Response::can_save_as_example`); use Save response to file.
        body: String,
    },
    Grpc {
        /// gRPC status code 0..=16 (0 = OK).
        code: u8,
        /// Decoded response message as JSON text.
        message: String,
        #[serde(default, with = "pairs")]
        metadata: Pairs,
        #[serde(default, with = "pairs")]
        trailers: Pairs,
    },
}

impl ResponseSnapshot {
    /// Label for the Status picker and the default example name.
    pub fn status_label(&self) -> String {
        match self {
            ResponseSnapshot::Rest { status, .. } => match http_reason(*status) {
                Some(r) => format!("{status} {r}"),
                None => status.to_string(),
            },
            ResponseSnapshot::Grpc { code, .. } => format!("{} {}", code, grpc_code_name(*code)),
        }
    }

    pub fn is_success(&self) -> bool {
        match self {
            ResponseSnapshot::Rest { status, .. } => (200..300).contains(status),
            ResponseSnapshot::Grpc { code, .. } => *code == 0,
        }
    }
}

/// gRPC status code names (google.rpc.Code).
pub const GRPC_CODES: [&str; 17] = [
    "OK",
    "CANCELLED",
    "UNKNOWN",
    "INVALID_ARGUMENT",
    "DEADLINE_EXCEEDED",
    "NOT_FOUND",
    "ALREADY_EXISTS",
    "PERMISSION_DENIED",
    "RESOURCE_EXHAUSTED",
    "FAILED_PRECONDITION",
    "ABORTED",
    "OUT_OF_RANGE",
    "UNIMPLEMENTED",
    "INTERNAL",
    "UNAVAILABLE",
    "DATA_LOSS",
    "UNAUTHENTICATED",
];

pub fn grpc_code_name(code: u8) -> &'static str {
    GRPC_CODES.get(code as usize).copied().unwrap_or("UNKNOWN")
}

pub fn http_reason(status: u16) -> Option<&'static str> {
    Some(match status {
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        301 => "Moved Permanently",
        302 => "Found",
        304 => "Not Modified",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        422 => "Unprocessable Entity",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => return None,
    })
}

/// What the app holds after Send — the live response, before saving.
/// The real app already has its own type; map it to this at the call site.
#[derive(Debug, Clone)]
pub struct LiveResponse {
    pub snapshot: ResponseSnapshot,
    /// Raw body bytes as received (REST) or encoded message (gRPC).
    pub raw: Vec<u8>,
    /// REST `content-type`, if any.
    pub content_type: Option<String>,
}

impl LiveResponse {
    /// Binary REST bodies (images, protobuf over HTTP, zip…) cannot be
    /// edited as text, so only "Save response to file" is offered.
    pub fn can_save_as_example(&self) -> bool {
        match &self.snapshot {
            ResponseSnapshot::Grpc { .. } => true,
            ResponseSnapshot::Rest { .. } => {
                let ct = self.content_type.as_deref();
                (std::str::from_utf8(&self.raw).is_ok() || in_named_charset(ct, &self.raw)) && !binary_type(ct)
            }
        }
    }
}

/// Text in the charset its content-type names (latin-1, Shift_JIS…): the
/// response panel shows it as text, so it saves as the text shown.
fn in_named_charset(content_type: Option<&str>, raw: &[u8]) -> bool {
    let charset = content_type.unwrap_or("").split(';').skip(1).find_map(|p| {
        let (name, value) = p.split_once('=')?;
        name.trim()
            .eq_ignore_ascii_case("charset")
            .then(|| value.trim().trim_matches(['"', '\'']))
    });
    charset
        .and_then(|c| encoding_rs::Encoding::for_label(c.as_bytes()))
        .is_some_and(|e| e.decode_without_bom_handling_and_without_replacement(raw).is_some())
}

/// A body that is binary by its content-type. Apps that keep the body as
/// text (lossy) can't tell from the bytes, so the type decides too.
pub fn binary_type(content_type: Option<&str>) -> bool {
    let ct = content_type.unwrap_or("").to_ascii_lowercase();
    let mime = ct.split(';').next().unwrap_or("").trim();
    mime.starts_with("image/") && mime != "image/svg+xml"
        || mime.starts_with("audio/")
        || mime.starts_with("video/")
        || mime.starts_with("font/")
        || matches!(
            mime,
            "application/octet-stream"
                | "application/pdf"
                | "application/zip"
                | "application/gzip"
                | "application/x-protobuf"
                | "application/protobuf"
                | "application/grpc"
        )
}

/// Pairs are written as `- Content-Type: application/json`, one line each,
/// so the YAML reads like the Headers table and diffs cleanly in Git.
mod pairs {
    use super::Pairs;
    use serde::de::{Deserializer, SeqAccess, Visitor};
    use serde::ser::{SerializeMap, SerializeSeq, Serializer};
    use std::collections::BTreeMap;
    use std::fmt;

    struct One<'a>(&'a str, &'a str);
    impl serde::Serialize for One<'_> {
        fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            let mut m = s.serialize_map(Some(1))?;
            m.serialize_entry(self.0, self.1)?;
            m.end()
        }
    }

    pub fn serialize<S: Serializer>(v: &Pairs, s: S) -> Result<S::Ok, S::Error> {
        let mut seq = s.serialize_seq(Some(v.len()))?;
        for (k, val) in v {
            seq.serialize_element(&One(k, val))?;
        }
        seq.end()
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Pairs, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Pairs;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a list of `name: value` entries")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Pairs, A::Error> {
                let mut out = Vec::new();
                while let Some(m) = seq.next_element::<BTreeMap<String, String>>()? {
                    out.extend(m);
                }
                Ok(out)
            }
        }
        d.deserialize_seq(V)
    }
}
