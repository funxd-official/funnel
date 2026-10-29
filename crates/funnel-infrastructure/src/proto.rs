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
    let msg = DynamicMessage::deserialize(desc.clone(), &mut de).map_err(|e| {
        // Valid JSON that doesn't fit the message: name the field, like the
        // mock ("qty must be a number (int32), not text").
        serde_json::from_str::<Value>(text)
            .ok()
            .and_then(|v| type_issue(&desc, &v, text))
            .unwrap_or_else(|| issue(e))
    })?;
    de.end().map_err(issue)?;
    Ok(msg)
}

/// The first field whose JSON value can't be its proto type, as a banner
/// issue with its line, and a fix when quoting the value is all it takes.
fn type_issue(desc: &MessageDescriptor, value: &Value, text: &str) -> Option<SchemaIssue> {
    let (path, key, expected, got, quote_fix) = mismatch(desc, value, "")?;
    let line = key_line(text, &key);
    let fix = quote_fix.then(|| quote_value(text, line, &key)).flatten();
    Some(SchemaIssue {
        line,
        message: format!("{path} must be {expected}, not {got}."),
        fix,
    })
}

type Mismatch = (String, String, String, &'static str, bool);

fn mismatch(desc: &MessageDescriptor, value: &Value, prefix: &str) -> Option<Mismatch> {
    let Value::Object(map) = value else { return None };
    for (key, v) in map {
        let Some(field) = desc.get_field_by_json_name(key).or_else(|| desc.get_field_by_name(key)) else {
            continue; // unknown fields: serde's own message says it well
        };
        let path = if prefix.is_empty() {
            key.clone()
        } else {
            format!("{prefix}.{key}")
        };
        if v.is_null() {
            continue;
        }
        if field.is_map() {
            if !v.is_object() {
                return Some((path, key.clone(), "an object".into(), kind_of(v), false));
            }
            continue;
        }
        if field.is_list() {
            let Value::Array(items) = v else {
                return Some((path, key.clone(), "a list".into(), kind_of(v), false));
            };
            for (i, item) in items.iter().enumerate() {
                if let Some(m) = scalar_mismatch(&field, item, &format!("{path}[{i}]"), key) {
                    return Some(m);
                }
            }
            continue;
        }
        if let Some(m) = scalar_mismatch(&field, v, &path, key) {
            return Some(m);
        }
    }
    None
}

fn scalar_mismatch(field: &FieldDescriptor, v: &Value, path: &str, key: &str) -> Option<Mismatch> {
    let numeric_text = |s: &str| s.trim().parse::<f64>().is_ok() || matches!(s, "NaN" | "Infinity" | "-Infinity");
    let wrong = |expected: String, quote: bool| Some((path.to_string(), key.to_string(), expected, kind_of(v), quote));
    match field.kind() {
        Kind::String => match v {
            Value::String(_) => None,
            Value::Number(_) | Value::Bool(_) => wrong("text (string)".into(), true),
            _ => wrong("text (string)".into(), false),
        },
        Kind::Bytes => (!v.is_string())
            .then(|| wrong("base64 text (bytes)".into(), false))
            .flatten(),
        Kind::Bool => (!v.is_boolean())
            .then(|| wrong("true or false (bool)".into(), false))
            .flatten(),
        Kind::Enum(e) => match v {
            Value::String(_) | Value::Number(_) => None,
            _ => wrong(format!("one of the {} names", e.name()), false),
        },
        Kind::Message(m) => {
            // Well-known types have their own JSON forms (timestamps as text…).
            if m.full_name().starts_with("google.protobuf.") {
                return None;
            }
            match v {
                Value::Object(_) => mismatch(&m, v, path),
                _ => wrong(format!("an object ({})", m.name()), false),
            }
        }
        kind => {
            let name = format!("{kind:?}").to_lowercase();
            match v {
                Value::Number(_) => None,
                Value::String(s) if numeric_text(s) => None,
                _ => wrong(format!("a number ({name})"), false),
            }
        }
    }
}

fn kind_of(v: &Value) -> &'static str {
    match v {
        Value::String(_) => "text",
        Value::Number(_) => "a number",
        Value::Bool(_) => "true/false",
        Value::Array(_) => "a list",
        Value::Object(_) => "an object",
        Value::Null => "null",
    }
}

/// 1-based line of the first `"key":` in the text.
fn key_line(text: &str, key: &str) -> usize {
    let needle = format!("\"{key}\"");
    text.lines()
        .position(|l| l.contains(&needle) && l.split(&needle).nth(1).is_some_and(|r| r.trim_start().starts_with(':')))
        .map_or(1, |i| i + 1)
}

/// The text with the value of `"key"` on `line` put in quotes.
fn quote_value(text: &str, line: usize, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let mut out = Vec::new();
    let mut done = false;
    for (i, l) in text.lines().enumerate() {
        if i + 1 == line && !done {
            let at = l.find(&needle)? + needle.len();
            let (head, tail) = l.split_at(at);
            let colon = tail.find(':')?;
            let (sep, rest) = tail.split_at(colon + 1);
            let value_start = rest.len() - rest.trim_start().len();
            let (space, value) = rest.split_at(value_start);
            let end = value.find([',', '}', ' ', ']']).unwrap_or(value.len());
            let (token, after) = value.split_at(end);
            if token.is_empty() || token.starts_with('"') {
                return None;
            }
            out.push(format!("{head}{sep}{space}\"{token}\"{after}"));
            done = true;
        } else {
            out.push(l.to_string());
        }
    }
    let mut fixed = out.join("\n");
    if text.ends_with('\n') {
        fixed.push('\n');
    }
    done.then_some(fixed)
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
