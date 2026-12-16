use crate::ids::RequestId;
use crate::url;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Protocol {
    Http,
    Grpc,
    WebSocket,
}

impl Protocol {
    /// Short family label shown next to folders ("REST", "gRPC", "WS").
    pub fn family_label(self) -> &'static str {
        match self {
            Protocol::Http => "REST",
            Protocol::Grpc => "gRPC",
            Protocol::WebSocket => "WS",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum HttpMethod {
    Get,
    Post,
    Put,
    Patch,
    Delete,
    Head,
    Options,
}

impl HttpMethod {
    pub const ALL: [HttpMethod; 7] = [
        HttpMethod::Get,
        HttpMethod::Post,
        HttpMethod::Put,
        HttpMethod::Patch,
        HttpMethod::Delete,
        HttpMethod::Head,
        HttpMethod::Options,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            HttpMethod::Get => "GET",
            HttpMethod::Post => "POST",
            HttpMethod::Put => "PUT",
            HttpMethod::Patch => "PATCH",
            HttpMethod::Delete => "DELETE",
            HttpMethod::Head => "HEAD",
            HttpMethod::Options => "OPTIONS",
        }
    }

    /// Badge text; DELETE is shortened to fit the 3–4 character badge column.
    pub fn badge(self) -> &'static str {
        match self {
            HttpMethod::Delete => "DEL",
            HttpMethod::Options => "OPT",
            other => other.as_str(),
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|m| m.as_str().eq_ignore_ascii_case(s.trim()))
    }

    /// Methods that change server state; Production protection asks before these.
    pub fn is_mutating(self) -> bool {
        matches!(
            self,
            HttpMethod::Post | HttpMethod::Put | HttpMethod::Patch | HttpMethod::Delete
        )
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct KeyValue {
    #[serde(default = "enabled_default", skip_serializing_if = "is_true")]
    pub enabled: bool,
    pub key: String,
    #[serde(default)]
    pub value: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
}

fn enabled_default() -> bool {
    true
}

// Helpers that keep the YAML short: a value equal to what reading assumes
// when it's missing isn't written.
pub(crate) fn is_true(v: &bool) -> bool {
    *v
}

pub(crate) fn is_false(v: &bool) -> bool {
    !*v
}

pub(crate) fn is_default<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}

impl KeyValue {
    pub fn new(key: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            enabled: true,
            key: key.into(),
            value: value.into(),
            description: String::new(),
        }
    }

    pub fn is_blank(&self) -> bool {
        self.key.trim().is_empty() && self.value.trim().is_empty()
    }
}

/// Key–value rows (headers, gRPC metadata) as a JSON object, e.g. to copy
/// them or edit them as text. Enabled rows only, in order; a key that
/// appears more than once becomes an array.
pub fn kv_to_json(rows: &[KeyValue]) -> String {
    let mut pairs: Vec<(String, Vec<String>)> = Vec::new();
    for r in rows.iter().filter(|r| r.enabled && !r.is_blank()) {
        match pairs.iter_mut().find(|(k, _)| *k == r.key) {
            Some((_, values)) => values.push(r.value.clone()),
            None => pairs.push((r.key.clone(), vec![r.value.clone()])),
        }
    }
    if pairs.is_empty() {
        return "{}".into();
    }
    let quote = |s: &str| serde_json::to_string(s).unwrap_or_default();
    let body: Vec<String> = pairs
        .iter()
        .map(|(k, values)| {
            let value = match values.as_slice() {
                [one] => quote(one),
                many => format!("[{}]", many.iter().map(|v| quote(v)).collect::<Vec<_>>().join(", ")),
            };
            format!("  {}: {value}", quote(k))
        })
        .collect();
    format!("{{\n{}\n}}", body.join(",\n"))
}

