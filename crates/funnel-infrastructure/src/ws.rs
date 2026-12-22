use crate::body::error_chain;
use async_trait::async_trait;
use funnel_application::ports::{WsConnection, WsEvent, WsEventSink, WsTransport};
use funnel_domain::url::host_of;
use funnel_domain::RequestError;
use futures_util::{SinkExt, StreamExt};
use std::time::{Duration, Instant};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::{HeaderName, HeaderValue, Response};
use tokio_tungstenite::tungstenite::{Error, Message};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const PER_ADDRESS_TIMEOUT: Duration = Duration::from_secs(4);
const PING_EVERY: Duration = Duration::from_secs(15);
const SEND_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Default)]
pub struct TungsteniteWsTransport;

/// Resolve and connect with IPv4 first and a short timeout per address.
/// `connect_async` tries addresses in order with the OS timeout, which can
/// stall for over a minute on networks with broken IPv6.
async fn connect_tcp(uri: &tokio_tungstenite::tungstenite::http::Uri) -> Result<TcpStream, String> {
    let host = uri.host().ok_or("The URL has no host.")?.trim_matches(['[', ']']);
    let port = uri
        .port_u16()
        .unwrap_or(if uri.scheme_str() == Some("wss") { 443 } else { 80 });
    let mut addrs: Vec<_> = tokio::net::lookup_host((host, port))
        .await
        .map_err(|e| format!("Can't resolve {host}: {e}"))?
        .collect();
    addrs.sort_by_key(|a| a.is_ipv6());
    let mut last = format!("No addresses found for {host}");
    for addr in addrs {
        match tokio::time::timeout(PER_ADDRESS_TIMEOUT, TcpStream::connect(addr)).await {
            Ok(Ok(stream)) => return Ok(stream),
            Ok(Err(e)) => last = format!("{addr}: {e}"),
            Err(_) => last = format!("{addr}: timed out"),
        }
    }
    Err(last)
}

/// The server answered, but not with a WebSocket: a 401, a redirect…
fn refused(answer: &Response<Option<Vec<u8>>>) -> RequestError {
    let status = answer.status();
    let mut text = format!(
        "The server answered {} {} instead of opening a WebSocket.",
        status.as_u16(),
        status.canonical_reason().unwrap_or_default()
    );
    if let Some(to) = answer.headers().get("location").and_then(|v| v.to_str().ok()) {
        text += &format!(" It points to {to}.");
    }
    let body = String::from_utf8_lossy(answer.body().as_deref().unwrap_or_default());
    let body: String = body.trim().chars().take(300).collect();
    if !body.is_empty() {
        text += &format!(" It said: {body}");
    }
    RequestError::Other(text)
}

enum Command {
    Text(String),
    Close,
}

struct Connection {
    tx: mpsc::UnboundedSender<Command>,
}

impl WsConnection for Connection {
    fn send_text(&self, text: String) -> Result<(), String> {
        self.tx
            .send(Command::Text(text))
            .map_err(|_| "The connection is closed.".to_string())
    }

    fn close(&self) {
        let _ = self.tx.send(Command::Close);
    }
}

