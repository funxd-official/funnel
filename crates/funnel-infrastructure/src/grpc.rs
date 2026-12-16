use crate::body::error_chain;
use crate::proto::{parse_message, ProtoxRegistry};
use async_trait::async_trait;
use funnel_application::ports::{GrpcTransport, Phase, PreparedGrpc, ProgressSink};
use funnel_domain::request::GrpcTransportKind;
use funnel_domain::{RequestError, Response, ResponseStatus, Timing};
use prost::Message;
use prost_reflect::{DescriptorPool, DynamicMessage, MessageDescriptor, MethodDescriptor, SerializeOptions};
use std::str::FromStr;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tonic::codec::{Codec, DecodeBuf, Decoder, EncodeBuf, Encoder};
use tonic::metadata::{Ascii, Binary, MetadataKey, MetadataMap, MetadataValue};
use tonic::transport::{Channel, ClientTlsConfig, Endpoint};
use tonic::{Code, Status};

/// Unary gRPC calls built at runtime from .proto descriptors.
pub struct TonicGrpcTransport {
    registry: Arc<ProtoxRegistry>,
    /// For gRPC-Web, built on first use: it reads the system's certificates.
    web: std::sync::OnceLock<Result<reqwest::Client, String>>,
}

impl TonicGrpcTransport {
    pub fn new(registry: Arc<ProtoxRegistry>) -> Self {
        Self {
            registry,
            web: Default::default(),
        }
    }
}

impl TonicGrpcTransport {
    fn web_client(&self) -> Result<reqwest::Client, RequestError> {
        self.web
            .get_or_init(|| crate::grpc_web::client(false).map_err(|e| e.sentence()))
            .clone()
            .map_err(RequestError::Other)
    }

    /// Normal gRPC. The flag says the server didn't take the call as gRPC at
    /// all, so sending it again another way can't run it twice.
    async fn native(
        &self,
        call: &PreparedGrpc,
        method: &MethodDescriptor,
        message: DynamicMessage,
        progress: &ProgressSink,
    ) -> (Result<Response, RequestError>, bool) {
        let host = call.address.clone();
        let timeout_secs = call.timeout.as_secs() as u32;

        let started = Instant::now();
        let phase = |name: &str, done_ms: Option<f64>| {
            progress(Phase {
                name: name.into(),
                done_ms,
            })
        };
        let connecting = if call.tls {
            "Connected · TLS handshake"
        } else {
            "Connected"
        };
        phase(connecting, None);
        let channel = match connect(&call.address, call.tls, call.timeout).await {
            Ok(channel) => channel,
            // Nothing was sent yet. A server that is too slow is slow either way.
            Err(e) => {
                let slow = matches!(e, RequestError::Timeout { .. });
                return (Err(e), !slow);
            }
        };
        let connect_ms = ms(started);
        phase(connecting, Some(connect_ms));

        let mut client = tonic::client::Grpc::new(channel)
            .max_decoding_message_size(call.max_message_bytes)
            .max_encoding_message_size(call.max_message_bytes);
        if let Err(e) = client.ready().await {
            return (Err(RequestError::Other(error_chain(&e))), true);
        }
        let prepared = metadata(&call.metadata).and_then(|metadata| {
            let path = http::uri::PathAndQuery::from_str(&format!("/{}/{}", call.service, call.method))
                .map_err(|e| RequestError::InvalidTarget(e.to_string()))?;
            Ok((request(message, metadata, call.timeout), path))
        });
        let (request, path) = match prepared {
            Ok(p) => p,
            Err(e) => return (Err(e), false),
        };

        phase("Waiting for response", None);
        let codec = DynamicCodec(method.output());
        let Ok(result) = tokio::time::timeout(call.timeout, client.unary(request, path, codec)).await else {
            return (
                Err(RequestError::Timeout {
                    after_secs: timeout_secs,
                }),
                false,
            );
        };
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
                (Ok(answer(&msg, metadata_pairs(&metadata), timing)), false)
            }
            Err(status) => {
                // A connection that broke says nothing by itself: the call may
                // have run. Only a server that answers no gRPC at all didn't run it.
                let broke = std::error::Error::source(&status).is_some();
                let foreign = not_grpc(&status) || broke && !speaks_grpc(call, method).await;
                (
                    status_to_result(status, method.parent_pool(), &host, timing, deadline_secs(call)),
                    foreign,
                )
            }
        }
    }

    /// The call over gRPC-Web. The flag says the server answered as gRPC-Web
    /// (with a message or a gRPC status), whatever the answer was.
    async fn web(
        &self,
        call: &PreparedGrpc,
        method: &MethodDescriptor,
        message: &DynamicMessage,
        progress: &ProgressSink,
        first_try_ms: Option<f64>,
    ) -> (Result<Response, RequestError>, bool) {
        let started = Instant::now();
        let name = "Waiting for response · gRPC-Web";
        progress(Phase {
            name: name.into(),
            done_ms: None,
        });
        let sent = async {
            let client = self.web_client()?;
            let metadata = metadata(&call.metadata)?;
            let url = crate::grpc_web::url(&call.address, call.tls, &call.service, &call.method);
            let bytes = message.encode_to_vec();
            crate::grpc_web::call(
                &client,
                &url,
                &call.address,
                metadata,
                &bytes,
                call.timeout,
                call.max_message_bytes,
            )
            .await
            .map_err(crate::grpc_web::WebError::into_request_error)
        };
        let reply = match sent.await {
            Ok(reply) => reply,
            Err(e) => return (Err(e), false),
        };
        let took = ms(started);
        progress(Phase {
            name: name.into(),
            done_ms: Some(took),
        });
        let mut phases = Vec::new();
        if let Some(first) = first_try_ms {
            phases.push((funnel_domain::response::GRPC_FIRST_TRY.to_string(), first));
        }
        phases.push(("gRPC-Web".to_string(), took));
        // The server's own time: a test's time check must not count the refused try.
        let timing = Timing { total_ms: took, phases };
        let result = match reply.result {
            Ok((bytes, trailers)) => match DynamicMessage::decode(method.output(), bytes.as_slice()) {
                Ok(msg) => Ok(answer(&msg, metadata_pairs(&trailers), timing)),
                Err(e) => Err(RequestError::Other(format!(
                    "The answer isn't a {}: {e}",
                    method.output().name()
                ))),
            },
            Err(status) => status_to_result(status, method.parent_pool(), &call.address, timing, deadline_secs(call)),
        };
        // The HTTP headers are what says it came over gRPC-Web.
        (
            result.map(|mut r| {
                r.headers = reply.headers;
                r
            }),
            true,
        )
    }
}

