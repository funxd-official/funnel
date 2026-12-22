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
                Segment::Var { raw, name } => match self.get(name).map(str::to_string).or_else(|| dynamic(name)) {
                    Some(v) => out.push_str(&v),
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

/// `{{$randomInt 2 99}}`: the two ends of the range, smallest first.
fn random_int_range(name: &str) -> Option<(i64, i64)> {
    let mut words = name.split_whitespace();
    if words.next()? != "$randomInt" {
        return None;
    }
    let a: i64 = words.next()?.parse().ok()?;
    let b: i64 = words.next()?.parse().ok()?;
    words.next().is_none().then_some((a.min(b), a.max(b)))
}

/// A value Funnel makes up every time it is filled in: `{{$randomInt 2 99}}`
/// is a whole number from 2 to 99, both included. `None` for any other name.
pub fn dynamic(name: &str) -> Option<String> {
    let (lo, hi) = random_int_range(name)?;
    let span = (hi as i128 - lo as i128 + 1) as u128;
    Some((lo as i128 + (random_u64() as u128 % span) as i128).to_string())
}

/// Whether `{{name}}` is made up by Funnel rather than read from an environment.
pub fn is_dynamic(name: &str) -> bool {
    random_int_range(name).is_some()
}

/// Text for ghz, which makes the same values with its own template:
/// `{{$randomInt 2 99}}` → `{{randomInt 2 100}}` (ghz leaves the max out).
pub fn for_ghz(text: &str) -> String {
    segments(text)
        .into_iter()
        .map(|seg| match seg {
            Segment::Var { name, raw } => match random_int_range(name) {
                Some((lo, hi)) => format!("{{{{randomInt {lo} {}}}}}", hi as i128 + 1),
                None => raw.to_string(),
            },
            Segment::Text(t) => t.to_string(),
        })
        .collect()
}

/// Test data, not secrets: std's randomly keyed hasher is enough, and every
/// new one hashes differently.
fn random_u64() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    std::collections::hash_map::RandomState::new().build_hasher().finish()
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
    fn random_int_stays_in_its_range_and_changes() {
        let scope = VariableScope::new();
        let mut seen = std::collections::HashSet::new();
        for _ in 0..500 {
            let (out, missing) = scope.interpolate("{\"batch\":{{$randomInt 2 99}}}");
            assert!(missing.is_empty());
            let n: i64 = out[9..out.len() - 1].parse().unwrap();
            assert!((2..=99).contains(&n), "{n}");
            seen.insert(n);
        }
        assert!(seen.contains(&2) && seen.contains(&99), "both ends come up");
        assert!(seen.len() > 50);
        // Either order, one number, the extremes.
        assert_eq!(scope.interpolate("{{ $randomInt 5 5 }}").0, "5");
        assert_eq!(scope.interpolate("{{$randomInt 7 7}}").0, "7");
        let big = scope
            .interpolate("{{$randomInt -9223372036854775808 9223372036854775807}}")
            .0;
        assert!(big.parse::<i64>().is_ok(), "{big}");
        let n: i64 = scope.interpolate("{{$randomInt 9 3}}").0.parse().unwrap();
        assert!((3..=9).contains(&n));
        // Wrong forms are reported like a missing variable.
        for bad in [
            "$randomInt",
            "$randomInt 1",
            "$randomInt a 2",
            "$randomInt 1 2 3",
            "$randomint 1 2",
        ] {
            let (_, missing) = scope.interpolate(&format!("{{{{{bad}}}}}"));
            assert_eq!(missing, [bad]);
        }
    }

    #[test]
    fn random_int_is_written_for_ghz() {
        assert_eq!(
            for_ghz(r#"{"a":"{{$randomInt 2 99}}","b":"{{token}}"}"#),
            r#"{"a":"{{randomInt 2 100}}","b":"{{token}}"}"#
        );
    }

    #[test]
    fn masks_secrets() {
        let mut scope = VariableScope::new();
        scope.insert("token", "eyJhbGciOiJ3f1a", true);
        assert_eq!(scope.mask("Bearer eyJhbGciOiJ3f1a"), "Bearer ••••••3f1a");
    }
}
