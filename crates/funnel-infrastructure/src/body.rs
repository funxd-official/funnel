use funnel_domain::Settings;

/// Response bytes → display text: pretty JSON when possible, cut at the
/// display limit. Returns `(text, truncated)`.
pub fn display_text(bytes: &[u8]) -> (String, bool) {
    let limit = Settings::DISPLAY_LIMIT_BYTES;
    if bytes.len() <= limit {
        if let Ok(v) = serde_json::from_slice::<serde_json::Value>(bytes) {
            if let Ok(pretty) = serde_json::to_string_pretty(&v) {
                return (pretty, false);
            }
        }
        return (String::from_utf8_lossy(bytes).into_owned(), false);
    }
    (String::from_utf8_lossy(&bytes[..limit]).into_owned(), true)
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
