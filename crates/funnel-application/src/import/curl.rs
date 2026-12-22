//! cURL ↔ request conversion: paste a command to import, "Copy as cURL" to export.

use crate::ports::{PreparedBody, PreparedGrpc, PreparedHttp, PreparedPart};
use funnel_domain::loadtest::{shell_arg, shell_quote};
use funnel_domain::{url, Auth, Body, BodyKind, HttpMethod, HttpRequest, KeyValue, MultipartField};

/// Flags that don't change the request itself.
const IGNORED: [&str; 48] = [
    "-s",
    "--silent",
    "-S",
    "--show-error",
    "-v",
    "--verbose",
    "-i",
    "--include",
    "-f",
    "--fail",
    "--fail-with-body",
    "-N",
    "--no-buffer",
    "-g",
    "--globoff",
    "-#",
    "--progress-bar",
    "--no-progress-meter",
    "--compressed",
    "-0",
    "--http1.0",
    "--http1.1",
    "--http2",
    "--http2-prior-knowledge",
    "--http3",
    "-1",
    "--tlsv1",
    "--tlsv1.0",
    "--tlsv1.1",
    "--tlsv1.2",
    "--tlsv1.3",
    "-4",
    "--ipv4",
    "-6",
    "--ipv6",
    "-O",
    "--remote-name",
    "-J",
    "--remote-header-name",
    "-j",
    "--junk-session-cookies",
    "-q",
    "--disable",
    "--basic",
    "--path-as-is",
    "--create-dirs",
    "--ssl-no-revoke",
    "--no-keepalive",
];
const IGNORED_WITH_VALUE: [&str; 19] = [
    "-o",
    "--output",
    "-w",
    "--write-out",
    "--connect-timeout",
    "--retry",
    "--retry-delay",
    "--retry-max-time",
    "--max-redirs",
    "-x",
    "--proxy",
    "-U",
    "--proxy-user",
    "-c",
    "--cookie-jar",
    "--cacert",
    "--capath",
    "--limit-rate",
    "--keepalive-time",
];

pub fn looks_like_curl(text: &str) -> bool {
    let text = without_prompt(text);
    // `curl.exe`: in PowerShell `curl` is another command. Any white space
    // may follow: a command written one option a line starts with `curl` and
    // a line break.
    ["curl.exe", "curl"].iter().any(|p| {
        text.strip_prefix(p)
            .is_some_and(|rest| rest.starts_with(char::is_whitespace) || rest.starts_with('\\'))
    })
}

/// The command without the prompt it was copied with from a README or a
/// terminal (`$ curl …`).
fn without_prompt(text: &str) -> &str {
    let text = text.trim_start();
    text.strip_prefix("$ ").map_or(text, str::trim_start)
}

/// What the shell does next or with the answer (`| jq .`, `> out.json`,
/// `&& echo done`), when it isn't inside quotes: not part of the request.
fn ends_the_command(word: &str) -> bool {
    matches!(word, "&&" | "&" | ";")
        || word.starts_with(['|', '>', '<'])
        || word.starts_with("2>")
        || word.starts_with("&>")
}

