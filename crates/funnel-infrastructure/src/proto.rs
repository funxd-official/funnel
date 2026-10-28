use funnel_application::ports::{MethodInfo, ProtoRegistry, ProtoSchema, SchemaIssue, ServiceInfo};
use prost_reflect::{DescriptorPool, DynamicMessage, FieldDescriptor, Kind, MessageDescriptor, MethodDescriptor};
use serde_json::{json, Map, Value};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

/// Compiles .proto files in-process with protox (no protoc needed) and
/// caches the result until a file changes on disk.
#[derive(Default)]
pub struct ProtoxRegistry {
    cache: Mutex<HashMap<CacheKey, DescriptorPool>>,
}

/// Each file with its modification time, so edits invalidate the cache.
type CacheKey = Vec<(PathBuf, Option<SystemTime>)>;

impl ProtoxRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn pool(&self, files: &[PathBuf]) -> Result<DescriptorPool, String> {
        let key: Vec<_> = files
            .iter()
            .map(|p| (p.clone(), std::fs::metadata(p).and_then(|m| m.modified()).ok()))
            .collect();
        if let Some(pool) = self.cache.lock().expect("proto cache").get(&key) {
            return Ok(pool.clone());
        }
        for p in files {
            if !p.exists() {
                return Err(format!("{} no longer exists. Import it again.", p.display()));
            }
        }
        let (sets, sources): (Vec<&PathBuf>, Vec<&PathBuf>) = files.iter().partition(|p| is_descriptor_set(p));
        let mut pool = if sources.is_empty() {
            DescriptorPool::new()
        } else {
            let includes: BTreeSet<&Path> = sources.iter().filter_map(|p| p.parent()).collect();
            let mut compiler = protox::Compiler::new(includes).map_err(|e| e.to_string())?;
            compiler.include_imports(true);
            compiler.open_files(&sources).map_err(|e| describe(&e))?;
            compiler.descriptor_pool()
        };
        for set in sets {
            let bytes = std::fs::read(set).map_err(|e| format!("Can't read {}: {e}", set.display()))?;
            pool.decode_file_descriptor_set(bytes.as_slice())
                .map_err(|e| format!("{} is not a valid descriptor set: {e}", set.display()))?;
        }
        self.cache.lock().expect("proto cache").insert(key, pool.clone());
        Ok(pool)
    }

    pub fn method(&self, files: &[PathBuf], service: &str, method: &str) -> Result<MethodDescriptor, String> {
        let pool = self.pool(files)?;
        let svc = pool
            .get_service_by_name(service)
            .ok_or_else(|| format!("Service {service} is not in the imported .proto files."))?;
        let found = svc.methods().find(|m| m.name() == method);
        found.ok_or_else(|| format!("{service} has no method {method}."))
    }
}

impl ProtoRegistry for ProtoxRegistry {
    fn load(&self, files: &[PathBuf]) -> Result<ProtoSchema, String> {
        let pool = self.pool(files)?;
        let wanted: BTreeSet<String> = files
            .iter()
            .filter(|p| !is_descriptor_set(p))
            .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .collect();
        // A descriptor set (from server reflection) contributes all its services.
        let from_set = files.iter().any(|p| is_descriptor_set(p));
        let services = pool
            .services()
            .filter_map(|s| {
                let file = Path::new(s.parent_file().name())
                    .file_name()?
                    .to_string_lossy()
                    .into_owned();
                // Skip services that only come in through imports.
                let keep = wanted.contains(&file) || (from_set && !s.full_name().starts_with("grpc."));
                keep.then(|| ServiceInfo {
                    file,
                    full_name: s.full_name().to_string(),
                    name: s.name().to_string(),
                    methods: s
                        .methods()
                        .map(|m| MethodInfo {
                            name: m.name().to_string(),
                            client_streaming: m.is_client_streaming(),
                            server_streaming: m.is_server_streaming(),
                        })
                        .collect(),
                })
            })
            .collect();
        Ok(ProtoSchema { services })
    }

