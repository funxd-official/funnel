//! Functional tests (screen 17): a suite is an ordered list of steps; each
//! step sends a saved request and checks its response with assertions.
//! Values can be captured from a response into `{{variables}}` that later
//! steps use (e.g. login → token). Evaluation here is pure.

use crate::ids::{CollectionId, RequestId};
use crate::response::{format_ms, RequestError, Response, ResponseStatus};
use crate::variables::VariableScope;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

macro_rules! uuid_id {
    ($name:ident) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(Uuid);

        impl $name {
            pub fn new() -> Self {
                Self(Uuid::now_v7())
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                self.0.fmt(f)
            }
        }
    };
}

uuid_id!(SuiteId);
uuid_id!(StepId);
uuid_id!(RunId);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TestSuite {
    pub id: SuiteId,
    pub name: String,
    #[serde(default)]
    pub steps: Vec<TestStep>,
    /// Times the whole list of steps runs.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub iterations: u32,
}

fn is_one(n: &u32) -> bool {
    *n == 1
}

fn one() -> u32 {
    1
}

impl TestSuite {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            id: SuiteId::new(),
            name: name.into(),
            steps: Vec::new(),
            iterations: 1,
        }
    }

    pub fn assertion_count(&self) -> usize {
        self.steps
            .iter()
            .map(|s| s.assertions.iter().filter(|a| a.enabled).count())
            .sum()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TestStep {
    pub id: StepId,
    pub collection: CollectionId,
    pub request: RequestId,
    /// `POST Create session`: for people reading the file. Funnel goes by
    /// `request` and fills this in when it saves.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub request_name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assertions: Vec<Assertion>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub captures: Vec<Capture>,
}

impl TestStep {
    /// A new step checks that the request succeeds, which is what people
    /// want first; they refine from there.
    pub fn new(collection: CollectionId, request: RequestId) -> Self {
        Self {
            id: StepId::new(),
            collection,
            request,
            request_name: String::new(),
            assertions: vec![Assertion::succeeds()],
            captures: Vec::new(),
        }
    }
}

/// What part of the response an assertion looks at.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "target", content = "key", rename_all = "snake_case")]
pub enum Target {
    /// `200` for HTTP, `OK` / `NOT_FOUND` for gRPC.
    Status,
    /// Total time in milliseconds.
    ResponseTime,
    /// A field of the JSON body, e.g. `data.items[0].id`.
    Body(String),
    /// A response header or gRPC trailer, by name.
    Header(String),
}

impl Target {
    pub fn label(&self) -> String {
        match self {
            Target::Status => "status".into(),
            Target::ResponseTime => "response time".into(),
            Target::Body(path) => format!("body.{path}"),
            Target::Header(name) => format!("header {name}"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Op {
    /// HTTP 2xx/3xx or gRPC OK. Status only.
    Succeeds,
    Equals,
    NotEquals,
    Contains,
    LessThan,
    GreaterThan,
    Exists,
}

impl Op {
    pub fn label(self) -> &'static str {
        match self {
            Op::Succeeds => "succeeds",
            Op::Equals => "equals",
            Op::NotEquals => "is not",
            Op::Contains => "contains",
            Op::LessThan => "is below",
            Op::GreaterThan => "is above",
            Op::Exists => "exists",
        }
    }

    /// Whether the op compares against an expected value.
    pub fn takes_value(self) -> bool {
        !matches!(self, Op::Succeeds | Op::Exists)
    }

    /// The ops that make sense for a target, in menu order.
    pub fn for_target(target: &Target) -> &'static [Op] {
        match target {
            Target::Status => &[Op::Succeeds, Op::Equals, Op::NotEquals],
            Target::ResponseTime => &[Op::LessThan, Op::GreaterThan],
            Target::Body(_) | Target::Header(_) => &[
                Op::Equals,
                Op::NotEquals,
                Op::Contains,
                Op::Exists,
                Op::LessThan,
                Op::GreaterThan,
            ],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Assertion {
    #[serde(flatten)]
    pub target: Target,
    pub op: Op,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub expected: String,
    #[serde(default = "yes", skip_serializing_if = "crate::request::is_true")]
    pub enabled: bool,
}

fn yes() -> bool {
    true
}

impl Assertion {
    pub fn succeeds() -> Self {
        Self {
            target: Target::Status,
            op: Op::Succeeds,
            expected: String::new(),
            enabled: true,
        }
    }

    /// `status succeeds`, `body.user.id equals "usr_1"`, `response time is below 500 ms`.
    pub fn describe(&self) -> String {
        let value = match (&self.target, self.op.takes_value()) {
            (_, false) => String::new(),
            (Target::ResponseTime, true) => format!(" {} ms", self.expected),
            (_, true) => format!(" {}", self.expected),
        };
        format!("{} {}{value}", self.target.label(), self.op.label())
    }

    /// Check one response. `actual` in the result is what was found.
    pub fn evaluate(&self, response: &Response) -> AssertionResult {
        let found = actual(&self.target, response);
        let passed = match (&found, self.op) {
            (_, Op::Succeeds) => response.status.is_success(),
            (None, Op::Exists) => false,
            (Some(_), Op::Exists) => true,
            // A body that isn't JSON says nothing about its fields.
            (None, Op::NotEquals) => !matches!(self.target, Target::Body(_)) || response.json().is_some(),
            (None, _) => false,
            // A list contains its items: as text, [10,20,30] would contain 2.
            (Some(Value::Array(items)), Op::Contains) => items.iter().any(|item| {
                let item = value_text(item);
                compare(&self.target, &response.status, &item, Op::Equals, self.expected.trim())
            }),
            (Some(a), op) => compare(&self.target, &response.status, &value_text(a), op, self.expected.trim()),
        };
        AssertionResult {
            description: self.describe(),
            passed,
            actual: match (&self.target, found.as_ref().map(value_text)) {
                (_, None) => "not present".into(),
                (Target::ResponseTime, Some(ms)) => format!("{ms} ms"),
                (Target::Status, Some(_)) => response.status.label(),
                (_, Some(v)) => found_text(v),
            },
        }
    }
}

impl Assertion {
    /// [`evaluate`](Self::evaluate) with the `{{variables}}` of the expected
    /// value filled in. The report keeps it as written: a value can be secret.
    fn evaluate_in(&self, response: &Response, scope: &VariableScope) -> AssertionResult {
        let (expected, missing) = scope.interpolate(&self.expected);
        let filled = Self {
            expected,
            ..self.clone()
        };
        let mut result = filled.evaluate(response);
        result.description = self.describe();
        if let (true, Some(name)) = (self.op.takes_value(), missing.first()) {
            result.passed = false;
            result.actual = format!("{{{{{name}}}}} has no value");
        }
        result
    }
}

/// What was found, as a report keeps it: a piece of a long value.
pub fn found_text(text: String) -> String {
    const MOST: usize = 1000;
    match text.char_indices().nth(MOST) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text,
    }
}

fn actual(target: &Target, response: &Response) -> Option<Value> {
    match target {
        Target::Status => Some(response.status.short().into()),
        Target::ResponseTime => Some(format!("{}", response.timing.total_ms.round() as i64).into()),
        Target::Body(path) => lookup(&response.json()?, path).cloned(),
        // A header sent twice is one header with both values (RFC 9110, 5.3).
        Target::Header(name) => [&response.headers, &response.trailers].into_iter().find_map(|list| {
            let values: Vec<&str> = list
                .iter()
                .filter(|(k, _)| k.eq_ignore_ascii_case(name.trim()))
                .map(|(_, v)| v.as_str())
                .collect();
            (!values.is_empty()).then(|| values.join(", ").into())
        }),
    }
}

fn compare(target: &Target, status: &ResponseStatus, actual: &str, op: Op, expected: &str) -> bool {
    let expected_unquoted = expected.trim_matches('"');
    let equal = || {
        actual == expected_unquoted
            || matches!((target, status), (Target::Status, ResponseStatus::Grpc { code, .. }) if expected_unquoted == code.to_string())
            || matches!((plain_number(actual), plain_number(expected_unquoted)), (Some(a), Some(b)) if a == b)
    };
    let numbers = || Some((actual.parse::<f64>().ok()?, expected_unquoted.parse::<f64>().ok()?));
    match op {
        Op::Equals => equal(),
        Op::NotEquals => !equal(),
        Op::Contains => actual.contains(expected_unquoted),
        Op::LessThan => numbers().is_some_and(|(a, b)| a < b),
        Op::GreaterThan => numbers().is_some_and(|(a, b)| a > b),
        Op::Succeeds | Op::Exists => true,
    }
}

/// A number `f64` holds exactly. Longer ones are ids, and `007` or `+62` are
/// text: those are only equal when written the same.
fn plain_number(s: &str) -> Option<f64> {
    let digits = s.strip_prefix('-').unwrap_or(s).as_bytes();
    let id_like = digits.first() == Some(&b'+')
        || digits.first() == Some(&b'0') && digits.get(1).is_some_and(u8::is_ascii_digit)
        || digits.iter().filter(|b| b.is_ascii_digit()).count() > 15;
    (!id_like).then(|| s.parse().ok()).flatten()
}

/// `data.items[0].id`, `$.user.name`, `items.0.id`. A key with a `.` or a
/// `[` in it is written as JSON in brackets: `data["a.b"]`. Nothing, `$` and
/// `.` are the whole body; a part with nothing in it (`...`, `data..token`,
/// `data.`) is a slip of the hand and finds nothing — read as the whole
/// body, `...` saved every answer whole into the variable.
pub fn lookup<'a>(json: &'a Value, path: &str) -> Option<&'a Value> {
    let path = path.trim();
    let path = path.strip_prefix('$').unwrap_or(path);
    let mut rest = path.strip_prefix('.').unwrap_or(path);
    let mut current = json;
    if rest.is_empty() {
        return Some(current);
    }
    loop {
        // One part: a key, then any `[0]` and `["a.b"]` behind it.
        let key = &rest[..rest.find(['.', '[']).unwrap_or(rest.len())];
        rest = &rest[key.len()..];
        if key.is_empty() && !rest.starts_with('[') {
            return None;
        }
        if !key.is_empty() {
            current = match current {
                Value::Object(map) => map.get(key)?,
                Value::Array(items) => items.get(key.parse::<usize>().ok()?)?,
                _ => return None,
            };
        }
        while let Some(inner) = rest.strip_prefix('[') {
            if inner.starts_with('"') {
                let mut read = serde_json::Deserializer::from_str(inner).into_iter::<String>();
                let key = read.next()?.ok()?;
                current = current.as_object()?.get(&key)?;
                rest = inner[read.byte_offset()..].strip_prefix(']')?;
            } else {
                let (index, after) = inner.split_once(']')?;
                current = current.as_array()?.get(index.trim().parse::<usize>().ok()?)?;
                rest = after;
            }
        }
        match rest.strip_prefix('.') {
            Some(next) => rest = next,
            None if rest.is_empty() => return Some(current),
            None => return None, // `items[1]x`
        }
    }
}

/// Strings without quotes, everything else as compact JSON.
pub(crate) fn value_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Save a value from the response into a variable for later steps.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Capture {
    pub variable: String,
    /// Body path, as in [`Target::Body`].
    pub path: String,
}

impl Capture {
    /// `None` for a `null` too: there is nothing there to save, and the
    /// word "null" in the next step's URL or token helps nobody.
    pub fn value(&self, response: &Response) -> Option<String> {
        let json = response.json()?;
        lookup(&json, &self.path).filter(|v| !v.is_null()).map(value_text)
    }
}

// ---------------------------------------------------------------- results

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AssertionResult {
    pub description: String,
    pub passed: bool,
    pub actual: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CaseOutcome {
    Passed,
    Failed,
    /// Not sent because an earlier step of the same iteration failed.
    Skipped,
}

/// One step in one iteration.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CaseResult {
    pub step: usize,
    pub iteration: u32,
    pub request_name: String,
    pub badge: String,
    pub outcome: CaseOutcome,
    /// `200`, `OK`, `UNAVAILABLE`, or empty when skipped.
    pub status: String,
    pub duration_ms: f64,
    pub assertions: Vec<AssertionResult>,
    /// Why the request never got a response, or why the step can't run.
    pub error: Option<String>,
    /// The response body, kept for failed cases so the report can show it.
    #[serde(default)]
    pub body: Option<String>,
}

impl CaseResult {
    pub fn from_response(
        step: usize,
        iteration: u32,
        request_name: &str,
        badge: &str,
        assertions: &[Assertion],
        scope: &VariableScope,
        result: &Result<Response, RequestError>,
    ) -> Self {
        let mut case = Self {
            step,
            iteration,
            request_name: request_name.to_string(),
            badge: badge.to_string(),
            outcome: CaseOutcome::Passed,
            status: String::new(),
            duration_ms: 0.0,
            assertions: Vec::new(),
            error: None,
            body: None,
        };
        match result {
            Ok(response) => {
                case.status = response.status.short();
                case.duration_ms = response.timing.total_ms;
                case.assertions = assertions
                    .iter()
                    .filter(|a| a.enabled)
                    .map(|a| a.evaluate_in(response, scope))
                    .collect();
                if case.assertions.iter().any(|a| !a.passed) {
                    case.outcome = CaseOutcome::Failed;
                    case.body = Some(response.body.chars().take(4000).collect());
                }
            }
            Err(e) => {
                case.outcome = CaseOutcome::Failed;
                case.status = match e {
                    RequestError::Unreachable { .. } => "UNAVAILABLE".into(),
                    RequestError::Timeout { .. } => "TIMEOUT".into(),
                    other => other.label().to_uppercase(),
                };
                case.error = Some(e.sentence());
            }
        }
        case
    }

    pub fn skipped(step: usize, iteration: u32, request_name: &str, badge: &str, why: &str) -> Self {
        Self {
            step,
            iteration,
            request_name: request_name.to_string(),
            badge: badge.to_string(),
            outcome: CaseOutcome::Skipped,
            status: String::new(),
            duration_ms: 0.0,
            assertions: Vec::new(),
            error: Some(why.to_string()),
            body: None,
        }
    }

    pub fn failed(step: usize, iteration: u32, request_name: &str, badge: &str, why: String) -> Self {
        Self {
            outcome: CaseOutcome::Failed,
            ..Self::skipped(step, iteration, request_name, badge, &why)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TestRun {
    pub id: RunId,
    pub suite: SuiteId,
    pub suite_name: String,
    /// `#12`: counts runs of this suite.
    pub number: u32,
    pub started_at: DateTime<Utc>,
    pub duration_ms: f64,
    pub environment: Option<String>,
    pub iterations: u32,
    pub cases: Vec<CaseResult>,
    /// Stopped by the user before the end.
    #[serde(default)]
    pub cancelled: bool,
}

/// Totals for the report header.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RunSummary {
    pub passed: usize,
    pub failed: usize,
    pub skipped: usize,
    pub assertions_passed: usize,
    pub assertions_total: usize,
    pub avg_ms: f64,
    pub p95_ms: f64,
}

impl RunSummary {
    pub fn finished(&self) -> usize {
        self.passed + self.failed
    }

    pub fn ok(&self) -> bool {
        self.failed == 0 && self.finished() > 0
    }
}

impl TestRun {
    pub fn summary(&self) -> RunSummary {
        let mut s = RunSummary::default();
        let mut times = Vec::new();
        for c in &self.cases {
            match c.outcome {
                CaseOutcome::Passed => s.passed += 1,
                CaseOutcome::Failed => s.failed += 1,
                CaseOutcome::Skipped => s.skipped += 1,
            }
            s.assertions_total += c.assertions.len();
            s.assertions_passed += c.assertions.iter().filter(|a| a.passed).count();
            if c.outcome != CaseOutcome::Skipped && c.error.is_none() {
                times.push(c.duration_ms);
            }
        }
        if !times.is_empty() {
            s.avg_ms = times.iter().sum::<f64>() / times.len() as f64;
            times.sort_by(|a, b| a.total_cmp(b));
            let idx = ((times.len() as f64 * 0.95).ceil() as usize).clamp(1, times.len()) - 1;
            s.p95_ms = times[idx];
        }
        s
    }

    /// "Run #12 · 2 failed" for the status bar and lists.
    pub fn headline(&self) -> String {
        let s = self.summary();
        let result = if s.failed > 0 {
            format!("{} failed", s.failed)
        } else if self.cancelled {
            "stopped".into()
        } else {
            "all passed".into()
        };
        format!("Run #{} · {result} · {}", self.number, format_ms(self.duration_ms))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::response::Timing;

    fn http(code: u16, body: &str) -> Response {
        Response {
            status: ResponseStatus::Http {
                code,
                reason: String::new(),
            },
            headers: vec![("Content-Type".into(), "application/json".into())],
            trailers: Vec::new(),
            body: body.into(),
            raw: Default::default(),
            size_bytes: body.len(),
            truncated: false,
            timing: Timing {
                total_ms: 120.4,
                phases: Vec::new(),
            },
        }
    }

    fn check(target: Target, op: Op, expected: &str, r: &Response) -> AssertionResult {
        Assertion {
            target,
            op,
            expected: expected.into(),
            enabled: true,
        }
        .evaluate(r)
    }

    #[test]
    fn a_report_keeps_a_piece_of_a_long_value_and_the_check_sees_all_of_it() {
        let long = "é".repeat(5000);
        let check = |expected: &str| {
            Assertion {
                target: Target::Body("id".into()),
                op: Op::Equals,
                expected: expected.into(),
                enabled: true,
            }
            .evaluate(&http(200, &format!("{{\"id\":\"{long}\"}}")))
        };
        assert!(check(&long).passed);
        let failed = check("x");
        assert!(!failed.passed && failed.actual.chars().count() == 1001);
    }

    #[test]
    fn an_expected_value_can_be_a_variable() {
        let mut scope = VariableScope::new();
        scope.insert("id", "7", true);
        let check = |op, expected: &str| {
            Assertion {
                target: Target::Body("id".into()),
                op,
                expected: expected.into(),
                enabled: true,
            }
            .evaluate_in(&http(200, r#"{"id":7}"#), &scope)
        };
        let ok = check(Op::Equals, "{{id}}");
        assert!(ok.passed);
        assert_eq!(ok.description, "body.id equals {{id}}", "not the secret's value");
        let missing = check(Op::NotEquals, "{{gone}}");
        assert!(!missing.passed);
        assert_eq!(missing.actual, "{{gone}} has no value");
    }

    #[test]
    fn a_cut_body_is_checked_whole_and_an_unreadable_one_never_passes() {
        let not_bad = Assertion {
            target: Target::Body("id".into()),
            op: Op::NotEquals,
            expected: "bad".into(),
            enabled: true,
        };
        let mut cut = http(200, r#"{"x":[1,"#);
        assert!(!not_bad.evaluate(&cut).passed);
        cut.truncated = true;
        cut.raw = br#"{"x":[1],"id":"bad"}"#.to_vec().into();
        assert!(!not_bad.evaluate(&cut).passed);
        cut.raw = br#"{"x":[1],"id":"good"}"#.to_vec().into();
        assert!(not_bad.evaluate(&cut).passed);
        assert!(not_bad.evaluate(&http(200, "{}")).passed, "no such field");
    }

    #[test]
    fn equals_tells_ids_apart_but_not_the_same_number_written_differently() {
        let passes = |body: &str, expected: &str| {
            Assertion {
                target: Target::Body("id".into()),
                op: Op::Equals,
                expected: expected.into(),
                enabled: true,
            }
            .evaluate(&http(200, body))
            .passed
        };
        assert!(passes(r#"{"id":1.0}"#, "1"));
        assert!(passes(r#"{"id":1234567890123456789}"#, "1234567890123456789"));
        assert!(!passes(r#"{"id":9007199254740992}"#, "9007199254740993"));
        assert!(!passes(r#"{"id":"1234567890123456788"}"#, "1234567890123456789"));
        assert!(!passes(r#"{"id":"007"}"#, "7"));
        assert!(!passes(r#"{"id":"+62812"}"#, "62812"));
    }

    #[test]
    fn evaluates_status_time_body_and_headers() {
        let r = http(
            201,
            r#"{"data":{"items":[{"id":7,"name":"Tee"}]},"ok":true,"code":"00"}"#,
        );
        assert!(check(Target::Status, Op::Succeeds, "", &r).passed);
        assert!(check(Target::Status, Op::Equals, "201", &r).passed);
        assert!(check(Target::ResponseTime, Op::LessThan, "500", &r).passed);
        assert!(!check(Target::ResponseTime, Op::LessThan, "100", &r).passed);
        assert!(check(Target::Body("data.items[0].id".into()), Op::Equals, "7", &r).passed);
        assert!(check(Target::Body("$.data.items[0].name".into()), Op::Equals, "\"Tee\"", &r).passed);
        assert!(check(Target::Body("code".into()), Op::Equals, "00", &r).passed);
        assert!(check(Target::Body("ok".into()), Op::Equals, "true", &r).passed);
        assert!(check(Target::Header("content-type".into()), Op::Contains, "json", &r).passed);

        let missing = check(Target::Body("data.nope".into()), Op::Exists, "", &r);
        assert!(!missing.passed);
        assert_eq!(missing.actual, "not present");
        assert_eq!(missing.description, "body.data.nope exists");
    }

    #[test]
    fn contains_is_an_item_of_a_list_and_a_header_is_all_its_values() {
        let mut r = http(
            200,
            r#"{"arr":[10,20,30],"tags":["admin"],"text":"[10,20,30]","big":123456789012345678901234567890}"#,
        );
        r.headers.push(("Set-Cookie".into(), "a=1".into()));
        r.headers.push(("set-cookie".into(), "session=s".into()));
        let body = |path: &str, op, expected| check(Target::Body(path.into()), op, expected, &r).passed;
        assert!(body("arr", Op::Contains, "20") && body("arr", Op::Contains, "20.0"));
        assert!(!body("arr", Op::Contains, "2") && !body("tags", Op::Contains, "adm"));
        assert!(body("tags", Op::Contains, "\"admin\"") && body("text", Op::Contains, "2"));
        assert!(body("big", Op::Equals, "123456789012345678901234567890"));
        assert!(!body("big", Op::Equals, "123456789012345678901234567891"));
        let cookie = check(Target::Header("Set-Cookie".into()), Op::Contains, "session=", &r);
        assert!(cookie.passed);
        assert_eq!(cookie.actual, "a=1, session=s");
    }

    #[test]
    fn grpc_status_matches_name_or_number() {
        let mut r = http(200, "{}");
        r.status = ResponseStatus::Grpc {
            code: 3,
            name: "INVALID_ARGUMENT".into(),
            message: String::new(),
        };
        assert!(check(Target::Status, Op::Equals, "INVALID_ARGUMENT", &r).passed);
        assert!(check(Target::Status, Op::Equals, "3", &r).passed);
        let failed = check(Target::Status, Op::Succeeds, "", &r);
        assert!(!failed.passed);
        assert_eq!(failed.actual, "INVALID_ARGUMENT");
    }

    #[test]
    fn captures_and_summary() {
        let r = http(200, r#"{"token":"abc"}"#);
        let cap = Capture {
            variable: "token".into(),
            path: "token".into(),
        };
        assert_eq!(cap.value(&r).as_deref(), Some("abc"));

        let ok = CaseResult::from_response(
            0,
            1,
            "Login",
            "POST",
            &[Assertion::succeeds()],
            &VariableScope::new(),
            &Ok(r.clone()),
        );
        let bad = CaseResult::from_response(
            1,
            1,
            "Me",
            "GET",
            &[Assertion::succeeds()],
            &VariableScope::new(),
            &Ok(http(500, "{}")),
        );
        let run = TestRun {
            id: RunId::new(),
            suite: SuiteId::new(),
            suite_name: "Smoke".into(),
            number: 3,
            started_at: Utc::now(),
            duration_ms: 400.0,
            environment: None,
            iterations: 1,
            cases: vec![ok, bad, CaseResult::skipped(2, 1, "Logout", "DEL", "after a failure")],
            cancelled: false,
        };
        let s = run.summary();
        assert_eq!((s.passed, s.failed, s.skipped), (1, 1, 1));
        assert_eq!((s.assertions_passed, s.assertions_total), (1, 2));
        assert_eq!(run.headline(), "Run #3 · 1 failed · 400 ms");
        assert!(run.cases[1].body.is_some(), "failed cases keep the body");
    }
}
