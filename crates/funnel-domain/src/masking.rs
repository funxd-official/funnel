//! What reports and copied commands may show of a request: credentials,
//! cookies, API keys, secret-looking JSON fields and environment secrets
//! become "••••". One function, used by the load test command panel
//! (screen 19), the PDF and the JSON export.

use crate::loadtest::{command_for, LoadTest};
use crate::request::{ApiKeyLocation, Auth, KeyValue, Request, RequestKind};
use crate::response::Response;
use crate::variables::VariableScope;

/// What a hidden value is printed as.
pub const MASK: &str = "••••";

/// `Authorization`, `Cookie`, `X-Api-Key` (any case) and their kin: the
/// names everyone uses, and any name that says what it carries, as a JSON
/// key does (`Private-Token`, `X-Amz-Security-Token`, `X-Vault-Token`,
/// `X-Client-Secret`). A list of names alone left those in History and in
/// reports as they were typed.
pub fn is_sensitive_header(name: &str) -> bool {
    let name = name.trim().to_ascii_lowercase();
    matches!(
        name.as_str(),
        "authorization"
            | "proxy-authorization"
            | "cookie"
            | "set-cookie"
            | "x-api-key"
            | "api-key"
            | "x-auth-token"
            | "ocp-apim-subscription-key"
            | "x-functions-key"
    ) || names_a_secret(&name)
}

/// JSON and form keys whose values are hidden: anything with password,
/// secret, token or api_key in its name, and `code` itself.
pub fn is_sensitive_key(key: &str) -> bool {
    let k = key.trim().to_ascii_lowercase();
    k == "code" || names_a_secret(&k)
}

/// Password, secret, token, api key… somewhere in a name, however it is
/// joined (`api_key`, `api-key`, `apiKey`): the words that make a variable
/// a secret, so `pwd` or `X-Auth-Key` isn't hidden in one place only.
fn names_a_secret(name: &str) -> bool {
    let squashed: String = name.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    crate::environment::looks_secret(&squashed)
}

/// A query parameter that is hidden: a sensitive key, or `key` itself
/// (`?key=AIza…`), which in a body is too common a name to hide.
fn is_sensitive_param(name: &str) -> bool {
    is_sensitive_key(name) || name.trim().eq_ignore_ascii_case("key")
}

/// A response as History and example files keep it: environment secrets
/// hidden (as `env` masks them) in headers, trailers and body, and headers
/// like `Set-Cookie` hidden whole. What the tab shows stays as received.
pub fn mask_response(response: &mut Response, env: &VariableScope) {
    for (name, value) in response.headers.iter_mut().chain(&mut response.trailers) {
        *value = if is_sensitive_header(name) {
            MASK.to_string()
        } else {
            env.mask(value)
        };
    }
    response.body = env.mask(&response.body);
}

/// A copy of `request` that is safe to print: header values, auth,
/// secret-looking JSON / form fields, sensitive query parameters and every
/// environment secret in `env` read "••••".
pub fn mask_secrets(request: &Request, env: &VariableScope) -> Request {
    let mut r = request.clone();
    match &mut r.kind {
        RequestKind::Http(h) => {
            let extra = api_key_name(&h.auth, env);
            mask_pairs(&mut h.headers, |k| {
                is_sensitive_header(k) || extra.header == Some(k.to_ascii_lowercase())
            });
            mask_pairs(&mut h.params, |k| {
                is_sensitive_param(k) || extra.query == Some(k.to_ascii_lowercase())
            });
            h.url = mask_url(&h.url, extra.query.as_deref());
            mask_auth(&mut h.auth);
            h.body.json = mask_json(&h.body.json);
            h.body.raw = mask_json(&h.body.raw);
            mask_pairs(&mut h.body.form, is_sensitive_key);
            for f in &mut h.body.multipart {
                if !f.is_file && is_sensitive_key(&f.key) {
                    f.value = MASK.into();
                }
            }
        }
        RequestKind::Grpc(g) => {
            let extra = api_key_name(&g.auth, env);
            mask_pairs(&mut g.metadata, |k| {
                is_sensitive_header(k) || extra.header == Some(k.to_ascii_lowercase())
            });
            mask_auth(&mut g.auth);
            g.message = mask_json(&g.message);
        }
        RequestKind::WebSocket(w) => {
            mask_pairs(&mut w.headers, is_sensitive_header);
            w.url = mask_url(&w.url, None);
            w.compose = mask_json(&w.compose);
        }
    }
    // Environment secrets wherever they were typed in literally.
    each_text(&mut r, &mut |text| {
        let masked = mask_text(text, env);
        if masked != *text {
            *text = masked;
        }
    });
    r
}

