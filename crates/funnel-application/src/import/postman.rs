//! Postman collection (v2.x) and environment import.

use funnel_domain::{
    ApiKeyLocation, Auth, Body, BodyKind, Folder, HttpMethod, HttpRequest, KeyValue, MultipartField, Node, RawType,
    Request, RequestKind,
};
use serde_json::Value;

pub struct PostmanCollection {
    pub name: String,
    pub nodes: Vec<Node>,
    pub request_count: usize,
    pub folder_count: usize,
    /// Pre-request / test scripts Funnel cannot run; reported as notes.
    pub script_count: usize,
}

pub struct PostmanEnvironment {
    pub name: String,
    pub values: Vec<(String, String, bool)>,
}

pub fn is_collection(v: &Value) -> bool {
    v.get("info")
        .and_then(|i| i.get("schema"))
        .and_then(Value::as_str)
        .is_some_and(|s| s.contains("postman"))
        || (v.get("info").is_some() && v.get("item").is_some())
}

pub fn is_environment(v: &Value) -> bool {
    v.get("values").is_some_and(Value::is_array) && v.get("name").is_some()
}

pub fn parse_collection(v: &Value) -> PostmanCollection {
    let mut out = PostmanCollection {
        name: str_at(v, &["info", "name"])
            .unwrap_or("Imported collection")
            .to_string(),
        nodes: Vec::new(),
        request_count: 0,
        folder_count: 0,
        script_count: count_scripts(v),
    };
    let collection_auth = v.get("auth").map(parse_auth);
    if let Some(items) = v.get("item").and_then(Value::as_array) {
        out.nodes = parse_items(
            items,
            collection_auth.as_ref(),
            &mut out.request_count,
            &mut out.folder_count,
        );
    }
    out
}

pub fn parse_environment(v: &Value) -> PostmanEnvironment {
    PostmanEnvironment {
        name: v.get("name").and_then(Value::as_str).unwrap_or("Imported").to_string(),
        values: v["values"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter(|e| e.get("enabled").and_then(Value::as_bool).unwrap_or(true))
                    .filter_map(|e| {
                        let key = e.get("key")?.as_str()?.to_string();
                        let value = value_to_string(e.get("value"));
                        let secret = e.get("type").and_then(Value::as_str) == Some("secret")
                            || funnel_domain::environment::looks_secret(&key);
                        Some((key, value, secret))
                    })
                    .collect()
            })
            .unwrap_or_default(),
    }
}

fn parse_items(items: &[Value], inherited: Option<&Auth>, requests: &mut usize, folders: &mut usize) -> Vec<Node> {
    items
        .iter()
        .filter_map(|item| {
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("Untitled")
                .to_string();
            if let Some(children) = item.get("item").and_then(Value::as_array) {
                *folders += 1;
                let auth = item.get("auth").map(parse_auth);
                let mut folder = Folder::new(name);
                folder.children = parse_items(children, auth.as_ref().or(inherited), requests, folders);
                return Some(Node::Folder(folder));
            }
            let req = item.get("request")?;
            *requests += 1;
            Some(Node::Request(Request::new(
                name,
                RequestKind::Http(parse_request(req, inherited)),
            )))
        })
        .collect()
}

fn parse_request(r: &Value, inherited: Option<&Auth>) -> HttpRequest {
    // A request can be just a URL string.
    if let Some(url) = r.as_str() {
        let mut h = HttpRequest {
            url: url.into(),
            ..Default::default()
        };
        h.sync_params_from_url();
        return h;
    }
    let url = match r.get("url") {
        Some(Value::String(s)) => s.clone(),
        Some(u) => u.get("raw").and_then(Value::as_str).unwrap_or_default().to_string(),
        None => String::new(),
    };
    let mut req = HttpRequest {
        method: r
            .get("method")
            .and_then(Value::as_str)
            .and_then(HttpMethod::parse)
            .unwrap_or(HttpMethod::Get),
        url,
        headers: kv_list(r.get("header")),
        auth: match r.get("auth") {
            Some(a) => parse_auth(a),
            None => inherited.cloned().unwrap_or_default(),
        },
        ..Default::default()
    };
    req.sync_params_from_url();
    if let Some(body) = r.get("body") {
        req.body = parse_body(body);
        // Funnel sets Content-Type itself.
        if req.body.kind != BodyKind::None {
            req.headers.retain(|h| !h.key.eq_ignore_ascii_case("content-type"));
        }
    }
    req
}

