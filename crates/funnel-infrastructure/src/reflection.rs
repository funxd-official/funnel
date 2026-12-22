//! gRPC server reflection client: asks a running server which services it
//! has and returns their descriptors as one encoded `FileDescriptorSet`, so
//! requests always match what the server actually runs.
//!
//! Speaks `grpc.reflection.v1` and falls back to `v1alpha` for older servers.
//! The messages are declared by hand (a few fields), so no codegen is needed.

use crate::body::error_chain;
use crate::grpc::{code_name, connect};
use funnel_domain::RequestError;
use prost::Message;
use prost_types::{FileDescriptorProto, FileDescriptorSet};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::str::FromStr;
use std::time::Duration;
use tonic::client::Grpc;
use tonic::codec::ProstCodec;
use tonic::transport::Channel;
use tonic::Code;

const PATHS: [&str; 2] = [
    "/grpc.reflection.v1.ServerReflection/ServerReflectionInfo",
    "/grpc.reflection.v1alpha.ServerReflection/ServerReflectionInfo",
];

#[derive(Clone, PartialEq, Message)]
struct ReflectionRequest {
    #[prost(string, tag = "1")]
    host: String,
    #[prost(oneof = "Ask", tags = "3, 4, 7")]
    ask: Option<Ask>,
}

#[derive(Clone, PartialEq, prost::Oneof)]
enum Ask {
    #[prost(string, tag = "3")]
    FileByFilename(String),
    #[prost(string, tag = "4")]
    FileContainingSymbol(String),
    #[prost(string, tag = "7")]
    ListServices(String),
}

#[derive(Clone, PartialEq, Message)]
struct ReflectionResponse {
    #[prost(oneof = "Answer", tags = "4, 6, 7")]
    answer: Option<Answer>,
}

#[derive(Clone, PartialEq, prost::Oneof)]
enum Answer {
    #[prost(message, tag = "4")]
    Files(FileDescriptorResponse),
    #[prost(message, tag = "6")]
    Services(ListServiceResponse),
    #[prost(message, tag = "7")]
    Error(ErrorResponse),
}

#[derive(Clone, PartialEq, Message)]
struct FileDescriptorResponse {
    #[prost(bytes = "vec", repeated, tag = "1")]
    file_descriptor_proto: Vec<Vec<u8>>,
}

#[derive(Clone, PartialEq, Message)]
struct ListServiceResponse {
    #[prost(message, repeated, tag = "1")]
    service: Vec<ServiceResponse>,
}

#[derive(Clone, PartialEq, Message)]
struct ServiceResponse {
    #[prost(string, tag = "1")]
    name: String,
}

#[derive(Clone, PartialEq, Message)]
struct ErrorResponse {
    #[prost(int32, tag = "1")]
    error_code: i32,
    #[prost(string, tag = "2")]
    error_message: String,
}

/// Everything the server exposes through reflection, as an encoded
/// `FileDescriptorSet` with dependencies before the files that import them.
pub async fn descriptor_set(address: &str, tls: bool, timeout: Duration) -> Result<Vec<u8>, RequestError> {
    let channel = connect(address, tls, timeout).await?;
    let work = async {
        let mut client = Client::new(channel).await?;
        let services: Vec<String> = match client.ask(Ask::ListServices(String::new())).await? {
            Answer::Services(list) => list
                .service
                .into_iter()
                .map(|s| s.name)
                .filter(|n| !n.starts_with("grpc.reflection.") && !n.starts_with("grpc.health."))
                .collect(),
            other => return Err(unexpected(other)),
        };
        if services.is_empty() {
            return Err(RequestError::Other(format!(
                "{address} answered reflection but lists no services."
            )));
        }

        let mut files: BTreeMap<String, FileDescriptorProto> = BTreeMap::new();
        for svc in &services {
            let found = client.files(Ask::FileContainingSymbol(svc.clone())).await?;
            for f in found {
                files.entry(f.name().to_string()).or_insert(f);
            }
        }
        // Servers usually send dependencies along; fetch any that are missing.
        let mut missing: VecDeque<String> = files
            .values()
            .flat_map(|f| f.dependency.clone())
            .filter(|d| !files.contains_key(d))
            .collect();
        let mut unavailable = BTreeSet::new();
        while let Some(name) = missing.pop_front() {
            if files.contains_key(&name) || unavailable.contains(&name) {
                continue;
            }
            match client.file_by_name(&name).await? {
                Some(found) => {
                    for f in found {
                        missing.extend(f.dependency.iter().filter(|d| !files.contains_key(*d)).cloned());
                        files.entry(f.name().to_string()).or_insert(f);
                    }
                }
                // Some servers register a file under another path than the one
                // its importers use (e.g. `validator.proto`). Such imports are
                // usually only options, which requests don't need.
                None => {
                    unavailable.insert(name);
                }
            }
        }
        for f in files.values_mut() {
            drop_dependencies(f, &unavailable);
        }
        Ok(FileDescriptorSet {
            file: dependency_order(files),
        }
        .encode_to_vec())
    };
    tokio::time::timeout(timeout * 2, work)
        .await
        .map_err(|_| RequestError::Timeout {
            after_secs: (timeout * 2).as_secs() as u32,
        })?
}

struct Client {
    grpc: Grpc<Channel>,
    path: http::uri::PathAndQuery,
}

impl Client {
    /// Pick the reflection version the server speaks.
    async fn new(channel: Channel) -> Result<Self, RequestError> {
        let mut last = None;
        for path in PATHS {
            let mut client = Self {
                grpc: Grpc::new(channel.clone()),
                path: http::uri::PathAndQuery::from_str(path).expect("static path"),
            };
            match client.ask(Ask::ListServices(String::new())).await {
                Ok(_) => return Ok(client),
                Err(e @ RequestError::Other(_)) if last.is_none() => last = Some(e),
                Err(e) => return Err(e),
            }
        }
        Err(last.unwrap_or_else(|| RequestError::Other("Reflection failed.".into())))
    }

