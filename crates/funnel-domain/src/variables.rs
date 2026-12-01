//! `{{name}}` variables: tokenizing for display and resolving for sending.

use std::collections::HashMap;

/// Piece of text split on `{{variable}}` markers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Segment<'a> {
    Text(&'a str),
    /// The whole marker (`{{name}}`) and the trimmed variable name.
    Var {
        raw: &'a str,
        name: &'a str,
    },
}

pub fn segments(text: &str) -> Vec<Segment<'_>> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let Some(len) = rest[start..].find("}}") else {
            break;
        };
        if start > 0 {
            out.push(Segment::Text(&rest[..start]));
        }
        let raw = &rest[start..start + len + 2];
        out.push(Segment::Var {
            raw,
            name: raw[2..raw.len() - 2].trim(),
        });
        rest = &rest[start + len + 2..];
    }
    if !rest.is_empty() {
        out.push(Segment::Text(rest));
    }
    out
}

/// Variable values available for one send (active env + globals).
#[derive(Clone, Debug, Default)]
pub struct VariableScope {
    values: HashMap<String, String>,
    secrets: Vec<String>,
}

impl VariableScope {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, name: impl Into<String>, value: impl Into<String>, secret: bool) {
        let value = value.into();
        if secret && !value.is_empty() {
            // Longest first: hiding `abc` inside `abc-def` would leave `-def`.
            let at = self.secrets.partition_point(|s| s.len() >= value.len());
            self.secrets.insert(at, value.clone());
        }
        self.values.insert(name.into(), value);
    }

    /// Every name and value, empty ones included (what a script sees).
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.values.iter().map(|(k, v)| (k.as_str(), v.as_str()))
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.values.get(name).map(String::as_str).filter(|v| !v.is_empty())
    }

    /// Replace every known `{{name}}`. Unknown or empty variables are kept
    /// verbatim and returned so the caller can report them.
    pub fn interpolate(&self, text: &str) -> (String, Vec<String>) {
        let mut out = String::with_capacity(text.len());
        let mut missing = Vec::new();
        for seg in segments(text) {
            match seg {
                Segment::Text(t) => out.push_str(t),
                Segment::Var { raw, name } => match self.get(name) {
                    Some(v) => out.push_str(v),
                    None => {
                        out.push_str(raw);
                        if !missing.iter().any(|m| m == name) {
                            missing.push(name.to_string());
                        }
                    }
                },
            }
        }
        (out, missing)
    }

    /// The values of secret variables (to hide them anywhere they show up).
    pub fn secret_values(&self) -> &[String] {
        &self.secrets
    }

    /// Hide secret values in text that is shown on screen or stored in history.
    pub fn mask(&self, text: &str) -> String {
        let mut out = text.to_string();
        // A shorter one would be found in ordinary text.
        for secret in self.secrets.iter().filter(|s| s.chars().count() >= 3) {
            out = out.replace(secret.as_str(), &mask_value(secret));
        }
        out
    }
}

/// `••••••3f1a` style mask that keeps the last four characters.
pub fn mask_value(value: &str) -> String {
    let chars: Vec<char> = value.chars().collect();
    if chars.len() <= 6 {
        return "•".repeat(8);
    }
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("••••••{tail}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_that_starts_another_leaves_nothing_of_it() {
        let mut s = VariableScope::new();
        s.insert("a", "token", true);
        s.insert("b", "token-very-private-123456", true);
        assert!(!s.mask("x token-very-private-123456").contains("private"));
    }

    #[test]
    fn splits_and_resolves() {
        let segs = segments("{{api}}/v2/{{ id }}");
        assert_eq!(segs.len(), 3);
        assert_eq!(
            segs[2],
            Segment::Var {
                raw: "{{ id }}",
                name: "id"
            }
        );

        let mut scope = VariableScope::new();
        scope.insert("api", "https://x.dev", false);
        let (out, missing) = scope.interpolate("{{api}}/v2/{{ id }}");
        assert_eq!(out, "https://x.dev/v2/{{ id }}");
        assert_eq!(missing, ["id"]);
    }

    #[test]
    fn masks_secrets() {
        let mut scope = VariableScope::new();
        scope.insert("token", "eyJhbGciOiJ3f1a", true);
        assert_eq!(scope.mask("Bearer eyJhbGciOiJ3f1a"), "Bearer ••••••3f1a");
    }
}
