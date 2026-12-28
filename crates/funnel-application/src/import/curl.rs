//! cURL ↔ request conversion: paste a command to import, "Copy as cURL" to export.

use crate::ports::{PreparedBody, PreparedGrpc, PreparedHttp, PreparedPart};
use funnel_domain::{Auth, Body, BodyKind, HttpMethod, HttpRequest, KeyValue, MultipartField};

pub fn looks_like_curl(text: &str) -> bool {
    text.trim_start().starts_with("curl ")
}

pub fn parse(command: &str) -> Result<HttpRequest, String> {
    let words = shell_words(command)?;
    let mut it = words.into_iter().peekable();
    if it.next().as_deref() != Some("curl") {
        return Err("Not a curl command.".into());
    }

    let mut req = HttpRequest::default();
    let mut method: Option<HttpMethod> = None;
    let mut data: Vec<String> = Vec::new();
    let mut form: Vec<MultipartField> = Vec::new();
    let mut url: Option<String> = None;

    while let Some(word) = it.next() {
        let mut value = |name: &str| it.next().ok_or_else(|| format!("{name} needs a value."));
        match word.as_str() {
            "-X" | "--request" => {
                let m = value(&word)?;
                method = Some(HttpMethod::parse(&m).ok_or(format!("Unknown method {m}."))?);
            }
            "-H" | "--header" => {
                let h = value(&word)?;
                if let Some((k, v)) = h.split_once(':') {
                    req.headers.push(KeyValue::new(k.trim(), v.trim()));
                } else if let Some(k) = h.trim().strip_suffix(';') {
                    // `Name;` sends the header with an empty value.
                    req.headers.push(KeyValue::new(k.trim(), ""));
                }
            }
            "-d" | "--data" | "--data-raw" | "--data-binary" | "--data-ascii" | "--data-urlencode" => {
                data.push(value(&word)?)
            }
            "-F" | "--form" => {
                let f = value(&word)?;
                if let Some((k, v)) = f.split_once('=') {
                    let is_file = v.starts_with('@');
                    form.push(MultipartField {
                        enabled: true,
                        key: k.into(),
                        value: v.trim_start_matches('@').into(),
                        is_file,
                    });
                }
            }
            "-u" | "--user" => {
                let u = value(&word)?;
                let (username, password) = u.split_once(':').unwrap_or((&u, ""));
                req.auth = Auth::Basic {
                    username: username.into(),
                    password: password.into(),
                };
            }
            "--url" => url = Some(value(&word)?),
            "-k" | "--insecure" => req.options.verify_tls = false,
            "-L" | "--location" => req.options.follow_redirects = true,
            "-I" | "--head" => method = Some(HttpMethod::Head),
            "-m" | "--max-time" => {
                req.options.timeout_secs = value(&word)?.parse::<f64>().ok().map(|s| s.ceil() as u32)
            }
            "-A" | "--user-agent" => req.headers.push(KeyValue::new("User-Agent", value(&word)?)),
            "-b" | "--cookie" => req.headers.push(KeyValue::new("Cookie", value(&word)?)),
            "-o" | "--output" | "-w" | "--write-out" | "--connect-timeout" | "--retry" => {
                value(&word)?;
            }
            w if w.starts_with('-') => {} // flags without values: --compressed, -s, -v …
            _ => {
                if url.is_none() {
                    url = Some(word)
                }
            }
        }
    }

    req.url = url.ok_or("The command has no URL.")?;
    req.sync_params_from_url();

    // Promote "Authorization: Bearer …" to the Auth tab so it can use variables.
    if let Some(pos) = req.headers.iter().position(|h| {
        h.key.eq_ignore_ascii_case("authorization") && h.value.to_ascii_lowercase().starts_with("bearer ")
    }) {
        let h = req.headers.remove(pos);
        req.auth = Auth::Bearer {
            token: h.value[7..].trim().into(),
            prefix: "Bearer".into(),
        };
    }

    if !form.is_empty() {
        req.body = Body {
            kind: BodyKind::Multipart,
            multipart: form,
            ..Default::default()
        };
    } else if !data.is_empty() {
        let joined = data.join("&");
        let content_type = take_header(&mut req.headers, "content-type").unwrap_or_default();
        req.body = if serde_json::from_str::<serde_json::Value>(&joined).is_ok() {
            Body {
                kind: BodyKind::Json,
                json: pretty_json(&joined),
                ..Default::default()
            }
        } else if content_type.contains("x-www-form-urlencoded") || content_type.is_empty() && joined.contains('=') {
            Body {
                kind: BodyKind::Form,
                form: joined
                    .split('&')
                    .filter_map(|p| p.split_once('=').map(|(k, v)| KeyValue::new(k, v)))
                    .collect(),
                ..Default::default()
            }
        } else {
            Body {
                kind: BodyKind::Raw,
                raw: joined,
                ..Default::default()
            }
        };
    }

    req.method = method.unwrap_or(if req.body.kind == BodyKind::None {
        HttpMethod::Get
    } else {
        HttpMethod::Post
    });
    Ok(req)
}

