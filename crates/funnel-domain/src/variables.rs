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

/// Variables Funnel makes up by itself, with Postman's names: a new value
/// each time one is used, so two in one body differ.
pub const DYNAMIC: [(&str, &str); 5] = [
    ("$guid", "UUID v4"),
    ("$randomUUID", "UUID v4"),
    ("$timestamp", "Unix seconds"),
    ("$isoTimestamp", "ISO 8601"),
    ("$randomInt", "0 to 1000"),
];

pub fn is_dynamic(name: &str) -> bool {
    DYNAMIC.iter().any(|(n, _)| *n == name)
}

/// A new random UUID (v4).
pub fn new_uuid() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn dynamic_value(name: &str) -> Option<String> {
    Some(match name {
        "$guid" | "$randomUUID" => new_uuid(),
        "$timestamp" => chrono::Utc::now().timestamp().to_string(),
        "$isoTimestamp" => chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        "$randomInt" => (uuid::Uuid::new_v4().as_u128() % 1001).to_string(),
        _ => return None,
    })
}

/// Variable values available for one send (active env + globals).
#[derive(Clone, Debug, Default)]
pub struct VariableScope {
    /// Leave `{{$guid}}` and the like as written, see [`VariableScope::preview`].
    keep_dynamic: bool,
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
            self.secrets.push(value.clone());
        }
        self.values.insert(name.into(), value);
    }

    /// For showing a request rather than sending it: dynamic variables stay
    /// as `{{$guid}}` instead of changing on every frame.
    pub fn preview(mut self) -> Self {
        self.keep_dynamic = true;
        self
    }

    /// Every variable with a value.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.values
            .iter()
            .filter(|(_, v)| !v.is_empty())
            .map(|(k, v)| (k.as_str(), v.as_str()))
    }

    /// A value a script (or an earlier step) set; it stays secret when the
    /// variable was, or when its name says so.
    pub fn set(&mut self, name: &str, value: &str) {
        let was_secret = self.get(name).is_some_and(|v| self.secrets.iter().any(|s| s == v));
        self.insert(name, value, was_secret || crate::environment::looks_secret(name));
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
                    None if is_dynamic(name) => match dynamic_value(name).filter(|_| !self.keep_dynamic) {
                        Some(v) => out.push_str(&v),
                        None => out.push_str(raw),
                    },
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
        for secret in &self.secrets {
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
    fn dynamic_variables_are_new_each_time() {
        let scope = VariableScope::new();
        let (out, missing) = scope.interpolate("{{$guid}} {{ $randomUUID }}");
        assert!(missing.is_empty());
        let ids: Vec<&str> = out.split(' ').collect();
        assert_ne!(ids[0], ids[1]);
        for id in ids {
            assert_eq!(uuid::Uuid::parse_str(id).unwrap().get_version_num(), 4);
        }
        let int: u32 = scope.interpolate("{{$randomInt}}").0.parse().unwrap();
        assert!(int <= 1000);
        for (name, _) in DYNAMIC {
            assert!(dynamic_value(name).is_some(), "{name}");
        }
        assert_eq!(scope.interpolate("{{$nope}}").1, ["$nope"]);
    }

    #[test]
    fn a_preview_leaves_dynamic_variables_as_written() {
        let mut scope = VariableScope::new();
        scope.insert("a", "1", false);
        let (out, missing) = scope.preview().interpolate("{{a}} {{$guid}}");
        assert_eq!(out, "1 {{$guid}}");
        assert!(missing.is_empty());
    }

    #[test]
    fn a_secret_set_again_stays_secret() {
        let mut scope = VariableScope::new();
        scope.insert("session", "old-secret-value", true);
        scope.set("session", "new-secret-value");
        scope.set("access_token", "tok-123456789");
        scope.set("page", "2");
        assert!(!scope.mask("new-secret-value tok-123456789").contains("secret-value"));
        assert!(!scope.mask("tok-123456789").contains("tok-1"));
        assert_eq!(scope.mask("page 2"), "page 2");
    }

    #[test]
    fn masks_secrets() {
        let mut scope = VariableScope::new();
        scope.insert("token", "eyJhbGciOiJ3f1a", true);
        assert_eq!(scope.mask("Bearer eyJhbGciOiJ3f1a"), "Bearer ••••••3f1a");
    }
}
