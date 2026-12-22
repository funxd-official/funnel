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
    /// One entry per set of files: the pool, and every file read for it
    /// (imports too) with its modification time.
    cache: Mutex<HashMap<CacheKey, (Stamps, DescriptorPool)>>,
    /// Folders the user pointed at for imports (Import › Choose folder…).
    search_folders: Mutex<Vec<PathBuf>>,
}

/// The chosen files and the extra search folders.
type CacheKey = (Vec<PathBuf>, Vec<PathBuf>);

/// Files with their modification time: an edit to any of them, an imported
/// one included, invalidates the cache.
type Stamps = Vec<(PathBuf, Option<SystemTime>)>;

fn stamps<'a>(files: impl IntoIterator<Item = &'a PathBuf>) -> Stamps {
    files
        .into_iter()
        .map(|p| (p.clone(), std::fs::metadata(p).and_then(|m| m.modified()).ok()))
        .collect()
}

impl ProtoxRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn pool(&self, files: &[PathBuf]) -> Result<DescriptorPool, String> {
        let folders = self.search_folders.lock().expect("search folders").clone();
        let key: CacheKey = (files.to_vec(), folders.clone());
        if let Some((read, pool)) = self.cache.lock().expect("proto cache").get(&key) {
            if stamps(read.iter().map(|(p, _)| p)) == *read {
                return Ok(pool.clone());
            }
        }
        for p in files {
            if !p.exists() {
                return Err(format!("{} no longer exists. Import it again.", p.display()));
            }
        }
        let (sets, sources): (Vec<&PathBuf>, Vec<&PathBuf>) = files.iter().partition(|p| is_descriptor_set(p));
        let plan = (!sources.is_empty()).then(|| imports::plan(&sources, &folders));
        if let Some((_, import)) = plan.as_ref().and_then(|p| p.missing.first()) {
            return Err(imports::missing_message(import));
        }
        // Taken before compiling: an edit made meanwhile is seen next time.
        let read = stamps(sets.iter().copied().chain(plan.iter().flat_map(|p| &p.files)));
        let mut pool = match plan {
            None => DescriptorPool::new(),
            Some(plan) => {
                let mut resolver = protox::file::ChainFileResolver::new();
                resolver.add(imports::Resolver {
                    roots: plan.roots,
                    skip: plan.skip,
                });
                resolver.add(protox::file::GoogleFileResolver::new());
                let mut compiler = protox::Compiler::with_file_resolver(resolver);
                compiler.include_imports(true);
                compiler.open_files(&sources).map_err(|e| describe(&e))?;
                compiler.descriptor_pool()
            }
        };
        for set in sets {
            let bytes = std::fs::read(set).map_err(|e| format!("Can't read {}: {e}", set.display()))?;
            pool.decode_file_descriptor_set(bytes.as_slice())
                .map_err(|e| format!("{} is not a valid descriptor set: {e}", set.display()))?;
        }
        self.cache
            .lock()
            .expect("proto cache")
            .insert(key, (read, pool.clone()));
        Ok(pool)
    }

    /// Extra folders to look for imported .proto files in.
    pub fn set_search_folders(&self, dirs: Vec<PathBuf>) {
        *self.search_folders.lock().expect("search folders") = dirs;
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
    fn set_search_folders(&self, dirs: Vec<PathBuf>) {
        ProtoxRegistry::set_search_folders(self, dirs);
    }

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

    fn source_files(&self, files: &[PathBuf]) -> Result<Vec<(PathBuf, Vec<u8>)>, String> {
        let folders = self.search_folders.lock().expect("search folders").clone();
        let sources: Vec<&PathBuf> = files.iter().collect();
        let plan = imports::plan(&sources, &folders);
        if let Some((_, import)) = plan.missing.first() {
            return Err(imports::missing_message(import));
        }
        plan.files
            .into_iter()
            .map(|f| {
                let bytes = std::fs::read(&f).map_err(|e| format!("Can't read {}: {e}", f.display()))?;
                Ok((f, bytes))
            })
            .collect()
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

/// Google's standard error details, which few servers' own files import.
pub(crate) fn error_details() -> &'static DescriptorPool {
    const SOURCE: &str = r#"syntax = "proto3"; package google.rpc; import "google/protobuf/duration.proto";
        message ErrorInfo { string reason = 1; string domain = 2; map<string, string> metadata = 3; }
        message RetryInfo { google.protobuf.Duration retry_delay = 1; }
        message DebugInfo { repeated string stack_entries = 1; string detail = 2; }
        message QuotaFailure { message Violation { string subject = 1; string description = 2; }
            repeated Violation violations = 1; }
        message PreconditionFailure { message Violation { string type = 1; string subject = 2; string description = 3; }
            repeated Violation violations = 1; }
        message BadRequest { message FieldViolation { string field = 1; string description = 2; string reason = 3; }
            repeated FieldViolation field_violations = 1; }
        message RequestInfo { string request_id = 1; string serving_data = 2; }
        message ResourceInfo { string resource_type = 1; string resource_name = 2; string owner = 3; string description = 4; }
        message Help { message Link { string description = 1; string url = 2; } repeated Link links = 1; }
        message LocalizedMessage { string locale = 1; string message = 2; }"#;
    struct Own;
    impl protox::file::FileResolver for Own {
        fn open_file(&self, name: &str) -> Result<protox::file::File, protox::Error> {
            match name {
                "google/rpc/error_details.proto" => protox::file::File::from_source(name, SOURCE),
                _ => Err(protox::Error::file_not_found(name)),
            }
        }
    }
    static POOL: std::sync::OnceLock<DescriptorPool> = std::sync::OnceLock::new();
    POOL.get_or_init(|| {
        let mut resolver = protox::file::ChainFileResolver::new();
        resolver.add(Own);
        resolver.add(protox::file::GoogleFileResolver::new());
        let mut compiler = protox::Compiler::with_file_resolver(resolver);
        compiler.include_imports(true);
        compiler
            .open_file("google/rpc/error_details.proto")
            .expect("Funnel's own proto compiles");
        compiler.descriptor_pool()
    })
}

/// JSON → protobuf message, reporting the line of the first problem.
pub fn parse_message(desc: MessageDescriptor, json: &str) -> Result<DynamicMessage, SchemaIssue> {
    // A message pasted from a file a Windows editor saved can start with a BOM.
    let json = funnel_domain::without_bom(json);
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
    // Types with a JSON form of their own.
    match desc.full_name().strip_prefix("google.protobuf.") {
        Some("Timestamp") => return json!("2026-01-01T00:00:00Z"),
        Some("Duration") => return json!("1s"),
        Some("Struct") => return json!({}),
        Some("ListValue") => return json!([]),
        Some("Value") => return Value::Null,
        Some("FieldMask") => return json!(""),
        // Holds any message; this one has nothing to fill in.
        Some("Any") => {
            let empty = "google.protobuf.Empty";
            let known = desc.parent_pool().get_message_by_name(empty).is_some();
            return known
                .then(|| json!({"@type": format!("type.googleapis.com/{empty}"), "value": {}}))
                .into();
        }
        Some(
            "DoubleValue" | "FloatValue" | "Int64Value" | "UInt64Value" | "Int32Value" | "UInt32Value" | "BoolValue"
            | "StringValue" | "BytesValue",
        ) => {
            let value = desc.get_field_by_name("value");
            return value.map(|f| field_example(&f, depth)).into();
        }
        _ => {}
    }
    let mut obj = Map::new();
    for field in desc.fields() {
        // Only one of a oneof can be set.
        let first = field.containing_oneof().and_then(|o| o.fields().next());
        if first.is_some_and(|f| f != field) {
            continue;
        }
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
        Kind::Message(m) if depth >= 3 && !m.full_name().starts_with("google.protobuf.") => json!({}),
        Kind::Message(m) => example(&m, depth + 1),
    };
    if field.is_list() {
        json!([single])
    } else {
        single
    }
}

/// Finding the files a .proto imports, the way `protoc -I` / buf would,
/// without asking the user for include paths.
mod imports {
    use protox::file::{File, FileResolver};
    use std::collections::HashSet;
    use std::path::{Path, PathBuf};

    /// Option-only protos: they only annotate (HTTP routes, validation
    /// rules, docs). When their files aren't around, the options are left
    /// out; the messages and calls are the same without them.
    const OPTION_ONLY: [(&str, &str); 5] = [
        ("google/api/", "google.api."),
        ("validate/", "validate."),
        ("buf/validate/", "buf.validate."),
        ("protoc-gen-openapiv2/", "grpc.gateway.protoc_gen_openapiv2."),
        ("gogoproto/", "gogoproto."),
    ];

    pub struct Plan {
        /// Where imports are looked up, most general first.
        pub roots: Vec<PathBuf>,
        /// Option-only imports that aren't on disk.
        pub skip: HashSet<String>,
        /// `(file, import)` found nowhere.
        pub missing: Vec<(String, String)>,
        /// The sources and every file they import that is on disk.
        pub files: Vec<PathBuf>,
    }

    /// Follow the imports from `sources`. An import that isn't next to the
    /// file is looked for in the folders above it (`proto/orders/v1/x.proto`
    /// importing `common/v1/money.proto` finds `proto/`), then in `extra`.
    pub fn plan(sources: &[&PathBuf], extra: &[PathBuf]) -> Plan {
        let own: Vec<PathBuf> = sources
            .iter()
            .filter_map(|p| p.parent().map(Path::to_path_buf))
            .collect();
        let mut found_roots: Vec<PathBuf> = Vec::new();
        let mut skip = HashSet::new();
        let mut missing = Vec::new();
        let mut queue: Vec<PathBuf> = sources.iter().map(|p| (*p).clone()).collect();
        let mut seen = HashSet::new();
        while let Some(file) = queue.pop() {
            if !seen.insert(file.clone()) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&file) else {
                continue;
            };
            let here = file.parent().map(Path::to_path_buf).unwrap_or_default();
            for import in imports_of(&text) {
                if import.starts_with("google/protobuf/") {
                    continue; // built into the compiler
                }
                let known = std::iter::once(&here)
                    .chain(&found_roots)
                    .chain(extra)
                    .chain(&own)
                    .map(|r| r.join(&import))
                    .find(|p| p.is_file());
                if let Some(path) = known {
                    queue.push(path);
                    continue;
                }
                if let Some(root) = here.ancestors().skip(1).find(|a| a.join(&import).is_file()) {
                    found_roots.push(root.to_path_buf());
                    queue.push(root.join(&import));
                    continue;
                }
                if OPTION_ONLY.iter().any(|(dir, _)| import.starts_with(dir)) {
                    skip.insert(import);
                    continue;
                }
                let name = file
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                missing.push((name, import));
            }
        }
        // The widest folder first, so a file has one name however it's reached.
        found_roots.sort_by_key(|r| r.components().count());
        found_roots.dedup();
        let mut roots = found_roots;
        for r in extra.iter().chain(&own) {
            if !roots.contains(r) {
                roots.push(r.clone());
            }
        }
        let mut files: Vec<PathBuf> = seen.into_iter().filter(|f| f.is_file()).collect();
        files.sort();
        Plan {
            roots,
            skip,
            missing,
            files,
        }
    }

    pub fn missing_message(import: &str) -> String {
        format!("Can't find {import}: it isn't next to the file or in a folder above it.")
    }

    /// `import "a/b.proto";` lines (also `public` / `weak`).
    pub fn imports_of(text: &str) -> Vec<String> {
        text.lines()
            .filter_map(|line| {
                let rest = line.trim().strip_prefix("import")?;
                if !rest.starts_with(char::is_whitespace) && !rest.starts_with('"') {
                    return None;
                }
                let rest = rest.trim_start();
                let rest = rest
                    .strip_prefix("public")
                    .or_else(|| rest.strip_prefix("weak"))
                    .unwrap_or(rest)
                    .trim_start();
                let quote = rest.chars().next().filter(|c| *c == '"' || *c == '\'')?;
                let body = &rest[1..];
                Some(body[..body.find(quote)?].to_string())
            })
            .collect()
    }

    /// Looks files up in `roots`; leaves out option-only imports in `skip`.
    pub struct Resolver {
        pub roots: Vec<PathBuf>,
        pub skip: HashSet<String>,
    }

    impl FileResolver for Resolver {
        fn resolve_path(&self, path: &Path) -> Option<String> {
            self.roots.iter().find_map(|r| {
                let rel = path.strip_prefix(r).ok()?;
                Some(rel.to_string_lossy().replace('\\', "/"))
            })
        }

        fn open_file(&self, name: &str) -> Result<File, protox::Error> {
            let Some(path) = self.roots.iter().map(|r| r.join(name)).find(|p| p.is_file()) else {
                return Err(protox::Error::file_not_found(name));
            };
            let source = std::fs::read_to_string(&path)
                .map_err(|e| protox::Error::new(std::io::Error::other(format!("{name}: {e}"))))?;
            let skipped: Vec<&str> = imports_of(&source)
                .iter()
                .filter(|i| self.skip.contains(*i))
                .filter_map(|i| OPTION_ONLY.iter().find(|(dir, _)| i.starts_with(dir)).map(|(_, p)| *p))
                .collect();
            // Notepad and other Windows editors save a byte order mark first,
            // which protox reads as an invalid token.
            let text = funnel_domain::without_bom(&source);
            match (skipped.is_empty(), text.len() == source.len()) {
                (true, true) => File::open(name, &path),
                (true, false) => File::from_source(name, text),
                (false, _) => File::from_source(name, &without_options(text, &self.skip, &skipped)),
            }
        }
    }

    /// The source without the skipped imports and the options they define
    /// (`option (google.api.http) = {…};`, `[(validate.rules).string.min_len = 1]`).
    pub fn without_options(source: &str, imports: &HashSet<String>, prefixes: &[&str]) -> String {
        let is_option = |s: &str| {
            let s = s.trim_start();
            s.strip_prefix('(')
                .is_some_and(|r| prefixes.iter().any(|p| r.starts_with(p)))
        };
        let chars: Vec<char> = source.chars().collect();
        let mut out = String::with_capacity(source.len());
        let mut i = 0;
        while i < chars.len() {
            let rest: String = chars[i..chars.len().min(i + 64)].iter().collect();
            // Comments and strings are copied as they are.
            if rest.starts_with("//") {
                while i < chars.len() && chars[i] != '\n' {
                    out.push(chars[i]);
                    i += 1;
                }
                continue;
            }
            if rest.starts_with("/*") {
                let end = (i + 2..chars.len().saturating_sub(1))
                    .find(|&j| chars[j] == '*' && chars[j + 1] == '/')
                    .map_or(chars.len(), |j| j + 2);
                out.extend(&chars[i..end]);
                i = end;
                continue;
            }
            if chars[i] == '"' || chars[i] == '\'' {
                let end = string_end(&chars, i);
                out.extend(&chars[i..end]);
                i = end;
                continue;
            }
            let word_start = i == 0 || !(chars[i - 1].is_alphanumeric() || chars[i - 1] == '_');
            if word_start && rest.starts_with("import") {
                let line_end = (i..chars.len())
                    .find(|&j| chars[j] == ';')
                    .map_or(chars.len(), |j| j + 1);
                let stmt: String = chars[i..line_end].iter().collect();
                if imports_of(&stmt).first().is_some_and(|imp| imports.contains(imp)) {
                    i = line_end;
                    continue;
                }
            }
            if word_start && rest.starts_with("option") && is_option(&rest[6..]) {
                i = statement_end(&chars, i);
                continue;
            }
            if chars[i] == '[' {
                let end = bracket_end(&chars, i);
                let inner: String = chars[i + 1..end.saturating_sub(1).max(i + 1)].iter().collect();
                let kept: Vec<String> = split_top(&inner)
                    .into_iter()
                    .filter(|e| !is_option(e))
                    .map(|e| e.trim().to_string())
                    .collect();
                if !kept.is_empty() {
                    out.push('[');
                    out.push_str(&kept.join(", "));
                    out.push(']');
                }
                i = end;
                continue;
            }
            out.push(chars[i]);
            i += 1;
        }
        out
    }

    fn string_end(chars: &[char], start: usize) -> usize {
        let quote = chars[start];
        let mut j = start + 1;
        while j < chars.len() {
            match chars[j] {
                '\\' => j += 2,
                c if c == quote => return j + 1,
                _ => j += 1,
            }
        }
        chars.len()
    }

    /// Index after the `;` that ends the statement at `start` (braces nest).
    fn statement_end(chars: &[char], start: usize) -> usize {
        let mut depth = 0i32;
        let mut j = start;
        while j < chars.len() {
            match chars[j] {
                '"' | '\'' => {
                    j = string_end(chars, j);
                    continue;
                }
                '{' => depth += 1,
                '}' => depth -= 1,
                ';' if depth <= 0 => return j + 1,
                _ => {}
            }
            j += 1;
        }
        chars.len()
    }

    /// Index after the `]` matching the `[` at `start`.
    fn bracket_end(chars: &[char], start: usize) -> usize {
        let mut depth = 0i32;
        let mut j = start;
        while j < chars.len() {
            match chars[j] {
                '"' | '\'' => {
                    j = string_end(chars, j);
                    continue;
                }
                '[' | '{' => depth += 1,
                ']' | '}' => {
                    depth -= 1;
                    if depth == 0 {
                        return j + 1;
                    }
                }
                _ => {}
            }
            j += 1;
        }
        chars.len()
    }

    /// Split at commas that aren't inside braces, brackets or strings.
    fn split_top(text: &str) -> Vec<String> {
        let chars: Vec<char> = text.chars().collect();
        let (mut parts, mut cur, mut depth, mut j) = (Vec::new(), String::new(), 0i32, 0);
        while j < chars.len() {
            match chars[j] {
                '"' | '\'' => {
                    let end = string_end(&chars, j);
                    cur.extend(&chars[j..end]);
                    j = end;
                    continue;
                }
                '{' | '[' => depth += 1,
                '}' | ']' => depth -= 1,
                ',' if depth == 0 => {
                    parts.push(std::mem::take(&mut cur));
                    j += 1;
                    continue;
                }
                _ => {}
            }
            cur.push(chars[j]);
            j += 1;
        }
        if !cur.trim().is_empty() {
            parts.push(cur);
        }
        parts
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whatever the message holds, its example can be sent as it is.
    #[test]
    fn every_example_is_a_valid_message() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("k.proto");
        let types = [
            "Timestamp",
            "Duration",
            "Any",
            "Struct",
            "Value",
            "ListValue",
            "FieldMask",
            "Empty",
            "DoubleValue",
            "FloatValue",
            "Int64Value",
            "UInt64Value",
            "Int32Value",
            "UInt32Value",
            "BoolValue",
            "StringValue",
            "BytesValue",
        ];
        let mut text = String::from("syntax = \"proto3\"; package k;\n");
        for import in [
            "timestamp",
            "duration",
            "any",
            "struct",
            "wrappers",
            "field_mask",
            "empty",
        ] {
            text += &format!("import \"google/protobuf/{import}.proto\";\n");
        }
        text += "enum E { ZERO = 0; }\n\
                 message Node { Node child = 1; repeated Node many = 2; map<string, Node> by = 3;\n\
                 oneof o { string a = 4; Node b = 5; google.protobuf.Any c = 6; }\n\
                 optional int64 n = 7; bytes d = 8; repeated E e = 9; google.protobuf.Int64Value w = 10;\n";
        for (i, t) in types.iter().enumerate() {
            text += &format!(
                "google.protobuf.{t} f{i} = {}; repeated google.protobuf.{t} r{i} = {};\n",
                i + 20,
                i + 60
            );
        }
        text += "}\nservice S { rpc Node(Node) returns (Node);\n";
        for t in types {
            text += &format!("rpc {t}(google.protobuf.{t}) returns (Node);\n");
        }
        std::fs::write(&file, text + "}").unwrap();
        let (registry, files) = (ProtoxRegistry::new(), [file]);
        for method in std::iter::once("Node").chain(types) {
            let json = registry.example_message(&files, "k.S", method).unwrap();
            let valid = registry.validate(&files, "k.S", method, &json);
            assert!(valid.is_ok(), "{method}: {valid:?}\n{json}");
        }
    }

    /// Half downloaded, or still being typed: an error, never a crash.
    #[test]
    fn a_cut_proto_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.proto");
        let text = "syntax = \"proto3\";\nimport \"google/api/annotations.proto\";\nmessage A { string a = 1 [";
        std::fs::write(&file, text).unwrap();
        assert!(ProtoxRegistry::new().load(&[file]).is_err());
    }

    /// Saved by Notepad: a byte order mark first, CRLF line ends.
    #[test]
    fn a_proto_and_a_message_with_a_bom_are_read() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("b.proto");
        let text = "\u{feff}syntax = \"proto3\";\r\npackage p;\r\nservice S { rpc M (A) returns (A); }\r\nmessage A { string a = 1; }\r\n";
        std::fs::write(&file, text).unwrap();
        let (registry, files) = (ProtoxRegistry::new(), [file]);
        assert!(registry.load(&files).is_ok());
        assert!(registry.validate(&files, "p.S", "M", "\u{feff}{\"a\": \"x\"}").is_ok());
    }
}
