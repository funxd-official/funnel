//! Named sets of gRPC metadata, to fill a request's Metadata in one click.

use crate::request::KeyValue;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MetadataPreset {
    pub name: String,
    #[serde(default)]
    pub rows: Vec<KeyValue>,
}

impl MetadataPreset {
    /// Its rows that have a key.
    pub fn filled(&self) -> impl Iterator<Item = &KeyValue> {
        self.rows.iter().filter(|r| !r.key.trim().is_empty())
    }

    /// Put the preset in a request's metadata: a key it has takes the place of
    /// the same key there (gRPC doesn't tell `A` from `a`), the rest stays.
    pub fn apply(&self, rows: &mut Vec<KeyValue>) {
        let same = |a: &KeyValue, b: &KeyValue| a.key.trim().eq_ignore_ascii_case(b.key.trim());
        // Empty rows were only waiting for something to be typed.
        rows.retain(|r| !(r.key.trim().is_empty() && r.value.is_empty()) && !self.filled().any(|p| same(p, r)));
        rows.extend(self.filled().cloned());
    }

    /// Every row of the preset is in `rows`, and nothing else has its keys.
    pub fn is_applied(&self, rows: &[KeyValue]) -> bool {
        let mut after = rows.to_vec();
        self.apply(&mut after);
        let plain = |rows: &[KeyValue]| {
            let mut out: Vec<(String, String, bool)> = rows
                .iter()
                .filter(|r| !r.key.trim().is_empty())
                .map(|r| (r.key.trim().to_ascii_lowercase(), r.value.clone(), r.enabled))
                .collect();
            out.sort();
            out
        };
        self.filled().next().is_some() && plain(&after) == plain(rows)
    }
}

/// Why the list can't be saved, in words for the dialog.
pub fn presets_problem(presets: &[MetadataPreset]) -> Option<String> {
    for (i, p) in presets.iter().enumerate() {
        let name = p.name.trim();
        if name.is_empty() {
            return Some("Give the preset a name.".into());
        }
        if presets[..i].iter().any(|o| o.name.trim().eq_ignore_ascii_case(name)) {
            return Some(format!("Two presets are named \"{name}\"."));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(pairs: &[(&str, &str)]) -> Vec<KeyValue> {
        pairs.iter().map(|(k, v)| KeyValue::new(*k, *v)).collect()
    }

    fn preset(name: &str, pairs: &[(&str, &str)]) -> MetadataPreset {
        MetadataPreset {
            name: name.into(),
            rows: rows(pairs),
        }
    }

    #[test]
    fn applying_replaces_the_same_keys_and_keeps_the_rest() {
        let teller = preset("teller", &[("x-role", "teller"), ("x-branch", "0206"), ("", "")]);
        let mut now = rows(&[("X-Role", "admin"), ("trace", "1"), ("x-role", "other"), ("", "")]);
        assert!(!teller.is_applied(&now));
        teller.apply(&mut now);
        assert_eq!(now, rows(&[("trace", "1"), ("x-role", "teller"), ("x-branch", "0206")]));
        assert!(teller.is_applied(&now));
        let before = now.clone();
        teller.apply(&mut now);
        assert_eq!(now, before);
        now[1].value = "changed".into();
        assert!(!teller.is_applied(&now));
    }

    #[test]
    fn a_key_sent_more_than_once_stays_so() {
        let p = preset("tags", &[("tag", "a"), ("tag", "b")]);
        let mut now = rows(&[("tag", "z")]);
        p.apply(&mut now);
        assert_eq!(now, rows(&[("tag", "a"), ("tag", "b")]));
    }

    #[test]
    fn names_are_needed_and_differ() {
        assert_eq!(presets_problem(&[preset("a", &[]), preset("b", &[])]), None);
        assert!(presets_problem(&[preset(" ", &[])]).is_some());
        assert!(presets_problem(&[preset("QA", &[]), preset("qa ", &[])]).is_some());
        // Nothing to apply isn't "applied".
        assert!(!preset("a", &[]).is_applied(&[]));
    }
}
