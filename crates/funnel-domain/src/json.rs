//! JSON text laid out for reading, without changing what it says.

/// `text` one value per line, with its own key order, numbers and repeated
/// keys, and `\u00e9` read as `é`. `None` when it isn't JSON.
pub fn pretty(text: &str) -> Option<String> {
    let tidy = crate::tools::format_json(text, false).ok()?;
    if !tidy.contains('\\') {
        return Some(tidy);
    }
    let bytes = tidy.as_bytes();
    let mut out = String::with_capacity(tidy.len());
    let (mut done, mut i) = (0, 0);
    while i < bytes.len() {
        if bytes[i] != b'"' {
            i += 1;
            continue;
        }
        let start = i;
        i += 1;
        while bytes[i] != b'"' {
            i += if bytes[i] == b'\\' { 2 } else { 1 };
        }
        i += 1;
        let token = &tidy[start..i];
        if token.contains('\\') {
            // An escape that isn't a letter stays.
            if let Ok(s) = serde_json::from_str::<String>(token) {
                out.push_str(&tidy[done..start]);
                out.push_str(&serde_json::to_string(&s).unwrap_or_default());
                done = i;
            }
        }
    }
    out.push_str(&tidy[done..]);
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
