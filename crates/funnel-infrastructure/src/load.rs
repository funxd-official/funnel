//! Load test targets: one prepared request, sent many times over shared
//! connections (one keep-alive reqwest pool, or N gRPC channels).

use crate::grpc::{code_name, connect, metadata, request, timed_out, to_json, DynamicCodec};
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
use std::sync::{Arc, OnceLock};
use tonic::metadata::MetadataMap;
use tonic::transport::Channel;

/// A sample body is cut here: it is read by a person, not measured.
const SAMPLE_BYTES: usize = 16 * 1024;

/// The first success and the first failure, as the server sent them. Only
/// those two calls keep their body, so the run isn't slowed.
#[derive(Default)]
struct Samples {
    ok: OnceLock<(String, String)>,
    failed: OnceLock<(String, String)>,
}

impl Samples {
    fn slot(&self, ok: bool) -> &OnceLock<(String, String)> {
        if ok {
            &self.ok
        } else {
            &self.failed
        }
    }

    fn wants(&self, ok: bool) -> bool {
        self.slot(ok).get().is_none()
    }

    fn keep(&self, ok: bool, status: &str, body: impl FnOnce() -> String) {
        if self.wants(ok) {
            let mut body = body();
            if body.len() > SAMPLE_BYTES {
                let mut end = SAMPLE_BYTES;
                while !body.is_char_boundary(end) {
                    end -= 1;
                }
                body.truncate(end);
                body.push_str("\n… (cut)");
            }
            let _ = self.slot(ok).set((status.to_string(), body));
        }
    }

    fn list(&self) -> Vec<(String, String)> {
        [&self.ok, &self.failed]
            .into_iter()
            .filter_map(|s| s.get().cloned())
            .collect()
    }
}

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
            // It would tell the next host this URL, API key included.
            .referer(false)
            .danger_accept_invalid_certs(!first.verify_tls)
            // One connection per worker, as oha does; HTTP/2 would share one.
            .http1_only()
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
        Ok(Arc::new(HttpTarget {
            client,
            requests,
            samples: Samples::default(),
        }))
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
            let metadata = metadata(&p.metadata)?;
            calls.push((message, metadata));
        }
        // A server set or remembered to take gRPC-Web: every call is one POST.
        // (Auto doesn't find that out here; a normal send does, once.)
        if first.transport == funnel_domain::request::GrpcTransportKind::GrpcWeb {
            return Ok(Arc::new(WebTarget {
                client: crate::grpc_web::client(true)?,
                url: crate::grpc_web::url(&first.address, first.tls, &first.service, &first.method),
                calls: calls
                    .into_iter()
                    .map(|(m, md)| (prost::Message::encode_to_vec(&m), md))
                    .collect(),
                timeout: first.timeout,
                max_bytes: first.max_message_bytes,
                host: first.address.clone(),
                output: method.output(),
                samples: Samples::default(),
            }));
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
            samples: Samples::default(),
        }))
    }
}

struct HttpTarget {
    client: reqwest::Client,
    requests: Vec<(reqwest::Method, reqwest::Url, PreparedHttp)>,
    samples: Samples,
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
        let mut resp = match builder.send().await {
            Ok(r) => r,
            Err(e) => return CallResult::Failed(map_error(e, &host, secs).sentence()),
        };
        let status = resp.status();
        let ok = status.is_success() || status.is_redirection();
        let label = format!("{} {}", status.as_u16(), status.canonical_reason().unwrap_or_default())
            .trim()
            .to_string();
        let mut sample = self.samples.wants(ok).then(Vec::new);
        // The whole body counts: the time is until the last byte.
        loop {
            match resp.chunk().await {
                Ok(Some(chunk)) => {
                    if let Some(kept) = sample.as_mut().filter(|k| k.len() <= SAMPLE_BYTES) {
                        kept.extend_from_slice(&chunk);
                    }
                }
                Ok(None) => break,
                Err(e) => return CallResult::Failed(map_error(e, &host, secs).sentence()),
            }
        }
        if let Some(kept) = sample {
            self.samples
                .keep(ok, &label, || String::from_utf8_lossy(&kept).into_owned());
        }
        CallResult::Answered { status: label, ok }
    }

    fn samples(&self) -> Vec<(String, String)> {
        self.samples.list()
    }
}

struct WebTarget {
    client: reqwest::Client,
    url: String,
    /// One message (and metadata) per data row.
    calls: Vec<(Vec<u8>, MetadataMap)>,
    timeout: std::time::Duration,
    max_bytes: usize,
    host: String,
    output: prost_reflect::MessageDescriptor,
    samples: Samples,
}

#[async_trait]
impl LoadTarget for WebTarget {
    async fn hit(&self, variant: usize) -> CallResult {
        let (message, metadata) = &self.calls[variant % self.calls.len()];
        let sent = crate::grpc_web::call(
            &self.client,
            &self.url,
            &self.host,
            metadata.clone(),
            message,
            self.timeout,
            self.max_bytes,
        );
        let reply = match sent.await {
            Ok(reply) => reply,
            Err(e) => return CallResult::Failed(e.into_request_error().sentence()),
        };
        match reply.result {
            Err(status) if timed_out(&status) => {
                let after_secs = self.timeout.as_secs() as u32;
                CallResult::Failed(RequestError::Timeout { after_secs }.sentence())
            }
            Ok((bytes, _)) => {
                self.samples.keep(true, "OK", || {
                    match DynamicMessage::decode(self.output.clone(), bytes.as_slice()) {
                        Ok(message) => to_json(&message),
                        Err(e) => format!("<could not read the answer: {e}>"),
                    }
                });
                CallResult::Answered {
                    status: "OK".into(),
                    ok: true,
                }
            }
            Err(status) => failed(&self.samples, &status),
        }
    }

    fn samples(&self) -> Vec<(String, String)> {
        self.samples.list()
    }
}

/// A call the server ended with an error status; its message is the sample.
fn failed(samples: &Samples, status: &tonic::Status) -> CallResult {
    let name = code_name(status.code());
    samples.keep(false, &name, || status.message().to_string());
    CallResult::Answered {
        status: name,
        ok: false,
    }
}

struct GrpcTarget {
    channels: Vec<Channel>,
    next: AtomicUsize,
    /// One message (and metadata) per data row.
    calls: Vec<(DynamicMessage, MetadataMap)>,
    path: http::uri::PathAndQuery,
    codec: DynamicCodec,
    timeout: std::time::Duration,
    max_bytes: usize,
    host: String,
    samples: Samples,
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
        let request = request(message.clone(), metadata.clone(), self.timeout);
        let too_slow = || {
            let after_secs = self.timeout.as_secs() as u32;
            CallResult::Failed(RequestError::Timeout { after_secs }.sentence())
        };
        match tokio::time::timeout(
            self.timeout,
            client.unary(request, self.path.clone(), self.codec.clone()),
        )
        .await
        {
            Err(_) => too_slow(),
            Ok(Err(status)) if timed_out(&status) => too_slow(),
            Ok(Ok(answer)) => {
                self.samples.keep(true, "OK", || to_json(answer.get_ref()));
                CallResult::Answered {
                    status: "OK".into(),
                    ok: true,
                }
            }
            Ok(Err(status)) => failed(&self.samples, &status),
        }
    }

    fn samples(&self) -> Vec<(String, String)> {
        self.samples.list()
    }
}
