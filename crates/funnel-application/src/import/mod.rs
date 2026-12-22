//! Use case: one import door for every format (screen 02).
//! Detect what each input is, preview it, then apply it to a collection.

pub mod curl;
pub mod postman;

use crate::ports::{ProtoRegistry, ProtoSchema};
use funnel_domain::{
    Collection, EnvironmentSet, Folder, GrpcRequest, HttpRequest, Node, Request, RequestKind, Variable,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A file picked or dropped by the user, already read by the caller.
pub struct ImportFile {
    pub path: PathBuf,
    pub contents: Result<String, String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceKind {
    Proto,
    /// Services read from a running server through reflection.
    Server,
    Postman,
    PostmanEnv,
    Curl,
    DotEnv,
    Unknown,
}

impl SourceKind {
    pub fn badge(self) -> &'static str {
        match self {
            SourceKind::Proto => ".proto",
            SourceKind::Server => "gRPC server",
            SourceKind::Postman => "Collection",
            SourceKind::PostmanEnv => "Environment",
            SourceKind::Curl => "cURL",
            SourceKind::DotEnv => ".env",
            SourceKind::Unknown => "Unknown",
        }
    }
}

enum Payload {
    Proto {
        files: Vec<PathBuf>,
        schema: ProtoSchema,
        /// Address and TLS of the server the schema came from (reflection).
        server: Option<(String, bool)>,
    },
    Postman(postman::PostmanCollection),
    Env(postman::PostmanEnvironment),
    Curl(Box<HttpRequest>),
    DotEnv {
        name: String,
        text: String,
    },
    Nothing,
}

/// Unlock every locked `.env` among `sources` with one password. All of
/// them open, or none is changed (`false`: a wrong password).
pub fn unlock_sources(sources: &mut [ImportSource], open: &mut dyn FnMut(&str) -> Option<String>) -> bool {
    let mut plain = Vec::new();
    for (i, s) in sources.iter().enumerate() {
        if let Payload::DotEnv { text, .. } = &s.payload {
            if funnel_domain::environment::is_locked(text) {
                match funnel_domain::environment::unlock_dotenv(text, open) {
                    Some(p) => plain.push((i, p)),
                    None => return false,
                }
            }
        }
    }
    for (i, p) in plain {
        if let Payload::DotEnv { text, .. } = &mut sources[i].payload {
            *text = p;
            sources[i].warning = None;
        }
    }
    true
}

/// One detected row in the Import dialog.
pub struct ImportSource {
    pub kind: SourceKind,
    pub title: String,
    pub detail: String,
    /// Imports, but with caveats (shown in accent).
    pub warning: Option<String>,
    /// Will be skipped (shown in danger).
    pub error: Option<String>,
    payload: Payload,
}

impl ImportSource {
    /// A `.env` whose values are locked with a password.
    pub fn is_locked(&self) -> bool {
        matches!(&self.payload, Payload::DotEnv { text, .. } if funnel_domain::environment::is_locked(text))
    }

    pub fn is_importable(&self) -> bool {
        self.error.is_none() && !matches!(self.payload, Payload::Nothing)
    }

    fn failed(kind: SourceKind, title: String, error: String) -> Self {
        Self {
            kind,
            title,
            detail: String::new(),
            warning: None,
            error: Some(error),
            payload: Payload::Nothing,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImportSummary {
    pub requests: usize,
    pub environments: usize,
    pub proto_files: usize,
    /// Collections left out because the same one is already there.
    pub already_there: usize,
}

impl ImportSummary {
    /// "Adds 30 requests, 1 environment, 5 proto files".
    pub fn sentence(&self) -> String {
        let mut parts = Vec::new();
        let plural = |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        if self.requests > 0 {
            parts.push(plural(self.requests, "request", "requests"));
        }
        if self.environments > 0 {
            parts.push(plural(self.environments, "environment", "environments"));
        }
        if self.proto_files > 0 {
            parts.push(plural(self.proto_files, "proto file", "proto files"));
        }
        let already = match self.already_there {
            0 => String::new(),
            1 => "1 collection was already there".into(),
            n => format!("{n} collections were already there"),
        };
        match (parts.is_empty(), already.is_empty()) {
            (true, true) => "Nothing to import yet".into(),
            (true, false) => format!("Nothing new: {already}"),
            (false, true) => format!("Adds {}", parts.join(", ")),
            (false, false) => format!("Adds {} ({already})", parts.join(", ")),
        }
    }
}

pub struct ImportService {
    protos: Arc<dyn ProtoRegistry>,
}

impl ImportService {
    pub fn new(protos: Arc<dyn ProtoRegistry>) -> Self {
        Self { protos }
    }

    /// Detect every file. All .proto files form one source so that imports
    /// between them resolve.
    pub fn detect(&self, files: Vec<ImportFile>) -> Vec<ImportSource> {
        let (protos, others): (Vec<_>, Vec<_>) = files
            .into_iter()
            .partition(|f| f.path.extension().is_some_and(|e| e == "proto"));
        let mut out = Vec::new();
        if !protos.is_empty() {
            out.push(self.detect_protos(protos.into_iter().map(|f| f.path).collect()));
        }
        out.extend(others.into_iter().map(detect_file));
        out
    }

    /// Detect pasted text: a cURL command.
    pub fn detect_text(&self, text: &str) -> Option<ImportSource> {
        let text = text.trim();
        if text.is_empty() {
            return None;
        }
        if curl::looks_like_curl(text) {
            return Some(match curl::parse(text) {
                Ok(req) => ImportSource {
                    kind: SourceKind::Curl,
                    title: format!("{} {}", req.method.as_str(), req.url),
                    detail: "cURL command · 1 request".into(),
                    warning: None,
                    error: None,
                    payload: Payload::Curl(Box::new(req)),
                },
                Err(e) => ImportSource::failed(SourceKind::Curl, "cURL command".into(), e),
            });
        }
        if text.starts_with("grpcurl") {
            return Some(ImportSource::failed(
                SourceKind::Unknown,
                "grpcurl command".into(),
                "Type the server address under \"Or load gRPC services from a running server\" above.".into(),
            ));
        }
        Some(ImportSource::failed(
            SourceKind::Unknown,
            text.chars().take(60).collect(),
            "Not a cURL command. Paste one that starts with curl, or drop files above.".into(),
        ))
    }

    pub fn summarize(&self, sources: &[ImportSource]) -> ImportSummary {
        let mut s = ImportSummary::default();
        for src in sources.iter().filter(|s| s.is_importable()) {
            match &src.payload {
                Payload::Proto { files, schema, .. } => {
                    s.proto_files += files.len();
                    s.requests += schema.services.iter().map(|svc| svc.methods.len()).sum::<usize>();
                }
                Payload::Postman(c) => s.requests += c.request_count,
                Payload::Curl(_) => s.requests += 1,
                Payload::Env(_) | Payload::DotEnv { .. } => s.environments += 1,
                Payload::Nothing => {}
            }
        }
        s
    }

    pub fn apply(&self, sources: &[ImportSource], target: &mut Collection, envs: &mut EnvironmentSet) -> ImportSummary {
        let mut summary = self.summarize(sources);
        for src in sources.iter().filter(|s| s.is_importable()) {
            match &src.payload {
                Payload::Proto { files, schema, server } => {
                    add_protos(target, envs, files, schema, server.as_ref(), self.protos.as_ref())
                }
                Payload::Postman(c) => {
                    // The same file imported again: a second, identical folder
                    // would only make the user pick between twins.
                    let twin = target
                        .nodes
                        .iter()
                        .any(|n| matches!(n, Node::Folder(f) if f.name == c.name && same_nodes(&f.children, &c.nodes)));
                    if twin {
                        summary.requests -= c.request_count;
                        summary.already_there += 1;
                        continue;
                    }
                    let mut folder = Folder::new(&c.name);
                    folder.children = c.nodes.clone();
                    target.nodes.push(Node::Folder(folder));
                    // For every environment, like the collection had them; a
                    // value already here stays.
                    for (key, value, secret) in &c.variables {
                        if !envs.variables.iter().any(|v| &v.name == key) {
                            let var = upsert_variable(envs, key, *secret);
                            var.in_globals = true;
                            var.global = value.clone();
                        }
                    }
                }
                Payload::Curl(req) => {
                    let name = curl_request_name(req);
                    target
                        .folder_mut("Imported")
                        .children
                        .push(Node::Request(Request::new(name, RequestKind::Http((**req).clone()))));
                }
                Payload::Env(e) => {
                    let id = envs.add_environment(&e.name);
                    for (key, value, secret) in &e.values {
                        upsert_variable(envs, key, *secret).values.insert(id, value.clone());
                    }
                }
                Payload::DotEnv { name, text } => {
                    let id = envs.add_environment(name);
                    envs.import_dotenv(id, text);
                }
                Payload::Nothing => {}
            }
        }
        summary
    }

    fn detect_protos(&self, files: Vec<PathBuf>) -> ImportSource {
        let names = files
            .iter()
            .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .collect::<Vec<_>>()
            .join(", ");
        match self.protos.load(&files) {
            Ok(schema) => {
                let methods: usize = schema.services.iter().map(|s| s.methods.len()).sum();
                let streaming = schema
                    .services
                    .iter()
                    .flat_map(|s| &s.methods)
                    .filter(|m| m.client_streaming || m.server_streaming)
                    .count();
                ImportSource {
                    kind: SourceKind::Proto,
                    title: names,
                    detail: format!(
                        "gRPC · {} {} · {methods} methods",
                        schema.services.len(),
                        if schema.services.len() == 1 {
                            "service"
                        } else {
                            "services"
                        }
                    ),
                    warning: (streaming > 0).then(|| {
                        format!(
                            "{streaming} streaming methods are imported; only unary calls can be sent in this version"
                        )
                    }),
                    error: None,
                    payload: Payload::Proto {
                        files,
                        schema,
                        server: None,
                    },
                }
            }
            Err(e) => ImportSource::failed(SourceKind::Proto, names, e),
        }
    }

    /// Imported .proto files become one descriptor set inside the workspace
    /// (via `bundle`, i.e. `WorkspaceService::bundle_protos`), so requests
    /// don't depend on where the .proto tree lives on this machine. On
    /// failure the files are kept; the repository then keeps their paths
    /// out of the shared YAML.
    pub fn bundle_protos(&self, sources: &mut [ImportSource], bundle: impl Fn(&[PathBuf]) -> Option<Vec<PathBuf>>) {
        for src in sources.iter_mut() {
            let Payload::Proto {
                files, server: None, ..
            } = &mut src.payload
            else {
                continue;
            };
            if files.iter().all(|f| f.extension().is_some_and(|e| e == "binpb")) {
                continue;
            }
            if let Some(paths) = bundle(files) {
                *files = paths;
            }
        }
    }

    /// Servers' schemas (reflection) kept outside the workspace while the
    /// Import dialog was open move into it now, at Apply.
    pub fn store_reflected(&self, sources: &mut [ImportSource], store: impl Fn(&Path) -> Option<PathBuf>) {
        for src in sources.iter_mut() {
            if let Payload::Proto {
                files, server: Some(_), ..
            } = &mut src.payload
            {
                for f in files.iter_mut() {
                    if let Some(path) = store(f) {
                        *f = path;
                    }
                }
            }
        }
    }

    /// Services a running server reported through reflection, already saved
    /// as a descriptor set at `set`.
    pub fn detect_reflected(&self, address: &str, tls: bool, set: PathBuf) -> ImportSource {
        let mut source = self.detect_protos(vec![set]);
        source.kind = SourceKind::Server;
        source.title = address.to_string();
        if let Payload::Proto { server, schema, .. } = &mut source.payload {
            *server = Some((address.to_string(), tls));
            source.detail = format!(
                "{} · from the server itself",
                schema
                    .services
                    .iter()
                    .map(|s| s.full_name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        source
    }

    /// A failed reflection attempt, shown as a row the user can read.
    pub fn reflection_failed(&self, address: &str, error: String) -> ImportSource {
        ImportSource::failed(SourceKind::Server, address.to_string(), error)
    }
}

fn detect_file(file: ImportFile) -> ImportSource {
    let name = file
        .path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| file.path.display().to_string());
    let text = match file.contents {
        Ok(t) => t,
        Err(e) => return ImportSource::failed(SourceKind::Unknown, name, e),
    };
    if name.ends_with(".env") || name == ".env" || name.starts_with(".env.") {
        let count = text
            .lines()
            .filter(|l| l.contains('=') && !l.trim_start().starts_with('#'))
            .count();
        let env_name = name
            .trim_start_matches(".env.")
            .trim_end_matches(".env")
            .trim_matches('.');
        return ImportSource {
            kind: SourceKind::DotEnv,
            title: name.clone(),
            detail: format!("Environment · {count} variables"),
            warning: funnel_domain::environment::is_locked(&text)
                .then(|| "Protected with a password: Funnel asks for it when you import.".to_string()),
            error: None,
            payload: Payload::DotEnv {
                name: if env_name.is_empty() {
                    "Imported".into()
                } else {
                    title_case(env_name)
                },
                text,
            },
        };
    }
    let json: serde_json::Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(_) if curl::looks_like_curl(&text) => {
            return match curl::parse(&text) {
                Ok(req) => ImportSource {
                    kind: SourceKind::Curl,
                    title: name,
                    detail: "cURL command · 1 request".into(),
                    warning: None,
                    error: None,
                    payload: Payload::Curl(Box::new(req)),
                },
                Err(e) => ImportSource::failed(SourceKind::Curl, name, e),
            }
        }
        Err(_) => {
            return ImportSource::failed(
                SourceKind::Unknown,
                name,
                "Not a format Funnel knows: .proto, collection .json, .env or a cURL command.".into(),
            )
        }
    };
    if postman::is_collection(&json) {
        let c = postman::parse_collection(&json);
        ImportSource {
            kind: SourceKind::Postman,
            title: name,
            detail: format!("Collection · {} requests · {} folders", c.request_count, c.folder_count),
            warning: postman_warning(&c),
            error: None,
            payload: Payload::Postman(c),
        }
    } else if postman::is_environment(&json) {
        let e = postman::parse_environment(&json);
        ImportSource {
            kind: SourceKind::PostmanEnv,
            title: name,
            detail: format!("Environment · {} variables", e.values.len()),
            warning: None,
            error: None,
            payload: Payload::Env(e),
        }
    } else {
        ImportSource::failed(
            SourceKind::Unknown,
            name,
            "This JSON isn’t a collection or an environment Funnel can read.".into(),
        )
    }
}

/// What of a collection won't come along, for the Import dialog.
/// Same names, requests and folders, whatever their ids (every import
/// makes new ones).
fn same_nodes(a: &[Node], b: &[Node]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|pair| match pair {
            (Node::Folder(x), Node::Folder(y)) => x.name == y.name && same_nodes(&x.children, &y.children),
            (Node::Request(x), Node::Request(y)) => {
                let Request {
                    id: _,
                    name,
                    kind,
                    captures,
                    scripts,
                } = x;
                (name, kind, captures, scripts) == (&y.name, &y.kind, &y.captures, &y.scripts)
            }
            _ => false,
        })
}

fn postman_warning(c: &postman::PostmanCollection) -> Option<String> {
    let mut parts = Vec::new();
    if c.script_count > 0 {
        parts.push(format!("{} scripts can't be imported and are skipped", c.script_count));
    }
    if c.example_count > 0 {
        parts.push(format!(
            "{} examples can't be imported and are skipped",
            c.example_count
        ));
    }
    if !c.skipped.is_empty() {
        let more = match c.skipped.len().saturating_sub(3) {
            0 => String::new(),
            n => format!(" and {n} more"),
        };
        let first: Vec<&str> = c.skipped.iter().take(3).map(String::as_str).collect();
        parts.push(format!("Not supported: {}{more}", first.join(", ")));
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// One request per method, grouped `file › service`. Importing the same
/// service again updates its requests in place (keeping edited messages)
/// instead of adding a second copy.
fn add_protos(
    target: &mut Collection,
    envs: &EnvironmentSet,
    files: &[PathBuf],
    schema: &ProtoSchema,
    server: Option<&(String, bool)>,
    protos: &dyn ProtoRegistry,
) {
    let (address, tls) = match server {
        Some((address, tls)) => (address.clone(), *tls),
        None if envs.variables.iter().any(|v| v.name == "host") => ("{{host}}".to_string(), false),
        None => ("localhost:50051".to_string(), false),
    };
    for svc in &schema.services {
        let file_folder = target.folder_mut(&svc.file);
        let existing = file_folder.children.iter().position(|n| match n {
            Node::Folder(f) => f.name == svc.name,
            _ => false,
        });
        let service_folder = match existing {
            Some(i) => match &mut file_folder.children[i] {
                Node::Folder(f) => f,
                _ => unreachable!("matched a folder above"),
            },
            None => {
                file_folder.children.push(Node::Folder(Folder::new(&svc.name)));
                match file_folder.children.last_mut() {
                    Some(Node::Folder(f)) => f,
                    _ => unreachable!("just pushed a folder"),
                }
            }
        };
        for m in &svc.methods {
            let current = service_folder.children.iter_mut().find_map(|n| match n {
                Node::Request(r) => match &mut r.kind {
                    RequestKind::Grpc(g) if g.method == m.name && g.service == svc.full_name => Some(g),
                    _ => None,
                },
                _ => None,
            });
            match current {
                Some(g) => {
                    g.proto_files = files.to_vec();
                    if server.is_some() {
                        g.address = address.clone();
                        g.tls = tls;
                    }
                    // Keep the user's message unless it no longer fits the proto.
                    if protos.validate(files, &svc.full_name, &m.name, &g.message).is_err() {
                        g.message = example(protos, files, &svc.full_name, &m.name);
                    }
                }
                None => service_folder.children.push(Node::Request(Request::new(
                    &m.name,
                    RequestKind::Grpc(GrpcRequest {
                        address: address.clone(),
                        tls,
                        proto_files: files.to_vec(),
                        service: svc.full_name.clone(),
                        method: m.name.clone(),
                        message: example(protos, files, &svc.full_name, &m.name),
                        ..Default::default()
                    }),
                ))),
            }
        }
    }
}

fn example(protos: &dyn ProtoRegistry, files: &[PathBuf], service: &str, method: &str) -> String {
    protos
        .example_message(files, service, method)
        .unwrap_or_else(|_| "{}".into())
}

fn upsert_variable<'a>(envs: &'a mut EnvironmentSet, name: &str, secret: bool) -> &'a mut Variable {
    let idx = match envs.variables.iter().position(|v| v.name == name) {
        Some(i) => i,
        None => {
            envs.variables.push(Variable::new(name));
            envs.variables.len() - 1
        }
    };
    let var = &mut envs.variables[idx];
    var.secret |= secret;
    var
}

/// `GET /delay/6`, `POST /v2/sessions`, `GET api.example.com` (no path).
fn curl_request_name(req: &HttpRequest) -> String {
    let (base, _) = funnel_domain::url::split_query(&req.url);
    let rest = base.split_once("://").map(|(_, r)| r).unwrap_or(base);
    let path = match rest.find('/') {
        Some(i) if rest[i..].trim_end_matches('/').len() > 1 => rest[i..].trim_end_matches('/'),
        _ => rest.trim_end_matches('/'),
    };
    let path = if path.chars().count() > 48 {
        format!(
            "…{}",
            path.chars()
                .rev()
                .take(47)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<String>()
        )
    } else {
        path.to_string()
    };
    format!("{} {path}", req.method.as_str())
}

fn title_case(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::{MethodInfo, SchemaIssue, ServiceInfo};

    /// Two methods; any JSON object is a valid message.
    struct FakeRegistry;

    impl ProtoRegistry for FakeRegistry {
        fn load(&self, _: &[PathBuf]) -> Result<ProtoSchema, String> {
            let method = |name: &str| MethodInfo {
                name: name.into(),
                client_streaming: false,
                server_streaming: false,
            };
            Ok(ProtoSchema {
                services: vec![ServiceInfo {
                    file: "rs.proto".into(),
                    full_name: "rs.RsService".into(),
                    name: "RsService".into(),
                    methods: vec![method("List"), method("Get")],
                }],
            })
        }

        fn validate(&self, _: &[PathBuf], _: &str, _: &str, json: &str) -> Result<(), SchemaIssue> {
            serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(json)
                .map(|_| ())
                .map_err(|e| SchemaIssue {
                    line: e.line(),
                    message: e.to_string(),
                    fix: None,
                })
        }

        fn example_message(&self, _: &[PathBuf], _: &str, method: &str) -> Result<String, String> {
            Ok(format!("{{\"{method}\": \"\"}}"))
        }

        fn descriptor_set(&self, _: &[PathBuf]) -> Result<Vec<u8>, String> {
            Ok(b"set".to_vec())
        }
    }

    fn grpc_requests(c: &Collection) -> Vec<GrpcRequest> {
        c.requests()
            .into_iter()
            .filter_map(|r| match &r.kind {
                RequestKind::Grpc(g) => Some(g.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn reflected_import_uses_server_and_reimport_merges() {
        let import = ImportService::new(Arc::new(FakeRegistry));
        let mut target = Collection::new("Shop");
        let mut envs = EnvironmentSet::default();

        let source = import.detect_reflected("localhost:8081", false, PathBuf::from("localhost-8081.binpb"));
        assert_eq!(source.kind, SourceKind::Server);
        import.apply(std::slice::from_ref(&source), &mut target, &mut envs);
        let first = grpc_requests(&target);
        assert_eq!(first.len(), 2);
        assert!(first.iter().all(|g| g.address == "localhost:8081" && !g.tls));
        assert_eq!(first[0].message, "{\"List\": \"\"}");

        // The user edits a message, then imports the same server again.
        fn edit(nodes: &mut [Node]) {
            for n in nodes {
                match n {
                    Node::Folder(f) => edit(&mut f.children),
                    Node::Request(r) => {
                        if let RequestKind::Grpc(g) = &mut r.kind {
                            if g.method == "List" {
                                g.message = "{\"List\": \"edited\"}".into();
                            }
                        }
                    }
                }
            }
        }
        edit(&mut target.nodes);
        import.apply(std::slice::from_ref(&source), &mut target, &mut envs);
        let again = grpc_requests(&target);
        assert_eq!(again.len(), 2, "no duplicate service folder");
        assert_eq!(again[0].message, "{\"List\": \"edited\"}", "edited message kept");
    }

    #[test]
    fn imported_protos_are_bundled_into_the_workspace() {
        let import = ImportService::new(Arc::new(FakeRegistry));
        let mut sources = vec![import.detect_protos(vec![PathBuf::from("/far/away/rs.proto")])];
        let asked = std::sync::Mutex::new(Vec::new());
        import.bundle_protos(&mut sources, |files| {
            asked.lock().unwrap().push(files.to_vec());
            Some(vec![PathBuf::from("/ws/protos/rs.binpb")])
        });
        assert_eq!(*asked.lock().unwrap(), vec![vec![PathBuf::from("/far/away/rs.proto")]]);

        let mut target = Collection::new("Shop");
        import.apply(&sources, &mut target, &mut EnvironmentSet::default());
        let files: Vec<_> = grpc_requests(&target).into_iter().map(|g| g.proto_files).collect();
        assert!(
            files.iter().all(|f| f == &vec![PathBuf::from("/ws/protos/rs.binpb")]),
            "{files:?}"
        );
    }

    #[test]
    fn a_collections_variables_become_globals_and_never_replace_a_value() {
        let import = ImportService::new(Arc::new(FakeRegistry));
        let sources = import.detect(vec![ImportFile {
            path: "shop.json".into(),
            contents: Ok(r#"{"info": {"name": "Shop", "schema": "postman"}, "item": [],
                "variable": [{"key": "baseUrl", "value": "https://a.dev"}, {"key": "mine", "value": "theirs"}]}"#
                .into()),
        }]);
        let mut envs = EnvironmentSet::default();
        let env = envs.add_environment("Staging");
        envs.set_value(env, "mine", "kept");
        import.apply(&sources, &mut Collection::new("c"), &mut envs);
        let scope = envs.scope();
        assert_eq!(scope.get("baseUrl"), Some("https://a.dev"));
        let mine = envs.variables.iter().find(|v| v.name == "mine").unwrap();
        assert_eq!((mine.value_in(env), mine.global.as_str()), ("kept", ""));
    }

    #[test]
    fn the_same_postman_file_twice_is_imported_once() {
        let import = ImportService::new(Arc::new(FakeRegistry));
        let file = |url: &str| ImportFile {
            path: "shop.json".into(),
            contents: Ok(format!(
                r#"{{"info": {{"name": "Shop", "schema": "postman"}},
                    "item": [{{"name": "Get", "request": {{"method": "GET", "url": "{url}"}}}}]}}"#
            )),
        };
        let (mut target, mut envs) = (Collection::new("c"), EnvironmentSet::default());
        let first = import.apply(&import.detect(vec![file("https://a.dev/x")]), &mut target, &mut envs);
        assert_eq!(first.requests, 1);
        let again = import.apply(&import.detect(vec![file("https://a.dev/x")]), &mut target, &mut envs);
        assert_eq!((again.requests, again.already_there), (0, 1));
        assert_eq!(again.sentence(), "Nothing new: 1 collection was already there");
        assert_eq!(target.nodes.len(), 1);
        // Changed since: it's another collection, and it's added.
        import.apply(&import.detect(vec![file("https://a.dev/y")]), &mut target, &mut envs);
        assert_eq!(target.nodes.len(), 2);
    }

    #[test]
    fn curl_requests_are_named_after_their_path() {
        let name = |url: &str| {
            curl_request_name(&HttpRequest {
                url: url.into(),
                ..Default::default()
            })
        };
        assert_eq!(name("https://httpbin.org/delay/6"), "GET /delay/6");
        assert_eq!(name("https://api.x.dev/v2/sessions/?a=1"), "GET /v2/sessions");
        assert_eq!(name("https://api.x.dev/"), "GET api.x.dev");
    }
}