/// Every text of a request the user writes.
fn each_text(r: &mut Request, f: &mut impl FnMut(&mut String)) {
    fn rows(list: &mut [KeyValue], f: &mut impl FnMut(&mut String)) {
        for row in list {
            f(&mut row.key);
            f(&mut row.value);
            f(&mut row.description);
        }
    }
    f(&mut r.name);
    f(&mut r.scripts.before);
    f(&mut r.scripts.after);
    for c in &mut r.captures {
        f(&mut c.variable);
        f(&mut c.path);
    }
    let auth = match &mut r.kind {
        RequestKind::Http(h) => {
            f(&mut h.url);
            rows(&mut h.params, f);
            rows(&mut h.headers, f);
            f(&mut h.body.json);
            f(&mut h.body.raw);
            rows(&mut h.body.form, f);
            for field in &mut h.body.multipart {
                f(&mut field.key);
                f(&mut field.value);
            }
            &mut h.auth
        }
        RequestKind::Grpc(g) => {
            f(&mut g.address);
            f(&mut g.service);
            f(&mut g.method);
            f(&mut g.message);
            rows(&mut g.metadata, f);
            &mut g.auth
        }
        RequestKind::WebSocket(w) => {
            f(&mut w.url);
            rows(&mut w.headers, f);
            f(&mut w.compose);
            w.saved_messages.iter_mut().for_each(f);
            return;
        }
    };
    match auth {
        Auth::None => {}
        Auth::Bearer { token, prefix } => {
            f(token);
            f(prefix);
        }
        Auth::Basic { username, password } => {
            f(username);
            f(password);
        }
        Auth::ApiKey { key, value, .. } => {
            f(key);
            f(value);
        }
    }
}

/// The resolved headers a request sends (auth included), safe to print.
pub fn mask_headers(headers: &[(String, String)], request: &Request, env: &VariableScope) -> Vec<(String, String)> {
    let extra = match &request.kind {
        RequestKind::Http(h) => api_key_name(&h.auth, env).header,
        RequestKind::Grpc(g) => api_key_name(&g.auth, env).header,
        RequestKind::WebSocket(_) => None,
    };
    headers
        .iter()
        .map(|(k, v)| {
            let hide = is_sensitive_header(k) || extra.as_deref() == Some(k.to_ascii_lowercase().as_str());
            (k.clone(), if hide { MASK.to_string() } else { mask_text(v, env) })
        })
        .collect()
}

/// The command that repeats a load test (`oha` for REST, `ghz` for gRPC),
/// complete with headers and the body inline, every secret masked.
/// `target` and `headers` are the request as resolved for sending.
pub fn repeat_command(
    test: &LoadTest,
    request: &Request,
    target: &str,
    headers: &[(String, String)],
    env: &VariableScope,
) -> String {
    let masked = mask_secrets(request, env);
    let query_key = match &request.kind {
        RequestKind::Http(h) => api_key_name(&h.auth, env).query,
        _ => None,
    };
    let target = mask_text(&mask_url(target, query_key.as_deref()), env);
    command_for(test, &masked, &target, &mask_headers(headers, request, env))
}

