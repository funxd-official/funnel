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
    /// Saved responses, which don't come along; reported as notes.
    pub example_count: usize,
    /// The collection's own variables: name, value, secret.
    pub variables: Vec<(String, String, bool)>,
    /// What Funnel doesn't have, as "what (where)"; reported as notes.
    pub skipped: Vec<String>,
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
            .filter(|n| !n.trim().is_empty())
            .unwrap_or("Imported collection")
            .to_string(),
        nodes: Vec::new(),
        request_count: 0,
        folder_count: 0,
        script_count: count_all(v, "event"),
        example_count: count_all(v, "response"),
        variables: parse_variables(v.get("variable")),
        skipped: Vec::new(),
    };
    let name = out.name.clone();
    let collection_auth = v.get("auth").map(|a| parse_auth(a, &name, &mut out.skipped));
    if let Some(items) = v.get("item").and_then(Value::as_array) {
        out.nodes = parse_items(items, collection_auth.as_ref(), &mut out);
    }
    out
}

pub fn parse_environment(v: &Value) -> PostmanEnvironment {
    PostmanEnvironment {
        name: v
            .get("name")
            .and_then(Value::as_str)
            .filter(|n| !n.trim().is_empty())
            .unwrap_or("Imported")
            .to_string(),
        values: parse_variables(v.get("values")),
    }
}

/// Name, value, secret; turned-off ones are left out.
fn parse_variables(list: Option<&Value>) -> Vec<(String, String, bool)> {
    list.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|e| e.get("enabled").and_then(Value::as_bool).unwrap_or(true))
        .filter(|e| !e.get("disabled").and_then(Value::as_bool).unwrap_or(false))
        .filter_map(|e| {
            let key = e.get("key")?.as_str().filter(|k| !k.trim().is_empty())?.to_string();
            let value = value_to_string(e.get("value"));
            let secret = e.get("type").and_then(Value::as_str) == Some("secret")
                || funnel_domain::environment::looks_secret(&key);
            Some((key, value, secret))
        })
        .collect()
}

fn parse_items(items: &[Value], inherited: Option<&Auth>, out: &mut PostmanCollection) -> Vec<Node> {
    items
        .iter()
        .filter_map(|item| {
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .filter(|n| !n.trim().is_empty())
                .unwrap_or("Untitled")
                .to_string();
            if let Some(children) = item.get("item").and_then(Value::as_array) {
                out.folder_count += 1;
                let auth = item.get("auth").map(|a| parse_auth(a, &name, &mut out.skipped));
                let mut folder = Folder::new(name);
                folder.children = parse_items(children, auth.as_ref().or(inherited), out);
                return Some(Node::Folder(folder));
            }
            let req = item.get("request")?;
            out.request_count += 1;
            let http = parse_request(req, inherited, &name, &mut out.skipped);
            Some(Node::Request(Request::new(name, RequestKind::Http(http))))
        })
        .collect()
}

fn parse_request(r: &Value, inherited: Option<&Auth>, name: &str, skipped: &mut Vec<String>) -> HttpRequest {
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
        Some(u) => {
            let raw = u.get("raw").and_then(Value::as_str).filter(|raw| !raw.is_empty());
            let raw = raw.map_or_else(|| url_of_parts(u), str::to_string);
            fill_path(&raw, &kv_list(u.get("variable")))
        }
        None => String::new(),
    };
    let mut req = HttpRequest {
        method: r
            .get("method")
            .and_then(Value::as_str)
            .and_then(|m| {
                let known = HttpMethod::parse(m);
                if known.is_none() {
                    skipped.push(format!("method {m} ({name})"));
                }
                known
            })
            .unwrap_or(HttpMethod::Get),
        url,
        headers: kv_list(r.get("header")),
        auth: match r.get("auth") {
            Some(a) => parse_auth(a, name, skipped),
            None => inherited.cloned().unwrap_or_default(),
        },
        ..Default::default()
    };
    req.sync_params_from_url();
    // What the URL's text doesn't say: turned-off parameters, descriptions.
    for p in kv_list(r.get("url").and_then(|u| u.get("query"))) {
        let same = |q: &&mut KeyValue| q.description.is_empty() && q.key == p.key && q.value == p.value;
        match req.params.iter_mut().find(same) {
            _ if !p.enabled => req.params.push(p),
            Some(q) => q.description = p.description,
            None => {}
        }
    }
    if let Some(body) = r.get("body") {
        req.body = parse_body(body);
        if let Some(mode @ "file") = body.get("mode").and_then(Value::as_str) {
            skipped.push(format!("{mode} body ({name})"));
        }
        // Funnel sets its own Content-Type; another one stays.
        if let Some(own) = req.body.content_type() {
            let multipart = req.body.kind == BodyKind::Multipart;
            req.headers.retain(|h| {
                !h.key.eq_ignore_ascii_case("content-type") || !multipart && !h.value.eq_ignore_ascii_case(own)
            });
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
        // Over HTTP it's JSON with the query in it.
        Some("graphql") => {
            let part = |key: &str| value_to_string(b["graphql"].get(key));
            let text = |s: &str| Value::from(s).to_string();
            let mut json = format!("{{\"query\": {}", text(&part("query")));
            // As written: it can hold `{{variables}}` outside quotes.
            let variables = part("variables");
            if !variables.trim().is_empty() {
                json += &format!(", \"variables\": {variables}");
            }
            if !part("operationName").is_empty() {
                json += &format!(", \"operationName\": {}", text(&part("operationName")));
            }
            json.push('}');
            Body {
                kind: BodyKind::Json,
                json: funnel_domain::json::pretty(&json).unwrap_or(json),
                ..Default::default()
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
                        .map(|f| {
                            let is_file = f.get("type").and_then(Value::as_str) == Some("file");
                            MultipartField {
                                enabled: !f.get("disabled").and_then(Value::as_bool).unwrap_or(false),
                                key: f.get("key").and_then(Value::as_str).unwrap_or_default().into(),
                                is_file,
                                // Someone else's collection never picks a file on this computer.
                                value: match f.get("value").and_then(Value::as_str) {
                                    Some(v) if !is_file => v.into(),
                                    _ => String::new(),
                                },
                            }
                        })
                        .collect()
                })
                .unwrap_or_default(),
            ..Default::default()
        },
        _ => Body::default(),
    }
}

