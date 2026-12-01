//! JSON text laid out for reading, without changing what it says.

/// `text` indented like `serde_json::to_string_pretty`, with its own key
/// order, numbers and repeated keys kept. `None` when it isn't JSON.
pub fn pretty(text: &str) -> Option<String> {
    serde_json::from_str::<serde::de::IgnoredAny>(text).ok()?;
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len() * 3 / 2);
    let mut depth = 0;
    let newline = |out: &mut String, depth: usize| {
        out.push('\n');
        out.extend(std::iter::repeat_n("  ", depth));
    };
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                let start = i;
                i += 1;
                while bytes[i] != b'"' {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
                let token = &text[start..=i];
                // `\u00e9` reads as `é`; an escape that isn't a letter stays.
                match serde_json::from_str::<String>(token) {
                    Ok(s) if token.contains('\\') => out.push_str(&serde_json::to_string(&s).unwrap_or_default()),
                    _ => out.push_str(token),
                }
            }
            open @ (b'{' | b'[') => {
                out.push(open as char);
                let rest = text[i + 1..].trim_start();
                if rest.starts_with(['}', ']']) {
                    // Empty: `{}` on one line.
                    i = text.len() - rest.len();
                    out.push(bytes[i] as char);
                } else {
                    depth += 1;
                    newline(&mut out, depth);
                }
            }
            close @ (b'}' | b']') => {
                depth -= 1;
                newline(&mut out, depth);
                out.push(close as char);
            }
            b',' => {
                out.push(',');
                newline(&mut out, depth);
            }
            b':' => out.push_str(": "),
            b if b.is_ascii_whitespace() => {}
            b => out.push(b as char),
        }
        i += 1;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::pretty;

    #[test]
    fn keeps_order_numbers_and_repeated_keys() {
        let text = r#"{"z":1.10,"a":12345678901234567890123,"d":1e2,"d":[ ],"s":"a\"{,:\u00e9/é","o":{ "x":[1,{}]}}"#;
        let want = "{\n  \"z\": 1.10,\n  \"a\": 12345678901234567890123,\n  \"d\": 1e2,\n  \"d\": [],\n  \
                    \"s\": \"a\\\"{,:é/é\",\n  \"o\": {\n    \"x\": [\n      1,\n      {}\n    ]\n  }\n}";
        assert_eq!(pretty(text).unwrap(), want);
        assert_eq!(pretty(want).unwrap(), want, "already laid out");
        // Same layout as before, line for line.
        let v = serde_json::json!({"a": [1, {"b": null}], "c": "x\ny"});
        assert_eq!(
            pretty(&v.to_string()).unwrap(),
            serde_json::to_string_pretty(&v).unwrap()
        );
        assert_eq!(pretty("7").as_deref(), Some("7"));
        for bad in ["", "{", "{{x}}", "[1,]", "a"] {
            assert_eq!(pretty(bad), None, "{bad}");
        }
    }
}