/// An OK answer.
fn answer(msg: &DynamicMessage, trailers: Vec<(String, String)>, timing: Timing) -> Response {
    Response {
        status: ResponseStatus::Grpc {
            code: 0,
            name: "OK".into(),
            message: String::new(),
        },
        headers: Vec::new(),
        trailers,
        body: to_json(msg),
        raw: Default::default(),
        size_bytes: msg.encoded_len(),
        truncated: false,
        timing,
    }
}

/// What came back isn't a gRPC answer, and the call can't have run: the
/// other side doesn't speak HTTP/2 (its HTTP/1.1 words read as a broken
/// frame), an HTTP server refused the request itself (a 4xx without a gRPC
/// status), or it sent a page where the message should be. A status a gRPC
/// server sent is an answer, and so is a proxy's 5xx: the call may have run.
fn not_grpc(status: &Status) -> bool {
    let chain = std::error::Error::source(status).map(error_chain).unwrap_or_default();
    chain.contains("frame with invalid size")
        || status.message().contains("mapped from HTTP status code 4")
        || status.message().contains("invalid compression flag")
}

/// Whether the server answers gRPC at all, asked with a method no server
/// has: a gRPC server says so in a status, anything else breaks again.
async fn speaks_grpc(call: &PreparedGrpc, method: &MethodDescriptor) -> bool {
    let wait = call.timeout.min(Duration::from_secs(5));
    let Ok(channel) = connect(&call.address, call.tls, wait).await else {
        return false;
    };
    let mut client = tonic::client::Grpc::new(channel);
    if client.ready().await.is_err() {
        return false;
    }
    let nothing = tonic::Request::new(DynamicMessage::new(method.input()));
    let path = http::uri::PathAndQuery::from_static("/funnel.Probe/None");
    match tokio::time::timeout(wait, client.unary(nothing, path, DynamicCodec(method.output()))).await {
        Ok(Err(status)) => std::error::Error::source(&status).is_none() && !not_grpc(&status),
        // Slow or (oddly) fine: it is there, so nothing is sent a second time.
        Ok(Ok(_)) | Err(_) => true,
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
        // tonic refuses it too, as an "h2 protocol error".
        if message.encoded_len() > call.max_message_bytes {
            return Err(RequestError::Other(format!(
                "The message is {} bytes, more than the limit in Settings.",
                message.encoded_len()
            )));
        }
        match call.transport {
            GrpcTransportKind::Grpc => self.native(&call, &method, message, &progress).await.0,
            GrpcTransportKind::GrpcWeb => self.web(&call, &method, &message, &progress, None).await.0,
            GrpcTransportKind::Auto => {
                let started = Instant::now();
                let (first, foreign) = self.native(&call, &method, message.clone(), &progress).await;
                if !foreign {
                    return first;
                }
                let (second, spoke_web) = self.web(&call, &method, &message, &progress, Some(ms(started))).await;
                // Not gRPC-Web either: the first answer is the one to show.
                if spoke_web {
                    second
                } else {
                    first
                }
            }
        }
    }

    async fn reflect(&self, address: &str, tls: bool, timeout: Duration) -> Result<Vec<u8>, RequestError> {
        crate::reflection::descriptor_set(address, tls, timeout).await
    }
}

