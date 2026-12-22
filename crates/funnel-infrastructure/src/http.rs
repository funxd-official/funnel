use crate::body::{display_text, error_chain};
use async_trait::async_trait;
use funnel_application::ports::{HttpTransport, Phase, PreparedBody, PreparedHttp, PreparedPart, ProgressSink};
use funnel_domain::url::host_of;
use funnel_domain::{RequestError, Response, ResponseStatus, Timing};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Instant;

/// HTTP/1.1 + HTTP/2 over rustls.
#[derive(Default)]
pub struct ReqwestHttpTransport {
    /// By (follow redirects, verify TLS, HTTP/1.1 only): building one reads the system's
    /// certificates, which takes a fifth of a second.
    clients: Mutex<HashMap<(bool, bool, bool), reqwest::Client>>,
}

impl ReqwestHttpTransport {
    fn client(&self, follow_redirects: bool, verify_tls: bool, http1: bool) -> Result<reqwest::Client, RequestError> {
        let mut clients = self.clients.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(c) = clients.get(&(follow_redirects, verify_tls, http1)) {
            return Ok(c.clone());
        }
        let mut builder = reqwest::Client::builder();
        if http1 {
            builder = builder.http1_only();
        }
        let client = builder
            .redirect(if follow_redirects {
                reqwest::redirect::Policy::limited(5)
            } else {
                reqwest::redirect::Policy::none()
            })
            // It would tell the next host this URL, API key included.
            .referer(false)
            .danger_accept_invalid_certs(!verify_tls)
            // Every send connects anew, so its timing says what it took.
            .pool_max_idle_per_host(0)
            .user_agent(concat!("Funnel/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| RequestError::Other(error_chain(&e)))?;
        clients.insert((follow_redirects, verify_tls, http1), client.clone());
        Ok(client)
    }
}

/// A bigger body is not read: it would fill the memory.
const BODY_LIMIT: usize = 200 * 1024 * 1024;

/// The whole body, unless it's over `limit`.
async fn read_body(
    mut resp: reqwest::Response,
    limit: usize,
    host: &str,
    timeout_secs: u32,
) -> Result<Vec<u8>, RequestError> {
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| map_error(e, host, timeout_secs))? {
        if body.len() + chunk.len() > limit {
            return Err(RequestError::Other(format!(
                "The response is over {} MB, so Funnel stopped reading it. Use Copy as cURL to download it.",
                limit / 1024 / 1024
            )));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

#[async_trait]
impl HttpTransport for ReqwestHttpTransport {
    async fn send(&self, p: PreparedHttp, progress: ProgressSink) -> Result<Response, RequestError> {
        let host = host_of(&p.url);
        let timeout_secs = p.timeout.as_secs() as u32;
        // HTTP/2 has no Host header: the request's own would be lost.
        let own_host = p.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("host"));
        let client = self.client(p.follow_redirects, p.verify_tls, own_host)?;
        let method = reqwest::Method::from_bytes(p.method.as_bytes())
            .map_err(|_| RequestError::InvalidTarget(format!("Unknown method {}", p.method)))?;
        let url = reqwest::Url::parse(&p.url)
            .map_err(|e| RequestError::InvalidTarget(format!("{} is not a valid URL ({e}).", p.url)))?;

        let mut builder = client.request(method, url).timeout(p.timeout);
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
        let bytes = read_body(resp, BODY_LIMIT, &host, timeout_secs).await?;
        let total = ms(started);
        phase("Reading body", Some(total - ttfb));

        let content_type = headers.iter().find(|(k, _)| k == "content-type");
        let (body, truncated) = display_text(&bytes, content_type.map_or("", |(_, v)| v));
        Ok(Response {
            status: ResponseStatus::Http {
                code: status.as_u16(),
                reason: status.canonical_reason().unwrap_or_default().to_string(),
            },
            headers,
            trailers: Vec::new(),
            body,
            size_bytes: bytes.len(),
            raw: bytes.into(),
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
    let failed = crate::tls::connect_error(host.to_string(), detail.clone());
    if matches!(failed, RequestError::Tls { .. }) {
        return failed;
    }
    let lower = detail.to_ascii_lowercase();
    if lower.contains("network is unreachable") || lower.contains("no route to host") {
        return RequestError::Offline { host: host.to_string() };
    }
    if lower.contains("message head is too large") || lower.contains("too many headers") {
        return RequestError::Other(format!(
            "{host} answered, but with more headers than Funnel can read (100 at most), \
             or headers too large to read."
        ));
    }
    if lower.contains(" parsed") {
        return RequestError::Other(format!(
            "{host} answered, but not with HTTP that Funnel can read ({}).",
            detail.rsplit(": ").next().unwrap_or(&detail)
        ));
    }
    if e.is_connect() || e.is_request() {
        return failed;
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
    async fn a_body_over_the_limit_is_not_read_into_memory() {
        let of = |n: usize| reqwest::Response::from(http::Response::new(vec![b'x'; n]));
        assert_eq!(read_body(of(10), 10, "h", 1).await.unwrap().len(), 10);
        assert!(read_body(of(11), 10, "h", 1).await.is_err());
    }

    #[tokio::test]
    async fn a_closed_port_is_not_a_tls_problem_whatever_the_url_says() {
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/tls/certificates", free.local_addr().unwrap());
        drop(free);
        let e = reqwest::get(url).await.unwrap_err();
        let mapped = map_error(e, "h", 1);
        assert!(matches!(mapped, RequestError::Unreachable { .. }), "{mapped:?}");
    }

    /// 120 header lines: hyper stops at 100. The server answered, so it's
    /// not "Can't connect".
    #[tokio::test]
    async fn too_many_response_headers_say_so() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let _ = s.read(&mut [0; 4096]);
            let mut head = String::from("HTTP/1.1 200 OK\r\ncontent-length: 0\r\n");
            for i in 0..120 {
                head += &format!("x-h{i}: {i}\r\n");
            }
            s.write_all((head + "\r\n").as_bytes()).unwrap();
        });
        let e = reqwest::get(url).await.unwrap_err();
        let mapped = map_error(e, "h", 1);
        assert!(
            matches!(&mapped, RequestError::Other(m) if m.contains("more headers")),
            "{mapped:?} / {}",
            mapped.sentence()
        );
    }

    #[tokio::test]
    async fn an_answer_that_is_not_http_is_not_a_failed_connection() {
        for answer in [
            "NOT HTTP AT ALL\r\n\r\n",
            "HTTP/1.1 200 OK\r\nContent-Length: 99999999999999999999999\r\n\r\nhi",
        ] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/", listener.local_addr().unwrap());
            std::thread::spawn(move || {
                let (mut s, _) = listener.accept().unwrap();
                let _ = s.read(&mut [0; 4096]);
                s.write_all(answer.as_bytes()).unwrap();
            });
            let mapped = map_error(reqwest::get(url).await.unwrap_err(), "h", 1);
            assert!(
                matches!(&mapped, RequestError::Other(m) if m.contains("not with HTTP")),
                "{answer}: {mapped:?}"
            );
        }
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
            let resp = ReqwestHttpTransport::default()
                .send(request, Arc::new(|_| {}))
                .await
                .unwrap();
            assert!(resp.raw[..] == sent[..], "{} bytes", sent.len());
        }
    }

    /// `{"a":1}`, compressed by Node's zlib.
    #[tokio::test]
    async fn compressed_bodies_are_opened() {
        let brotli = b"\x0b\x03\x80{\"a\":1}\x03".to_vec();
        let deflate = b"\x78\x9c\xab\x56\x4a\x54\xb2\x32\xac\x05\x00\x08\x2a\x02\x09".to_vec();
        for (encoding, body) in [("br", brotli), ("deflate", deflate)] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/", listener.local_addr().unwrap());
            std::thread::spawn(move || {
                let (mut s, _) = listener.accept().unwrap();
                let _ = s.read(&mut [0; 4096]);
                let head = format!(
                    "HTTP/1.1 200 OK\r\ncontent-encoding: {encoding}\r\ncontent-length: {}\r\n\r\n",
                    body.len()
                );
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
            let sent = ReqwestHttpTransport::default().send(request, Arc::new(|_| {})).await;
            assert_eq!(sent.unwrap().raw[..], *b"{\"a\":1}", "{encoding}");
        }
    }

    /// The URL before a redirect can hold an API key; the next host must not
    /// see it, sent once or in a load test.
    #[tokio::test]
    async fn a_redirect_does_not_tell_where_it_came_from() {
        use funnel_application::ports::LoadTransport;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = std::thread::spawn(move || {
            let mut redirected = Vec::new();
            while redirected.len() < 2 {
                let (mut s, _) = listener.accept().unwrap();
                let mut buf = [0; 4096];
                let n = s.read(&mut buf).unwrap();
                let head = String::from_utf8_lossy(&buf[..n]).to_lowercase();
                let reply = if head.starts_with("get /next") {
                    redirected.push(head);
                    "HTTP/1.1 200 OK\r\n".to_string()
                } else {
                    format!("HTTP/1.1 302 Found\r\nlocation: http://localhost:{port}/next\r\n")
                };
                let end = "content-length: 0\r\nconnection: close\r\n\r\n";
                s.write_all((reply + end).as_bytes()).unwrap();
            }
            redirected
        });
        let request = || PreparedHttp {
            method: "GET".into(),
            url: format!("http://127.0.0.1:{port}/?api_key=k"),
            headers: Vec::new(),
            body: PreparedBody::None,
            timeout: std::time::Duration::from_secs(10),
            follow_redirects: true,
            verify_tls: true,
        };
        ReqwestHttpTransport::default()
            .send(request(), Arc::new(|_| {}))
            .await
            .unwrap();
        let load = crate::NativeLoadTransport::new(Default::default());
        load.http(vec![request()]).await.unwrap().hit(0).await;
        for head in seen.join().unwrap() {
            assert!(!head.contains("api_key"), "{head}");
        }
    }
}