/// Rows from a JSON object such as `{"authorization": "Bearer {{token}}"}`.
/// Order is kept. Strings are used as they are (variables keep working),
/// numbers and booleans become text, an array gives one row per item and a
/// nested object stays JSON. Descriptions and switched-off rows of `old`
/// are kept.
pub fn kv_from_json(text: &str, old: &[KeyValue]) -> Result<Vec<KeyValue>, String> {
    let pairs: OrderedObject = serde_json::from_str(crate::without_bom(text)).map_err(|e| {
        if e.is_data() {
            "Expected an object like {\"key\": \"value\"}.".to_string()
        } else {
            format!("Line {}, column {}: {}", e.line(), e.column(), plain_json_error(&e))
        }
    })?;
    // A number stays as it was typed: read as a value, 1.10 would come back as 1.1.
    // What only looks like JSON (half a surrogate pair, a number too big to
    // count) is refused here, as it was when the whole text was read at once.
    let as_text = |key: &str, raw: &RawValue| match serde_json::from_str(raw.get()) {
        Ok(serde_json::Value::String(s)) => Ok(s),
        Ok(serde_json::Value::Null) => Ok(String::new()),
        Ok(serde_json::Value::Number(_)) => Ok(raw.get().to_string()),
        Ok(other) => Ok(other.to_string()),
        Err(e) => Err(format!("{key}: {}", plain_json_error(&e))),
    };
    let mut rows = Vec::new();
    for (key, value) in pairs.0 {
        let values: Vec<String> = match serde_json::from_str::<Vec<&RawValue>>(value.get()) {
            Ok(items) => items.into_iter().map(|v| as_text(&key, v)).collect::<Result<_, _>>()?,
            Err(_) => vec![as_text(&key, &value)?],
        };
        for value in values {
            let description = old
                .iter()
                .find(|o| o.enabled && o.key == key)
                .map(|o| o.description.clone())
                .unwrap_or_default();
            rows.push(KeyValue {
                enabled: true,
                key: key.clone(),
                value,
                description,
            });
        }
    }
    rows.extend(old.iter().filter(|o| !o.enabled).cloned());
    Ok(rows)
}

/// serde's message without its trailing "at line … column …".
fn plain_json_error(e: &serde_json::Error) -> String {
    let msg = e.to_string();
    msg.split(" at line ").next().unwrap_or(&msg).to_string()
}

/// A JSON object read in the order it was written.
struct OrderedObject(Vec<(String, Box<RawValue>)>);

impl<'de> Deserialize<'de> for OrderedObject {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Visit;
        impl<'de> serde::de::Visitor<'de> for Visit {
            type Value = OrderedObject;

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a JSON object")
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<OrderedObject, A::Error> {
                let mut out = Vec::new();
                while let Some((k, v)) = map.next_entry::<String, Box<RawValue>>()? {
                    out.push((k, v));
                }
                Ok(OrderedObject(out))
            }
        }
        d.deserialize_map(Visit)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum BodyKind {
    #[default]
    None,
    Json,
    Form,
    Multipart,
    Raw,
}

impl BodyKind {
    pub const ALL: [BodyKind; 5] = [
        BodyKind::None,
        BodyKind::Json,
        BodyKind::Form,
        BodyKind::Multipart,
        BodyKind::Raw,
    ];