/// Metadata ready to send; a row that can't be sent is named, not dropped.
/// A name that ends in `-bin` has its value in base64, as in grpcurl.
pub(crate) fn metadata(pairs: &[(String, String)]) -> Result<MetadataMap, RequestError> {
    let invalid = |text: String| RequestError::InvalidTarget(text);
    let name = |k: &str| invalid(format!("\"{k}\" can't be a metadata name."));
    let mut map = MetadataMap::new();
    for (k, v) in pairs {
        if k.ends_with("-bin") {
            let key = MetadataKey::<Binary>::from_str(k).map_err(|_| name(k))?;
            let bytes = funnel_domain::tools::decode(v)
                .map_err(|_| invalid(format!("The value of metadata \"{k}\" has to be base64.")))?;
            map.append_bin(key, MetadataValue::from_bytes(&bytes));
            continue;
        }
        let key = MetadataKey::<Ascii>::from_str(k).map_err(|_| name(k))?;
        let value = MetadataValue::from_str(v).map_err(|_| {
            invalid(format!(
                "The value of metadata \"{k}\" has characters that can't be sent."
            ))
        })?;
        // A name on two rows is sent twice.
        map.append(key, value);
    }
    Ok(map)
}

/// A call with its metadata, and its deadline so the server knows it too.
pub(crate) fn request(
    message: DynamicMessage,
    metadata: MetadataMap,
    timeout: Duration,
) -> tonic::Request<DynamicMessage> {
    let own_deadline = metadata.contains_key("grpc-timeout");
    let mut request = tonic::Request::new(message);
    *request.metadata_mut() = metadata;
    if !own_deadline {
        request.set_timeout(timeout);
    }
    request
}

/// The deadline passed, as the server or this client noticed it.
pub(crate) fn timed_out(status: &Status) -> bool {
    status.code() == Code::DeadlineExceeded || status.code() == Code::Cancelled && status.message() == "Timeout expired"
}

/// Open a channel to `address` (host:port), mapping failures to plain errors.
pub(crate) async fn connect(address: &str, tls: bool, timeout: Duration) -> Result<Channel, RequestError> {
    // Also for the calls that don't come from a prepared request (reflection, a reload).
    let address = funnel_domain::url::grpc_authority(address);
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
    connected.map_err(|e| crate::tls::connect_error(host, error_chain(&e)))
}

/// The deadline Funnel gave the call; none when its metadata has a `grpc-timeout` of its own.
fn deadline_secs(call: &PreparedGrpc) -> Option<u32> {
    (!call.metadata.iter().any(|(k, _)| k == "grpc-timeout")).then_some(call.timeout.as_secs() as u32)
}

fn status_to_result(
    status: Status,
    pool: &DescriptorPool,
    host: &str,
    timing: Timing,
    deadline_secs: Option<u32>,
) -> Result<Response, RequestError> {
    if let (true, Some(after_secs)) = (timed_out(&status), deadline_secs) {
        return Err(RequestError::Timeout { after_secs });
    }
    match status.code() {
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
            body: {
                let mut body = serde_json::json!({
                    "code": code_name(code),
                    "message": status.message(),
                });
                let details = details(status.details(), pool);
                if !details.is_empty() {
                    body["details"] = details.into();
                }
                serde_json::to_string_pretty(&body).unwrap_or_default()
            },
            raw: Default::default(),
            size_bytes: status.message().len(),
            truncated: false,
            timing,
        }),
    }
}