/// "Copy as cURL" for a resolved request.
pub fn to_curl(p: &PreparedHttp) -> String {
    // `-X HEAD` would wait for a body that never comes.
    let method = match p.method.as_str() {
        "HEAD" => "--head".to_string(),
        method => format!("-X {method}"),
    };
    let mut parts = vec![format!("curl {method} {}", quote(&p.url))];
    for (k, v) in &p.headers {
        // `K:` would take the header out; `K;` sends it empty.
        let header = if v.is_empty() {
            format!("{k};")
        } else {
            format!("{k}: {v}")
        };
        parts.push(format!("-H {}", quote(&header)));
    }
    match &p.body {
        PreparedBody::None => {}
        PreparedBody::Bytes(b) => parts.push(format!("--data-raw {}", quote(&String::from_utf8_lossy(b)))),
        PreparedBody::Form(pairs) => {
            for (k, v) in pairs {
                parts.push(format!("--data-urlencode {}", quote(&format!("{k}={v}"))));
            }
        }
        PreparedBody::Multipart(fields) => {
            for f in fields {
                let arg = match f {
                    PreparedPart::Text { name, value } => format!("{name}={value}"),
                    PreparedPart::File { name, path } => format!("{name}=@{}", path.display()),
                };
                parts.push(format!("-F {}", quote(&arg)));
            }
        }
    }
    if !p.verify_tls {
        parts.push("--insecure".into());
    }
    if p.follow_redirects {
        parts.push("--location".into());
    }
    parts.join(" \\\n  ")
}

/// The same call for `grpcurl`.
pub fn to_grpcurl(p: &PreparedGrpc) -> String {
    let mut parts = vec![if p.tls { "grpcurl" } else { "grpcurl -plaintext" }.to_string()];
    for (k, v) in &p.metadata {
        parts.push(format!("-H {}", quote(&format!("{k}: {v}"))));
    }
    let mut folders = Vec::new();
    for file in &p.proto_files {
        // What a server's reflection or an import with folders is kept as.
        if file.extension().is_some_and(|e| e == "binpb") {
            parts.push(format!("-protoset {}", quote(&file.display().to_string())));
        } else if let (Some(folder), Some(name)) = (file.parent(), file.file_name()) {
            if !folders.contains(&folder) {
                folders.push(folder);
                parts.push(format!("-import-path {}", quote(&folder.display().to_string())));
            }
            parts.push(format!("-proto {}", quote(&name.to_string_lossy())));
        }
    }
    parts.push(format!("-d {}", quote(p.message_json.trim())));
    parts.push(format!(
        "{} {}",
        quote(&p.address),
        quote(&format!("{}/{}", p.service, p.method))
    ));
    parts.join(" \\\n  ")
}

fn take_header(headers: &mut Vec<KeyValue>, name: &str) -> Option<String> {
    let pos = headers.iter().position(|h| h.key.eq_ignore_ascii_case(name))?;
    Some(headers.remove(pos).value.to_ascii_lowercase())
}

fn pretty_json(s: &str) -> String {
    serde_json::from_str::<serde_json::Value>(s)
        .and_then(|v| serde_json::to_string_pretty(&v))
        .unwrap_or_else(|_| s.to_string())
}

fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Split a shell command into words, honouring quotes and `\` line breaks.
fn shell_words(input: &str) -> Result<Vec<String>, String> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let mut in_word = false;
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                in_word = true;
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(ch) => cur.push(ch),
                        None => return Err("Unclosed ' quote.".into()),
                    }
                }
            }
            '"' => {
                in_word = true;
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some('\\') => match chars.next() {
                            Some(ch @ ('"' | '\\' | '$' | '`')) => cur.push(ch),
                            Some(ch) => {
                                cur.push('\\');
                                cur.push(ch);
                            }
                            None => return Err("Unclosed \" quote.".into()),
                        },
                        Some(ch) => cur.push(ch),
                        None => return Err("Unclosed \" quote.".into()),
                    }
                }
            }
            '\\' => match chars.next() {
                Some('\n') | Some('\r') => {}
                Some(ch) => {
                    in_word = true;
                    cur.push(ch);
                }
                None => {}
            },
            c if c.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut cur));
                    in_word = false;
                }
            }
            c => {
                in_word = true;
                cur.push(c);
            }
        }
    }
    if in_word {
        words.push(cur);
    }
    Ok(words)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_json_post_with_bearer() {
        let req = parse(
            "curl -X POST 'https://api.example.com/v2/sessions?remember=true' \\\n  -H 'Content-Type: application/json' \\\n  -H \"Authorization: Bearer abc\" \\\n  --data-raw '{\"email\":\"dev@funnel.local\"}'",
        )
        .unwrap();
        assert_eq!(req.method, HttpMethod::Post);
        assert_eq!(req.params[0].key, "remember");
        assert_eq!(req.body.kind, BodyKind::Json);
        assert!(req.headers.is_empty(), "content-type and auth are derived");
        assert!(matches!(req.auth, Auth::Bearer { ref token, .. } if token == "abc"));
    }

    #[test]
    fn parses_postman_code_snippet() {
        let req = parse(
            "curl --location 'https://api.example.com:5556/gateway/report/transactions' \\\n\
             --header 'Content-Type: application/json' \\\n\
             --header 'Authorization;' \\\n\
             --header 'Cookie: a=b' \\\n\
             --header 'X-Channel-Id: INDS' \\\n\
             --data '{\n    \"filter\": {\"status\": \"0004\"},\n    \"pagination\": {\"page\": \"1\"\n\n    }\n}'",
        )
        .unwrap();
        assert_eq!(req.method, HttpMethod::Post);
        assert_eq!(req.url, "https://api.example.com:5556/gateway/report/transactions");
        let headers: Vec<_> = req.headers.iter().map(|h| (h.key.as_str(), h.value.as_str())).collect();
        assert_eq!(
            headers,
            [("Authorization", ""), ("Cookie", "a=b"), ("X-Channel-Id", "INDS")]
        );
        assert_eq!(req.body.kind, BodyKind::Json);
        assert!(req.body.json.contains("\"status\": \"0004\""));
        assert!(req.options.follow_redirects);
    }

    #[test]
    fn parses_form_and_get_default() {
        let get = parse("curl https://x.dev/users").unwrap();
        assert_eq!(get.method, HttpMethod::Get);
        let form = parse("curl https://x.dev/login -d user=a -d pw=b").unwrap();
        assert_eq!(form.method, HttpMethod::Post);
        assert_eq!(form.body.kind, BodyKind::Form);
        assert_eq!(form.body.form.len(), 2);
    }

    #[test]
    fn exports_round_trip() {
        let p = PreparedHttp {
            method: "POST".into(),
            url: "https://x.dev/a".into(),
            headers: vec![("Content-Type".into(), "application/json".into())],
            body: PreparedBody::Bytes(br#"{"a":"it's"}"#.to_vec()),
            timeout: std::time::Duration::from_secs(1),
            follow_redirects: false,
            verify_tls: true,
        };
        let back = parse(&to_curl(&p)).unwrap();
        assert_eq!(back.url, "https://x.dev/a");
        assert_eq!(back.body.kind, BodyKind::Json);
    }

    #[test]
    fn an_empty_header_and_head_survive_the_export() {
        let p = PreparedHttp {
            method: "HEAD".into(),
            url: "https://x.dev/a".into(),
            headers: vec![("X-Empty".into(), String::new())],
            body: PreparedBody::None,
            timeout: std::time::Duration::from_secs(1),
            follow_redirects: false,
            verify_tls: true,
        };
        assert_eq!(to_curl(&p), "curl --head 'https://x.dev/a' \\\n  -H 'X-Empty;'");
    }

    #[test]
    fn grpcurl_has_the_metadata_protos_and_message() {
        let mut p = PreparedGrpc {
            address: "localhost:50051".into(),
            tls: false,
            proto_files: vec!["/ws/a.proto".into(), "/ws/b.proto".into()],
            service: "shop.Orders".into(),
            method: "Get".into(),
            message_json: r#"{"name": "it's"}"#.into(),
            metadata: vec![("authorization".into(), "Bearer t".into())],
            timeout: std::time::Duration::from_secs(1),
            max_message_bytes: 1,
        };
        assert_eq!(
            to_grpcurl(&p),
            [
                "grpcurl -plaintext",
                "-H 'authorization: Bearer t'",
                "-import-path '/ws'",
                "-proto 'a.proto'",
                "-proto 'b.proto'",
                r#"-d '{"name": "it'\''s"}'"#,
                "'localhost:50051' 'shop.Orders/Get'",
            ]
            .join(" \\\n  ")
        );
        p.tls = true;
        p.proto_files = vec!["/ws/rs.binpb".into()];
        let command = to_grpcurl(&p);
        assert!(command.starts_with("grpcurl \\\n") && command.contains("-protoset '/ws/rs.binpb'"));
    }
}