#[async_trait]
impl WsTransport for TungsteniteWsTransport {
    async fn connect(
        &self,
        url: String,
        headers: Vec<(String, String)>,
        events: WsEventSink,
    ) -> Result<Box<dyn WsConnection>, RequestError> {
        let host = host_of(&url);
        // Spaces and letters like `é` are encoded, as for REST.
        let sent = reqwest::Url::parse(&url).map_or_else(|_| url.clone(), String::from);
        let mut request = sent
            .as_str()
            .into_client_request()
            .map_err(|e| RequestError::InvalidTarget(format!("{url} is not a valid WebSocket URL ({e}).")))?;
        for (i, (k, v)) in headers.iter().enumerate() {
            let name = HeaderName::from_bytes(k.as_bytes())
                .map_err(|_| RequestError::InvalidTarget(format!("\"{k}\" can't be a header name.")))?;
            let value = HeaderValue::from_str(v).map_err(|_| {
                RequestError::InvalidTarget(format!(
                    "The value of header \"{k}\" has characters that can't be sent."
                ))
            })?;
            if headers[..i].iter().any(|(earlier, _)| earlier.eq_ignore_ascii_case(k)) {
                request.headers_mut().append(name, value);
            } else {
                request.headers_mut().insert(name, value);
            }
        }

        let tcp = connect_tcp(request.uri())
            .await
            .map_err(|detail| RequestError::Unreachable {
                host: host.clone(),
                detail,
            })?;
        let handshake =
            tokio_tungstenite::client_async_tls_with_config(request, tcp, None, Some(crate::tls::connector()));
        let (stream, _) = tokio::time::timeout(CONNECT_TIMEOUT, handshake)
            .await
            .map_err(|_| RequestError::Timeout {
                after_secs: CONNECT_TIMEOUT.as_secs() as u32,
            })?
            .map_err(|e| match e {
                Error::Http(answer) => refused(&answer),
                e => crate::tls::connect_error(host, error_chain(&e)),
            })?;
        let (mut write, mut read) = stream.split();
        let (tx, mut rx) = mpsc::unbounded_channel::<Command>();
        events(WsEvent::Opened);

        tokio::spawn(async move {
            let mut ping_sent: Option<Instant> = None;
            let mut ping = tokio::time::interval(PING_EVERY);
            ping.tick().await;
            loop {
                tokio::select! {
                    incoming = read.next() => match incoming {
                        Some(Ok(Message::Text(text))) => events(WsEvent::Received {
                            text: text.to_string(),
                            binary: false,
                            at: chrono::Local::now(),
                        }),
                        Some(Ok(Message::Binary(bytes))) => events(WsEvent::Received {
                            text: String::from_utf8(bytes.to_vec())
                                .unwrap_or_else(|e| format!("<{} bytes binary>", e.as_bytes().len())),
                            binary: true,
                            at: chrono::Local::now(),
                        }),
                        Some(Ok(Message::Pong(_))) => {
                            if let Some(sent) = ping_sent.take() {
                                events(WsEvent::Pong { rtt_ms: sent.elapsed().as_secs_f64() * 1000.0 });
                            }
                        }
                        Some(Ok(Message::Close(frame))) => {
                            let reason = frame
                                .map(|f| format!("Server closed ({}) {}", u16::from(f.code), f.reason))
                                .unwrap_or_else(|| "Server closed the connection".into());
                            events(WsEvent::Closed { reason: reason.trim().to_string() });
                            break;
                        }
                        Some(Ok(_)) => {}
                        Some(Err(e)) => {
                            events(WsEvent::Error(error_chain(&e)));
                            events(WsEvent::Closed { reason: "Connection lost".into() });
                            break;
                        }
                        None => {
                            events(WsEvent::Closed { reason: "Connection ended".into() });
                            break;
                        }
                    },
                    command = rx.recv() => match command {
                        Some(Command::Text(text)) => {
                            match tokio::time::timeout(SEND_TIMEOUT, write.send(Message::Text(text))).await {
                                Ok(Ok(())) => {}
                                Ok(Err(e)) => events(WsEvent::Error(error_chain(&e))),
                                Err(_) => {
                                    events(WsEvent::Closed { reason: format!("The server stopped taking messages for {} s", SEND_TIMEOUT.as_secs()) });
                                    break;
                                }
                            }
                        }
                        Some(Command::Close) | None => {
                            // A server that stops reading can't keep Disconnect waiting.
                            let _ = tokio::time::timeout(Duration::from_secs(2), write.send(Message::Close(None))).await;
                            events(WsEvent::Closed { reason: "Disconnected".into() });
                            break;
                        }
                    },
                    _ = ping.tick() => {
                        // The last ping got no pong in 15 s: the line is dead (no FIN ever came).
                        if ping_sent.is_some() {
                            events(WsEvent::Closed { reason: format!("No answer from the server for {} s", PING_EVERY.as_secs()) });
                            break;
                        }
                        ping_sent = Some(Instant::now());
                        let _ = tokio::time::timeout(SEND_TIMEOUT, write.send(Message::Ping(Vec::new()))).await;
                    }
                }
            }
        });

        Ok(Box::new(Connection { tx }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::sync::Arc;

    #[tokio::test]
    async fn a_refusal_says_what_the_server_said_and_any_url_is_sent_encoded() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("ws://{}/é b?q=ü", listener.local_addr().unwrap());
        let asked = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = [0; 4096];
            let n = s.read(&mut buf).unwrap();
            s.write_all(b"HTTP/1.1 401 Unauthorized\r\ncontent-length: 9\r\nconnection: close\r\n\r\nbad token")
                .unwrap();
            String::from_utf8_lossy(&buf[..n]).into_owned()
        });
        let twice = vec![
            ("X-M".to_string(), "a".to_string()),
            ("x-m".to_string(), "b".to_string()),
        ];
        let result = TungsteniteWsTransport.connect(url, twice, Arc::new(|_| {})).await;
        let said = result.err().unwrap().sentence();
        assert!(
            said.contains("401 Unauthorized") && said.contains("bad token"),
            "{said}"
        );
        let asked = asked.join().unwrap();
        assert!(asked.starts_with("GET /%C3%A9%20b?q=%C3%BC HTTP/1.1"));
        assert_eq!(
            asked.to_lowercase().matches("x-m: ").count(),
            2,
            "a name on two rows: {asked}"
        );
    }
}
