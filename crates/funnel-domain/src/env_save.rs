//! Capture: after a successful response, copy values from it (a body
//! path or a header) into variables of the active environment, e.g. the
//! token a login returns. Only the rules are part of the request (and so of
//! Git); the values land in the environment, secrets in the keychain.

use crate::request::{is_default, is_true};
use crate::response::{Response, ResponseStatus};
use crate::testing::{lookup, value_text};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SaveFrom {
    /// A path in the JSON body: `data.access_token`, `items[0].id`.
    #[default]
    Body,
    /// A response header (or gRPC metadata), by name.
    Header,
}

impl SaveFrom {
    pub fn label(self) -> &'static str {
        match self {
            SaveFrom::Body => "Body",
            SaveFrom::Header => "Header",
        }
    }
}

/// `variable ← path`, applied after every successful response.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EnvSave {
    #[serde(default = "enabled_default", skip_serializing_if = "is_true")]
    pub enabled: bool,
    pub variable: String,
    #[serde(default, skip_serializing_if = "is_default")]
    pub from: SaveFrom,
    #[serde(default)]
    pub path: String,
}

fn enabled_default() -> bool {
    true
}

impl EnvSave {
    pub fn new(variable: impl Into<String>, path: impl Into<String>) -> Self {
        Self {
            enabled: true,
            variable: variable.into(),
            from: SaveFrom::Body,
            path: path.into(),
        }
    }

    /// A row that does nothing yet: no variable or no path.
    pub fn is_blank(&self) -> bool {
        self.variable.trim().is_empty() || self.path.trim().is_empty()
    }

    /// `body data.token`, `header X-Session`.
    pub fn source(&self) -> String {
        format!("{} {}", self.from.label().to_lowercase(), self.path.trim())
    }
}

/// What one rule did with a response.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SaveOutcome {
    Saved {
        variable: String,
        value: String,
    },
    /// The response has nothing at that path: the variable is left as it is.
    Missing {
        variable: String,
        source: String,
    },
}

/// Saves only follow a 2xx (or gRPC OK): a failed login keeps the old token.
pub fn applies_to(status: &ResponseStatus) -> bool {
    match status {
        ResponseStatus::Http { code, .. } => (200..300).contains(code),
        ResponseStatus::Grpc { code, .. } => *code == 0,
    }
}

/// The value a rule reads from a response. Strings come without quotes,
/// anything else as compact JSON.
pub fn value_of(from: SaveFrom, path: &str, response: &Response) -> Option<String> {
    match from {
        SaveFrom::Body => {
            let json = response.json()?;
            // A `null` is nothing to save: `"token": null` after a logout
            // would turn a good token into the word "null".
            lookup(&json, path).filter(|v| !v.is_null()).map(value_text)
        }
        SaveFrom::Header => {
            let name = path.trim();
            response
                .headers
                .iter()
                .chain(&response.trailers)
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, v)| v.clone())
        }
    }
}

/// Apply the enabled rules to a response. Nothing when it wasn't a success.
pub fn run(rules: &[EnvSave], response: &Response) -> Vec<SaveOutcome> {
    if !applies_to(&response.status) {
        return Vec::new();
    }
    rules
        .iter()
        .filter(|r| r.enabled && !r.is_blank())
        .map(|r| {
            let variable = r.variable.trim().to_string();
            match value_of(r.from, &r.path, response) {
                Some(value) => SaveOutcome::Saved { variable, value },
                None => SaveOutcome::Missing {
                    variable,
                    source: r.source(),
                },
            }
        })
        .collect()
}

/// A name that works as `{{name}}`: letters, digits, `_`, `-` and `.`.
pub fn valid_variable(name: &str) -> bool {
    let name = name.trim();
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

/// A variable name for a body path: its last key (`data.access_token` →
/// `access_token`, `items[0].id` → `id`).
pub fn suggested_name(path: &str) -> String {
    let last = path
        .trim_end_matches("\"]")
        .rsplit('.')
        .map(|p| p.split('[').next().unwrap_or(""))
        .find(|p| !p.is_empty() && p.parse::<usize>().is_err())
        .unwrap_or("value");
    let name: String = last
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '_' { c } else { '_' })
        .collect();
    if name.trim_matches('_').is_empty() {
        "value".into()
    } else {
        name
    }
}