fn parse_body(b: &Value) -> Body {
    match b.get("mode").and_then(Value::as_str) {
        Some("raw") => {
            let raw = b.get("raw").and_then(Value::as_str).unwrap_or_default().to_string();
            let lang = str_at(b, &["options", "raw", "language"]).unwrap_or("");
            if lang == "json" || (lang.is_empty() && serde_json::from_str::<Value>(&raw).is_ok()) {
                Body {
                    kind: BodyKind::Json,
                    json: raw,
                    ..Default::default()
                }
            } else {
                Body {
                    kind: BodyKind::Raw,
                    raw,
                    raw_type: match lang {
                        "xml" => RawType::Xml,
                        "html" => RawType::Html,
                        "javascript" => RawType::JavaScript,
                        _ => RawType::Text,
                    },
                    ..Default::default()
                }
            }
        }
        Some("urlencoded") => Body {
            kind: BodyKind::Form,
            form: kv_list(b.get("urlencoded")),
            ..Default::default()
        },
        Some("formdata") => Body {
            kind: BodyKind::Multipart,
            multipart: b["formdata"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|f| MultipartField {
                            enabled: !f.get("disabled").and_then(Value::as_bool).unwrap_or(false),
                            key: f.get("key").and_then(Value::as_str).unwrap_or_default().into(),
                            is_file: f.get("type").and_then(Value::as_str) == Some("file"),
                            value: f
                                .get("value")
                                .or_else(|| f.get("src"))
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .into(),
                        })
                        .collect()
                })
                .unwrap_or_default(),
            ..Default::default()
        },
        _ => Body::default(),
    }
}

fn parse_auth(a: &Value) -> Auth {
    let param = |name: &str| -> String {
        let kind = a.get("type").and_then(Value::as_str).unwrap_or_default();
        a.get(kind)
            .and_then(Value::as_array)
            .and_then(|list| list.iter().find(|p| p.get("key").and_then(Value::as_str) == Some(name)))
            .map(|p| value_to_string(p.get("value")))
            .unwrap_or_default()
    };
    match a.get("type").and_then(Value::as_str) {
        Some("bearer") => Auth::Bearer {
            token: param("token"),
            prefix: "Bearer".into(),
        },
        Some("basic") => Auth::Basic {
            username: param("username"),
            password: param("password"),
        },
        Some("apikey") => Auth::ApiKey {
            key: param("key"),
            value: param("value"),
            location: if param("in") == "query" {
                ApiKeyLocation::Query
            } else {
                ApiKeyLocation::Header
            },
        },
        _ => Auth::None,
    }
}

fn kv_list(v: Option<&Value>) -> Vec<KeyValue> {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|h| {
                    Some(KeyValue {
                        enabled: !h.get("disabled").and_then(Value::as_bool).unwrap_or(false),
                        key: h.get("key")?.as_str()?.to_string(),
                        value: value_to_string(h.get("value")),
                        description: h.get("description").and_then(Value::as_str).unwrap_or_default().into(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn count_scripts(v: &Value) -> usize {
    let own = v.get("event").and_then(Value::as_array).map_or(0, Vec::len);
    let nested: usize = v
        .get("item")
        .and_then(Value::as_array)
        .map_or(0, |items| items.iter().map(count_scripts).sum());
    own + nested
}

fn str_at<'a>(v: &'a Value, path: &[&str]) -> Option<&'a str> {
    path.iter().try_fold(v, |acc, key| acc.get(key))?.as_str()
}

fn value_to_string(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn an_environment_exported_by_funnel_imports_back() {
        let mut set = funnel_domain::EnvironmentSet::default();
        let env = set.add_environment("Staging");
        let mut host = funnel_domain::Variable::new("host");
        host.values.insert(env, "api.example.com".into());
        let mut token = funnel_domain::Variable::new("token");
        token.secret = true;
        token.values.insert(env, "s3cret".into());
        set.variables.extend([host, token]);
        let json = set.to_json(env, true);
        assert!(is_environment(&json));
        let back = parse_environment(&json);
        assert_eq!(back.name, "Staging");
        assert_eq!(
            back.values,
            [
                ("host".to_string(), "api.example.com".to_string(), false),
                ("token".to_string(), "s3cret".to_string(), true)
            ]
        );
    }

    use super::*;

    #[test]
    fn parses_nested_collection() {
        let v: Value = serde_json::from_str(
            r#"{
              "info": {"name": "Shop API", "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"},
              "auth": {"type": "bearer", "bearer": [{"key": "token", "value": "{{token}}"}]},
              "item": [
                {"name": "Users", "item": [
                  {"name": "Get user", "request": {"method": "GET", "url": {"raw": "{{api}}/users/1?x=1"}}}
                ]},
                {"name": "Login", "event": [{"listen": "test"}], "request": {
                  "method": "POST", "url": "{{api}}/login",
                  "header": [{"key": "Content-Type", "value": "application/json"}],
                  "body": {"mode": "raw", "raw": "{\"a\":1}", "options": {"raw": {"language": "json"}}}
                }}
              ]
            }"#,
        )
        .unwrap();
        assert!(is_collection(&v));
        let c = parse_collection(&v);
        assert_eq!((c.request_count, c.folder_count, c.script_count), (2, 1, 1));
        let Node::Request(login) = &c.nodes[1] else { panic!() };
        let RequestKind::Http(h) = &login.kind else { panic!() };
        assert_eq!(h.body.kind, BodyKind::Json);
        assert!(h.headers.is_empty());
        assert!(matches!(h.auth, Auth::Bearer { .. }), "inherits collection auth");
    }
}