/// Every environment secret in `text` becomes "••••".
pub fn mask_text(text: &str, env: &VariableScope) -> String {
    let mut out = text.to_string();
    for s in env.secret_values() {
        if s.chars().count() >= 3 {
            out = out.replace(s.as_str(), MASK);
        }
    }
    out
}

/// Query parameters with a sensitive name (or the API key's) hidden:
/// `…?token=abc&page=2` → `…?token=••••&page=2`, the same after a `#`
/// (`#access_token=…`), and so is a name and password before the host.
pub fn mask_url(url: &str, api_key_param: Option<&str>) -> String {
    let start = url.find("://").map_or(0, |i| i + 3);
    let end = start + url[start..].find(['/', '?', '#']).unwrap_or(url.len() - start);
    let masked = url[start..end]
        .rfind('@')
        .map(|at| format!("{}{MASK}{}", &url[..start], &url[start + at..]));
    let url = masked.as_deref().unwrap_or(url);
    let (rest, fragment) = match url.split_once('#') {
        Some((r, f)) => (r, Some(f)),
        None => (url, None),
    };
    let (base, query) = match rest.split_once('?') {
        Some((b, q)) => (b, Some(q)),
        None => (rest, None),
    };
    let pairs = |text: &str| {
        mask_form(text, |k| {
            is_sensitive_param(k) || api_key_param.is_some_and(|p| p.eq_ignore_ascii_case(k))
        })
    };
    let mut out = base.to_string();
    for (mark, part) in [('?', query), ('#', fragment)] {
        if let Some(part) = part {
            out.push(mark);
            out.push_str(&pairs(part));
        }
    }
    out
}

/// `a=1&password=x` → `a=1&password=••••`, for every name `hide` picks.
fn mask_form(text: &str, hide: impl Fn(&str) -> bool) -> String {
    let parts: Vec<String> = text
        .split('&')
        .map(|pair| match pair.split_once('=') {
            Some((k, _)) if hide(k) => format!("{k}={MASK}"),
            _ => pair.to_string(),
        })
        .collect();
    parts.join("&")
}

/// Sensitive fields of a JSON body hidden, the rest kept as written.
/// Text that isn't JSON (a body with `{{variables}}` in number places)
/// has `"key": "value"` pairs with sensitive keys hidden, XML its
/// `<password>…</password>` elements, a form typed as text
/// (`grant_type=password&password=…`) its sensitive fields.
pub fn mask_json(text: &str) -> String {
    if text.trim().is_empty() {
        return text.to_string();
    }
    match serde_json::from_str::<serde_json::Value>(text) {
        Ok(mut v) => {
            if !mask_value(&mut v) {
                return text.to_string(); // nothing to hide: keep the formatting
            }
            if text.contains('\n') {
                serde_json::to_string_pretty(&v).unwrap_or_else(|_| text.to_string())
            } else {
                v.to_string()
            }
        }
        Err(_) if text.trim_start().starts_with('<') => mask_xml(text),
        // A form field's name is one bare word: a `=` after anything else is prose or JSON.
        Err(_) => mask_form(&mask_json_like(text), |k| {
            is_sensitive_key(k) && !k.trim().contains([' ', '"', '\n'])
        }),
    }
}

/// `<password>x</password>` → `<password>••••</password>`: what is inside an
/// element whose name says it is a secret (`<code>` is left: HTML has one).
fn mask_xml(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((open, end)) = rest
        .find('<')
        .and_then(|open| Some((open, open + rest[open..].find('>')? + 1)))
    {
        let tag = &rest[open + 1..end - 1];
        out.push_str(&rest[..end]);
        rest = &rest[end..];
        let name = tag.split_whitespace().next().unwrap_or("");
        // Its end is looked for only when the name is a secret's: a long
        // page of tags that are never closed isn't searched once for each.
        if tag.starts_with(['/', '?', '!']) || tag.ends_with('/') || !names_a_secret(name) {
            continue;
        }
        if let Some(inside) = rest
            .find(&format!("</{name}"))
            .filter(|i| !rest[..*i].trim().is_empty())
        {
            out.push_str(MASK);
            rest = &rest[inside..];
        }
    }
    out.push_str(rest);
    out
}

