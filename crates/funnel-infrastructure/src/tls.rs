//! The certificates gRPC and WebSocket accept: this computer's (a company's
//! own included, as for REST) and the public ones.

use funnel_domain::RequestError;
use std::sync::{Arc, OnceLock};
use tokio_tungstenite::Connector;

/// Read once: asking the system for them takes a fifth of a second.
pub(crate) fn roots() -> &'static rustls::RootCertStore {
    static ROOTS: OnceLock<rustls::RootCertStore> = OnceLock::new();
    ROOTS.get_or_init(|| {
        let mut roots = rustls::RootCertStore::empty();
        roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        roots
    })
}

/// An HTTP client that trusts this computer's certificates, built from
/// `make`. If those can't be read (SSL_CERT_FILE names a file with no usable
/// certificate), reqwest refuses to build, so the client trusts `roots()`
/// instead: whatever could be read, plus the public ones. The app still opens.
pub(crate) fn http_client(make: impl Fn() -> reqwest::ClientBuilder) -> reqwest::Client {
    make()
        .tls_built_in_native_certs(true)
        .build()
        .or_else(|_| with_roots(make()))
        .or_else(|_| make().tls_built_in_root_certs(false).build())
        .unwrap_or_default()
}

fn with_roots(builder: reqwest::ClientBuilder) -> reqwest::Result<reqwest::Client> {
    let mut config = rustls::ClientConfig::builder()
        .with_root_certificates(roots().clone())
        .with_no_client_auth();
    config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    builder.use_preconfigured_tls(config).build()
}

pub(crate) fn connector() -> Connector {
    static CONFIG: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
    let config = CONFIG.get_or_init(|| {
        Arc::new(
            rustls::ClientConfig::builder()
                .with_root_certificates(roots().clone())
                .with_no_client_auth(),
        )
    });
    Connector::Rustls(config.clone())
}

/// Why a connection failed, by what the error says: TLS, or no server there.
pub(crate) fn connect_error(host: String, detail: String) -> RequestError {
    let lower = detail.to_ascii_lowercase();
    // An alert is the server's refusal; InvalidContentType, a server without TLS.
    let tls = ["certificate", "tls", "handshake", "fatal alert", "invalidcontenttype"];
    if tls.iter().any(|w| lower.contains(w)) {
        RequestError::Tls { host, detail }
    } else {
        RequestError::Unreachable { host, detail }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fallback_client_builds_with_the_roots_that_could_be_read() {
        // What the app uses when SSL_CERT_FILE leaves no system certificates.
        assert!(with_roots(reqwest::Client::builder()).is_ok());
    }

    #[test]
    fn a_tls_failure_is_told_from_no_server() {
        for (detail, tls) in [
            ("IO error: invalid peer certificate: UnknownIssuer", true),
            ("transport error: received fatal alert: ProtocolVersion", true),
            (
                "client error (Connect): received corrupt message of type InvalidContentType",
                true,
            ),
            ("tcp connect error: Connection refused (os error 61)", false),
            ("dns error: failed to lookup address information", false),
        ] {
            let error = connect_error("h".into(), detail.into());
            assert_eq!(matches!(error, RequestError::Tls { .. }), tls, "{detail}");
        }
    }

    /// A server without TLS, asked for TLS by all three.
    #[tokio::test]
    async fn every_protocol_says_it_is_tls() {
        use funnel_application::ports::{HttpTransport, PreparedBody, PreparedHttp, WsTransport};
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let host = listener.local_addr().unwrap().to_string();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut s = stream.unwrap();
                let _ = s.read(&mut [0; 4096]);
                let _ = s.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n");
            }
        });
        let wait = std::time::Duration::from_secs(10);
        let request = PreparedHttp {
            method: "GET".into(),
            url: format!("https://{host}/"),
            headers: Vec::new(),
            body: PreparedBody::None,
            timeout: wait,
            follow_redirects: false,
            verify_tls: true,
        };
        let rest = crate::ReqwestHttpTransport::default();
        let ws = crate::TungsteniteWsTransport;
        let errors = [
            rest.send(request, Arc::new(|_| {})).await.err(),
            ws.connect(format!("wss://{host}/"), Vec::new(), Arc::new(|_| {}))
                .await
                .err(),
            crate::grpc::connect(&host, true, wait).await.err(),
        ];
        for e in errors {
            assert!(matches!(e, Some(RequestError::Tls { .. })), "{e:?}");
        }
    }
}
