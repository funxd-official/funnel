//! "Save response to file": the body exactly as received (REST) or the
//! decoded message as pretty JSON (gRPC).

use std::fs;
use std::io;
use std::path::Path;

use crate::model::{LiveResponse, ResponseSnapshot};

/// Suggested file name for the save dialog: `response.json`, `response.png`…
pub fn suggested_file_name(resp: &LiveResponse) -> String {
    format!("response.{}", extension(resp))
}

pub fn extension(resp: &LiveResponse) -> &'static str {
    match &resp.snapshot {
        ResponseSnapshot::Grpc { .. } => "json",
        ResponseSnapshot::Rest { .. } => {
            let ct = resp.content_type.as_deref().unwrap_or("").to_ascii_lowercase();
            let mime = ct.split(';').next().unwrap_or("").trim();
            match mime {
                m if m == "application/json" || m.ends_with("+json") => "json",
                "application/xml" | "text/xml" => "xml",
                "text/html" => "html",
                "text/csv" => "csv",
                "text/plain" | "" => {
                    if std::str::from_utf8(&resp.raw).is_ok() {
                        "txt"
                    } else {
                        "bin"
                    }
                }
                "image/png" => "png",
                "image/jpeg" => "jpg",
                "image/gif" => "gif",
                "image/svg+xml" => "svg",
                "image/webp" => "webp",
                "application/pdf" => "pdf",
                "application/zip" => "zip",
                m if m.starts_with("text/") => "txt",
                _ => "bin",
            }
        }
    }
}

/// Bytes to write. REST: unchanged, so binary files open correctly.
/// gRPC: the decoded message, pretty-printed when it is valid JSON.
pub fn file_bytes(resp: &LiveResponse) -> Vec<u8> {
    match &resp.snapshot {
        ResponseSnapshot::Rest { .. } => resp.raw.clone(),
        ResponseSnapshot::Grpc { message, .. } => match serde_json::from_str::<serde_json::Value>(message) {
            Ok(v) => serde_json::to_vec_pretty(&v).unwrap_or_else(|_| message.clone().into_bytes()),
            Err(_) => message.clone().into_bytes(),
        },
    }
}

pub fn save_to(path: &Path, resp: &LiveResponse) -> io::Result<()> {
    fs::write(path, file_bytes(resp))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rest(ct: &str, raw: &[u8]) -> LiveResponse {
        LiveResponse {
            snapshot: ResponseSnapshot::Rest {
                status: 200,
                headers: vec![],
                body: String::new(),
            },
            raw: raw.to_vec(),
            content_type: Some(ct.into()),
        }
    }

    #[test]
    fn extensions() {
        assert_eq!(
            suggested_file_name(&rest("application/json; charset=utf-8", b"{}")),
            "response.json"
        );
        assert_eq!(extension(&rest("application/problem+json", b"{}")), "json");
        assert_eq!(extension(&rest("image/png", &[0x89, 0x50])), "png");
        assert_eq!(extension(&rest("", &[0xff, 0xfe, 0x00])), "bin");
    }

    #[test]
    fn grpc_is_pretty_json() {
        let r = LiveResponse {
            snapshot: ResponseSnapshot::Grpc {
                code: 0,
                message: r#"{"a":1}"#.into(),
                metadata: vec![],
                trailers: vec![],
            },
            raw: vec![],
            content_type: None,
        };
        assert_eq!(String::from_utf8(file_bytes(&r)).unwrap(), "{\n  \"a\": 1\n}");
        assert_eq!(suggested_file_name(&r), "response.json");
    }

    #[test]
    fn binary_rest_cannot_be_example() {
        assert!(!rest("image/png", &[0x89, 0xff, 0x00, 0xc3]).can_save_as_example());
        assert!(rest("application/json", b"{}").can_save_as_example());
        // Text that was decoded lossily still says what it was.
        assert!(!rest("image/png", b"PNG...").can_save_as_example());
        assert!(!rest("application/octet-stream; x=1", b"abc").can_save_as_example());
        assert!(rest("image/svg+xml", b"<svg/>").can_save_as_example());
    }
}