/// Returns whether anything was hidden.
fn mask_value(v: &mut serde_json::Value) -> bool {
    let mut changed = false;
    match v {
        serde_json::Value::Object(map) => {
            for (k, val) in map.iter_mut() {
                if is_sensitive_key(k) && !val.is_null() {
                    *val = serde_json::Value::String(MASK.into());
                    changed = true;
                } else {
                    changed |= mask_value(val);
                }
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                changed |= mask_value(item);
            }
        }
        _ => {}
    }
    changed
}

/// `"password": "x"` → `"password": "••••"` in text that isn't valid JSON.
fn mask_json_like(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('"') {
        let end = start + string_len(&rest[start..]);
        let key = &rest[start..end];
        out.push_str(&rest[..end]);
        rest = &rest[end..];
        let Some(after) = rest.trim_start().strip_prefix(':') else {
            continue;
        };
        let value = after.trim_start();
        if is_sensitive_key(key) && !value.starts_with("null") {
            out.push_str(&rest[..rest.len() - value.len()]);
            out.push('"');
            out.push_str(MASK);
            out.push('"');
            rest = &value[value_len(value)..];
        }
    }
    out.push_str(rest);
    out
}

/// Bytes of the JSON string `text` starts with, quotes included.
pub(crate) fn string_len(text: &str) -> usize {
    let mut escaped = false;
    for (i, b) in text.bytes().enumerate().skip(1) {
        match b {
            _ if escaped => escaped = false,
            b'\\' => escaped = true,
            b'"' => return i + 1,
            _ => {}
        }
    }
    text.len()
}

/// Bytes of the value `text` starts with: a string, a `{…}` or `[…]` with
/// all in it, or whatever comes before the next `,`, `}`, `]` or line end.
fn value_len(text: &str) -> usize {
    let (mut at, mut depth) = (0, 0);
    while let Some(b) = text.as_bytes().get(at) {
        match b {
            b'"' => {
                at += string_len(&text[at..]);
                if depth == 0 {
                    return at;
                }
                continue;
            }
            b'{' | b'[' => depth += 1,
            b'}' | b']' if depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    return at + 1;
                }
            }
            b',' | b'}' | b']' | b'\n' if depth == 0 => return at,
            _ => {}
        }
        at += 1;
    }
    at
}

fn mask_pairs(pairs: &mut [KeyValue], hide: impl Fn(&str) -> bool) {
    for p in pairs {
        if hide(&p.key) && !p.value.is_empty() {
            p.value = MASK.into();
        }
    }
}

fn mask_auth(auth: &mut Auth) {
    match auth {
        Auth::None => {}
        Auth::Bearer { token, .. } => *token = MASK.into(),
        Auth::Basic { username, password } => {
            *username = MASK.into();
            *password = MASK.into();
        }
        Auth::ApiKey { value, .. } => *value = MASK.into(),
    }
}

/// Where an API key from the Auth tab goes, lower-cased.
struct ApiKeyName {
    header: Option<String>,
    query: Option<String>,
}

