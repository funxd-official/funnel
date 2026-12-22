//! The gRPC server of `scripts/e2e.py`, in place of grpcb.in: HelloService
//! over TLS, with reflection. Prints its port.
//!
//!     cargo run -p funnel-infrastructure --example grpc_server -- cert.pem key.pem

use funnel_application::sample::{SAMPLE_PROTO, SAMPLE_PROTO_NAME};
use futures_util::{future, stream, StreamExt};
use prost::Message;
use std::convert::Infallible;
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};
use tonic::body::BoxBody;
use tonic::codec::ProstCodec;
use tonic::codegen::Service;
use tonic::server::{Grpc, NamedService, StreamingService, UnaryService};
use tonic::transport::server::TcpIncoming;
use tonic::transport::{Identity, Server, ServerTlsConfig};
use tonic::{Request, Response, Status, Streaming};

type Pinned<T> = Pin<Box<dyn Future<Output = T> + Send>>;

/// HelloRequest, HelloResponse and reflection's ServiceResponse: one string.
#[derive(Clone, PartialEq, Message)]
struct Text {
    #[prost(string, tag = "1")]
    text: String,
}

#[derive(Clone, PartialEq, Message)]
struct Ask {
    #[prost(string, optional, tag = "7")]
    list_services: Option<String>,
}

#[derive(Clone, PartialEq, Message)]
struct Answer {
    #[prost(message, optional, tag = "4")]
    files: Option<Files>,
    #[prost(message, optional, tag = "6")]
    services: Option<Services>,
}

#[derive(Clone, PartialEq, Message)]
struct Files {
    #[prost(bytes = "vec", repeated, tag = "1")]
    file: Vec<Vec<u8>>,
}

#[derive(Clone, PartialEq, Message)]
struct Services {
    #[prost(message, repeated, tag = "1")]
    service: Vec<Text>,
}

#[derive(Clone)]
struct Hello;

impl NamedService for Hello {
    const NAME: &'static str = "hello.HelloService";
}

impl UnaryService<Text> for Hello {
    type Response = Text;
    type Future = future::Ready<Result<Response<Text>, Status>>;
    fn call(&mut self, r: Request<Text>) -> Self::Future {
        let text = r.into_inner().text;
        if let Some(why) = text.strip_prefix("refuse:") {
            return future::ready(Err(Status::invalid_argument(why)));
        }
        let text = format!("hello {text}");
        future::ready(Ok(Response::new(Text { text })))
    }
}

impl Service<http::Request<BoxBody>> for Hello {
    type Response = http::Response<BoxBody>;
    type Error = Infallible;
    type Future = Pinned<Result<Self::Response, Infallible>>;
    fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<Result<(), Infallible>> {
        Poll::Ready(Ok(()))
    }
    fn call(&mut self, r: http::Request<BoxBody>) -> Self::Future {
        Box::pin(async move { Ok(Grpc::new(ProstCodec::default()).unary(Hello, r).await) })
    }
}

/// The encoded .proto: the answer to any question but "which services".
#[derive(Clone)]
struct Reflection(Vec<u8>);

impl NamedService for Reflection {
    const NAME: &'static str = "grpc.reflection.v1.ServerReflection";
}

impl StreamingService<Ask> for Reflection {
    type Response = Answer;
    type ResponseStream = stream::BoxStream<'static, Result<Answer, Status>>;
    type Future = future::Ready<Result<Response<Self::ResponseStream>, Status>>;
    fn call(&mut self, r: Request<Streaming<Ask>>) -> Self::Future {
        let file = self.0.clone();
        let answer = move |ask: Ask| match ask.list_services {
            Some(_) => Answer {
                files: None,
                services: Some(Services {
                    service: vec![Text {
                        text: Hello::NAME.into(),
                    }],
                }),
            },
            None => Answer {
                files: Some(Files {
                    file: vec![file.clone()],
                }),
                services: None,
            },
        };
        let answers = r
            .into_inner()
            .filter_map(move |ask| future::ready(ask.ok().map(&answer).map(Ok)));
        future::ready(Ok(Response::new(answers.boxed())))
    }
}

impl Service<http::Request<BoxBody>> for Reflection {
    type Response = http::Response<BoxBody>;
    type Error = Infallible;
    type Future = Pinned<Result<Self::Response, Infallible>>;
    fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<Result<(), Infallible>> {
        Poll::Ready(Ok(()))
    }
    fn call(&mut self, r: http::Request<BoxBody>) -> Self::Future {
        let me = self.clone();
        Box::pin(async move { Ok(Grpc::new(ProstCodec::default()).streaming(me, r).await) })
    }
}

#[tokio::main]
async fn main() {
    let pem = |i| std::fs::read(std::env::args().nth(i).expect("cert.pem key.pem")).expect("a .pem file");
    let file = protox::file::File::from_source(SAMPLE_PROTO_NAME, SAMPLE_PROTO).expect("the sample .proto");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("a free port");
    println!("{}", listener.local_addr().unwrap().port());
    Server::builder()
        .tls_config(ServerTlsConfig::new().identity(Identity::from_pem(pem(1), pem(2))))
        .expect("a certificate")
        .add_service(Hello)
        .add_service(Reflection(file.file_descriptor_proto().encode_to_vec()))
        .serve_with_incoming(TcpIncoming::from_listener(listener, true, None).expect("the port"))
        .await
        .expect("serving");
}
