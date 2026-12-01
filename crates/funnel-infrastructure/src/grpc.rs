use crate::body::error_chain;
use crate::proto::{parse_message, ProtoxRegistry};
use async_trait::async_trait;
use funnel_application::ports::{GrpcTransport, Phase, PreparedGrpc, ProgressSink};
use funnel_domain::{RequestError, Response, ResponseStatus, Timing};
use prost::Message;
use prost_reflect::{DynamicMessage, MessageDescriptor, SerializeOptions};
use std::str::FromStr;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tonic::codec::{Codec, DecodeBuf, Decoder, EncodeBuf, Encoder};
use tonic::metadata::{Ascii, MetadataKey, MetadataMap, MetadataValue};
use tonic::transport::{Channel, ClientTlsConfig, Endpoint};
use tonic::{Code, Status};

/// Unary gRPC calls built at runtime from .proto descriptors.
pub struct TonicGrpcTransport {
    registry: Arc<ProtoxRegistry>,
}

impl TonicGrpcTransport {
    pub fn new(registry: Arc<ProtoxRegistry>) -> Self {
        Self { registry }
    }
}

#[async_trait]
impl GrpcTransport for TonicGrpcTransport {
    async fn unary(&self, call: PreparedGrpc, progress: ProgressSink) -> Result<Response, RequestError> {
        let method = self
            .registry
            .method(&call.proto_files, &call.service, &call.method)
            .map_err(RequestError::Proto)?;
        if method.is_client_streaming() || method.is_server_streaming() {
            return Err(RequestError::Other(
                "Streaming methods arrive in a later version. Unary methods work today.".into(),
            ));
        }
        let message = parse_message(method.input(), &call.message_json).map_err(|i| RequestError::Schema {
            line: i.line,
            message: i.message,
        })?;

        let host = call.address.clone();
        let timeout_secs = call.timeout.as_secs() as u32;

        let started = Instant::now();
        let phase = |name: &str, done_ms: Option<f64>| {
            progress(Phase {
                name: name.into(),
                done_ms,
            })
        };

        phase(
            if call.tls {
                "Connected · TLS handshake"
            } else {
                "Connected"
            },
            None,
        );
        let channel = connect(&call.address, call.tls, call.timeout).await?;
        let connect_ms = ms(started);
        phase(
            if call.tls {
                "Connected · TLS handshake"
            } else {
                "Connected"
            },
            Some(connect_ms),
        );

        let mut client = tonic::client::Grpc::new(channel)
            .max_decoding_message_size(call.max_message_bytes)
            .max_encoding_message_size(call.max_message_bytes);
        client.ready().await.map_err(|e| RequestError::Other(error_chain(&e)))?;

        let mut request = tonic::Request::new(message);
        for (key, value) in metadata(&call.metadata)? {
            request.metadata_mut().insert(key, value);
        }
        let path = http::uri::PathAndQuery::from_str(&format!("/{}/{}", call.service, call.method))
            .map_err(|e| RequestError::InvalidTarget(e.to_string()))?;

        phase("Waiting for response", None);
        let codec = DynamicCodec(method.output());
        let result = tokio::time::timeout(call.timeout, client.unary(request, path, codec))
            .await
            .map_err(|_| RequestError::Timeout {
                after_secs: timeout_secs,
            })?;
        let total = ms(started);
        phase("Waiting for response", Some(total - connect_ms));

        let timing = Timing {
            total_ms: total,
            phases: vec![
                ("Connect".into(), connect_ms),
                ("Server processing & transfer".into(), total - connect_ms),
            ],
        };
        match result {
            Ok(resp) => {
                let (metadata, msg, _) = resp.into_parts();
                let size = msg.encoded_len();
                Ok(Response {
                    status: ResponseStatus::Grpc {
                        code: 0,
                        name: "OK".into(),
                        message: String::new(),
                    },
                    headers: Vec::new(),
                    trailers: metadata_pairs(&metadata),
                    body: to_json(&msg),
                    raw: Default::default(),
                    size_bytes: size,
                    truncated: false,
                    timing,
                })
            }
            Err(status) => status_to_result(status, &host, timing, timeout_secs),
        }
    }

    async fn reflect(&self, address: &str, tls: bool, timeout: Duration) -> Result<Vec<u8>, RequestError> {
        crate::reflection::descriptor_set(address, tls, timeout).await
    }
}

/// gRPC metadata, parsed.
pub(crate) type Metadata = Vec<(MetadataKey<Ascii>, MetadataValue<Ascii>)>;

/// Metadata ready to send; a row that can't be sent is named, not dropped.
pub(crate) fn metadata(pairs: &[(String, String)]) -> Result<Metadata, RequestError> {
    pairs
        .iter()
        .map(|(k, v)| match (MetadataKey::from_str(k), MetadataValue::from_str(v)) {
            (Ok(key), Ok(value)) => Ok((key, value)),
            (Err(_), _) => Err(RequestError::InvalidTarget(format!(
                "\"{k}\" can't be a metadata name."
            ))),
            _ => Err(RequestError::InvalidTarget(format!(
                "The value of metadata \"{k}\" has characters that can't be sent."
            ))),
        })
        .collect()
}

