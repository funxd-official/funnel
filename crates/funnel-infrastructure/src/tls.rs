//! The certificates gRPC and WebSocket accept: this computer's (a company's
//! own included, as for REST) and the public ones.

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