pub fn parse(command: &str) -> Result<HttpRequest, String> {
    let words: Vec<String> = quoted_words(&from_cmd(&from_powershell(without_prompt(command))))?
        .into_iter()
        .take_while(|(word, quoted)| *quoted || !ends_the_command(word))
        .map(|(word, _)| word)
        .collect();
    let mut it = words.into_iter().peekable();
    if !matches!(it.next().as_deref(), Some("curl" | "curl.exe")) {
        return Err("Not a curl command.".into());
    }

    let mut req = HttpRequest::default();
    let mut method: Option<HttpMethod> = None;
    let mut data: Vec<String> = Vec::new();
    let mut form: Vec<MultipartField> = Vec::new();
    let mut target: Option<String> = None;
    // Words that are neither an option nor its value, after the URL.
    let mut more: Vec<String> = Vec::new();
    let (mut data_in_url, mut json) = (false, false);

    while let Some(word) = it.next() {
        // `-XPOST`, `-sSL`: each letter is a flag, until one takes the rest
        // of the word (or the next word) as its value.
        let mut letters = match word.strip_prefix('-') {
            Some(rest) if !rest.is_empty() && !rest.starts_with('-') => rest,
            _ => "",
        };
        let mut flag = word.clone();
        loop {
            if let Some(c) = letters.chars().next() {
                flag = format!("-{c}");
                letters = &letters[c.len_utf8()..];
            }
            let mut value = |name: &str| match std::mem::take(&mut letters) {
                "" => it.next().ok_or_else(|| format!("{name} needs a value.")),
                rest => Ok(rest.to_string()),
            };
            match flag.as_str() {
                "-X" | "--request" => {
                    let m = value(&flag)?;
                    method = Some(HttpMethod::parse(&m).ok_or(format!("Unknown method {m}."))?);
                }
                "-H" | "--header" => {
                    let h = value(&flag)?;
                    if h.starts_with('@') {
                        return Err(format!("The headers are in a file ({h}). Paste them instead."));
                    }
                    if let Some((k, v)) = h.split_once(':') {
                        // `Name:` leaves out a header curl would set itself.
                        if !v.trim().is_empty() {
                            req.headers.push(KeyValue::new(k.trim(), v.trim()));
                        }
                    } else if let Some(k) = h.trim().strip_suffix(';') {
                        // `Name;` sends the header with an empty value.
                        req.headers.push(KeyValue::new(k.trim(), ""));
                    }
                }
                "--data-raw" => data.push(value(&flag)?),
                "-d" | "--data" | "--data-binary" | "--data-ascii" => data.push(no_file(value(&flag)?)?),
                "--json" => {
                    json = true;
                    data.push(no_file(value(&flag)?)?);
                }
                // `name=text`, `=text` or `text`: only the text is encoded.
                "--data-urlencode" => {
                    let v = no_file(value(&flag)?)?;
                    data.push(match v.split_once('=') {
                        Some(("", text)) => url::encode(text),
                        Some((name, text)) => format!("{name}={}", url::encode(text)),
                        // `name@file`, for curl.
                        None if v.contains('@') => {
                            return Err(format!("The text is in a file ({v}). Paste its text instead."));
                        }
                        None => url::encode(&v),
                    });
                }
                "-F" | "--form" | "--form-string" => {
                    let f = value(&flag)?;
                    if let Some((k, v)) = f.split_once('=') {
                        let plain = flag == "--form-string";
                        let file = v.strip_prefix('@').filter(|_| !plain);
                        if let Some(path) = v.strip_prefix('<').filter(|_| !plain) {
                            return Err(format!(
                                "The text of {k} is in a file ({}). Paste its text instead.",
                                form_value(path)
                            ));
                        }
                        form.push(MultipartField {
                            enabled: true,
                            key: k.into(),
                            value: if plain { v.into() } else { form_value(file.unwrap_or(v)) },
                            is_file: file.is_some(),
                        });
                    }
                }
                "-u" | "--user" => {
                    let u = value(&flag)?;
                    let (username, password) = u.split_once(':').unwrap_or((&u, ""));
                    req.auth = Auth::Basic {
                        username: username.into(),
                        password: password.into(),
                    };
                }
                "--url" => target = Some(value(&flag)?),
                "-G" | "--get" => data_in_url = true,
                "-k" | "--insecure" => req.options.verify_tls = false,
                "-L" | "--location" | "--location-trusted" => req.options.follow_redirects = true,
                "-I" | "--head" => method = Some(HttpMethod::Head),
                "-m" | "--max-time" => {
                    req.options.timeout_secs = value(&flag)?
                        .parse::<f64>()
                        .ok()
                        .filter(|s| *s >= 0.0)
                        .map(|s| s.ceil() as u32)
                }
                "-A" | "--user-agent" => req.headers.push(KeyValue::new("User-Agent", value(&flag)?)),
                "-e" | "--referer" => req.headers.push(KeyValue::new("Referer", value(&flag)?)),
                "-b" | "--cookie" => {
                    let cookie = value(&flag)?;
                    if !cookie.contains('=') {
                        return Err(format!(
                            "The cookies are in a file ({cookie}). Paste them as name=value instead."
                        ));
                    }
                    req.headers.push(KeyValue::new("Cookie", cookie));
                }
                // How this computer runs curl, not what is sent.
                f if IGNORED_WITH_VALUE.contains(&f) => {
                    value(&flag)?;
                }
                f if IGNORED.contains(&f) => {}
                f if f.starts_with('-') => return Err(format!("{f} isn't supported here. Remove it and try again.")),
                _ => match target {
                    None => target = Some(flag.clone()),
                    Some(_) => more.push(flag.clone()),
                },
            }
            if letters.is_empty() {
                break;
            }
        }
    }

    req.url = target.ok_or("The command has no URL.")?;
    // One request a command. A sentence that starts with "curl" used to be
    // imported as a request to its second word, the rest dropped unsaid.
    if !more.is_empty() {
        return Err(format!(
            "The command names {} URLs ({}, {}…). Paste one request at a time.",
            more.len() + 1,
            req.url,
            more[0]
        ));
    }
    if data_in_url && !data.is_empty() {
        let (base, fragment) = match req.url.split_once('#') {
            Some((base, f)) => (base, format!("#{f}")),
            None => (req.url.as_str(), String::new()),
        };
        let sep = if base.contains('?') { '&' } else { '?' };
        req.url = format!("{base}{sep}{}{fragment}", data.join("&"));
        data.clear();
    }
    req.sync_params_from_url();

    // The browser's own list: Funnel asks for what it can open.
    req.headers.retain(|h| !h.key.eq_ignore_ascii_case("accept-encoding"));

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
        // The boundary is made when it's sent.
        take_header(&mut req.headers, "content-type");
        req.body = Body {
            kind: BodyKind::Multipart,
            multipart: form,
            ..Default::default()
        };
    } else if !data.is_empty() {
        let joined = data.join(if json { "" } else { "&" });
        let header = take_header(&mut req.headers, "content-type");
        let content_type = header.as_deref().unwrap_or_default().to_ascii_lowercase();
        let is_form = content_type.contains("x-www-form-urlencoded");
        let json_type = json || content_type.is_empty() || content_type.contains("json");
        req.body = if json_type && serde_json::from_str::<serde_json::Value>(&joined).is_ok() {
            Body {
                kind: BodyKind::Json,
                json: pretty_json(&joined),
                ..Default::default()
            }
        } else if is_form || !json && content_type.is_empty() && joined.contains('=') {
            Body {
                kind: BodyKind::Form,
                // Funnel encodes the fields when it sends them.
                form: joined
                    .split('&')
                    .filter(|p| !p.is_empty())
                    .map(|p| p.split_once('=').unwrap_or((p, "")))
                    .map(|(k, v)| KeyValue::new(url::decode(k), url::decode(v)))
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
        let sent = header.or(json.then(|| "application/json".into()));
        // Kept only when it isn't what Funnel sets for this body anyway.
        if let Some(ct) = sent.filter(|ct| !req.body.content_type().is_some_and(|own| own.eq_ignore_ascii_case(ct))) {
            req.headers.push(KeyValue::new("Content-Type", ct));
        }
        if json && !req.headers.iter().any(|h| h.key.eq_ignore_ascii_case("accept")) {
            req.headers.push(KeyValue::new("Accept", "application/json"));
        }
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
    // `-X HEAD` would wait for a body.
    let method = match (p.method.as_str(), &p.body) {
        ("HEAD", PreparedBody::None) => "--head".to_string(),
        (m, _) => format!("-X {m}"),
    };
    let url = curl_url(&p.url);
    // Otherwise curl reads `[1-9]` and `{a,b}` as a list of URLs.
    let glob = if url.contains(['[', ']', '{', '}']) {
        "--globoff "
    } else {
        ""
    };
    let mut parts = vec![format!("curl {method} {glob}{}", shell_quote(&url))];
    for (k, v) in &p.headers {
        // `Name:` would leave the header out.
        let header = if v.is_empty() {
            format!("{k};")
        } else {
            format!("{k}: {v}")
        };
        parts.push(format!("-H {}", shell_quote(&header)));
    }
    match &p.body {
        PreparedBody::None => {}
        PreparedBody::Bytes(b) => parts.push(format!("--data-raw {}", shell_quote(&String::from_utf8_lossy(b)))),
        PreparedBody::Form(pairs) => {
            let body = url::join_query("", pairs);
            parts.push(format!("--data-raw {}", shell_quote(body.trim_start_matches('?'))));
        }
        PreparedBody::Multipart(fields) => {
            for f in fields {
                parts.push(match f {
                    // With -F, `@` and `<` would read a file and `;type=` be cut off.
                    PreparedPart::Text { name, value } => {
                        format!("--form-string {}", shell_quote(&format!("{name}={value}")))
                    }
                    PreparedPart::File { name, path } => {
                        let path = path.display().to_string().replace('\\', r"\\").replace('"', "\\\"");
                        format!("-F {}", shell_quote(&format!("{name}=@\"{path}\"")))
                    }
                });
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

/// What Funnel encodes when it sends and curl refuses or sends as it is. The
/// host stays: curl knows its letters.
fn curl_url(url: &str) -> String {
    let start = url.find("://").map_or(0, |i| i + 3);
    let path = start + url[start..].find(['/', '?', '#']).unwrap_or(url.len() - start);
    let mut out = url[..path].to_string();
    for c in url[path..].chars() {
        if c.is_ascii_graphic() && !"\"<>`".contains(c) {
            out.push(c);
        } else {
            let mut buf = [0; 4];
            out.extend(c.encode_utf8(&mut buf).bytes().map(|b| format!("%{b:02X}")));
        }
    }
    out
}

/// A text or path in `-F`, without what curl sets after it (`;type=…`): as
/// it is, or in quotes with `\` before `"` and `\`.
fn form_value(text: &str) -> String {
    if let Some(quoted) = text.strip_prefix('"') {
        let mut out = String::new();
        let mut chars = quoted.chars();
        while let Some(c) = chars.next() {
            match c {
                '\\' => out.extend(chars.next()),
                '"' if chars.as_str().is_empty() || chars.as_str().starts_with(';') => return out,
                c => out.push(c),
            }
        }
    }
    let end = [";type=", ";filename=", ";headers=", ";encoder="]
        .iter()
        .filter_map(|s| text.find(s))
        .min();
    text[..end.unwrap_or(text.len())].to_string()
}

/// `@file`: curl would read it; there's nothing to paste it from here.
fn no_file(value: String) -> Result<String, String> {
    if value.starts_with('@') {
        return Err(format!("The body is in a file ({value}). Paste its text instead."));
    }
    Ok(value)
}

/// "Copy as grpcurl" for a resolved call.
pub fn to_grpcurl(p: &PreparedGrpc) -> String {
    let mut parts = vec!["grpcurl".to_string()];
    if !p.tls {
        parts.push("-plaintext".into());
    }
    for (k, v) in &p.metadata {
        parts.push(format!("-H {}", shell_quote(&format!("{k}: {v}"))));
    }
    for file in &p.proto_files {
        let set = file
            .extension()
            .is_some_and(|e| e == "binpb" || e == "pb" || e == "desc");
        if set {
            parts.push(format!("-protoset {}", shell_quote(&file.display().to_string())));
        } else if let (Some(dir), Some(name)) = (file.parent(), file.file_name()) {
            parts.push(format!(
                "-import-path {} -proto {}",
                shell_quote(&dir.display().to_string()),
                shell_quote(&name.to_string_lossy())
            ));
        }
    }
    parts.push(format!("-d {}", shell_quote(&p.message_json)));
    parts.push(shell_quote(&p.address));
    parts.push(shell_arg(&format!("{}/{}", p.service, p.method)));
    parts.join(" ")
}

fn take_header(headers: &mut Vec<KeyValue>, name: &str) -> Option<String> {
    let pos = headers.iter().position(|h| h.key.eq_ignore_ascii_case(name))?;
    Some(headers.remove(pos).value)
}

fn pretty_json(s: &str) -> String {
    funnel_domain::json::pretty(s).unwrap_or_else(|| s.to_string())
}

/// A command for cmd.exe, as Chrome's "Copy as cURL (cmd)" writes it or
/// typed with `^` at the end of each line: `^` escapes the next character,
/// and the line break at the end of a line.
fn from_cmd(command: &str) -> std::borrow::Cow<'_, str> {
    let Some(rest) = command.trim_start().strip_prefix("curl") else {
        return command.into();
    };
    let caret_lines = command.lines().any(|l| l.trim_end().ends_with('^'));
    if !rest.trim_start().starts_with("^\"") && !caret_lines {
        return command.into();
    }
    let mut out = String::with_capacity(command.len());
    let mut chars = command.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '^' => {
                let cr = chars.next_if_eq(&'\r').is_some();
                if chars.next_if_eq(&'\n').is_none() && !cr {
                    out.extend(chars.next());
                }
            }
            c => out.push(c),
        }
    }
    out.into()
}

/// A command for PowerShell: a backtick at the end of a line joins it to the
/// next one. Other backticks are left as they are.
fn from_powershell(command: &str) -> std::borrow::Cow<'_, str> {
    if !command.lines().any(|l| l.trim_end().ends_with('`')) {
        return command.into();
    }
    let lines: Vec<&str> = command.lines().collect();
    let mut out = String::with_capacity(command.len());
    for (i, line) in lines.iter().enumerate() {
        match line.trim_end().strip_suffix('`') {
            Some(joined) if i + 1 < lines.len() => {
                out.push_str(joined);
                out.push(' ');
            }
            _ => {
                out.push_str(line);
                out.push('\n');
            }
        }
    }
    out.into()
}

/// The text of `$'…'`, after its opening quote (`\n`, `\'`, `\u0021`…).
fn ansi_c(chars: &mut std::iter::Peekable<std::str::Chars>) -> Result<String, String> {
    fn digits(chars: &mut std::iter::Peekable<std::str::Chars>, radix: u32, most: usize) -> u32 {
        let mut n = 0;
        for _ in 0..most {
            let Some(d) = chars.peek().and_then(|c| c.to_digit(radix)) else {
                break;
            };
            n = n * radix + d;
            chars.next();
        }
        n
    }
    let mut units: Vec<u16> = Vec::new();
    let mut push = |c: char| units.extend(c.encode_utf16(&mut [0; 2]).iter());
    let mut raw_units: Vec<(usize, u16)> = Vec::new();
    let mut len = 0;
    loop {
        let c = match chars.next() {
            None => return Err("Unclosed ' quote.".into()),
            Some('\'') => break,
            Some('\\') => match chars.next() {
                None => return Err("Unclosed ' quote.".into()),
                Some('n') => '\n',
                Some('r') => '\r',
                Some('t') => '\t',
                Some('u') => {
                    // One half of a pair like \ud83d\ude00 isn't a character yet.
                    raw_units.push((len, digits(chars, 16, 4) as u16));
                    '\0'
                }
                Some('x') => char::from(digits(chars, 16, 2) as u8),
                Some(c) => c,
            },
            Some(c) => c,
        };
        len += c.len_utf16();
        push(c);
    }
    for (at, unit) in raw_units {
        units[at] = unit;
    }
    Ok(String::from_utf16_lossy(&units))
}

/// Split a shell command into words, honouring quotes and `\` line breaks.
#[cfg(test)]
fn shell_words(input: &str) -> Result<Vec<String>, String> {
    Ok(quoted_words(input)?.into_iter().map(|(word, _)| word).collect())
}

/// The words of a shell command, each with whether any of it was quoted or
/// escaped: `'|'` is text, `|` is a pipe.
fn quoted_words(input: &str) -> Result<Vec<(String, bool)>, String> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let mut in_word = false;
    let mut quoted = false;
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '$' if chars.peek() == Some(&'\'') => {
                in_word = true;
                quoted = true;
                chars.next();
                cur.push_str(&ansi_c(&mut chars)?);
            }
            '\'' => {
                in_word = true;
                quoted = true;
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
                quoted = true;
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
                    quoted = true;
                    cur.push(ch);
                }
                None => {}
            },
            c if c.is_whitespace() => {
                if in_word {
                    words.push((std::mem::take(&mut cur), quoted));
                    in_word = false;
                    quoted = false;
                }
            }
            c => {
                in_word = true;
                cur.push(c);
            }
        }
    }
    if in_word {
        words.push((cur, quoted));
    }
    Ok(words)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_prompt_a_pipe_and_a_line_break_after_curl_are_read_and_prose_is_not() {
        // Copied with its prompt, one option a line, piped into jq.
        assert!(looks_like_curl("$ curl 'https://x.test/a'"));
        assert!(looks_like_curl("curl\n  -X POST\n  'https://x.test/a'\n"));
        assert!(looks_like_curl("curl\\\n  'https://x.test/a'"));
        assert!(!looks_like_curl("curlew"));
        assert!(!looks_like_curl("$ wget https://x.test"));
        let req =
            parse("$ curl\n  -X POST\n  'https://x.test/a' | jq '.items | length' > out.json && echo done").unwrap();
        assert_eq!((req.method, req.url.as_str()), (HttpMethod::Post, "https://x.test/a"));
        // A quoted pipe is text, an unquoted & inside a URL stays in it.
        let req = parse("curl https://x.test/a?b=1&c=2 -d 'a|b' -H 'X-A: >1'").unwrap();
        assert_eq!(req.url, "https://x.test/a?b=1&c=2");
        assert_eq!(req.headers[0].value, ">1");
        // A sentence isn't a request to its second word.
        let e = parse("curl is a tool to transfer data").unwrap_err();
        assert!(e.contains("6 URLs") && e.contains("one request at a time"), "{e}");
        assert!(parse("curl https://a.test https://b.test").is_err());
        assert_eq!(parse("curl is").unwrap().url, "is", "one word is still curl's host");
    }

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
    fn what_chrome_copies_is_read() {
        let bash =
            r#"curl 'https://x.dev/a' -H 'accept: */*' --data-raw $'{"a":"it\'s\u0021 \ud83d\ude00","b":"1\\n2"}'"#;
        let r = parse(bash).unwrap();
        assert_eq!(r.body.kind, BodyKind::Json);
        let v: serde_json::Value = serde_json::from_str(&r.body.json).unwrap();
        assert_eq!((v["a"].as_str(), v["b"].as_str()), (Some("it's! 😀"), Some("1\n2")));
        assert!(parse("curl https://x.dev -d $'open").is_err());

        let cmd = "curl ^\"https://x.dev/a?b=1^&c=2^\" ^\r\n  -H ^\"accept: */*^\" ^\r\n  --data-raw ^\"^{^\\^\"a^\\^\":^\\^\"x^\\^\"^}^\"";
        let r = parse(cmd).unwrap();
        assert_eq!(r.url, "https://x.dev/a?b=1&c=2");
        assert_eq!(
            (r.headers[0].key.as_str(), r.headers[0].value.as_str()),
            ("accept", "*/*")
        );
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&r.body.json).unwrap()["a"],
            "x"
        );
        // A `^` anywhere else is itself.
        assert_eq!(parse("curl https://x.dev -d 'a^b=1'").unwrap().body.form[0].key, "a^b");
    }

    #[test]
    fn a_command_typed_for_cmd_or_powershell_is_read_whole() {
        // cmd: `^` at the end of each line.
        let cmd = "curl ^\r\n  -X POST ^\r\n  -H \"X-Win: 1\" ^\r\n  \"https://x.dev/a\"";
        assert!(looks_like_curl(cmd));
        let r = parse(cmd).unwrap();
        assert_eq!((r.method, r.url.as_str()), (HttpMethod::Post, "https://x.dev/a"));
        assert_eq!((r.headers[0].key.as_str(), r.headers[0].value.as_str()), ("X-Win", "1"));

        // PowerShell: `curl.exe`, and a backtick at the end of each line.
        let ps = "curl.exe `\r\n  -X PUT `\n  -H \"X-Ps: 1\" `\r\n  \"https://x.dev/b\"";
        assert!(looks_like_curl(ps));
        let r = parse(ps).unwrap();
        assert_eq!((r.method, r.url.as_str()), (HttpMethod::Put, "https://x.dev/b"));
        assert_eq!(r.headers[0].key, "X-Ps");

        // Elsewhere a backtick is itself, and bash's `\` still joins lines.
        assert_eq!(parse("curl https://x.dev -d 'a`b=1'").unwrap().body.form[0].key, "a`b");
        assert_eq!(
            parse("curl \\\n  -X DELETE \\\n  https://x.dev/c").unwrap().method,
            HttpMethod::Delete
        );
    }

    #[test]
    fn means_what_curl_means() {
        let ct = |r: &HttpRequest| {
            let h = r.headers.iter().find(|h| h.key == "Content-Type");
            h.map(|h| h.value.clone())
        };
        let form = |r: &HttpRequest| -> Vec<(String, String)> {
            r.body.form.iter().map(|f| (f.key.clone(), f.value.clone())).collect()
        };
        assert_eq!(
            parse("curl -XDELETE https://x.dev/1").unwrap().method,
            HttpMethod::Delete
        );
        let r = parse("curl -sSLXPUT https://x.dev/1 -ubob:pw").unwrap();
        assert_eq!(r.method, HttpMethod::Put);
        assert!(r.options.follow_redirects && matches!(r.auth, Auth::Basic { ref password, .. } if password == "pw"));
        assert_eq!(
            parse("curl -x http://proxy:8080 https://x.dev").unwrap().url,
            "https://x.dev"
        );

        let r = parse("curl -G 'https://x.dev/s?a=1#top' -d q=1 --data-urlencode 'r=a b&c'").unwrap();
        assert_eq!(r.method, HttpMethod::Get);
        assert_eq!(r.url, "https://x.dev/s?a=1&q=1&r=a%20b%26c#top");
        let r = parse("curl https://x.dev -d 'q=a%20b&x=c%26d' --data-urlencode 'z=50% & {{v}}'").unwrap();
        let want = [("q", "a b"), ("x", "c&d"), ("z", "50% & {{v}}")];
        assert_eq!(form(&r), want.map(|(k, v)| (k.to_string(), v.to_string())));

        let r = parse("curl https://x.dev -H 'content-type: application/xml' -d '<a/>'").unwrap();
        assert_eq!((r.body.kind, ct(&r)), (BodyKind::Raw, Some("application/xml".into())));
        let r = parse("curl https://x.dev -H 'Content-Type: application/vnd.api+json' -d '{}'").unwrap();
        assert_eq!(
            (r.body.kind, ct(&r)),
            (BodyKind::Json, Some("application/vnd.api+json".into()))
        );
        let r = parse("curl https://x.dev --json '{\"a\":1}'").unwrap();
        assert_eq!(
            (r.method, r.body.kind, ct(&r)),
            (HttpMethod::Post, BodyKind::Json, None)
        );
        let r = parse("curl https://x.dev -H 'Content-Type: multipart/form-data' -F a=b").unwrap();
        assert_eq!(ct(&r), None, "the boundary is Funnel's");

        for (command, says) in [
            ("curl https://x.dev -d @body.json", "@body.json"),
            ("curl https://x.dev -H @headers.txt", "@headers.txt"),
            ("curl https://x.dev --data-urlencode q@body.txt", "q@body.txt"),
            ("curl --cert me.pem https://x.dev", "--cert"),
            ("curl https://x.dev -T up.bin", "-T"),
            ("curl -b cookies.txt https://x.dev", "cookies.txt"),
            ("curl https://x.dev -X", "needs a value"),
        ] {
            let e = parse(command).unwrap_err();
            assert!(e.contains(says), "{command}: {e}");
        }
    }

    #[test]
    fn a_grpcurl_command_is_complete_and_quoted() {
        let p = PreparedGrpc {
            address: "h:1".into(),
            tls: false,
            proto_files: vec!["/w/a.binpb".into(), "/w/b.proto".into()],
            service: "s.S".into(),
            method: "M;x".into(),
            message_json: r#"{"n":"it's"}"#.into(),
            metadata: vec![("authorization".into(), "Bearer t'1".into())],
            timeout: std::time::Duration::from_secs(1),
            max_message_bytes: 1,
            transport: Default::default(),
        };
        assert_eq!(
            shell_words(&to_grpcurl(&p)).unwrap(),
            [
                "grpcurl",
                "-plaintext",
                "-H",
                "authorization: Bearer t'1",
                "-protoset",
                "/w/a.binpb",
                "-import-path",
                "/w",
                "-proto",
                "b.proto",
                "-d",
                r#"{"n":"it's"}"#,
                "h:1",
                "s.S/M;x"
            ]
        );
    }

    #[test]
    fn form_settings_are_not_part_of_the_value_and_an_empty_header_is_left_out() {
        let req = parse(
            r#"curl https://x.dev -H 'Expect:' -H 'X-A;' -H 'Accept-Encoding: gzip, br, zstd' -F 'data={"a":";x"};type=application/json' -F 'f=@a b.csv;type=text/csv;filename=z' -F 'q="a;type=b \"c";type=x' -F 'r="a"b' --form-string 's=<x;type=y'"#,
        )
        .unwrap();
        let headers: Vec<_> = req.headers.iter().map(|h| h.key.as_str()).collect();
        assert_eq!(headers, ["X-A"]);
        let parts = req.body.multipart;
        let parts: Vec<_> = parts.iter().map(|p| (p.value.as_str(), p.is_file)).collect();
        assert_eq!(
            parts,
            [
                (r#"{"a":";x"}"#, false),
                ("a b.csv", true),
                (r#"a;type=b "c"#, false),
                (r#""a"b"#, false),
                ("<x;type=y", false),
            ]
        );
        let e = parse("curl https://x.dev -F 'f=<a.txt;type=text/plain'").unwrap_err();
        assert!(e.contains("(a.txt)"), "{e}");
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
        assert_eq!(
            to_curl(&PreparedHttp {
                method: "HEAD".into(),
                body: PreparedBody::None,
                headers: vec![("X-Empty".into(), String::new())],
                ..p.clone()
            }),
            "curl --head 'https://x.dev/a' \\\n  -H 'X-Empty;'"
        );
        assert_eq!(
            to_curl(&PreparedHttp {
                url: "https://é.dev/é b?f[x]={1}".into(),
                headers: Vec::new(),
                body: PreparedBody::Form(vec![("a b@".into(), "c&é".into()), ("d".into(), String::new())]),
                ..p.clone()
            }),
            "curl -X POST --globoff 'https://é.dev/%C3%A9%20b?f[x]={1}' \\\n  --data-raw 'a%20b%40=c%26%C3%A9&d='"
        );
        let p = PreparedHttp {
            headers: Vec::new(),
            body: PreparedBody::Multipart(vec![
                PreparedPart::Text {
                    name: "a".into(),
                    value: "@/etc/passwd;type=x".into(),
                },
                PreparedPart::File {
                    name: "f".into(),
                    path: r#"/w/a;b "q"\c.txt"#.into(),
                },
            ]),
            ..p
        };
        let parts = parse(&to_curl(&p)).unwrap().body.multipart;
        assert_eq!(
            (parts[0].value.as_str(), parts[0].is_file),
            ("@/etc/passwd;type=x", false)
        );
        assert_eq!(
            (parts[1].value.as_str(), parts[1].is_file),
            (r#"/w/a;b "q"\c.txt"#, true)
        );
    }
}