fn api_key_name(auth: &Auth, env: &VariableScope) -> ApiKeyName {
    match auth {
        Auth::ApiKey { key, location, .. } => {
            let k = Some(env.interpolate(key).0.trim().to_ascii_lowercase());
            match location {
                ApiKeyLocation::Header => ApiKeyName { header: k, query: None },
                ApiKeyLocation::Query => ApiKeyName { header: None, query: k },
            }
        }
        _ => ApiKeyName {
            header: None,
            query: None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_header_that_names_a_secret_is_sensitive_whatever_list_it_is_on() {
        for name in [
            "Authorization",
            "cookie",
            "X-API-Key",
            "Private-Token",
            "X-Amz-Security-Token",
            "X-Vault-Token",
            "x-csrf-token",
            "X-Client-Secret",
            "X-Goog-Api-Key",
            "Ocp-Apim-Subscription-Key",
            " X-Password ",
            "X-Auth-Key",
            "X-Authentication",
            "X-Author-Token",
        ] {
            assert!(is_sensitive_header(name), "{name}");
        }
        for name in [
            "Accept",
            "Content-Type",
            "X-Client",
            "X-Request-Id",
            "Code",
            "Idempotency-Key",
            "User-Agent",
            "X-Author",
            "X-Authority",
            "WWW-Authenticate",
        ] {
            assert!(!is_sensitive_header(name), "{name}");
        }
    }
    use crate::request::{BodyKind, HttpMethod, HttpRequest};

    fn http(url: &str) -> HttpRequest {
        HttpRequest {
            method: HttpMethod::Post,
            url: url.into(),
            ..Default::default()
        }
    }

    fn env() -> VariableScope {
        let mut s = VariableScope::new();
        s.insert("host", "api.example.com", false);
        s.insert("token", "tok-123456", true);
        s
    }

    #[test]
    fn headers_auth_and_cookies_are_hidden() {
        let mut h = http("https://api.example.com/v1/sessions?token=abc&page=2");
        h.headers = vec![
            KeyValue::new("Authorization", "Basic bmRzOnB3"),
            KeyValue::new("Cookie", "sid=42"),
            KeyValue::new("X-Api-Key", "k-1"),
            KeyValue::new("X-Teller-Id", "0229006"),
        ];
        h.auth = Auth::Basic {
            username: "nds".into(),
            password: "pw".into(),
        };
        let m = mask_secrets(&Request::new("r", RequestKind::Http(h)), &env());
        let RequestKind::Http(h) = &m.kind else { panic!() };
        let values: Vec<&str> = h.headers.iter().map(|k| k.value.as_str()).collect();
        assert_eq!(values, [MASK, MASK, MASK, "0229006"]);
        assert_eq!(h.url, "https://api.example.com/v1/sessions?token=••••&page=2");
        assert_eq!(
            h.auth,
            Auth::Basic {
                username: MASK.into(),
                password: MASK.into()
            }
        );
    }

    #[test]
    fn secret_json_fields_and_env_secrets_are_hidden() {
        let mut h = http("https://{{host}}/login");
        h.body.kind = BodyKind::Json;
        h.body.json = r#"{"user":"imam","password":"hunter2","client_secret":"cs","code":"9921","country_code":"ID","nested":{"accessToken":"t"},"note":"tok-123456"}"#.into();
        let m = mask_secrets(&Request::new("r", RequestKind::Http(h)), &env());
        let RequestKind::Http(h) = &m.kind else { panic!() };
        let v: serde_json::Value = serde_json::from_str(&h.body.json).unwrap();
        assert_eq!(v["user"], "imam");
        assert_eq!(v["password"], MASK);
        assert_eq!(v["client_secret"], MASK);
        assert_eq!(v["code"], MASK);
        assert_eq!(v["country_code"], "ID", "only `code` itself, not every *_code");
        assert_eq!(v["nested"]["accessToken"], MASK);
        assert_eq!(v["note"], MASK, "an env secret typed in literally");
        assert_eq!(h.url, "https://{{host}}/login", "variable names stay");
    }

    #[test]
    fn a_secret_that_looks_like_part_of_the_file_hides_the_others_too() {
        let mut s = env();
        s.insert("word", "http", true);
        s.insert("digits", "019", true);
        let mut h = http("https://x/a");
        h.body.raw = "note tok-123456".into();
        let m = mask_secrets(&Request::new("r", RequestKind::Http(h)), &s);
        let RequestKind::Http(h) = &m.kind else { panic!() };
        assert_eq!(h.body.raw, format!("note {MASK}"));
    }

    #[test]
    fn a_body_that_isnt_json_still_hides_fields() {
        assert_eq!(
            mask_json(r#"{"pin": {{pin}}, "password": "x y", "n": 1}"#),
            r#"{"pin": {{pin}}, "password": "••••", "n": 1}"#
        );
        assert_eq!(mask_json(r#"{"a":1}"#), r#"{"a":1}"#, "nothing to hide: unchanged");
        assert_eq!(mask_json(""), "");
        // A form typed as text; a `=` inside half-JSON is not a form field.
        assert_eq!(
            mask_json("grant_type=password&username=ana&password=hunter2&client_secret=x"),
            "grant_type=password&username=ana&password=••••&client_secret=••••"
        );
        let prose = r#"{"note": "the password docs", "url": "x?a=b&c=d", "n": {{n}}}"#;
        assert_eq!(mask_json(prose), prose);
    }

    #[test]
    fn nothing_secret_is_left_of_a_body_that_isnt_json() {
        let cases = [
            (r#"{"token": 12345, "n": {{n}}}"#, r#"{"token": "••••", "n": {{n}}}"#),
            (
                r#"{"password": "a\"b", "n": {{n}}}"#,
                r#"{"password": "••••", "n": {{n}}}"#,
            ),
            (
                r#"{"secrets": {"v": ["}", 1]}, "n": {{n}}}"#,
                r#"{"secrets": "••••", "n": {{n}}}"#,
            ),
            (
                r#"{"q":"\"","password":"x","n":{{n}}}"#,
                r#"{"q":"\"","password":"••••","n":{{n}}}"#,
            ),
            (
                r#"{"token": {{t}}, "pin": null, "n": 1}"#,
                r#"{"token": "••••", "pin": null, "n": 1}"#,
            ),
            (r#"{"token": null, "n": {{n}}}"#, r#"{"token": null, "n": {{n}}}"#),
            (
                r#"{"n": {{n}}, "password": "unfinished"#,
                r#"{"n": {{n}}, "password": "••••""#,
            ),
            (r#"{"é": {{n}}, "token": é"#, r#"{"é": {{n}}, "token": "••••""#),
        ];
        for (text, want) in cases {
            assert_eq!(mask_json(text), want);
        }
    }

    #[test]
    fn what_is_kept_of_a_request_and_its_response_has_no_secret() {
        // After the #, and the key of a `?key=`; a `key` field in a body stays.
        assert_eq!(
            mask_url("https://x.dev/cb?key=AIza&page=2#access_token=abc&state=1", None),
            "https://x.dev/cb?key=••••&page=2#access_token=••••&state=1"
        );
        assert_eq!(
            mask_url("https://x.dev/#/route?tab=1", None),
            "https://x.dev/#/route?tab=1"
        );
        assert_eq!(
            mask_json(r#"{"key":"color","pwd":"p"}"#),
            r#"{"key":"color","pwd":"••••"}"#
        );
        assert!(is_sensitive_header("X-Auth-Key") && is_sensitive_key("private_key"));
        // XML: what is inside an element named like a secret.
        assert_eq!(
            mask_json(
                "<login><user>a</user><ns:Password kind=\"x\">hunter2</ns:Password><token/><code>1</code></login>"
            ),
            "<login><user>a</user><ns:Password kind=\"x\">••••</ns:Password><token/><code>1</code></login>"
        );
        // A response: Set-Cookie whole, an echoed environment secret as the scope masks it.
        let mut r = Response {
            status: crate::response::ResponseStatus::Http {
                code: 200,
                reason: "OK".into(),
            },
            headers: vec![
                ("Set-Cookie".into(), "sid=1".into()),
                ("X-Echo".into(), "s3cret-value".into()),
            ],
            trailers: vec![("x-token".into(), "t".into())],
            body: r#"{"authorization":"Bearer s3cret-value","access_token":"at-1"}"#.into(),
            raw: Default::default(),
            size_bytes: 0,
            truncated: false,
            timing: Default::default(),
        };
        let mut scope = VariableScope::new();
        scope.insert("token", "s3cret-value", true);
        mask_response(&mut r, &scope);
        assert_eq!((r.headers[0].1.as_str(), r.trailers[0].1.as_str()), (MASK, MASK));
        assert!(!format!("{r:?}").contains("s3cret-value"), "{r:?}");
        assert!(r.body.contains("at-1"), "a token the server made is kept: {}", r.body);
    }

    #[test]
    fn a_password_in_the_url_a_raw_body_and_a_named_key_are_hidden() {
        assert_eq!(mask_url("https://bob:pw@x.dev", None), "https://••••@x.dev");
        assert_eq!(mask_url("bob:p@w@x.dev/a?token=1", None), "••••@x.dev/a?token=••••");
        assert_eq!(mask_url("https://x.dev/@bob?to=a@b", None), "https://x.dev/@bob?to=a@b");
        let mut h = http("https://x.dev");
        h.body.kind = BodyKind::Raw;
        h.body.raw = r#"{"password":"pw"}"#.into();
        h.auth = Auth::ApiKey {
            key: "{{name}}".into(),
            value: "typed".into(),
            location: ApiKeyLocation::Header,
        };
        let req = Request::new("r", RequestKind::Http(h));
        let mut env = env();
        env.insert("name", "X-My", false);
        let RequestKind::Http(h) = mask_secrets(&req, &env).kind else {
            panic!()
        };
        assert_eq!(h.body.raw, r#"{"password":"••••"}"#);
        assert_eq!(mask_headers(&[("X-My".into(), "typed".into())], &req, &env)[0].1, MASK);
    }

    #[test]
    fn the_api_key_from_the_auth_tab_is_hidden_where_it_goes() {
        let mut h = http("https://x/y?api_key=1&k=2");
        h.auth = Auth::ApiKey {
            key: "k".into(),
            value: "secret-value".into(),
            location: ApiKeyLocation::Query,
        };
        let req = Request::new("r", RequestKind::Http(h));
        let m = mask_secrets(&req, &VariableScope::new());
        let RequestKind::Http(h) = &m.kind else { panic!() };
        assert_eq!(h.url, "https://x/y?api_key=••••&k=••••");
        let headers = mask_headers(
            &[
                ("Content-Type".into(), "application/json".into()),
                ("authorization".into(), "Bearer x".into()),
            ],
            &req,
            &env(),
        );
        assert_eq!(headers[0].1, "application/json");
        assert_eq!(headers[1].1, MASK);
    }

    #[test]
    fn the_repeat_command_is_complete_and_masked() {
        let test: LoadTest = serde_json::from_value(serde_json::json!({
            "id": crate::loadtest::LoadTestId::new(), "name": "Post BRIFAST", "collection": crate::CollectionId::new(),
            "request": crate::RequestId::new(), "stop": {"requests": 1000}, "concurrency": 10, "timeout_secs": 20
        }))
        .unwrap();
        let mut h = http("https://api.example.com/report");
        h.body.kind = BodyKind::Json;
        h.body.json = r#"{"date":{"endDate":"0000-00-00"},"password":"p","items":[1,2,3]}"#.into();
        let req = Request::new("r", RequestKind::Http(h));
        let cmd = repeat_command(
            &test,
            &req,
            "https://api.example.com/report?token=tok-123456",
            &[
                ("Authorization".into(), "Basic bmRzOnB3".into()),
                ("Cookie".into(), "54e4579e306a480af5f0119dfe".into()),
                ("X-Channel-Id".into(), "INDS".into()),
            ],
            &env(),
        );
        assert_eq!(
            cmd,
            "oha \\\n-n 1000 -c 10 -t 20s \\\n-m POST \\\n-H 'Authorization: ••••' \\\n-H 'Cookie: ••••' \\\n\
             -H 'X-Channel-Id: INDS' \\\n-d '{\"date\":{\"endDate\":\"0000-00-00\"},\"items\":[1,2,3],\"password\":\"••••\"}' \\\n\
             'https://api.example.com/report?token=••••'"
        );
        assert!(!cmd.contains("bmRz") && !cmd.contains("tok-123456") && !cmd.contains("54e4579e"));
    }
}