/// The body path of the value that starts on `line` (0-based) of a JSON
/// text, e.g. `data.access_token` for the line `"access_token": "eyJ…",`.
/// `None` for a line without a value (`}`), the root, or text that isn't
/// JSON.
pub fn path_at_line(body: &str, line: usize) -> Option<String> {
    serde_json::from_str::<Value>(body).ok()?;
    enum Frame {
        Object { key: Option<String>, expect_key: bool },
        Array { index: usize },
    }
    fn path(stack: &[Frame]) -> String {
        let mut out = String::new();
        for frame in stack {
            match frame {
                // A key `lookup` would take apart (`a.b`, `list[0]`): as JSON, in brackets.
                Frame::Object { key: Some(k), .. } if k.is_empty() || k.contains(['.', '[', '$']) || k.trim() != k => {
                    out.push_str(&format!("[{}]", Value::String(k.clone())));
                }
                Frame::Object { key: Some(k), .. } => {
                    if !out.is_empty() {
                        out.push('.');
                    }
                    out.push_str(k);
                }
                Frame::Object { key: None, .. } => {}
                Frame::Array { index } => out.push_str(&format!("[{index}]")),
            }
        }
        out
    }
    let mut stack: Vec<Frame> = Vec::new();
    let mut current = 0usize;
    let mut chars = body.chars().peekable();
    // The first value that starts on the line wins.
    let mut found: Option<String> = None;
    let mut value_here = |stack: &[Frame], current: usize| {
        if current == line && found.is_none() {
            found = Some(path(stack));
        }
    };
    while let Some(ch) = chars.next() {
        match ch {
            '\n' => current += 1,
            c if c.is_whitespace() => {}
            '{' => {
                value_here(&stack, current);
                stack.push(Frame::Object {
                    key: None,
                    expect_key: true,
                });
            }
            '[' => {
                value_here(&stack, current);
                stack.push(Frame::Array { index: 0 });
            }
            '}' | ']' => {
                stack.pop();
            }
            ',' => match stack.last_mut() {
                Some(Frame::Object { expect_key, .. }) => *expect_key = true,
                Some(Frame::Array { index }) => *index += 1,
                None => {}
            },
            ':' => {
                if let Some(Frame::Object { expect_key, .. }) = stack.last_mut() {
                    *expect_key = false;
                }
            }
            '"' => {
                let mut text = String::new();
                while let Some(c) = chars.next() {
                    match c {
                        '\\' => {
                            if let Some(escaped) = chars.next() {
                                text.push(escaped);
                            }
                        }
                        '"' => break,
                        c => text.push(c),
                    }
                }
                match stack.last_mut() {
                    Some(Frame::Object { key, expect_key: true }) => *key = Some(text),
                    _ => value_here(&stack, current),
                }
            }
            _ => {
                // A number, true, false or null.
                value_here(&stack, current);
                while chars
                    .peek()
                    .is_some_and(|c| !c.is_whitespace() && !matches!(c, ',' | '}' | ']'))
                {
                    chars.next();
                }
            }
        }
        if current > line {
            break;
        }
    }
    found.filter(|p| !p.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::response::Timing;

    fn response(code: u16, body: &str) -> Response {
        Response {
            status: ResponseStatus::Http {
                code,
                reason: String::new(),
            },
            headers: vec![("X-Session".into(), "abc".into())],
            trailers: Vec::new(),
            body: body.into(),
            raw: Default::default(),
            size_bytes: body.len(),
            truncated: false,
            timing: Timing::default(),
        }
    }

    #[test]
    fn a_null_and_a_path_with_an_empty_part_save_nothing() {
        let r = response(
            200,
            r#"{"data": {"token": "t-1", "nil": null, "items": [{"id": 7}], "zero": 0, "no": false}}"#,
        );
        let body = |path: &str| value_of(SaveFrom::Body, path, &r);
        assert_eq!(body("data.token").as_deref(), Some("t-1"));
        assert_eq!(body("$.data.items[0].id").as_deref(), Some("7"));
        // What looks empty but isn't is saved as it is.
        assert_eq!(body("data.zero").as_deref(), Some("0"));
        assert_eq!(body("data.no").as_deref(), Some("false"));
        // `null`: nothing there, the variable keeps its value.
        assert_eq!(body("data.nil"), None);
        // Dots alone, two in a row, one at the end: a slip, not the whole body.
        for slip in ["..", "...", "data..token", "data.", "$..", "data.items[0]."] {
            assert_eq!(body(slip), None, "{slip:?}");
        }
        // `$` and `.` still are the whole body.
        assert!(body("$").is_some_and(|v| v.starts_with('{')));
        assert!(body(".").is_some_and(|v| v.starts_with('{')));
    }

    const LOGIN: &str = r#"{
  "data": {
    "access_token": "eyJ.one",
    "expires_in": 3600,
    "roles": [
      "admin",
      { "name": "dev" }
    ]
  },
  "ok": true
}"#;

    #[test]
    fn a_login_saves_its_token_and_reports_what_is_missing() {
        let rules = vec![
            EnvSave::new("token", "data.access_token"),
            EnvSave::new("ttl", "$.data.expires_in"),
            EnvSave {
                from: SaveFrom::Header,
                ..EnvSave::new("session", "x-session")
            },
            EnvSave::new("refresh", "data.refresh_token"),
            EnvSave {
                enabled: false,
                ..EnvSave::new("off", "ok")
            },
            EnvSave::new("", "ok"),
        ];
        let out = run(&rules, &response(200, LOGIN));
        assert_eq!(
            out,
            vec![
                SaveOutcome::Saved {
                    variable: "token".into(),
                    value: "eyJ.one".into()
                },
                SaveOutcome::Saved {
                    variable: "ttl".into(),
                    value: "3600".into()
                },
                SaveOutcome::Saved {
                    variable: "session".into(),
                    value: "abc".into()
                },
                SaveOutcome::Missing {
                    variable: "refresh".into(),
                    source: "body data.refresh_token".into()
                },
            ]
        );
    }

    #[test]
    fn a_failed_response_changes_nothing() {
        let rules = vec![EnvSave::new("token", "data.access_token")];
        assert!(run(&rules, &response(401, LOGIN)).is_empty());
        assert!(run(&rules, &response(302, LOGIN)).is_empty());
        let grpc = Response {
            status: ResponseStatus::Grpc {
                code: 16,
                name: "UNAUTHENTICATED".into(),
                message: String::new(),
            },
            ..response(200, LOGIN)
        };
        assert!(run(&rules, &grpc).is_empty());
    }

    #[test]
    fn each_line_knows_the_path_of_its_value() {
        let at = |line| path_at_line(LOGIN, line);
        assert_eq!(at(0), None); // the root
        assert_eq!(at(1).as_deref(), Some("data"));
        assert_eq!(at(2).as_deref(), Some("data.access_token"));
        assert_eq!(at(3).as_deref(), Some("data.expires_in"));
        assert_eq!(at(4).as_deref(), Some("data.roles"));
        assert_eq!(at(5).as_deref(), Some("data.roles[0]"));
        assert_eq!(at(6).as_deref(), Some("data.roles[1]"));
        assert_eq!(at(7), None); // ]
        assert_eq!(at(9).as_deref(), Some("ok"));
        assert_eq!(path_at_line("not json", 0), None);
        // Every path found reads back the value on its line.
        let json: Value = serde_json::from_str(LOGIN).unwrap();
        for line in 0..LOGIN.lines().count() {
            if let Some(p) = path_at_line(LOGIN, line) {
                assert!(lookup(&json, &p).is_some(), "{p}");
            }
        }
        // Keys a path would take apart are written as JSON, in brackets.
        let odd = "{\n  \"a.b\": 1,\n  \"list[0]\": {\n    \"in \\\"it\\\".\": [\n      2\n    ]\n  },\n  \"a\": {\n    \"b\": 3\n  }\n}";
        let json: Value = serde_json::from_str(odd).unwrap();
        let found = |line| path_at_line(odd, line).and_then(|p| lookup(&json, &p).map(|v| (p, v.to_string())));
        assert_eq!(found(1), Some((r#"["a.b"]"#.into(), "1".into())));
        assert_eq!(found(4), Some((r#"["list[0]"]["in \"it\"."][0]"#.into(), "2".into())));
        assert_eq!(found(8), Some(("a.b".into(), "3".into())));
        assert_eq!(suggested_name(r#"data["a.b"]"#), "b");
        for broken in [r#"["a.b"#, r#"["a.b"]x"#, r#"["nope"]"#, "a[0", "a[x]"] {
            assert_eq!(lookup(&json, broken), None, "{broken}");
        }
    }

    #[test]
    fn names_come_from_the_last_key() {
        assert_eq!(suggested_name("data.access_token"), "access_token");
        assert_eq!(suggested_name("items[0].id"), "id");
        assert_eq!(suggested_name("data.roles[1]"), "roles");
        assert_eq!(suggested_name("x-request-id"), "x_request_id");
        assert_eq!(suggested_name(""), "value");
        assert!(valid_variable("access_token"));
        assert!(!valid_variable("my token"));
        assert!(!valid_variable("{{t}}"));
    }
}