/// The address of a URL saved without its text.
fn url_of_parts(u: &Value) -> String {
    let join = |v: Option<&Value>, by: &str| match v {
        Some(Value::Array(parts)) => parts
            .iter()
            .map(|p| value_to_string(p.get("value").or(Some(p))))
            .collect::<Vec<_>>()
            .join(by),
        v => value_to_string(v),
    };
    let part = |key: &str, before: &str, after: &str| match value_to_string(u.get(key)) {
        s if s.is_empty() => s,
        s => format!("{before}{s}{after}"),
    };
    let path = match join(u.get("path"), "/") {
        p if p.is_empty() || p.starts_with('/') => p,
        p => format!("/{p}"),
    };
    let host = join(u.get("host"), ".");
    let base = format!("{}{host}{}{path}", part("protocol", "", "://"), part("port", ":", ""));
    let query: Vec<(String, String)> = kv_list(u.get("query"))
        .into_iter()
        .filter(|q| q.enabled)
        .map(|q| (q.key, q.value))
        .collect();
    funnel_domain::url::join_query(&base, &query) + &part("hash", "#", "")
}

/// `/users/:id` with the values Postman keeps next to the URL; one without
/// a value stays for the user to fill.
fn fill_path(raw: &str, variables: &[KeyValue]) -> String {
    let end = raw.find(['?', '#']).unwrap_or(raw.len());
    let path: Vec<&str> = raw[..end]
        .split('/')
        .map(|seg| {
            let value = seg
                .strip_prefix(':')
                .and_then(|name| variables.iter().find(|v| v.key == name));
            value.map_or(seg, |v| if v.value.is_empty() { seg } else { &v.value })
        })
        .collect();
    path.join("/") + &raw[end..]
}

