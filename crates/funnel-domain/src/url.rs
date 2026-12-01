//! Minimal URL helpers that tolerate `{{variables}}`, which a strict URL
//! parser would reject before interpolation.

/// Split `url` into the part before `?` and its decoded query pairs.
pub fn split_query(url: &str) -> (&str, Vec<(String, String)>) {
    let without_fragment = url.split('#').next().unwrap_or(url);
    match without_fragment.split_once('?') {
        None => (without_fragment, Vec::new()),
        Some((base, query)) => {
            let pairs = query
                .split('&')
                .filter(|p| !p.is_empty())
                .map(|pair| match pair.split_once('=') {
                    Some((k, v)) => (decode(k), decode(v)),
                    None => (decode(pair), String::new()),
                })
                .collect();
            (base, pairs)
        }
    }
}

pub fn join_query(base: &str, pairs: &[(String, String)]) -> String {
    if pairs.is_empty() {
        return base.to_string();
    }
    let query = pairs
        .iter()
        .map(|(k, v)| format!("{}={}", encode(k), encode(v)))
        .collect::<Vec<_>>()
        .join("&");
    format!("{base}?{query}")
}

/// `:name` segments in the path, e.g. `/users/:id` → `["id"]`.
pub fn path_variables(url: &str) -> Vec<String> {
    let (base, _) = split_query(url);
    let path = base.split_once("://").map(|(_, rest)| rest).unwrap_or(base);
    path.split('/')
        .filter_map(|seg| seg.strip_prefix(':'))
        .filter(|name| !name.is_empty() && !name.chars().all(|c| c.is_ascii_digit()))
        .map(str::to_string)
        .collect()
}

/// Host part (`host[:port]`) of a URL or bare address, for error messages.
pub fn host_of(target: &str) -> String {
    let rest = target.split_once("://").map(|(_, r)| r).unwrap_or(target);
    rest.split(['/', '?', '#']).next().unwrap_or(rest).to_string()
}

/// True for loopback hosts, which stay reachable while offline.
pub fn is_local_host(host: &str) -> bool {
    let name = host.rsplit_once(':').map(|(h, _)| h).unwrap_or(host);
    matches!(name, "localhost" | "127.0.0.1" | "[::1]" | "0.0.0.0")
}

pub fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        // Leave `{{var}}` untouched so it can be resolved later.
        if s[i..].starts_with("{{") {
            if let Some(end) = s[i..].find("}}") {
                out.push_str(&s[i..i + end + 2]);
                while chars.peek().is_some_and(|(j, _)| *j < i + end + 2) {
                    chars.next();
                }
                continue;
            }
        }
        match c {
            'A'..='Z' | 'a'..='z' | '0'..='9' | '-' | '_' | '.' | '~' | ':' | '/' | ',' => out.push(c),
            ' ' => out.push_str("%20"),
            _ => {
                let mut buf = [0u8; 4];
                for b in c.encode_utf8(&mut buf).bytes() {
                    out.push_str(&format!("%{b:02X}"));
                }
            }
        }
    }
    out
}

pub fn decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            // Two hex digits, read as bytes: slicing the str could cut a
            // letter like `é` in half.
            b'%' => match (hex(bytes.get(i + 1)), hex(bytes.get(i + 2))) {
                (Some(hi), Some(lo)) => {
                    out.push(hi << 4 | lo);
                    i += 2;
                }
                _ => out.push(b'%'),
            },
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex(b: Option<&u8>) -> Option<u8> {
    (*b? as char).to_digit(16).map(|d| d as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_query_with_variables() {
        let (base, pairs) = split_query("{{api}}/search?q=a%20b&x={{token}}");
        assert_eq!(base, "{{api}}/search");
        assert_eq!(pairs[0], ("q".into(), "a b".into()));
        assert_eq!(join_query(base, &pairs), "{{api}}/search?q=a%20b&x={{token}}");
    }

    #[test]
    fn a_percent_before_a_non_ascii_letter_doesnt_crash() {
        let (_, pairs) = split_query("https://x.dev/?q=%1é&r=%é&s=50%&t=%41");
        assert_eq!(pairs[0].1, "%1é");
        assert_eq!(pairs[1].1, "%é");
        assert_eq!(pairs[2].1, "50%");
        assert_eq!(pairs[3].1, "A");
    }

    #[test]
    fn finds_path_variables_and_hosts() {
        assert_eq!(path_variables("https://x.dev/users/:id/posts/:post"), ["id", "post"]);
        assert!(path_variables("localhost:8080/a").is_empty());
        assert_eq!(host_of("https://api.shop.com/v2?x=1"), "api.shop.com");
        assert!(is_local_host("localhost:50051"));
    }
}