/// `google.rpc.Status`, what `grpc-status-details-bin` holds.
#[derive(Clone, PartialEq, Message)]
struct RpcStatus {
    #[prost(message, repeated, tag = "3")]
    details: Vec<prost_types::Any>,
}

/// The messages a server attached to its error: as JSON when the request's
/// .proto files (or Google's own error types) know them, else in base64.
fn details(bytes: &[u8], pool: &DescriptorPool) -> Vec<serde_json::Value> {
    let Ok(status) = RpcStatus::decode(bytes) else {
        return Vec::new();
    };
    let known = |any: &prost_types::Any| {
        let name = any.type_url.rsplit('/').next()?;
        let own = pool.get_message_by_name(name);
        let desc = own.or_else(|| crate::proto::error_details().get_message_by_name(name))?;
        let message = DynamicMessage::decode(desc, any.value.as_slice()).ok()?;
        serde_json::from_str(&to_json(&message)).ok()
    };
    let shown = |any: prost_types::Any| {
        let value = known(&any).unwrap_or_else(|| funnel_domain::tools::encode(&any.value).into());
        let mut out = serde_json::json!({ "@type": any.type_url });
        match value {
            serde_json::Value::Object(fields) => out.as_object_mut().expect("an object").extend(fields),
            value => out["value"] = value,
        }
        out
    };
    status.details.into_iter().map(shown).collect()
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

pub(crate) fn to_json(msg: &DynamicMessage) -> String {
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

    #[test]
    fn metadata_can_be_binary_and_a_bad_row_is_named() {
        let pairs = |k: &str, v: &str| metadata(&[(k.to_string(), v.to_string())]);
        let map = pairs("x-bin", "AAE=").unwrap();
        assert_eq!(map.get_bin("x-bin").unwrap().to_bytes().unwrap().as_ref(), [0, 1]);
        assert_eq!(pairs("x", "1").unwrap().get("x").unwrap(), "1");
        let twice = metadata(&[("x".into(), "a".into()), ("x".into(), "b".into())]).unwrap();
        assert_eq!(twice.get_all("x").iter().count(), 2, "a name on two rows");
        for (k, v, said) in [
            ("x y", "1", "can't be"),
            ("x-bin", "%", "base64"),
            ("x", "a\nb", "can't be sent"),
        ] {
            assert!(pairs(k, v).unwrap_err().sentence().contains(said), "{k}");
        }
        let call = |map| {
            let pool = crate::proto::error_details();
            let empty = DynamicMessage::new(pool.get_message_by_name("google.rpc.Help").unwrap());
            request(empty, map, Duration::from_secs(3))
        };
        assert_eq!(call(map).metadata().get("grpc-timeout").unwrap(), "3000000u");
        let own = pairs("grpc-timeout", "1S").unwrap();
        assert_eq!(call(own).metadata().get("grpc-timeout").unwrap(), "1S");
    }

    #[test]
    fn what_a_server_attached_to_its_error_is_shown() {
        let any = |name: &str, value: &[u8]| prost_types::Any {
            type_url: format!("type.googleapis.com/{name}"),
            value: value.to_vec(),
        };
        // BadRequest { field_violations: [{ field: "a", description: "b" }] }
        let bad = any("google.rpc.BadRequest", b"\x0a\x06\x0a\x01a\x12\x01b");
        let status = RpcStatus {
            details: vec![bad, any("acme.Unknown", b"\x01")],
        };
        let shown = details(&status.encode_to_vec(), &DescriptorPool::new());
        assert_eq!(shown[0]["@type"], "type.googleapis.com/google.rpc.BadRequest");
        assert_eq!(shown[0]["field_violations"][0]["field"], "a");
        assert_eq!(shown[0]["field_violations"][0]["description"], "b");
        assert_eq!(shown[1]["value"], "AQ==");
        assert!(details(b"", &DescriptorPool::new()).is_empty());
        assert!(details(b"\xff", &DescriptorPool::new()).is_empty());
    }
}
