//! Load test targets: one prepared request, sent many times over shared
//! connections (one keep-alive reqwest pool, or N gRPC channels).

use crate::grpc::{code_name, connect, DynamicCodec};
use crate::http::{map_error, multipart};
use crate::proto::{parse_message, ProtoxRegistry};
use async_trait::async_trait;
use funnel_application::ports::{LoadTarget, LoadTransport, PreparedBody, PreparedGrpc, PreparedHttp};
use funnel_domain::loadtest::CallResult;
use funnel_domain::url::host_of;
use funnel_domain::RequestError;
use prost_reflect::DynamicMessage;
use std::str::FromStr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use tonic::metadata::{MetadataKey, MetadataValue};
use tonic::transport::Channel;

pub struct NativeLoadTransport {
    registry: Arc<ProtoxRegistry>,
}

impl NativeLoadTransport {
    pub fn new(registry: Arc<ProtoxRegistry>) -> Self {
        Self { registry }
    }
}

#[async_trait]
impl LoadTransport for NativeLoadTransport {
    async fn http(&self, variants: Vec<PreparedHttp>) -> Result<Arc<dyn LoadTarget>, RequestError> {
        let first = variants
            .first()
            .ok_or_else(|| RequestError::Other("Nothing to send.".into()))?;
        let client = reqwest::Client::builder()
            .timeout(first.timeout)
            .redirect(if first.follow_redirects {
                reqwest::redirect::Policy::limited(5)
            } else {
                reqwest::redirect::Policy::none()
            })
            .danger_accept_invalid_certs(!first.verify_tls)
            .pool_max_idle_per_host(usize::MAX)
            .user_agent(concat!("Funnel/", env!("CARGO_PKG_VERSION"), " (load test)"))
            .build()
            .map_err(|e| RequestError::Other(crate::body::error_chain(&e)))?;
        let mut requests = Vec::new();
        for p in variants {
            let method = reqwest::Method::from_bytes(p.method.as_bytes())
                .map_err(|_| RequestError::InvalidTarget(format!("Unknown method {}", p.method)))?;
            let url = reqwest::Url::parse(&p.url)
                .map_err(|e| RequestError::InvalidTarget(format!("{} is not a valid URL ({e}).", p.url)))?;
            requests.push((method, url, p));
        }
        Ok(Arc::new(HttpTarget { client, requests }))
    }

    async fn grpc(&self, variants: Vec<PreparedGrpc>, connections: usize) -> Result<Arc<dyn LoadTarget>, RequestError> {
        let first = variants
            .first()
            .ok_or_else(|| RequestError::Other("Nothing to send.".into()))?;
        let method = self
            .registry
            .method(&first.proto_files, &first.service, &first.method)
            .map_err(RequestError::Proto)?;
        if method.is_client_streaming() || method.is_server_streaming() {
            return Err(RequestError::Other(
                "Load tests support unary methods; this one streams.".into(),
            ));
        }
        let mut calls = Vec::new();
        for p in &variants {
            let message = parse_message(method.input(), &p.message_json).map_err(|i| RequestError::Schema {
                line: i.line,
                message: i.message,
            })?;
            let metadata: Vec<_> = p
                .metadata
                .iter()
                .filter_map(|(k, v)| Some((MetadataKey::from_str(k).ok()?, MetadataValue::from_str(v).ok()?)))
                .collect();
            calls.push((message, metadata));
        }
        let mut channels = Vec::new();
        for _ in 0..connections.max(1) {
            channels.push(connect(&first.address, first.tls, first.timeout).await?);
        }
        let path = http::uri::PathAndQuery::from_str(&format!("/{}/{}", first.service, first.method))
            .map_err(|e| RequestError::InvalidTarget(e.to_string()))?;
        Ok(Arc::new(GrpcTarget {
            channels,
            next: AtomicUsize::new(0),
            calls,
            path,
            codec: DynamicCodec(method.output()),
            timeout: first.timeout,
            max_bytes: first.max_message_bytes,
            host: first.address.clone(),
        }))
    }
}

struct HttpTarget {
    client: reqwest::Client,
    requests: Vec<(reqwest::Method, reqwest::Url, PreparedHttp)>,
}

#[async_trait]
impl LoadTarget for HttpTarget {
    async fn hit(&self, variant: usize) -> CallResult {
        let (method, url, p) = &self.requests[variant % self.requests.len()];
        let mut builder = self.client.request(method.clone(), url.clone());
        for (k, v) in &p.headers {
            builder = builder.header(k, v);
        }
        builder = match &p.body {
            PreparedBody::None => builder,
            PreparedBody::Bytes(b) => builder.body(b.clone()),
            PreparedBody::Form(pairs) => builder.form(pairs),
            PreparedBody::Multipart(parts) => match multipart(parts.clone()).await {
                Ok(form) => builder.multipart(form),
                Err(e) => return CallResult::Failed(e.sentence()),
            },
        };
        let host = host_of(&p.url);
        let secs = p.timeout.as_secs() as u32;
        let resp = match builder.send().await {
            Ok(r) => r,
            Err(e) => return CallResult::Failed(map_error(&e, &host, secs).sentence()),
        };
        let status = resp.status();
        // The whole body counts: the time is until the last byte.
        if let Err(e) = resp.bytes().await {
            return CallResult::Failed(map_error(&e, &host, secs).sentence());
        }
        CallResult::Answered {
            status: format!("{} {}", status.as_u16(), status.canonical_reason().unwrap_or_default())
                .trim()
                .to_string(),
            ok: status.is_success() || status.is_redirection(),
        }
    }
}

/// gRPC metadata, parsed once.
type Metadata = Vec<(
    MetadataKey<tonic::metadata::Ascii>,
    MetadataValue<tonic::metadata::Ascii>,
)>;

struct GrpcTarget {
    channels: Vec<Channel>,
    next: AtomicUsize,
    /// One message (and metadata) per data row.
    calls: Vec<(DynamicMessage, Metadata)>,
    path: http::uri::PathAndQuery,
    codec: DynamicCodec,
    timeout: std::time::Duration,
    max_bytes: usize,
    host: String,
}

#[async_trait]
impl LoadTarget for GrpcTarget {
    async fn hit(&self, variant: usize) -> CallResult {
        let channel = self.channels[self.next.fetch_add(1, Ordering::Relaxed) % self.channels.len()].clone();
        let mut client = tonic::client::Grpc::new(channel)
            .max_decoding_message_size(self.max_bytes)
            .max_encoding_message_size(self.max_bytes);
        if let Err(e) = client.ready().await {
            return CallResult::Failed(
                RequestError::Unreachable {
                    host: self.host.clone(),
                    detail: crate::body::error_chain(&e),
                }
                .sentence(),
            );
        }
        let (message, metadata) = &self.calls[variant % self.calls.len()];
        let mut request = tonic::Request::new(message.clone());
        for (k, v) in metadata {
            request.metadata_mut().insert(k.clone(), v.clone());
        }
        match tokio::time::timeout(
            self.timeout,
            client.unary(request, self.path.clone(), self.codec.clone()),
        )
        .await
        {
            Err(_) => CallResult::Failed(
                RequestError::Timeout {
                    after_secs: self.timeout.as_secs() as u32,
                }
                .sentence(),
            ),
            Ok(Ok(_)) => CallResult::Answered {
                status: "OK".into(),
                ok: true,
            },
            Ok(Err(status)) => CallResult::Answered {
                status: code_name(status.code()),
                ok: false,
            },
        }
    }
}