/// Open a channel to `address` (host:port), mapping failures to plain errors.
pub(crate) async fn connect(address: &str, tls: bool, timeout: Duration) -> Result<Channel, RequestError> {
    let host = address.to_string();
    let scheme = if tls { "https" } else { "http" };
    let mut endpoint = Endpoint::from_shared(format!("{scheme}://{address}"))
        .map_err(|e| RequestError::InvalidTarget(format!("{address} is not a valid address ({e}).")))?;
    if tls {
        endpoint = endpoint
            .tls_config(ClientTlsConfig::new().trust_anchors(crate::tls::roots().roots.iter().cloned()))
            .map_err(|e| RequestError::Tls {
                host: host.clone(),
                detail: error_chain(&e),
            })?;
    }
    // The endpoint's own connect timeout leaves the TLS handshake out.
    let connected = tokio::time::timeout(timeout, endpoint.connect())
        .await
        .map_err(|_| RequestError::Timeout {
            after_secs: timeout.as_secs() as u32,
        })?;
    connected.map_err(|e| {
        let detail = error_chain(&e);
        if detail.to_ascii_lowercase().contains("tls") || detail.contains("certificate") {
            RequestError::Tls { host, detail }
        } else {
            RequestError::Unreachable { host, detail }
        }
    })
}

fn status_to_result(status: Status, host: &str, timing: Timing, timeout_secs: u32) -> Result<Response, RequestError> {
    match status.code() {
        Code::DeadlineExceeded => Err(RequestError::Timeout {
            after_secs: timeout_secs,
        }),
        Code::Unavailable if status.message().contains("connect") || status.message().contains("transport") => {
            Err(RequestError::Unreachable {
                host: host.to_string(),
                detail: status.message().to_string(),
            })
        }
        code => Ok(Response {
            status: ResponseStatus::Grpc {
                code: code as i32,
                name: code_name(code),
                message: status.message().to_string(),
            },
            headers: Vec::new(),
            trailers: metadata_pairs(status.metadata()),
            body: serde_json::to_string_pretty(&serde_json::json!({
                "code": code_name(code),
                "message": status.message(),
            }))
            .unwrap_or_default(),
            raw: Default::default(),
            size_bytes: status.message().len(),
            truncated: false,
            timing,
        }),
    }
}

/// `Code::PermissionDenied` → `PERMISSION_DENIED`.
pub(crate) fn code_name(code: Code) -> String {
    let camel = format!("{code:?}");
    let mut out = String::new();
    for (i, c) in camel.chars().enumerate() {
        if c.is_uppercase() && i > 0 {
            out.push('_');
        }
        out.push(c.to_ascii_uppercase());
    }
    if code == Code::Ok {
        "OK".into()
    } else {
        out
    }
}

fn metadata_pairs(md: &MetadataMap) -> Vec<(String, String)> {
    md.clone()
        .into_headers()
        .iter()
        .map(|(k, v)| {
            (
                k.as_str().to_string(),
                String::from_utf8_lossy(v.as_bytes()).into_owned(),
            )
        })
        .collect()
}

fn to_json(msg: &DynamicMessage) -> String {
    let mut buf = Vec::new();
    let mut ser = serde_json::Serializer::pretty(&mut buf);
    let options = SerializeOptions::new()
        .use_proto_field_name(true)
        .skip_default_fields(false)
        .stringify_64_bit_integers(false);
    match msg.serialize_with_options(&mut ser, &options) {
        Ok(()) => String::from_utf8_lossy(&buf).into_owned(),
        Err(e) => format!("<could not render response: {e}>"),
    }
}

fn ms(since: Instant) -> f64 {
    since.elapsed().as_secs_f64() * 1000.0
}

/// Encodes/decodes `DynamicMessage`s for tonic.
#[derive(Clone)]
pub(crate) struct DynamicCodec(pub(crate) MessageDescriptor);

impl Codec for DynamicCodec {
    type Encode = DynamicMessage;
    type Decode = DynamicMessage;
    type Encoder = DynamicEncoder;
    type Decoder = DynamicDecoder;

    fn encoder(&mut self) -> Self::Encoder {
        DynamicEncoder
    }

    fn decoder(&mut self) -> Self::Decoder {
        DynamicDecoder(self.0.clone())
    }
}

pub(crate) struct DynamicEncoder;

impl Encoder for DynamicEncoder {
    type Item = DynamicMessage;
    type Error = Status;

    fn encode(&mut self, item: Self::Item, dst: &mut EncodeBuf<'_>) -> Result<(), Self::Error> {
        item.encode(dst).map_err(|e| Status::internal(e.to_string()))
    }
}

pub(crate) struct DynamicDecoder(MessageDescriptor);

impl Decoder for DynamicDecoder {
    type Item = DynamicMessage;
    type Error = Status;

    fn decode(&mut self, src: &mut DecodeBuf<'_>) -> Result<Option<Self::Item>, Self::Error> {
        let mut msg = DynamicMessage::new(self.0.clone());
        msg.merge(src).map_err(|e| Status::internal(e.to_string()))?;
        Ok(Some(msg))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_server_that_never_answers_tls_is_a_timeout() {
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = silent.local_addr().unwrap().to_string();
        let wait = Duration::from_secs(1);
        let result = tokio::time::timeout(wait * 10, connect(&address, true, wait)).await;
        assert!(matches!(
            result.unwrap().unwrap_err(),
            RequestError::Timeout { after_secs: 1 }
        ));
    }
}