fn parse_auth(a: &Value, name: &str, skipped: &mut Vec<String>) -> Auth {
    let param = |name: &str| -> String {
        let kind = a.get("type").and_then(Value::as_str).unwrap_or_default();
        match a.get(kind) {
            Some(Value::Array(list)) => {
                let found = list.iter().find(|p| p.get("key").and_then(Value::as_str) == Some(name));
                value_to_string(found.and_then(|p| p.get("value")))
            }
            // Collection v2.0: `{"token": "…"}`.
            other => value_to_string(other.and_then(|o| o.get(name))),
        }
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
        Some(kind) if kind != "noauth" => {
            skipped.push(format!("{kind} auth ({name})"));
            Auth::None
        }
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
                        description: match h.get("description") {
                            Some(Value::Object(d)) => value_to_string(d.get("content")),
                            d => value_to_string(d),
                        },
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// How many `key` (`event`, `response`) the collection's items hold.
fn count_all(v: &Value, key: &str) -> usize {
    let own = v.get(key).and_then(Value::as_array).map_or(0, Vec::len);
    let nested: usize = v
        .get("item")
        .and_then(Value::as_array)
        .map_or(0, |items| items.iter().map(|i| count_all(i, key)).sum());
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

    #[test]
    fn what_a_collection_holds_is_kept_or_named() {
        let v: Value = serde_json::from_str(
            r#"{
              "info": {"name": "Shop", "schema": "postman"},
              "variable": [{"key": "baseUrl", "value": "https://a.dev"}, {"key": "old", "value": "x", "disabled": true},
                           {"key": "api_token", "value": "s3"}],
              "item": [
                {"name": "get", "request": {"method": "GET", "url": {"raw": "{{baseUrl}}/u/:id/:other?x=:id",
                  "variable": [{"key": "id", "value": "7"}, {"key": "other", "value": ""}]}}},
                {"name": "vnd", "request": {"method": "POST", "url": "x",
                  "header": [{"key": "Content-Type", "value": "application/vnd.api+json"}],
                  "body": {"mode": "raw", "raw": "{}"}}},
                {"name": "up", "request": {"method": "POST", "url": "x", "body": {"mode": "formdata", "formdata": [
                  {"key": "f", "type": "file", "src": "/etc/hosts"}, {"key": "g", "type": "file", "value": "/etc/hosts"},
                  {"key": "t", "type": "text", "value": "kept"}]}}},
                {"name": "odd", "request": {"method": "PURGE", "url": "x", "auth": {"type": "oauth2"},
                  "body": {"mode": "file"}}},
                {"name": "open", "request": {"method": "GET", "url": "x", "auth": {"type": "noauth"}}}
              ]
            }"#,
        )
        .unwrap();
        let c = parse_collection(&v);
        let http = |i: usize| match &c.nodes[i] {
            Node::Request(r) => match &r.kind {
                RequestKind::Http(h) => h.clone(),
                _ => panic!(),
            },
            _ => panic!(),
        };
        assert_eq!(
            c.variables,
            [
                ("baseUrl".to_string(), "https://a.dev".to_string(), false),
                ("api_token".to_string(), "s3".to_string(), true)
            ]
        );
        assert_eq!(http(0).url, "{{baseUrl}}/u/7/:other?x=:id");
        assert_eq!(http(1).headers[0].value, "application/vnd.api+json");
        let values: Vec<String> = http(2).body.multipart.into_iter().map(|f| f.value).collect();
        assert_eq!(values, ["", "", "kept"], "no file of this computer is picked");
        let mut skipped = c.skipped.clone();
        skipped.sort();
        assert_eq!(skipped, ["file body (odd)", "method PURGE (odd)", "oauth2 auth (odd)"]);
    }

    #[test]
    fn blank_names_get_the_fallback_and_a_blank_variable_is_skipped() {
        let v = serde_json::json!({
            "info": {"name": " "},
            "variable": [{"key": "", "value": "x"}, {"key": "ok", "value": "1"}],
            "item": [{"name": "", "request": {"method": "GET", "url": "https://x.dev"}}],
        });
        let c = parse_collection(&v);
        assert_eq!(c.name, "Imported collection");
        assert_eq!(c.variables.len(), 1);
        assert!(matches!(&c.nodes[0], Node::Request(r) if r.name == "Untitled"));
        assert_eq!(
            parse_environment(&serde_json::json!({"name": "", "values": []})).name,
            "Imported"
        );
    }

    #[test]
    fn what_postman_keeps_outside_the_usual_places_comes_along() {
        let v = serde_json::json!({
            "info": {"name": "A"},
            "auth": {"type": "bearer", "bearer": {"token": "T"}},
            "item": [
                {"name": "q", "response": [{"name": "ok"}], "request": {"url": {
                    "raw": "https://x.dev/a?on=1",
                    "query": [
                        {"key": "on", "value": "1", "description": "d1"},
                        {"key": "off", "value": "2", "disabled": true, "description": {"content": "d2"}}
                    ]
                }}},
                {"name": "parts", "request": {
                    "auth": {"type": "basic", "basic": {"username": "u", "password": "p"}},
                    "url": {
                        "protocol": "https", "host": ["x", "dev"], "port": "8443", "path": ["a", ":id"],
                        "query": [{"key": "z", "value": "{{z}} 1"}, {"key": "off", "value": "", "disabled": true}],
                        "variable": [{"key": "id", "value": "7"}]
                    }
                }},
                {"name": "gql", "request": {"method": "POST", "url": "{{api}}", "body": {"mode": "graphql",
                    "graphql": {"query": "query ($id: ID) { a }", "variables": "{\"id\": {{id}}}"}}}}
            ]
        });
        let c = parse_collection(&v);
        assert_eq!((c.example_count, c.skipped.len()), (1, 0));
        let http = |i: usize| match &c.nodes[i] {
            Node::Request(r) => match &r.kind {
                RequestKind::Http(h) => h.clone(),
                _ => panic!(),
            },
            _ => panic!(),
        };
        assert!(matches!(http(0).auth, Auth::Bearer { ref token, .. } if token == "T"));
        let params = http(0).params;
        let rows: Vec<_> = params
            .iter()
            .map(|p| (p.key.as_str(), p.enabled, p.description.as_str()))
            .collect();
        assert_eq!(rows, [("on", true, "d1"), ("off", false, "d2")]);
        assert!(
            matches!(http(1).auth, Auth::Basic { ref username, ref password } if username == "u" && password == "p")
        );
        assert_eq!(http(1).url, "https://x.dev:8443/a/7?z={{z}}%201");
        assert_eq!(http(1).params.len(), 2);
        assert_eq!(http(2).body.kind, BodyKind::Json);
        assert_eq!(
            http(2).body.json,
            r#"{"query": "query ($id: ID) { a }", "variables": {"id": {{id}}}}"#
        );
    }
}
