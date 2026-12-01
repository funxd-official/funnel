use funnel_domain::Settings;

/// Response bytes → display text, in the charset `content_type` names (UTF-8
/// when it names none): pretty JSON when possible, cut at the display limit.
/// Returns `(text, truncated)`.
pub fn display_text(bytes: &[u8], content_type: &str) -> (String, bool) {
    let charset = content_type.split(';').skip(1).find_map(|p| {
        let (name, value) = p.split_once('=')?;
        let value = value.trim().trim_matches(['"', '\'']);
        name.trim().eq_ignore_ascii_case("charset").then_some(value)
    });
    let encoding = charset
        .and_then(|c| encoding_rs::Encoding::for_label(c.as_bytes()))
        .unwrap_or(encoding_rs::UTF_8);
    let limit = Settings::DISPLAY_LIMIT_BYTES;
    if bytes.len() <= limit {
        let (text, _, _) = encoding.decode(bytes);
        return (
            funnel_domain::json::pretty(&text).unwrap_or_else(|| text.into_owned()),
            false,
        );
    }
    (encoding.decode(&bytes[..limit]).0.into_owned(), true)
}

/// Flatten an error and its sources into one readable line.
pub fn error_chain(err: &(dyn std::error::Error + 'static)) -> String {
    let mut parts = vec![err.to_string()];
    let mut source = err.source();
    while let Some(s) = source {
        let text = s.to_string();
        if !parts.iter().any(|p| p.contains(&text)) {
            parts.push(text);
        }
        source = s.source();
    }
    parts.join(": ")
}

#[cfg(test)]
mod tests {
    use super::display_text;

    #[test]
    fn the_body_is_read_in_its_charset() {
        let utf16: Vec<u8> = "\u{feff}{\"a\":\"é\"}"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        let cases: [(&[u8], &str, &str); 8] = [
            (b"caf\xe9", "text/plain; charset=iso-8859-1", "café"),
            (b"\x80 5", "text/html;Charset=\"windows-1252\"", "€ 5"),
            (b"\x83\x65\x83\x58", "text/html; charset=Shift_JIS", "テス"),
            (&utf16, "application/json; charset=utf-16", "{\n  \"a\": \"é\"\n}"),
            ("é".as_bytes(), "text/plain", "é"),
            ("é".as_bytes(), "text/plain; charset=nonsense", "é"),
            (b"\xef\xbb\xbf{\"a\":1}", "", "{\n  \"a\": 1\n}"),
            (b"\xff", "", "\u{fffd}"),
        ];
        for (bytes, content_type, want) in cases {
            assert_eq!(
                display_text(bytes, content_type),
                (want.to_string(), false),
                "{content_type}"
            );
        }
    }
}
