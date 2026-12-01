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
use tokio_tungstenite::tungstenite::http::{HeaderName, HeaderValue};
use tokio_tungstenite::tungstenite::Message;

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
        let mut request = url
            .as_str()
            .into_client_request()
            .map_err(|e| RequestError::InvalidTarget(format!("{url} is not a valid WebSocket URL ({e}).")))?;
        for (k, v) in headers {
            let name = HeaderName::from_bytes(k.as_bytes())
                .map_err(|_| RequestError::InvalidTarget(format!("\"{k}\" can't be a header name.")))?;
            let value = HeaderValue::from_str(&v).map_err(|_| {
                RequestError::InvalidTarget(format!(
                    "The value of header \"{k}\" has characters that can't be sent."
                ))
            })?;
            request.headers_mut().insert(name, value);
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
            .map_err(|e| RequestError::Unreachable {
                host,
                detail: error_chain(&e),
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
