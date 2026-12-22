//! gRPC-Web: a unary call as one HTTP POST, for servers behind a proxy that
//! doesn't pass normal gRPC (HTTP/2 with trailers) through. The message is
//! framed as in gRPC; the status comes in a last frame instead of trailers.

use crate::http::map_error;
use base64::Engine;
use funnel_domain::RequestError;
use std::time::Duration;
use tonic::metadata::MetadataMap;
use tonic::{Code, Status};

/// A server's gRPC-Web answer.
pub(crate) struct WebReply {
    /// The HTTP response's own headers.
    pub headers: Vec<(String, String)>,
    /// The message's bytes and the trailers, or the status the call ended with.
    pub result: Result<(Vec<u8>, MetadataMap), Status>,
}

pub(crate) enum WebError {
    /// What answered doesn't speak gRPC-Web (a web page, a proxy's error).
    NotGrpcWeb(String),
    Request(RequestError),
}

impl WebError {
    pub(crate) fn into_request_error(self) -> RequestError {
        match self {
            Self::NotGrpcWeb(why) => RequestError::Other(why),
            Self::Request(e) => e,
        }
    }
}

/// `per_worker`: a load test's, one connection per worker as for REST (HTTP/2
/// would put every worker on one connection, and they'd wait for each other).
pub(crate) fn client(per_worker: bool) -> Result<reqwest::Client, RequestError> {
    let builder = if per_worker {
        reqwest::Client::builder().http1_only()
    } else {
        reqwest::Client::builder()
    };
    builder
        // The certificates gRPC trusts, a company's own included.
        .tls_built_in_native_certs(true)
        // gRPC follows none: another host would get the metadata, keys included.
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(concat!("Funnel/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| RequestError::Other(crate::body::error_chain(&e)))
}

pub(crate) fn url(address: &str, tls: bool, service: &str, method: &str) -> String {
    let scheme = if tls { "https" } else { "http" };
    format!("{scheme}://{address}/{service}/{method}")
}

/// One call. `metadata` goes out as HTTP headers, as gRPC sends it.
pub(crate) async fn call(
    client: &reqwest::Client,
    url: &str,
    host: &str,
    metadata: MetadataMap,
    message: &[u8],
    timeout: Duration,
    max_bytes: usize,
) -> Result<WebReply, WebError> {
    let secs = timeout.as_secs() as u32;
    let own_deadline = metadata.contains_key("grpc-timeout");
    let mut request = client
        .post(url)
        .timeout(timeout)
        .headers(metadata.into_headers())
        .header("content-type", "application/grpc-web+proto")
        .header("accept", "application/grpc-web+proto")
        .header("x-grpc-web", "1")
        .body(frame(message));
    if !own_deadline {
        // Whole seconds anyway; gRPC allows 8 digits at most.
        request = request.header("grpc-timeout", format!("{}S", timeout.as_secs().clamp(1, 99_999_999)));
    }
    let failed = |e| WebError::Request(map_error(e, host, secs));
    let mut response = request.send().await.map_err(failed)?;
    let status = response.status();
    let head = response.headers().clone();
    let content_type = head
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    if !content_type.starts_with("application/grpc-web") && !head.contains_key("grpc-status") {
        return Err(WebError::NotGrpcWeb(format!(
            "{host} didn't answer as gRPC-Web (HTTP {}{}).",
            status.as_u16(),
            if content_type.is_empty() {
                String::new()
            } else {
                format!(", {content_type}")
            }
        )));
    }
    if content_type.starts_with("application/grpc-web-text") {
        return Err(WebError::NotGrpcWeb(format!(
            "{host} answered in gRPC-Web's text form, which Funnel doesn't read yet."
        )));
    }
    let headers: Vec<_> = head
        .iter()
        .map(|(k, v)| {
            (
                k.as_str().to_string(),
                String::from_utf8_lossy(v.as_bytes()).into_owned(),
            )
        })
        .collect();
    // Read up to the limit only (and the status frame): more would fill the memory.
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(failed)? {
        if body.len() + chunk.len() > max_bytes + STATUS_ROOM {
            let over = Status::resource_exhausted("The answer is more than the limit in Settings.");
            return Ok(WebReply {
                headers,
                result: Err(over),
            });
        }
        body.extend_from_slice(&chunk);
    }
    Ok(WebReply {
        headers,
        result: read(&head, &body, max_bytes),
    })
}

const DETAILS: base64::engine::GeneralPurpose = base64::engine::GeneralPurpose::new(
    &base64::alphabet::STANDARD,
    base64::engine::GeneralPurposeConfig::new()
        .with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent),
);

/// Room for the frame headers and the status frame after the message.
const STATUS_ROOM: usize = 64 * 1024;

/// `0`, the length in four bytes, the message.
fn frame(message: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(message.len() + 5);
    out.push(0);
    out.extend_from_slice(&(message.len() as u32).to_be_bytes());
    out.extend_from_slice(message);
    out
}

/// The first message and the status of a reply's body. The status is in the
/// frame flagged `0x80`, or in the HTTP headers when there was no message.
// tonic's own status, as its calls return it.
#[allow(clippy::result_large_err)]
fn read(head: &http::HeaderMap, body: &[u8], max_bytes: usize) -> Result<(Vec<u8>, MetadataMap), Status> {
    let mut message = None;
    let mut trailers = http::HeaderMap::new();
    let mut rest = body;
    while rest.len() >= 5 {
        let len = u32::from_be_bytes([rest[1], rest[2], rest[3], rest[4]]) as usize;
        let Some(payload) = rest.get(5..5 + len) else {
            return Err(Status::internal("The gRPC-Web reply was cut short."));
        };
        match rest[0] {
            0 if message.is_none() => message = Some(payload),
            0 => {}
            flag if flag & 0x80 != 0 => {
                for line in String::from_utf8_lossy(payload).lines() {
                    let Some((name, value)) = line.split_once(':') else {
                        continue;
                    };
                    let name = http::HeaderName::from_bytes(name.trim().to_ascii_lowercase().as_bytes());
                    if let (Ok(name), Ok(value)) = (name, http::HeaderValue::from_str(value.trim())) {
                        trailers.append(name, value);
                    }
                }
            }
            _ => return Err(Status::unimplemented("The gRPC-Web reply is compressed.")),
        }
        rest = &rest[5 + len..];
    }
    let mut said = if trailers.contains_key("grpc-status") {
        trailers.clone()
    } else {
        head.clone()
    };
    // tonic panics on details that aren't base64.
    if said
        .get(Status::GRPC_STATUS_DETAILS)
        .is_some_and(|v| DETAILS.decode(v.as_bytes()).is_err())
    {
        said.remove(Status::GRPC_STATUS_DETAILS);
    }
    match (Status::from_header_map(&said), message) {
        (Some(status), _) if status.code() != Code::Ok => Err(status),
        (_, Some(m)) if m.len() > max_bytes => Err(Status::resource_exhausted(format!(
            "The answer is {} bytes, more than the limit in Settings.",
            m.len()
        ))),
        (_, Some(m)) => Ok((m.to_vec(), MetadataMap::from_headers(trailers))),
        (Some(_), None) => Err(Status::internal("The server said OK but sent no message.")),
        (None, None) => Err(Status::unknown("The gRPC-Web reply has no status and no message.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(parts: &[(u8, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        for (flag, payload) in parts {
            out.push(*flag);
            out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
            out.extend_from_slice(payload);
        }
        out
    }

    #[test]
    fn a_reply_is_a_message_and_a_status_frame() {
        let none = http::HeaderMap::new();
        assert_eq!(frame(b"ab"), [0, 0, 0, 0, 2, b'a', b'b']);
        let ok = reply(&[(0, b"hi"), (0x80, b"grpc-status: 0\r\nx-took: 3\r\n")]);
        let (message, trailers) = read(&none, &ok, 100).unwrap();
        assert_eq!(message, b"hi");
        assert_eq!(trailers.get("x-took").unwrap(), "3");

        let refused = reply(&[(0x80, b"grpc-status:7\r\ngrpc-message:no%20entry\r\n")]);
        let status = read(&none, &refused, 100).unwrap_err();
        assert_eq!((status.code(), status.message()), (Code::PermissionDenied, "no entry"));

        // No frames at all: the status is in the HTTP headers.
        let mut head = http::HeaderMap::new();
        head.insert("grpc-status", "5".parse().unwrap());
        assert_eq!(read(&head, b"", 100).unwrap_err().code(), Code::NotFound);

        assert_eq!(read(&none, &ok, 1).unwrap_err().code(), Code::ResourceExhausted);
        assert_eq!(
            read(&none, &ok[..6], 100).unwrap_err().code(),
            Code::Internal,
            "cut short"
        );
        assert_eq!(
            read(&none, &reply(&[(1, b"zz")]), 100).unwrap_err().code(),
            Code::Unimplemented
        );
        assert_eq!(read(&none, b"", 100).unwrap_err().code(), Code::Unknown);

        let bad = reply(&[(0x80, b"grpc-status:3\r\ngrpc-status-details-bin:!!!\r\n")]);
        let status = read(&none, &bad, 100).unwrap_err();
        assert_eq!(status.code(), Code::InvalidArgument, "details that aren't base64");
        assert!(status.details().is_empty());
    }
}