    async fn ask(&mut self, ask: Ask) -> Result<Answer, RequestError> {
        match self.ask_raw(ask).await? {
            Answer::Error(e) => Err(RequestError::Other(format!(
                "Reflection error {}: {}",
                e.error_code, e.error_message
            ))),
            other => Ok(other),
        }
    }

    /// A file by its path; `None` when the server says it has no such file.
    async fn file_by_name(&mut self, name: &str) -> Result<Option<Vec<FileDescriptorProto>>, RequestError> {
        match self.ask_raw(Ask::FileByFilename(name.to_string())).await? {
            Answer::Error(e) if e.error_code == Code::NotFound as i32 => Ok(None),
            Answer::Files(f) => decode_files(&f).map(Some),
            Answer::Error(e) => Err(RequestError::Other(format!(
                "Reflection error {} for {name}: {}",
                e.error_code, e.error_message
            ))),
            other => Err(unexpected(other)),
        }
    }

    /// The server's answer, an error reply included.
    async fn ask_raw(&mut self, ask: Ask) -> Result<Answer, RequestError> {
        self.grpc
            .ready()
            .await
            .map_err(|e| RequestError::Other(error_chain(&e)))?;
        let request = ReflectionRequest {
            host: String::new(),
            ask: Some(ask),
        };
        let stream = futures_util::stream::iter(vec![request]);
        let codec: ProstCodec<ReflectionRequest, ReflectionResponse> = ProstCodec::default();
        let response = self
            .grpc
            .streaming(tonic::Request::new(stream), self.path.clone(), codec)
            .await
            .map_err(|status| match status.code() {
                Code::Unimplemented => RequestError::Other(
                    "This server has reflection turned off. Import its .proto files instead.".into(),
                ),
                code => RequestError::Other(format!("Reflection failed: {} {}", code_name(code), status.message())),
            })?;
        let mut stream = response.into_inner();
        stream
            .message()
            .await
            .map_err(|s| RequestError::Other(format!("Reflection failed: {}", s.message())))?
            .and_then(|r| r.answer)
            .ok_or_else(|| RequestError::Other("The server sent an empty reflection reply.".into()))
    }

    async fn files(&mut self, ask: Ask) -> Result<Vec<FileDescriptorProto>, RequestError> {
        match self.ask(ask).await? {
            Answer::Files(f) => decode_files(&f),
            other => Err(unexpected(other)),
        }
    }
}

fn decode_files(f: &FileDescriptorResponse) -> Result<Vec<FileDescriptorProto>, RequestError> {
    f.file_descriptor_proto
        .iter()
        .map(|bytes| {
            FileDescriptorProto::decode(bytes.as_slice())
                .map_err(|e| RequestError::Other(format!("Bad descriptor from server: {e}")))
        })
        .collect()
}

/// Remove imports the server couldn't send, keeping `public_dependency` and
/// `weak_dependency` (indexes into `dependency`) pointing at the same files.
fn drop_dependencies(file: &mut FileDescriptorProto, gone: &BTreeSet<String>) {
    if !file.dependency.iter().any(|d| gone.contains(d)) {
        return;
    }
    let mut new_index = Vec::with_capacity(file.dependency.len());
    let mut kept = Vec::new();
    for dep in file.dependency.drain(..) {
        if gone.contains(&dep) {
            new_index.push(None);
        } else {
            new_index.push(Some(kept.len() as i32));
            kept.push(dep);
        }
    }
    file.dependency = kept;
    let remap = |list: &mut Vec<i32>| {
        *list = list
            .iter()
            .filter_map(|&i| new_index.get(i as usize).copied().flatten())
            .collect();
    };
    remap(&mut file.public_dependency);
    remap(&mut file.weak_dependency);
}

fn unexpected(answer: Answer) -> RequestError {
    let what = match answer {
        Answer::Files(_) => "files",
        Answer::Services(_) => "a service list",
        Answer::Error(_) => "an error",
    };
    RequestError::Other(format!("The server answered reflection with {what} unexpectedly."))
}

/// Topological order: every file after the files it imports.
fn dependency_order(mut files: BTreeMap<String, FileDescriptorProto>) -> Vec<FileDescriptorProto> {
    let mut out = Vec::with_capacity(files.len());
    let mut done = BTreeSet::new();
    fn visit(
        name: &str,
        files: &mut BTreeMap<String, FileDescriptorProto>,
        done: &mut BTreeSet<String>,
        out: &mut Vec<FileDescriptorProto>,
    ) {
        if !done.insert(name.to_string()) {
            return;
        }
        let Some(file) = files.remove(name) else {
            return;
        };
        for dep in &file.dependency {
            visit(dep, files, done, out);
        }
        out.push(file);
    }
    let names: Vec<String> = files.keys().cloned().collect();
    for name in names {
        visit(&name, &mut files, &mut done, &mut out);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_the_server_cant_send_are_dropped_and_indexes_kept() {
        let mut f = FileDescriptorProto {
            dependency: vec!["a.proto".into(), "validator.proto".into(), "b.proto".into()],
            // b.proto is public, validator.proto weak.
            public_dependency: vec![2],
            weak_dependency: vec![1],
            ..Default::default()
        };
        drop_dependencies(&mut f, &BTreeSet::from(["validator.proto".to_string()]));
        assert_eq!(f.dependency, ["a.proto", "b.proto"]);
        assert_eq!(f.public_dependency, [1]);
        assert!(f.weak_dependency.is_empty());
    }
}