    fn validate(&self, files: &[PathBuf], service: &str, method: &str, json: &str) -> Result<(), SchemaIssue> {
        let m = self.method(files, service, method).map_err(|message| SchemaIssue {
            line: 1,
            message,
            fix: None,
        })?;
        // Only what the proto itself requires: the JSON must encode to the
        // method's input message. Funnel adds no rules of its own.
        parse_message(m.input(), json).map(|_| ())
    }

    fn descriptor_set(&self, files: &[PathBuf]) -> Result<Vec<u8>, String> {
        use prost::Message;
        let pool = self.pool(files)?;
        let set = prost_types::FileDescriptorSet {
            file: pool.file_descriptor_protos().cloned().collect(),
        };
        Ok(set.encode_to_vec())
    }

    fn example_message(&self, files: &[PathBuf], service: &str, method: &str) -> Result<String, String> {
        let m = self.method(files, service, method)?;
        let value = example(&m.input(), 0);
        serde_json::to_string_pretty(&value).map_err(|e| e.to_string())
    }
}

/// `.binpb` / `.pb` / `.desc`: an encoded `FileDescriptorSet` (e.g. from reflection).
fn is_descriptor_set(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e == "binpb" || e == "pb" || e == "desc")
}

/// JSON → protobuf message, reporting the line of the first problem.
pub fn parse_message(desc: MessageDescriptor, json: &str) -> Result<DynamicMessage, SchemaIssue> {
    let text = if json.trim().is_empty() { "{}" } else { json };
    let mut de = serde_json::Deserializer::from_str(text);
    let issue = |e: serde_json::Error| SchemaIssue {
        line: e.line().max(1),
        message: humanize(&e.to_string()),
        fix: None,
    };
    let msg = DynamicMessage::deserialize(desc, &mut de).map_err(issue)?;
    de.end().map_err(issue)?;
    Ok(msg)
}

/// serde's wording → the plain sentence style used in the banners.
fn humanize(raw: &str) -> String {
    let msg = raw.split(" at line ").next().unwrap_or(raw);
    if let Some(rest) = msg.strip_prefix("invalid type: string ") {
        if let Some((value, expected)) = rest.split_once(", expected ") {
            return format!("{value} must be {expected}, not text.");
        }
    }
    let mut s = msg.to_string();
    if let Some(first) = s.get_mut(0..1) {
        first.make_ascii_uppercase();
    }
    s
}

fn describe(e: &protox::Error) -> String {
    let file = e.file().map(|f| format!("{f}: ")).unwrap_or_default();
    format!("{file}{e}")
}

fn example(desc: &MessageDescriptor, depth: usize) -> Value {
    let mut obj = Map::new();
    for field in desc.fields() {
        obj.insert(field.name().to_string(), field_example(&field, depth));
    }
    Value::Object(obj)
}

fn field_example(field: &FieldDescriptor, depth: usize) -> Value {
    if field.is_map() {
        return json!({});
    }
    let single = match field.kind() {
        Kind::String => json!(""),
        Kind::Bool => json!(false),
        Kind::Bytes => json!(""),
        Kind::Double | Kind::Float => json!(0.0),
        Kind::Int64 | Kind::Uint64 | Kind::Sint64 | Kind::Fixed64 | Kind::Sfixed64 => json!("0"),
        Kind::Int32 | Kind::Uint32 | Kind::Sint32 | Kind::Fixed32 | Kind::Sfixed32 => json!(0),
        Kind::Enum(e) => json!(e.values().next().map(|v| v.name().to_string()).unwrap_or_default()),
        Kind::Message(m) => match m.full_name() {
            "google.protobuf.Timestamp" => json!("2026-01-01T00:00:00Z"),
            "google.protobuf.Duration" => json!("1s"),
            _ if depth >= 3 => json!({}),
            _ => example(&m, depth + 1),
        },
    };
    if field.is_list() {
        json!([single])
    } else {
        single
    }
}