    pub fn label(self) -> &'static str {
        match self {
            BodyKind::None => "None",
            BodyKind::Json => "JSON",
            BodyKind::Form => "Form",
            BodyKind::Multipart => "Multipart",
            BodyKind::Raw => "Raw",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RawType {
    #[default]
    Text,
    Xml,
    Html,
    JavaScript,
    Yaml,
}

impl RawType {
    pub const ALL: [RawType; 5] = [
        RawType::Text,
        RawType::Xml,
        RawType::Html,
        RawType::JavaScript,
        RawType::Yaml,
    ];

    pub fn label(self) -> &'static str {
        match self {
            RawType::Text => "Text",
            RawType::Xml => "XML",
            RawType::Html => "HTML",
            RawType::JavaScript => "JavaScript",
            RawType::Yaml => "YAML",
        }
    }

    pub fn content_type(self) -> &'static str {
        match self {
            RawType::Text => "text/plain",
            RawType::Xml => "application/xml",
            RawType::Html => "text/html",
            RawType::JavaScript => "application/javascript",
            RawType::Yaml => "application/yaml",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MultipartField {
    #[serde(default = "enabled_default", skip_serializing_if = "is_true")]
    pub enabled: bool,
    pub key: String,
    /// Text value, or the file path when `is_file` is set.
    #[serde(default)]
    pub value: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub is_file: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Body {
    #[serde(default, skip_serializing_if = "is_default")]
    pub kind: BodyKind,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub json: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub raw: String,
    #[serde(default, skip_serializing_if = "is_default")]
    pub raw_type: RawType,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub form: Vec<KeyValue>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub multipart: Vec<MultipartField>,
}

impl Body {
    /// Content-Type that Funnel sets automatically for this body, if any.
    /// Multipart's boundary is only known at send time, so it is elided.
    pub fn content_type(&self) -> Option<&'static str> {
        match self.kind {
            BodyKind::None => None,
            BodyKind::Json => Some("application/json"),
            BodyKind::Form => Some("application/x-www-form-urlencoded"),
            BodyKind::Multipart => Some("multipart/form-data; boundary=…"),
            BodyKind::Raw => Some(self.raw_type.content_type()),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ApiKeyLocation {
    #[default]
    Header,
    Query,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Auth {
    #[default]
    None,
    Bearer {
        token: String,
        #[serde(default = "bearer_prefix")]
        prefix: String,
    },
    Basic {
        username: String,
        password: String,
    },
    ApiKey {
        key: String,
        value: String,
        #[serde(default)]
        location: ApiKeyLocation,
    },
}

fn bearer_prefix() -> String {
    "Bearer".into()
}

impl Auth {
    pub fn label(&self) -> &'static str {
        match self {
            Auth::None => "None",
            Auth::Bearer { .. } => "Bearer token",
            Auth::Basic { .. } => "Basic",
            Auth::ApiKey { .. } => "API key",
        }
    }

    pub fn is_set(&self) -> bool {
        !matches!(self, Auth::None)
    }

    /// The header this auth sets (`Authorization`, or the API key's name).
    pub fn header_name(&self) -> Option<&str> {
        match self {
            Auth::None
            | Auth::ApiKey {
                location: ApiKeyLocation::Query,
                ..
            } => None,
            Auth::Bearer { .. } | Auth::Basic { .. } => Some("Authorization"),
            Auth::ApiKey { key, .. } => Some(key),
        }
    }

    pub fn bearer() -> Self {
        Auth::Bearer {
            token: String::new(),
            prefix: bearer_prefix(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HttpOptions {
    /// `None` means "use the Settings › Requests default".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_secs: Option<u32>,
    #[serde(default = "enabled_default", skip_serializing_if = "is_true")]
    pub follow_redirects: bool,
    #[serde(default = "enabled_default", skip_serializing_if = "is_true")]
    pub verify_tls: bool,
}

impl Default for HttpOptions {
    fn default() -> Self {
        Self {
            timeout_secs: None,
            follow_redirects: true,
            verify_tls: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HttpRequest {
    pub method: HttpMethod,
    /// Full URL including the query string. Params are kept in sync with it.
    pub url: String,
    /// Query parameters, including disabled ones and descriptions that the
    /// URL itself cannot carry.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub params: Vec<KeyValue>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub headers: Vec<KeyValue>,
    #[serde(default, skip_serializing_if = "is_default")]
    pub body: Body,
    #[serde(default, skip_serializing_if = "is_default")]
    pub auth: Auth,
    #[serde(default, skip_serializing_if = "is_default")]
    pub options: HttpOptions,
}

impl Default for HttpRequest {
    fn default() -> Self {
        Self {
            method: HttpMethod::Get,
            url: String::new(),
            params: Vec::new(),
            headers: Vec::new(),
            body: Body::default(),
            auth: Auth::None,
            options: HttpOptions::default(),
        }
    }
}

/// A header Funnel adds on its own, derived from the Body or Auth tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DerivedHeader {
    pub name: String,
    pub value: String,
    pub source: &'static str,
}

impl HttpRequest {
    /// Re-read the query string from `url` into `params`, keeping disabled
    /// params and descriptions the user already wrote.
    pub fn sync_params_from_url(&mut self) {
        let (_, query) = url::split_query(&self.url);
        let mut next: Vec<KeyValue> = query
            .into_iter()
            .map(|(key, value)| {
                let description = self
                    .params
                    .iter()
                    .find(|p| p.enabled && p.key == key)
                    .map(|p| p.description.clone())
                    .unwrap_or_default();
                KeyValue {
                    enabled: true,
                    key,
                    value,
                    description,
                }
            })
            .collect();
        next.extend(self.params.iter().filter(|p| !p.enabled).cloned());
        self.params = next;
    }

    /// Rewrite the query string of `url` from the enabled `params`. A
    /// parameter that didn't change stays as written (`debug`, `{{rest}}`,
    /// `%E9`), and so does the `#fragment`.
    pub fn sync_url_from_params(&mut self) {
        let (before, fragment) = self.url.split_at(self.url.find('#').unwrap_or(self.url.len()));
        let (base, query) = before.split_once('?').unwrap_or((before, ""));
        let mut written: Vec<(&str, (String, String))> = query
            .split('&')
            .filter(|p| !p.is_empty())
            .map(|p| (p, url::decode_pair(p)))
            .collect();
        let mut query = String::new();
        for p in self.params.iter().filter(|p| p.enabled) {
            let pair = (p.key.clone(), p.value.clone());
            let text = match written.iter().position(|(_, w)| *w == pair) {
                Some(i) => written.remove(i).0.to_string(),
                None if p.key.is_empty() => continue,
                None => url::encode_pair(&p.key, &p.value),
            };
            query.push(if query.is_empty() { '?' } else { '&' });
            query += &text;
        }
        self.url = format!("{base}{query}{fragment}");
    }

    /// Headers Funnel sets for the user. A user header with the same name
    /// overrides the derived one.
    pub fn derived_headers(&self) -> Vec<DerivedHeader> {
        let mut out = Vec::new();
        if let Some(ct) = self.body.content_type() {
            out.push(DerivedHeader {
                name: "Content-Type".into(),
                value: ct.into(),
                source: "Body",
            });
        }
        match &self.auth {
            Auth::None => {}
            Auth::Bearer { token, prefix } => out.push(DerivedHeader {
                name: "Authorization".into(),
                value: format!("{} {}", prefix.trim(), token).trim().to_string(),
                source: "Auth",
            }),
            Auth::Basic { username, .. } => out.push(DerivedHeader {
                name: "Authorization".into(),
                value: format!("Basic {username}:••••••"),
                source: "Auth",
            }),
            Auth::ApiKey {
                key,
                value,
                location: ApiKeyLocation::Header,
            } => out.push(DerivedHeader {
                name: key.clone(),
                value: value.clone(),
                source: "Auth",
            }),
            Auth::ApiKey { .. } => {}
        }
        out.retain(|d| {
            !self
                .headers
                .iter()
                .any(|h| h.enabled && h.key.eq_ignore_ascii_case(&d.name))
        });
        out
    }

    /// Path variables like `/users/:id` found in the URL.
    pub fn path_variables(&self) -> Vec<String> {
        url::path_variables(&self.url)
    }
}

/// How a gRPC call travels. Some servers sit behind a proxy that only
/// passes gRPC-Web (one plain HTTP POST per call) through.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GrpcTransportKind {
    /// Normal gRPC first; gRPC-Web when the server doesn't take it.
    #[default]
    Auto,
    Grpc,
    GrpcWeb,
}

impl GrpcTransportKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Grpc => "gRPC",
            Self::GrpcWeb => "gRPC-Web",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GrpcRequest {
    /// `host:port`, may contain variables like `{{host}}`.
    pub address: String,
    /// .proto files that define the service.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub proto_files: Vec<PathBuf>,
    /// Fully qualified service name, e.g. `orders.v1.OrderService`.
    pub service: String,
    pub method: String,
    /// Request message as JSON.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub message: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub metadata: Vec<KeyValue>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub tls: bool,
    #[serde(default, skip_serializing_if = "is_default")]
    pub auth: Auth,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_secs: Option<u32>,
    /// `None`: the default from Settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transport: Option<GrpcTransportKind>,
}

impl GrpcRequest {
    /// The one descriptor set the schema comes from (what Load services
    /// stores), which the server can send again; none for `.proto` sources,
    /// whose copy in the workspace no longer knows where it came from.
    pub fn server_schema(&self) -> Option<&std::path::Path> {
        match self.proto_files.as_slice() {
            [one]
                if one
                    .extension()
                    .is_some_and(|e| e == "binpb" || e == "pb" || e == "desc") =>
            {
                Some(one)
            }
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WsRequest {
    pub url: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub headers: Vec<KeyValue>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub compose: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub saved_messages: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "protocol", rename_all = "snake_case")]
pub enum RequestKind {
    Http(HttpRequest),
    Grpc(GrpcRequest),
    #[serde(rename = "websocket")]
    WebSocket(WsRequest),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub id: RequestId,
    pub name: String,
    #[serde(flatten)]
    pub kind: RequestKind,
    /// Values copied into the active environment after a successful
    /// response (Capture tab).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub captures: Vec<crate::env_save::EnvSave>,
    /// Before request / After response scripts (Scripts tab).
    #[serde(default, skip_serializing_if = "crate::script::Scripts::is_empty")]
    pub scripts: crate::script::Scripts,
}

impl Request {
    pub fn new(name: impl Into<String>, kind: RequestKind) -> Self {
        Self {
            id: RequestId::new(),
            name: name.into(),
            kind,
            captures: Vec::new(),
            scripts: Default::default(),
        }
    }

    pub fn protocol(&self) -> Protocol {
        match self.kind {
            RequestKind::Http(_) => Protocol::Http,
            RequestKind::Grpc(_) => Protocol::Grpc,
            RequestKind::WebSocket(_) => Protocol::WebSocket,
        }
    }

    /// Badge text shown in trees, tabs and history.
    pub fn badge(&self) -> &'static str {
        match &self.kind {
            RequestKind::Http(h) => h.method.badge(),
            RequestKind::Grpc(_) => "RPC",
            RequestKind::WebSocket(_) => "WS",
        }
    }

    /// The URL / address line as the user wrote it (unresolved).
    pub fn target(&self) -> String {
        match &self.kind {
            RequestKind::Http(h) => h.url.clone(),
            RequestKind::Grpc(g) => format!("{}/{}/{}", g.address, g.service, g.method),
            RequestKind::WebSocket(w) => w.url.clone(),
        }
    }

    pub fn is_mutating(&self) -> bool {
        match &self.kind {
            RequestKind::Http(h) => h.method.is_mutating(),
            RequestKind::Grpc(_) => true,
            RequestKind::WebSocket(_) => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editing_one_param_leaves_the_rest_of_the_url_as_written() {
        let mut r = HttpRequest {
            url: "https://x.dev/p?debug&a=%E9&{{rest}}&q=1+2&=v&f[x]=1&a=1#frag".into(),
            ..Default::default()
        };
        r.sync_params_from_url();
        r.params[3].value = "3 4".into();
        r.params.push(KeyValue::new("new", "é"));
        r.sync_url_from_params();
        assert_eq!(
            r.url,
            "https://x.dev/p?debug&a=%E9&{{rest}}&q=3%204&=v&f[x]=1&a=1&new=%C3%A9#frag"
        );
        r.params.clear();
        r.sync_url_from_params();
        assert_eq!(r.url, "https://x.dev/p#frag");
    }

    #[test]
    fn params_follow_url_and_keep_disabled() {
        let mut r = HttpRequest {
            url: "{{api}}/v2/sessions?remember=true".into(),
            params: vec![KeyValue {
                enabled: false,
                key: "locale".into(),
                value: "id-ID".into(),
                description: String::new(),
            }],
            ..Default::default()
        };
        r.sync_params_from_url();
        assert_eq!(r.params.len(), 2);
        assert_eq!(r.params[0].key, "remember");
        assert!(!r.params[1].enabled);

        r.params[1].enabled = true;
        r.sync_url_from_params();
        assert_eq!(r.url, "{{api}}/v2/sessions?remember=true&locale=id-ID");
    }

    #[test]
    fn user_header_overrides_derived() {
        let mut r = HttpRequest {
            body: Body {
                kind: BodyKind::Json,
                ..Default::default()
            },
            auth: Auth::Bearer {
                token: "{{token}}".into(),
                prefix: "Bearer".into(),
            },
            ..Default::default()
        };
        assert_eq!(r.derived_headers().len(), 2);
        r.headers.push(KeyValue::new("content-type", "text/plain"));
        let derived = r.derived_headers();
        assert_eq!(derived.len(), 1);
        assert_eq!(derived[0].value, "Bearer {{token}}");
    }

    #[test]
    fn key_values_round_trip_through_json() {
        let old = vec![
            KeyValue {
                description: "who".into(),
                ..KeyValue::new("authorization", "x")
            },
            KeyValue {
                enabled: false,
                ..KeyValue::new("x-debug", "1")
            },
        ];
        let rows = kv_from_json(
            r#"{"x-tenant": ["a", "b"], "authorization": "Bearer {{token}}", "retries": 3, "beta": true}"#,
            &old,
        )
        .unwrap();
        let keys: Vec<_> = rows
            .iter()
            .map(|r| (r.key.as_str(), r.value.as_str(), r.enabled))
            .collect();
        assert_eq!(
            keys,
            vec![
                ("x-tenant", "a", true),
                ("x-tenant", "b", true),
                ("authorization", "Bearer {{token}}", true),
                ("retries", "3", true),
                ("beta", "true", true),
                ("x-debug", "1", false),
            ]
        );
        assert_eq!(rows[2].description, "who");
        let json = kv_to_json(&rows);
        assert_eq!(
            json,
            "{\n  \"x-tenant\": [\"a\", \"b\"],\n  \"authorization\": \"Bearer {{token}}\",\n  \"retries\": \"3\",\n  \"beta\": \"true\"\n}"
        );
        assert_eq!(kv_from_json(&json, &[]).unwrap().len(), 5);
        assert_eq!(kv_to_json(&[]), "{}");
        assert!(kv_from_json("[1]", &[]).unwrap_err().starts_with("Expected an object"));
        let typed = kv_from_json(
            r#"{"a": 123456789012345678901234567890, "b": [1.10, true], "c": {"d": 1}}"#,
            &[],
        )
        .unwrap();
        let values: Vec<&str> = typed.iter().map(|r| r.value.as_str()).collect();
        assert_eq!(values, ["123456789012345678901234567890", "1.10", "true", r#"{"d":1}"#]);
        assert!(kv_from_json("{\"a\": ", &[]).unwrap_err().starts_with("Line 1"));
        // Pasted from a file a Windows editor saved.
        assert_eq!(kv_from_json("\u{feff}{\"a\": \"1\"}", &[]).unwrap()[0].key, "a");
        // Half a surrogate pair isn't text: refused, alone or in a list.
        assert!(kv_from_json(r#"{"X-U": "\ud83d"}"#, &[])
            .unwrap_err()
            .starts_with("X-U: "));
        assert!(kv_from_json(r#"{"X-U": ["ok", "\ud83d"]}"#, &[]).is_err());
    }

    #[test]
    fn only_a_single_descriptor_set_comes_from_a_server() {
        let with = |files: &[&str]| GrpcRequest {
            proto_files: files.iter().map(PathBuf::from).collect(),
            ..Default::default()
        };
        assert!(with(&["protos/localhost-8081.binpb"]).server_schema().is_some());
        assert!(with(&["protos/orders/orders/v1/orders.proto"])
            .server_schema()
            .is_none());
        assert!(with(&["a.binpb", "b.binpb"]).server_schema().is_none());
        assert!(with(&[]).server_schema().is_none());
    }
}
