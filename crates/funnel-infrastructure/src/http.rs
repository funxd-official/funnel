use crate::body::{display_text, error_chain};
use async_trait::async_trait;
use funnel_application::ports::{HttpTransport, Phase, PreparedBody, PreparedHttp, PreparedPart, ProgressSink};
use funnel_domain::url::host_of;
use funnel_domain::{RequestError, Response, ResponseStatus, Timing};
use std::time::Instant;

/// HTTP/1.1 + HTTP/2 over rustls.
#[derive(Default)]
pub struct ReqwestHttpTransport;

#[async_trait]
impl HttpTransport for ReqwestHttpTransport {
    async fn send(&self, p: PreparedHttp, progress: ProgressSink) -> Result<Response, RequestError> {
        let host = host_of(&p.url);
        let timeout_secs = p.timeout.as_secs() as u32;
        let client = reqwest::Client::builder()
            .timeout(p.timeout)
            .redirect(if p.follow_redirects {
                reqwest::redirect::Policy::limited(5)
            } else {
                reqwest::redirect::Policy::none()
            })
            .danger_accept_invalid_certs(!p.verify_tls)
            .user_agent(concat!("Funnel/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| RequestError::Other(error_chain(&e)))?;

        let method = reqwest::Method::from_bytes(p.method.as_bytes())
            .map_err(|_| RequestError::InvalidTarget(format!("Unknown method {}", p.method)))?;
        let url = reqwest::Url::parse(&p.url)
            .map_err(|e| RequestError::InvalidTarget(format!("{} is not a valid URL ({e}).", p.url)))?;

        let mut builder = client.request(method, url);
        for (k, v) in &p.headers {
            builder = builder.header(k, v);
        }
        builder = match p.body {
            PreparedBody::None => builder,
            PreparedBody::Bytes(b) => builder.body(b),
            PreparedBody::Form(pairs) => builder.form(&pairs),
            PreparedBody::Multipart(parts) => builder.multipart(multipart(parts).await?),
        };

        let started = Instant::now();
        let phase = |name: &str, done_ms: Option<f64>| {
            progress(Phase {
                name: name.into(),
                done_ms,
            })
        };
        phase("Waiting for response", None);
        let resp = builder.send().await.map_err(|e| map_error(e, &host, timeout_secs))?;
        let ttfb = ms(started);
        phase("Waiting for response", Some(ttfb));

        let status = resp.status();
        let headers: Vec<(String, String)> = resp
            .headers()
            .iter()
            .map(|(k, v)| {
                (
                    k.as_str().to_string(),
                    String::from_utf8_lossy(v.as_bytes()).into_owned(),
                )
            })
            .collect();

        phase("Reading body", None);
        let bytes = resp.bytes().await.map_err(|e| map_error(e, &host, timeout_secs))?;
        let total = ms(started);
        phase("Reading body", Some(total - ttfb));

        let (body, truncated) = display_text(&bytes);
        Ok(Response {
            status: ResponseStatus::Http {
                code: status.as_u16(),
                reason: status.canonical_reason().unwrap_or_default().to_string(),
            },
            headers,
            trailers: Vec::new(),
            body,
            raw: bytes[..].into(),
            size_bytes: bytes.len(),
            truncated,
            timing: Timing {
                total_ms: total,
                phases: vec![
                    ("Connect, TLS & first byte".into(), ttfb),
                    ("Download".into(), total - ttfb),
                ],
            },
        })
    }
}

pub(crate) async fn multipart(parts: Vec<PreparedPart>) -> Result<reqwest::multipart::Form, RequestError> {
    let mut form = reqwest::multipart::Form::new();
    for part in parts {
        form = match part {
            PreparedPart::Text { name, value } => form.text(name, value),
            PreparedPart::File { name, path } => {
                // No file on this computer (none picked yet, or the shared
                // collection named one outside the workspace): say so plainly.
                if path.as_os_str().is_empty() {
                    return Err(RequestError::Other(format!(
                        "Choose a file for \"{name}\" in Body › Multipart: none is set on this computer."
                    )));
                }
                let data = tokio::fs::read(&path)
                    .await
                    .map_err(|e| RequestError::Other(format!("Can't read {}: {e}", path.display())))?;
                let file_name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "file".into());
                form.part(name, reqwest::multipart::Part::bytes(data).file_name(file_name))
            }
        };
    }
    Ok(form)
}

pub(crate) fn map_error(e: reqwest::Error, host: &str, timeout_secs: u32) -> RequestError {
    // The URL's own words (`/certificates`) say nothing about what failed.
    let e = e.without_url();
    let detail = error_chain(&e);
    if e.is_timeout() {
        return RequestError::Timeout {
            after_secs: timeout_secs,
        };
    }
    let lower = detail.to_ascii_lowercase();
    if lower.contains("certificate") || lower.contains("tls") || lower.contains("handshake") {
        return RequestError::Tls {
            host: host.to_string(),
            detail,
        };
    }
    if lower.contains("network is unreachable") || lower.contains("no route to host") {
        return RequestError::Offline { host: host.to_string() };
    }
    if e.is_connect() || e.is_request() {
        return RequestError::Unreachable {
            host: host.to_string(),
            detail,
        };
    }
    RequestError::Other(detail)
}

fn ms(since: Instant) -> f64 {
    since.elapsed().as_secs_f64() * 1000.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::sync::Arc;

    #[tokio::test]
    async fn a_closed_port_is_not_a_tls_problem_whatever_the_url_says() {
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/tls/certificates", free.local_addr().unwrap());
        drop(free);
        let e = reqwest::get(url).await.unwrap_err();
        let mapped = map_error(e, "h", 1);
        assert!(matches!(mapped, RequestError::Unreachable { .. }), "{mapped:?}");
    }

    /// What the server sent is kept byte for byte, whatever is shown.
    #[tokio::test]
    async fn the_body_is_kept_as_received() {
        let big = vec![b'x'; funnel_domain::Settings::DISPLAY_LIMIT_BYTES + 1];
        for sent in [
            b"\x89PNG\r\n\x1a\n\xff\x00".to_vec(),
            br#"{"b":1,"a":12345678901234567890123}"#.to_vec(),
            big,
        ] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/", listener.local_addr().unwrap());
            let body = sent.clone();
            std::thread::spawn(move || {
                let (mut s, _) = listener.accept().unwrap();
                let _ = s.read(&mut [0; 4096]);
                let head = format!("HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n", body.len());
                s.write_all(head.as_bytes()).unwrap();
                s.write_all(&body).unwrap();
            });
            let request = PreparedHttp {
                method: "GET".into(),
                url,
                headers: Vec::new(),
                body: PreparedBody::None,
                timeout: std::time::Duration::from_secs(10),
                follow_redirects: false,
                verify_tls: true,
            };
            let resp = ReqwestHttpTransport.send(request, Arc::new(|_| {})).await.unwrap();
            assert!(resp.raw[..] == sent[..], "{} bytes", sent.len());
        }
    }
}
