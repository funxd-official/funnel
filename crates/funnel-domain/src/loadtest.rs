//! Load tests (screens 19–20): one saved request sent many times, ghz/oha
//! style. The config, the statistics and the report are pure; the engine
//! that sends lives in the application layer.

use crate::ids::{CollectionId, RequestId};
use crate::request::{Request, RequestKind};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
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

uuid_id!(LoadTestId);
uuid_id!(LoadRunId);

/// When a run ends: after N calls, or after N seconds. Written as
/// `stop: { requests: 1000 }` (plain YAML); the older `stop: !requests 1000`
/// is still read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopWhen {
    Requests(u64),
    Seconds(u64),
}

impl Serialize for StopWhen {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = s.serialize_map(Some(1))?;
        match self {
            StopWhen::Requests(n) => map.serialize_entry("requests", n)?,
            StopWhen::Seconds(n) => map.serialize_entry("seconds", n)?,
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for StopWhen {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Visit;
        impl<'de> serde::de::Visitor<'de> for Visit {
            type Value = StopWhen;

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("{ requests: N } or { seconds: N }")
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<StopWhen, A::Error> {
                let Some((key, n)) = map.next_entry::<String, u64>()? else {
                    return Err(serde::de::Error::custom("say requests: N or seconds: N"));
                };
                StopWhen::from_key(&key, n)
                    .ok_or_else(|| serde::de::Error::unknown_field(&key, &["requests", "seconds"]))
            }

            // `!requests 1000` (YAML tag) and `{"requests": 1000}` (JSON) from before.
            fn visit_enum<A: serde::de::EnumAccess<'de>>(self, data: A) -> Result<StopWhen, A::Error> {
                use serde::de::VariantAccess;
                let (key, variant): (String, _) = data.variant()?;
                let n: u64 = variant.newtype_variant()?;
                StopWhen::from_key(&key, n)
                    .ok_or_else(|| serde::de::Error::unknown_variant(&key, &["requests", "seconds"]))
            }
        }
        d.deserialize_any(Visit)
    }
}

impl StopWhen {
    fn from_key(key: &str, n: u64) -> Option<StopWhen> {
        match key {
            "requests" => Some(StopWhen::Requests(n)),
            "seconds" => Some(StopWhen::Seconds(n)),
            _ => None,
        }
    }
}

/// Pass limits; empty means "no limit".
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Limits {
    /// Average latency.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avg_ms: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p95_ms: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p99_ms: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_pct: Option<f64>,
}

impl Limits {
    /// The limits in one line, as the run checks them:
    /// `avg < 3000 ms · p99 < 2000 ms · errors ≤ 3.96%` (empty: none set).
    pub fn pass_if(&self) -> String {
        let latency = [("avg", self.avg_ms), ("p95", self.p95_ms), ("p99", self.p99_ms)];
        let mut parts: Vec<String> = latency
            .into_iter()
            .filter_map(|(name, max)| max.map(|m| format!("{name} < {m} ms")))
            .collect();
        parts.extend(self.error_pct.map(|e| format!("errors ≤ {}", limit_label(e))));
        parts.join(" · ")
    }
}

/// The error limit is "at most": 0% means no call may fail, and passes
/// when none did (a strict "below 0%" could never pass).
pub fn errors_within(error_pct: f64, max: f64) -> bool {
    error_pct <= max
}

/// An error limit as it was typed: `3.96%`, `0.5%`, `1%`. Results are
/// rounded for reading (`pct_label`); a limit never is, or 3.96 would read 4%.
pub fn limit_label(max: f64) -> String {
    let fixed = format!("{max:.4}");
    let trimmed = fixed.trim_end_matches('0').trim_end_matches('.');
    format!("{trimmed}%")
}

/// A latency limit is "under": 2000 ms passes at 1999.9 ms, not at 2000.
pub fn latency_within(actual_ms: f64, max_ms: u32) -> bool {
    actual_ms < max_ms as f64
}

/// The error rate and its limit as shown side by side. The limit reads as
/// typed; the rate gets at least the limit's decimals, and more when they
/// would still look alike: "4.00% > 3.96%", "1.04% > 1.00%", never "1% > 1%".
pub fn error_labels(error_pct: f64, max: f64) -> (String, String) {
    let limit = limit_label(max);
    let decimals = |s: &str| s.trim_end_matches('%').split_once('.').map_or(0, |(_, d)| d.len());
    let at_least = decimals(&limit);
    let short = pct_label(error_pct);
    if decimals(&short) >= at_least && (short != limit || error_pct == max) {
        return (short, limit);
    }
    for d in at_least..=4 {
        let (e, m) = (format!("{error_pct:.d$}%"), format!("{max:.d$}%"));
        if e != m || error_pct == max {
            return (e, if d == at_least { limit } else { m });
        }
    }
    (short, limit)
}

/// A saved load test (YAML in the workspace, next to the functional tests).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LoadTest {
    pub id: LoadTestId,
    pub name: String,
    pub collection: CollectionId,
    pub request: RequestId,
    /// `RPC SayHello`: for people reading the file; Funnel goes by `request`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub request_name: String,
    pub stop: StopWhen,
    /// Calls in flight at once (virtual users), after the ramp-up.
    pub concurrency: u32,
    /// Calls per second at most; `None` = as fast as the server answers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate: Option<u32>,
    /// Start with this many workers and add the rest over `ramp_secs`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ramp_from: Option<u32>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub ramp_secs: u32,
    /// gRPC: connections shared by the workers; 0 is one per worker
    /// (see [`LoadTest::connection_count`]). REST uses keep-alive.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub connections: u32,
    /// 0 is no timeout: a call waits for as long as the server takes.
    pub timeout_secs: u32,
    /// CSV whose columns become `{{variables}}`, one row per call (round-robin).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_file: Option<String>,
    #[serde(default, skip_serializing_if = "crate::request::is_default")]
    pub limits: Limits,
}

fn one() -> u32 {
    1
}

fn is_one(n: &u32) -> bool {
    *n == 1
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

impl LoadTest {
    /// gRPC connections the run opens: the number set, or one per worker.
    pub fn connection_count(&self) -> u32 {
        if self.connections == 0 {
            self.concurrency.max(1)
        } else {
            self.connections
        }
    }

    pub fn new(name: impl Into<String>, collection: CollectionId, request: RequestId) -> Self {
        Self {
            id: LoadTestId::new(),
            name: name.into(),
            collection,
            request,
            request_name: String::new(),
            stop: StopWhen::Requests(1000),
            concurrency: 10,
            rate: None,
            ramp_from: None,
            ramp_secs: 0,
            connections: 1,
            timeout_secs: 20,
            data_file: None,
            limits: Limits {
                p95_ms: Some(500),
                error_pct: Some(1.0),
                ..Default::default()
            },
        }
    }

    /// "About 10,000 calls in ~20 s": calls, and seconds when it can be known.
    pub fn estimate(&self) -> (Option<u64>, Option<u64>) {
        match self.stop {
            StopWhen::Requests(n) => (Some(n), self.rate.filter(|r| *r > 0).map(|r| n.div_ceil(r as u64))),
            // A rate and a time from a pasted command can be any size.
            StopWhen::Seconds(s) => (self.rate.map(|r| (r as u64).saturating_mul(s)), Some(s)),
        }
    }

    /// Workers running `secs` into the run (ramp-up grows them linearly).
    pub fn workers_at(&self, secs: f64) -> u32 {
        let end = self.concurrency.max(1);
        match self.ramp_from {
            Some(start) if self.ramp_secs > 0 && start < end => {
                let t = (secs / self.ramp_secs as f64).clamp(0.0, 1.0);
                (start as f64 + (end - start) as f64 * t).floor() as u32
            }
            _ => end,
        }
        .max(1)
    }
}

// ---------------------------------------------------------------- commands

/// The equivalent `ghz` (gRPC) or `oha` (REST) command, so the same load
/// can run in CI. `target` is the request with variables already resolved.
pub fn command_for(test: &LoadTest, request: &Request, target: &str, headers: &[(String, String)]) -> String {
    let mut lines = Vec::new();
    match &request.kind {
        RequestKind::Grpc(g) => {
            lines.push(if g.tls {
                "ghz".to_string()
            } else {
                "ghz --insecure".to_string()
            });
            lines.push(format!("--call {}", shell_arg(&format!("{}.{}", g.service, g.method))));
            let mut load = Vec::new();
            match test.stop {
                StopWhen::Requests(n) => load.push(format!("-n {n}")),
                StopWhen::Seconds(s) => load.push(format!("-z {s}s")),
            }
            load.push(format!("-c {}", test.concurrency));
            if let Some(r) = test.rate {
                load.push(format!("--rps {r}"));
            }
            lines.push(load.join(" "));
            // ghz reads `-t 0` as no timeout.
            lines.push(format!(
                "--connections {} -t {}s",
                test.connection_count(),
                test.timeout_secs
            ));
            if let Some(start) = test.ramp_from.filter(|_| test.ramp_secs > 0) {
                lines.push("--concurrency-schedule line".into());
                lines.push(format!(
                    "--concurrency-start {start} --concurrency-end {} --concurrency-step-duration {}s",
                    test.concurrency, test.ramp_secs
                ));
            }
            if let Some(f) = &test.data_file {
                lines.push(format!("--data-file {}", shell_arg(f)));
            } else if !g.message.trim().is_empty() {
                let data = crate::variables::for_ghz(&compact_json(&g.message));
                lines.push(format!("-d {}", shell_quote(&data)));
            }
            if !headers.is_empty() {
                let meta: BTreeMap<_, _> = headers.iter().cloned().collect();
                lines.push(format!(
                    "-m {}",
                    shell_quote(&serde_json::to_string(&meta).unwrap_or_default())
                ));
            }
            lines.push(shell_arg(target));
        }
        _ => {
            lines.push("oha".into());
            let mut load = Vec::new();
            match test.stop {
                StopWhen::Requests(n) => load.push(format!("-n {n}")),
                StopWhen::Seconds(s) => load.push(format!("-z {s}s")),
            }
            load.push(format!("-c {}", test.concurrency));
            if let Some(r) = test.rate {
                load.push(format!("-q {r}"));
            }
            // oha has no timeout unless told one.
            if test.timeout_secs > 0 {
                load.push(format!("-t {}s", test.timeout_secs));
            }
            lines.push(load.join(" "));
            if let RequestKind::Http(h) = &request.kind {
                if h.method.as_str() != "GET" {
                    lines.push(format!("-m {}", h.method.as_str()));
                }
            }
            for (k, v) in headers {
                lines.push(format!("-H {}", shell_quote(&format!("{k}: {v}"))));
            }
            if let RequestKind::Http(h) = &request.kind {
                use crate::request::BodyKind;
                let body = match h.body.kind {
                    BodyKind::Json => compact_json(&h.body.json),
                    BodyKind::Raw => h.body.raw.clone(),
                    BodyKind::Form => form_body(&h.body.form),
                    // oha has no way to send files.
                    BodyKind::Multipart | BodyKind::None => String::new(),
                };
                if !body.trim().is_empty() {
                    lines.push(format!("-d {}", shell_quote(&body)));
                }
            }
            lines.push(shell_quote(target));
        }
    }
    lines.join(" \\\n")
}

/// `s` as one word for a shell: nothing in it is run.
pub fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Like [`shell_quote`], left plain when it's only a name, a path or an address.
pub fn shell_arg(s: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "_-./:@%+,".contains(c);
    if !s.is_empty() && s.chars().all(plain) {
        s.to_string()
    } else {
        shell_quote(s)
    }
}

/// `a=1&b=%20`, with a hidden value readable as such.
fn form_body(rows: &[crate::request::KeyValue]) -> String {
    let encode = |s: &str| match s {
        crate::masking::MASK => s.to_string(),
        _ => crate::url::encode(s),
    };
    rows.iter()
        .filter(|f| f.enabled && !f.key.is_empty())
        .map(|f| format!("{}={}", encode(&f.key), encode(&f.value)))
        .collect::<Vec<_>>()
        .join("&")
}

fn compact_json(text: &str) -> String {
    serde_json::from_str::<serde_json::Value>(text)
        .map(|v| v.to_string())
        .unwrap_or_else(|_| text.replace('\n', " "))
}

/// Read the load settings from a pasted `ghz`, `oha` or `hey` command.
/// Returns how many settings it found, and the ones it knows but can't
/// read (`-z 2weeks`), left as they were; unknown flags are ignored.
pub fn apply_command(test: &mut LoadTest, command: &str) -> (usize, Vec<String>) {
    // Comment lines (the note on a gRPC-Web test's command) are a shell's to skip too.
    let command: Vec<&str> = command.lines().filter(|l| !l.trim_start().starts_with('#')).collect();
    let words = split_words(&command.join("\n"));
    let mut found = 0;
    let mut unread = Vec::new();
    let mut rate = None;
    let mut timed = false;
    let secs = duration_secs;
    let mut i = 0;
    while i < words.len() {
        let (flag, inline) = match words[i].split_once('=') {
            Some((f, v)) if f.starts_with('-') => (f.to_string(), Some(v.to_string())),
            _ => (words[i].clone(), None),
        };
        let value = inline.or_else(|| words.get(i + 1).cloned());
        let took = |v: &Option<String>| v.is_some();
        let (mut used, mut known) = (false, true);
        match flag.as_str() {
            "-n" | "--total" => {
                if let Some(n) = value.as_deref().and_then(|v| v.parse().ok()) {
                    test.stop = StopWhen::Requests(n);
                    used = true;
                }
            }
            "-z" | "--duration" => {
                if let Some(s) = value.as_deref().and_then(secs) {
                    test.stop = StopWhen::Seconds(s);
                    used = true;
                }
            }
            "-c" | "--concurrency" => {
                if let Some(n) = value.as_deref().and_then(|v| v.parse().ok()) {
                    test.concurrency = n;
                    used = true;
                }
            }
            "-q" | "--rps" | "--qps" => {
                if let Some(n) = value.as_deref().and_then(|v| v.parse::<f64>().ok()) {
                    rate = Some(n);
                    used = true;
                }
            }
            "-t" | "--timeout" => {
                if let Some(s) = value.as_deref().and_then(secs) {
                    // Longer than the form can hold is the longest it can
                    // hold: cut to 32 bits, 4294967296 s read as 0, no timeout.
                    test.timeout_secs = u32::try_from(s).unwrap_or(u32::MAX);
                    timed = true;
                    used = true;
                }
            }
            "--connections" => {
                if let Some(n) = value.as_deref().and_then(|v| v.parse().ok()) {
                    test.connections = n;
                    used = true;
                }
            }
            "--concurrency-start" => {
                if let Some(n) = value.as_deref().and_then(|v| v.parse().ok()) {
                    test.ramp_from = Some(n);
                    used = true;
                }
            }
            "--concurrency-end" => {
                if let Some(n) = value.as_deref().and_then(|v| v.parse().ok()) {
                    test.concurrency = n;
                    used = true;
                }
            }
            "--concurrency-step-duration" => {
                if let Some(s) = value.as_deref().and_then(secs) {
                    test.ramp_secs = u32::try_from(s).unwrap_or(u32::MAX);
                    used = true;
                }
            }
            "--data-file" => {
                if let Some(f) = value.clone() {
                    test.data_file = Some(f);
                    used = true;
                }
            }
            _ => known = false,
        }
        if used {
            found += 1;
            if !words[i].contains('=') && took(&value) {
                i += 1;
            }
        } else if known {
            unread.push(match (&value, words[i].contains('=')) {
                (Some(v), false) => format!("{flag} {v}"),
                _ => words[i].clone(),
            });
        }
        i += 1;
    }
    if let Some(n) = rate {
        // hey's -q is for each worker; the rate here is for all of them.
        let all = match words.first() {
            Some(w) if w == "hey" => n * test.concurrency.max(1) as f64,
            _ => n,
        };
        test.rate = (all > 0.0).then_some(all.round().max(1.0) as u32);
    }
    // oha waits for ever unless told a timeout; ghz and hey have their own.
    if found > 0 && !timed && words.first().is_some_and(|w| w == "oha") {
        test.timeout_secs = 0;
    }
    (found, unread)
}

/// A time as ghz and hey write it (Go's durations): `90s`, `2m`, `1h`,
/// `1m30s`, `1.5m`, `500ms` (part of a second counts as a whole one), as
/// oha also takes it (`2min`, `30sec`), and `90` for seconds. `None` for
/// anything else (`2weeks`), and for a time
/// longer than a number of seconds can say: `-z 1h` used to be left out
/// without a word, the test then ran its 1000 calls.
fn duration_secs(text: &str) -> Option<u64> {
    let mut rest = text.trim();
    if let Ok(secs) = rest.parse() {
        return Some(secs);
    }
    let mut ms = 0.0;
    let mut parts = 0;
    while !rest.is_empty() {
        let digits = rest
            .find(|c: char| !c.is_ascii_digit() && c != '.')
            .filter(|i| *i > 0)?;
        let n: f64 = rest[..digits].parse().ok()?;
        rest = &rest[digits..];
        let len = rest.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(rest.len());
        let unit = match &rest[..len] {
            "ms" | "msec" => 1.0,
            "s" | "sec" | "secs" => 1000.0,
            "m" | "min" | "mins" => 60_000.0,
            "h" | "hr" | "hrs" => 3_600_000.0,
            _ => return None,
        };
        ms += n * unit;
        rest = &rest[len..];
        parts += 1;
    }
    // Past what u64 holds, the cast stops at u128's end and the try fails.
    (parts > 0)
        .then(|| u64::try_from((ms / 1000.0).ceil() as u128).ok())
        .flatten()
}

/// Shell-like split: quotes group words, `\` + newline joins lines.
fn split_words(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match (quote, ch) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => cur.push(c),
            (None, '\'' | '"') => quote = Some(ch),
            (None, '\\') if chars.peek().is_some_and(|c| *c == '\n' || *c == '\r') => {}
            // `'it'\''s'`, `my\ file.csv`: an escaped quote or space is itself.
            // Any other `\` stays, so a Windows path (`C:\Users\me\rows.csv`)
            // keeps its backslashes.
            (None, '\\')
                if chars
                    .peek()
                    .is_some_and(|c| matches!(c, '\'' | '"' | '\\' | ' ' | '\t')) =>
            {
                cur.extend(chars.next())
            }
            (None, c) if c.is_whitespace() => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            (None, c) => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

// ---------------------------------------------------------------- data file

/// Rows of a CSV data file, keyed by the header row. Each column becomes a
/// `{{variable}}` for one call. Quoted fields may hold commas and `""`.
pub fn parse_csv(text: &str) -> Result<Vec<BTreeMap<String, String>>, String> {
    let text = crate::without_bom(text);
    // Excel writes `;` where the decimal sign is a comma.
    let first = text.lines().next().unwrap_or_default();
    let comma = if first.contains(';') && !first.contains(',') {
        ';'
    } else {
        ','
    };
    let mut records = Vec::new();
    let (mut field, mut record, mut quoted) = (String::new(), Vec::new(), false);
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match (quoted, ch) {
            (true, '"') if chars.peek() == Some(&'"') => {
                chars.next();
                field.push('"');
            }
            (true, '"') => quoted = false,
            (true, c) => field.push(c),
            (false, '"') if field.is_empty() => quoted = true,
            (false, c) if c == comma => record.push(std::mem::take(&mut field)),
            (false, '\r') => {}
            (false, '\n') => {
                record.push(std::mem::take(&mut field));
                records.push(std::mem::take(&mut record));
            }
            (false, c) => field.push(c),
        }
    }
    if !field.is_empty() || !record.is_empty() {
        record.push(field);
        records.push(record);
    }
    records.retain(|r| !(r.len() == 1 && r[0].trim().is_empty()));
    let mut rows = records.into_iter();
    let header: Vec<String> = rows
        .next()
        .ok_or("The data file is empty.")?
        .into_iter()
        .map(|h| h.trim().to_string())
        .collect();
    if header.iter().any(String::is_empty) {
        return Err("Every column in the first row needs a name.".into());
    }
    let out: Vec<_> = rows
        .map(|r| {
            header
                .iter()
                .cloned()
                .zip(r.into_iter().chain(std::iter::repeat(String::new())))
                .collect()
        })
        .collect();
    if out.is_empty() {
        return Err("The data file has a header but no rows.".into());
    }
    Ok(out)
}

// ---------------------------------------------------------------- stats

/// The outcome of one call.
#[derive(Clone, Debug, PartialEq)]
pub enum CallResult {
    /// The server answered: its status (`200 OK`, `UNAVAILABLE`) and whether it counts as success.
    Answered {
        status: String,
        ok: bool,
    },
    Refused {
        status: String,
        message: String,
    },
    /// No answer: timeout, refused connection… in plain words.
    Failed(String),
}

/// Collects every call of a run; [`LoadStats::report`] turns it into numbers.
#[derive(Clone, Debug, Default)]
pub struct LoadStats {
    /// Calls recorded; in a [`LoadStats::live_copy`] more than `latencies` holds.
    count: u64,
    latencies: Vec<f32>,
    ok: u64,
    statuses: BTreeMap<String, (bool, u64)>,
    errors: BTreeMap<String, u64>,
    /// Per second since the start: (calls, failed, latencies, its first failure).
    seconds: Vec<(u64, u64, Vec<f32>, Option<String>)>,
    /// Every call for the CSV export, up to `MAX_CALL_ROWS`:
    /// (ms since the start, latency, index into `outcomes`, ok).
    calls: Vec<(f32, f32, u32, bool)>,
    /// Statuses and error messages the calls point at.
    outcomes: Vec<String>,
    /// The longest call that finished, in ms.
    slowest: f64,
}

/// Latencies a live copy keeps at most, so copying it stays quick.
pub const LIVE_SAMPLES: usize = 200_000;

/// Calls kept for the CSV export; a longer run keeps its first ones.
pub const MAX_CALL_ROWS: usize = 200_000;

/// Different statuses / messages kept for the CSV; more (a server that puts
/// an id in every error) share one "(other)" entry, so recording stays fast.
const MAX_OUTCOMES: usize = 500;
/// The most frequent errors a report lists.
const MAX_ERRORS: usize = 10;
const OTHER_OUTCOME: &str = "(other)";

/// One more of this error. Different texts are capped like the CSV's
/// outcomes: a server that puts an id in every message mustn't grow the list
/// without end.
fn count_error(errors: &mut BTreeMap<String, u64>, text: String) {
    let known = errors.len() < MAX_OUTCOMES || errors.contains_key(&text);
    *errors
        .entry(if known { text } else { OTHER_OUTCOME.into() })
        .or_default() += 1;
}

impl LoadStats {
    /// A call still waiting when a timed run ends. Usually it only started
    /// late and doesn't count; one that has waited a second, and twice as long
    /// as any that finished, is stuck: left out, a hung server would look fast.
    /// Without a timeout nothing else ever counts it, so a run where no call
    /// finished counts it too.
    pub fn record_cut(&mut self, at_secs: f64, waited_ms: f64, no_timeout: bool) {
        let slowest = self.slowest;
        if (slowest > 0.0 || no_timeout) && waited_ms > (slowest * 2.0).max(1000.0) {
            self.record(
                at_secs,
                waited_ms,
                CallResult::Failed("No answer by the end of the test.".into()),
            );
            self.slowest = slowest;
        }
    }

    pub fn record(&mut self, at_secs: f64, latency_ms: f64, result: CallResult) {
        self.count += 1;
        self.slowest = self.slowest.max(latency_ms);
        self.latencies.push(latency_ms as f32);
        let sec = at_secs.max(0.0) as usize;
        if self.seconds.len() <= sec {
            self.seconds.resize_with(sec + 1, Default::default);
        }
        let bucket = &mut self.seconds[sec];
        bucket.0 += 1;
        bucket.2.push(latency_ms as f32);
        if self.calls.len() < MAX_CALL_ROWS {
            let (text, ok) = match &result {
                CallResult::Answered { status, ok } => (status.as_str(), *ok),
                CallResult::Refused { status, .. } => (status.as_str(), false),
                CallResult::Failed(reason) => (reason.as_str(), false),
            };
            let idx = match self.outcomes.iter().position(|o| o == text) {
                Some(i) => i,
                None if self.outcomes.len() < MAX_OUTCOMES => {
                    self.outcomes.push(text.to_string());
                    self.outcomes.len() - 1
                }
                None => match self.outcomes.iter().position(|o| o == OTHER_OUTCOME) {
                    Some(i) => i,
                    None => {
                        self.outcomes.push(OTHER_OUTCOME.to_string());
                        self.outcomes.len() - 1
                    }
                },
            };
            let answered = !matches!(result, CallResult::Failed(_));
            // Answered: the status column; no answer: the error column.
            let idx = if answered { idx as u32 } else { idx as u32 | 1 << 31 };
            self.calls.push(((at_secs * 1000.0) as f32, latency_ms as f32, idx, ok));
        }
        match result {
            CallResult::Answered { status, ok } => {
                let e = self.statuses.entry(status.clone()).or_insert((ok, 0));
                e.1 += 1;
                if ok {
                    self.ok += 1;
                } else {
                    bucket.1 += 1;
                    bucket.3.get_or_insert_with(|| status.clone());
                    count_error(&mut self.errors, status);
                }
            }
            CallResult::Refused { status, message } => {
                self.statuses.entry(status).or_insert((false, 0)).1 += 1;
                bucket.1 += 1;
                bucket.3.get_or_insert_with(|| message.clone());
                count_error(&mut self.errors, message);
            }
            CallResult::Failed(reason) => {
                bucket.1 += 1;
                bucket.3.get_or_insert_with(|| reason.clone());
                count_error(&mut self.errors, reason);
            }
        }
    }

    pub fn count(&self) -> u64 {
        self.count
    }

    /// What the live view needs, with every k-th latency up to [`LIVE_SAMPLES`]:
    /// copying all of a long run under the lock held up every worker, which
    /// showed in the latencies measured. Counts stay exact, percentiles near.
    pub fn live_copy(&self) -> LoadStats {
        let k = self.latencies.len().div_ceil(LIVE_SAMPLES).max(1);
        LoadStats {
            count: self.count,
            latencies: self.latencies.iter().step_by(k).copied().collect(),
            ok: self.ok,
            statuses: self.statuses.clone(),
            errors: self.errors.clone(),
            seconds: self
                .seconds
                .iter()
                .map(|(n, f, l, e)| (*n, *f, l.iter().step_by(k).copied().collect(), e.clone()))
                .collect(),
            calls: Vec::new(),
            outcomes: Vec::new(),
            slowest: self.slowest,
        }
    }

    /// One CSV row per call, in the order they finished.
    pub fn csv_rows(&self, step: &str) -> Vec<crate::report::CsvRow> {
        let mut rows: Vec<crate::report::CsvRow> = self
            .calls
            .iter()
            .map(|(at, latency, idx, ok)| {
                let failed_to_answer = idx & (1 << 31) != 0;
                let text = self
                    .outcomes
                    .get((idx & !(1 << 31)) as usize)
                    .cloned()
                    .unwrap_or_default();
                let (status, error) = if failed_to_answer {
                    (String::new(), text)
                } else if *ok {
                    (text, String::new())
                } else {
                    (text.clone(), text)
                };
                crate::report::CsvRow {
                    time_ms: *at as f64,
                    step: step.to_string(),
                    status,
                    latency_ms: *latency as f64,
                    bytes: None,
                    error,
                }
            })
            .collect();
        rows.sort_by(|a, b| a.time_ms.total_cmp(&b.time_ms));
        rows
    }

    /// The numbers so far. `elapsed_ms` is the wall time of the run.
    pub fn summary(&self, elapsed_ms: f64) -> LoadSummary {
        let mut sorted = self.latencies.clone();
        sorted.sort_by(f32::total_cmp);
        let count = self.count;
        let pct = |p: f64| -> f64 {
            if sorted.is_empty() {
                return 0.0;
            }
            let i = ((p / 100.0) * (sorted.len() - 1) as f64).round() as usize;
            sorted[i.min(sorted.len() - 1)] as f64
        };
        let failed = count - self.ok;
        let (fastest, slowest) = (
            sorted.first().copied().unwrap_or(0.0) as f64,
            sorted.last().copied().unwrap_or(0.0) as f64,
        );
        // oha-style histogram: ten even buckets from fastest to slowest.
        let mut histogram = Vec::new();
        if count > 0 {
            let width = ((slowest - fastest) / 10.0).max(0.001);
            let mut counts = [0u64; 10];
            for v in &sorted {
                let i = (((*v as f64) - fastest) / width) as usize;
                counts[i.min(9)] += 1;
            }
            // A live copy holds a sample: scale it to every call.
            let scale = |n: u64| n * count / sorted.len() as u64;
            for (i, n) in counts.iter().enumerate() {
                histogram.push((fastest + width * (i + 1) as f64, scale(*n)));
            }
        }
        let mut statuses: Vec<StatusCount> = self
            .statuses
            .iter()
            .map(|(label, (ok, n))| StatusCount {
                label: label.clone(),
                ok: *ok,
                count: *n,
            })
            .collect();
        statuses.sort_by_key(|s| std::cmp::Reverse(s.count));
        let mut errors: Vec<(String, u64)> = self.errors.iter().map(|(k, v)| (k.clone(), *v)).collect();
        errors.sort_by_key(|e| std::cmp::Reverse(e.1));
        errors.truncate(MAX_ERRORS);
        let timeline = self
            .seconds
            .iter()
            .map(|(n, f, lat, error)| {
                let mut l = lat.clone();
                l.sort_by(f32::total_cmp);
                let at = |q: f64| {
                    if l.is_empty() {
                        0.0
                    } else {
                        l[((q * (l.len() - 1) as f64).round() as usize).min(l.len() - 1)] as f64
                    }
                };
                Tick {
                    calls: *n,
                    failed: *f,
                    p95_ms: at(0.95),
                    p99_ms: Some(at(0.99)),
                    error: error.clone(),
                }
            })
            .collect();
        LoadSummary {
            count,
            failed,
            duration_ms: elapsed_ms,
            rps: if elapsed_ms > 0.0 {
                count as f64 / (elapsed_ms / 1000.0)
            } else {
                0.0
            },
            avg_ms: if count > 0 {
                sorted.iter().map(|v| *v as f64).sum::<f64>() / sorted.len() as f64
            } else {
                0.0
            },
            fastest_ms: fastest,
            slowest_ms: slowest,
            percentiles: PERCENTILES.iter().map(|p| (*p, pct(*p as f64))).collect(),
            histogram,
            statuses,
            errors,
            timeline,
            samples: Vec::new(),
        }
    }
}

pub const PERCENTILES: [u8; 7] = [10, 25, 50, 75, 90, 95, 99];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StatusCount {
    pub label: String,
    pub ok: bool,
    pub count: u64,
}

/// One second of the run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tick {
    pub calls: u64,
    pub failed: u64,
    pub p95_ms: f64,
    /// Runs saved before p99 limits have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p99_ms: Option<f64>,
    /// The second's first failure, for the live terminal; not kept with the report.
    #[serde(skip)]
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LoadSummary {
    pub count: u64,
    pub failed: u64,
    pub duration_ms: f64,
    pub rps: f64,
    pub avg_ms: f64,
    pub fastest_ms: f64,
    pub slowest_ms: f64,
    /// `(10, ms)`, `(25, ms)` … `(99, ms)`.
    pub percentiles: Vec<(u8, f64)>,
    /// `(bucket upper bound ms, calls)`.
    pub histogram: Vec<(f64, u64)>,
    pub statuses: Vec<StatusCount>,
    /// The most common failures, most frequent first.
    pub errors: Vec<(String, u64)>,
    pub timeline: Vec<Tick>,
    /// What the server really sent: `(status, body)` of the first success
    /// and the first failure. Not kept with the report: a body can hold a token.
    #[serde(skip)]
    pub samples: Vec<(String, String)>,
}

impl LoadSummary {
    /// The upper edge of each histogram bucket, for reading: whole
    /// milliseconds, or with decimals when the buckets are closer together
    /// than that (ten rows all saying "1 ms" tell nothing).
    pub fn histogram_labels(&self) -> Vec<String> {
        let step = match self.histogram.as_slice() {
            [first, second, ..] => second.0 - first.0,
            _ => 1.0,
        };
        let decimals = match step {
            s if s >= 1.0 => return self.histogram.iter().map(|b| crate::response::format_ms(b.0)).collect(),
            s if s >= 0.1 => 1,
            _ => 2,
        };
        self.histogram
            .iter()
            .map(|b| format!("{:.decimals$} ms", b.0))
            .collect()
    }

    pub fn percentile(&self, p: u8) -> f64 {
        self.percentiles.iter().find(|(q, _)| *q == p).map_or(0.0, |(_, v)| *v)
    }

    /// The latency charts per second, one per percentile with a limit (p95,
    /// p99), each with its limit; p95 without a limit when none has one.
    /// Runs saved before p99 was kept per second have no p99 chart.
    pub fn latency_timelines(
        &self,
        p95_limit: Option<f64>,
        p99_limit: Option<f64>,
    ) -> Vec<(u8, Option<f64>, Vec<f64>)> {
        let p95 = || self.timeline.iter().map(|t| t.p95_ms).collect();
        let mut charts = Vec::new();
        if p95_limit.is_some() {
            charts.push((95, p95_limit, p95()));
        }
        if let (Some(_), Some(v)) = (
            p99_limit,
            self.timeline.iter().map(|t| t.p99_ms).collect::<Option<Vec<_>>>(),
        ) {
            charts.push((99, p99_limit, v));
        }
        if charts.is_empty() {
            charts.push((95, None, p95()));
        }
        charts
    }

    pub fn error_pct(&self) -> f64 {
        if self.count == 0 {
            0.0
        } else {
            self.failed as f64 * 100.0 / self.count as f64
        }
    }

    /// Why it failed against the limits (empty: passed).
    pub fn failures(&self, limits: &Limits) -> Vec<String> {
        let mut out = Vec::new();
        let latency = [
            ("avg", limits.avg_ms, self.avg_ms),
            ("p95", limits.p95_ms, self.percentile(95)),
            ("p99", limits.p99_ms, self.percentile(99)),
        ];
        for (name, max, actual) in latency {
            if let Some(max) = max.filter(|m| !latency_within(actual, *m)) {
                out.push(format!("{name} {} ≥ {max} ms", crate::response::format_ms(actual)));
            }
        }
        if let Some(max) = limits.error_pct {
            let e = self.error_pct();
            if !errors_within(e, max) {
                let (e, max) = error_labels(e, max);
                out.push(format!("errors {e} > {max}"));
            }
        }
        out
    }
}

/// `1.2%`, `0%`, `0.04%`.
pub fn pct_label(v: f64) -> String {
    if v == 0.0 {
        "0%".into()
    } else if v < 0.1 {
        format!("{v:.2}%")
    } else if v < 10.0 {
        format!("{:.1}%", v).replace(".0%", "%")
    } else {
        format!("{v:.0}%")
    }
}

/// A finished (or stopped) run, kept in the local data folder.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LoadRun {
    pub id: LoadRunId,
    pub test: LoadTestId,
    pub name: String,
    pub number: u32,
    pub started_at: DateTime<Utc>,
    pub environment: Option<String>,
    /// `POST /v1/sessions`, `RPC orders.v1.OrderService/CreateOrder`.
    pub target: String,
    pub host: String,
    /// `http` or `https` for REST (empty: gRPC, or a run from before).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub scheme: String,
    /// The command that repeats it, secrets masked (empty: a run from before).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub command: String,
    pub config: LoadTest,
    pub summary: LoadSummary,
    pub cancelled: bool,
    /// Couldn't start (bad URL, missing variable…).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Ran, but its report couldn't be written (disk full…): said once, never stored.
    #[serde(skip)]
    pub not_saved: Option<String>,
}

impl LoadRun {
    pub fn failures(&self) -> Vec<String> {
        self.summary.failures(&self.config.limits)
    }

    pub fn passed(&self) -> bool {
        self.error.is_none() && !self.cancelled && self.summary.count > 0 && self.failures().is_empty()
    }

    /// Short label for chips: `Passed`, `Failed · errors 1.2% > 1%`,
    /// `Stopped`, `Didn't start`.
    pub fn verdict(&self) -> String {
        if self.error.is_some() {
            return "Didn't start".into();
        }
        self.headline()
    }

    /// `Passed`, `Failed · errors 1.2% > 1%`, `Stopped`.
    pub fn headline(&self) -> String {
        if let Some(e) = &self.error {
            return format!("Didn't start · {e}");
        }
        if self.cancelled {
            return "Stopped".into();
        }
        // Same rule as `passed`: no finished call is no pass.
        if self.summary.count == 0 {
            return "Failed · no call finished".into();
        }
        match self.failures().first() {
            None => "Passed".into(),
            Some(f) => format!("Failed · {f}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::request::{GrpcRequest, HttpMethod, HttpRequest};

    #[test]
    fn a_live_copy_is_short_and_still_counts_every_call() {
        let mut s = LoadStats::default();
        let n = LIVE_SAMPLES * 3 + 7;
        for i in 0..n {
            let result = if i % 10 == 0 {
                CallResult::Failed("refused".into())
            } else {
                CallResult::Answered {
                    status: "200".into(),
                    ok: true,
                }
            };
            // Spread over 0–100 ms in no regular pattern, as real calls are.
            let latency = (i as u64).wrapping_mul(2_654_435_761) % 10_000;
            s.record(i as f64 / 200_000.0, latency as f64 / 100.0, result);
        }
        let live = s.live_copy();
        assert!(live.latencies.len() <= LIVE_SAMPLES);
        assert!(live.calls.is_empty());
        let (exact, near) = (s.summary(5_000.0), live.summary(5_000.0));
        assert_eq!(
            (near.count, near.failed, near.rps),
            (exact.count, exact.failed, exact.rps)
        );
        assert_eq!(near.statuses, exact.statuses);
        let calls: u64 = near.histogram.iter().map(|(_, c)| c).sum();
        assert!(calls.abs_diff(n as u64) <= 10, "{calls}");
        for ((p, a), (_, b)) in exact.percentiles.iter().zip(&near.percentiles) {
            assert!((a - b).abs() <= 1.0, "p{p}: {a} vs {b}");
        }
        let ticks = |s: &LoadSummary| s.timeline.iter().map(|t| (t.calls, t.failed)).collect::<Vec<_>>();
        assert_eq!(ticks(&near), ticks(&exact));
    }

    #[test]
    fn many_different_errors_share_one_entry_in_the_call_log() {
        let mut s = LoadStats::default();
        for i in 0..2000 {
            s.record(
                i as f64 / 1000.0,
                1.0,
                CallResult::Failed(format!("request {i} failed")),
            );
        }
        assert!(s.outcomes.len() <= MAX_OUTCOMES + 1);
        let rows = s.csv_rows("x");
        assert_eq!(rows.len(), 2000);
        assert_eq!(rows[0].error, "request 0 failed");
        assert_eq!(rows[1999].error, "(other)");
    }

    #[test]
    fn every_call_becomes_a_csv_row_in_time_order() {
        let mut s = LoadStats::default();
        s.record(
            0.020,
            31.0,
            CallResult::Answered {
                status: "200 OK".into(),
                ok: true,
            },
        );
        s.record(0.010, 12.5, CallResult::Failed("Timed out after 20 s".into()));
        s.record(
            0.030,
            40.0,
            CallResult::Answered {
                status: "503 Service Unavailable".into(),
                ok: false,
            },
        );
        let rows = s.csv_rows("Create session");
        assert_eq!(rows.len(), 3);
        assert_eq!(
            (rows[0].time_ms.round(), rows[0].status.as_str(), rows[0].error.as_str()),
            (10.0, "", "Timed out after 20 s")
        );
        assert_eq!((rows[1].status.as_str(), rows[1].error.as_str()), ("200 OK", ""));
        assert_eq!(
            (rows[2].status.as_str(), rows[2].error.as_str()),
            ("503 Service Unavailable", "503 Service Unavailable")
        );
        assert!(rows.iter().all(|r| r.step == "Create session"));
    }

    #[test]
    fn histogram_rows_of_a_fast_server_dont_all_read_the_same() {
        let with = |edges: &[f64]| LoadSummary {
            histogram: edges.iter().map(|e| (*e, 1)).collect(),
            ..Default::default()
        };
        assert_eq!(
            with(&[12.0, 24.0, 36.0]).histogram_labels(),
            ["12 ms", "24 ms", "36 ms"]
        );
        assert_eq!(
            with(&[0.4, 0.6, 0.8]).histogram_labels(),
            ["0.4 ms", "0.6 ms", "0.8 ms"]
        );
        assert_eq!(
            with(&[0.21, 0.24, 0.27]).histogram_labels(),
            ["0.21 ms", "0.24 ms", "0.27 ms"]
        );
        assert_eq!(with(&[1500.0, 3000.0]).histogram_labels(), ["1.5 s", "3.0 s"]);
        assert!(with(&[]).histogram_labels().is_empty());
    }

    #[test]
    fn a_refused_call_keeps_its_status_and_the_servers_message() {
        let mut s = LoadStats::default();
        let refused = |code: &str, why: &str| CallResult::Refused {
            status: code.into(),
            message: format!("rpc error: code = {code} desc = {why}"),
        };
        for i in 0..3 {
            s.record(0.0, 1.0, refused("INTERNAL", "the server broke"));
            s.record(
                0.0,
                1.0,
                refused("INVALID_ARGUMENT", &format!("greeting {} is not allowed", i % 2)),
            );
        }
        let sum = s.summary(1000.0);
        assert_eq!((sum.count, sum.failed), (6, 6));
        let statuses: Vec<_> = sum
            .statuses
            .iter()
            .map(|st| (st.label.as_str(), st.ok, st.count))
            .collect();
        assert_eq!(
            statuses.len(),
            2,
            "one row per status, whatever the message: {statuses:?}"
        );
        assert!(statuses.contains(&("INTERNAL", false, 3)) && statuses.contains(&("INVALID_ARGUMENT", false, 3)));
        assert_eq!(
            sum.errors[0],
            ("rpc error: code = INTERNAL desc = the server broke".into(), 3)
        );
        assert_eq!(sum.errors.len(), 3, "each message with its own count");
        assert_eq!(
            s.csv_rows("t")[0].status,
            "INTERNAL",
            "the CSV's status column has the status, not the sentence"
        );
        // An id in every message: the list stops growing.
        for i in 0..2 * MAX_OUTCOMES {
            s.record(0.0, 1.0, refused("INTERNAL", &format!("request {i} failed")));
        }
        assert!(s.errors.len() <= MAX_OUTCOMES + 1 && s.errors.contains_key(OTHER_OUTCOME));
    }

    #[test]
    fn stats_give_percentiles_statuses_and_errors() {
        let mut s = LoadStats::default();
        for i in 1..=100 {
            let r = if i % 50 == 0 {
                CallResult::Answered {
                    status: "503 Service Unavailable".into(),
                    ok: false,
                }
            } else if i == 7 {
                CallResult::Failed("Timed out after 20 s".into())
            } else {
                CallResult::Answered {
                    status: "200 OK".into(),
                    ok: true,
                }
            };
            s.record(i as f64 / 50.0, i as f64, r);
        }
        let sum = s.summary(2000.0);
        assert_eq!(sum.count, 100);
        assert_eq!(sum.failed, 3);
        assert_eq!(sum.rps, 50.0);
        assert_eq!(sum.percentile(50), 51.0);
        assert_eq!(sum.percentile(95), 95.0);
        assert_eq!(sum.statuses[0].label, "200 OK");
        assert_eq!(sum.errors[0], ("503 Service Unavailable".into(), 2));
        assert_eq!(sum.histogram.iter().map(|b| b.1).sum::<u64>(), 100);
        assert_eq!(sum.timeline.len(), 3);
        assert_eq!(sum.timeline[0].error.as_deref(), Some("Timed out after 20 s"));
        assert_eq!(sum.timeline[1].error.as_deref(), Some("503 Service Unavailable"));
        assert!(
            !serde_json::to_string(&sum).unwrap().contains("\"error\""),
            "kept for the live view only"
        );
        let mut limits = Limits {
            p95_ms: Some(300),
            error_pct: Some(1.0),
            ..Default::default()
        };
        assert_eq!(sum.failures(&limits), vec!["errors 3% > 1%".to_string()]);
        // Average and p99 limits fail on their own numbers; generous ones pass.
        limits.avg_ms = Some(1);
        limits.p99_ms = Some(1);
        let failed = sum.failures(&limits);
        assert_eq!(failed.len(), 3);
        assert!(failed[0].starts_with("avg ") && failed[1].starts_with("p99 "));
        limits.avg_ms = Some(3000);
        limits.p99_ms = Some(3000);
        assert_eq!(sum.failures(&limits), vec!["errors 3% > 1%".to_string()]);
        // 0% errors allowed: passes with no failures, fails with any.
        assert!(errors_within(0.0, 0.0) && !errors_within(0.1, 0.0));
        assert!(errors_within(1.0, 1.0));
        // Never "1% > 1%": the rate gets the decimals that tell it apart.
        let labels = |e, m| {
            let (e, m) = error_labels(e, m);
            format!("{e} {m}")
        };
        assert_eq!(labels(1.04, 1.0), "1.04% 1.00%");
        assert_eq!(labels(1.004, 1.0), "1.004% 1.000%");
        assert_eq!(labels(0.996, 1.0), "0.996% 1.000%");
        assert_eq!(labels(0.3, 5.0), "0.3% 5%", "a small rate keeps its decimal");
        assert_eq!(labels(0.04, 0.0), "0.04% 0%");
        assert_eq!(labels(0.0, 0.0), "0% 0%");
        assert_eq!(
            labels(4.0, 3.96),
            "4.00% 3.96%",
            "the limit as typed, the rate as precise"
        );
        assert_eq!(labels(3.96, 3.96), "3.96% 3.96%");
        assert_eq!(labels(3.964, 3.96), "3.964% 3.960%", "apart only at 3 decimals");
        let typed = Limits {
            avg_ms: Some(3000),
            p99_ms: Some(2000),
            error_pct: Some(3.96),
            ..Default::default()
        };
        assert_eq!(typed.pass_if(), "avg < 3000 ms · p99 < 2000 ms · errors ≤ 3.96%");
        assert_eq!(Limits::default().pass_if(), "");
        for (max, shown) in [
            (3.999, "3.999%"),
            (3.96, "3.96%"),
            (0.5, "0.5%"),
            (1.0, "1%"),
            (0.0, "0%"),
            (10.0, "10%"),
            (100.0, "100%"),
        ] {
            assert_eq!(limit_label(max), shown);
        }
        assert_eq!(labels(4.0, 4.0), "4% 4%");
        assert_eq!(labels(3.0, 1.0), "3% 1%");
        let mut over = LoadSummary {
            count: 10_000,
            failed: 104,
            ..Default::default()
        };
        let one = Limits {
            error_pct: Some(1.0),
            ..Default::default()
        };
        assert_eq!(over.failures(&one), vec!["errors 1.04% > 1.00%".to_string()]);
        over.failed = 100;
        assert!(over.failures(&one).is_empty(), "exactly at the limit passes");
        // Latency is "under": the limit itself fails.
        assert!(latency_within(1999.9, 2000) && !latency_within(2000.0, 2000));

        // One chart per limited percentile; p95 alone when none is limited.
        let shown = |s: &LoadSummary, p95, p99| {
            s.latency_timelines(p95, p99)
                .into_iter()
                .map(|(p, l, v)| (p, l, v.len()))
                .collect::<Vec<_>>()
        };
        assert_eq!(shown(&sum, None, Some(500.0)), vec![(99, Some(500.0), 3)]);
        assert_eq!(
            shown(&sum, Some(300.0), Some(500.0)),
            vec![(95, Some(300.0), 3), (99, Some(500.0), 3)]
        );
        assert_eq!(shown(&sum, None, None), vec![(95, None, 3)]);
        // A run saved before p99 was kept per second falls back to p95.
        let mut old = sum.clone();
        old.timeline.iter_mut().for_each(|t| t.p99_ms = None);
        assert_eq!(shown(&old, None, Some(500.0)), vec![(95, None, 3)]);
        assert_eq!(shown(&old, Some(300.0), Some(500.0)), vec![(95, Some(300.0), 3)]);
    }

    #[test]
    fn csv_rows_become_variables() {
        let rows = parse_csv("user,note\r\nana,\"hi, there\"\nbo,\"say \"\"x\"\"\"\n").unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["note"], "hi, there");
        assert_eq!(rows[1]["note"], "say \"x\"");
        assert!(parse_csv("a,b\n").is_err());
    }

    #[test]
    fn csv_files_from_excel_are_read() {
        for text in ["\u{feff}user,pw\r\nana,1\r\n", "\u{feff}user;pw\r\nana;1\r\n"] {
            let rows = parse_csv(text).unwrap();
            assert_eq!(
                (rows[0]["user"].as_str(), rows[0]["pw"].as_str()),
                ("ana", "1"),
                "{text:?}"
            );
        }
        let rows = parse_csv("user,list\nana,a;b\n").unwrap();
        assert_eq!(rows[0]["list"], "a;b");
    }

    #[test]
    fn ramp_up_grows_workers() {
        let mut t = LoadTest::new("x", CollectionId::new(), RequestId::new());
        t.concurrency = 50;
        t.ramp_from = Some(10);
        t.ramp_secs = 30;
        assert_eq!(t.workers_at(0.0), 10);
        assert_eq!(t.workers_at(15.0), 30);
        assert_eq!(t.workers_at(60.0), 50);
    }

    #[test]
    fn a_copied_command_never_runs_what_a_request_holds() {
        let evil = "'; rm -rf ~; '";
        let mut t = LoadTest::new("x", CollectionId::new(), RequestId::new());
        t.data_file = Some(evil.into());
        let http = Request::new(
            "r",
            RequestKind::Http(HttpRequest {
                body: crate::request::Body {
                    kind: crate::request::BodyKind::Json,
                    json: evil.into(),
                    ..Default::default()
                },
                ..Default::default()
            }),
        );
        let grpc = Request::new(
            "r",
            RequestKind::Grpc(GrpcRequest {
                service: evil.into(),
                method: evil.into(),
                ..Default::default()
            }),
        );
        let headers = [("X".to_string(), evil.to_string())];
        for cmd in [
            command_for(&t, &http, evil, &headers),
            command_for(&t, &grpc, evil, &headers),
        ] {
            let words = split_words(&cmd);
            assert!(!words.iter().any(|w| w == "rm" || w == "-rf"), "{cmd}");
            assert!(words.iter().any(|w| w == evil), "{cmd}");
        }
    }

    #[test]
    fn a_pasted_windows_path_keeps_its_backslashes() {
        let mut t = LoadTest::new("x", CollectionId::new(), RequestId::new());
        apply_command(&mut t, r"oha -n 4 --data-file C:\Users\me\rows.csv http://x");
        assert_eq!(t.data_file.as_deref(), Some(r"C:\Users\me\rows.csv"));
        apply_command(&mut t, r#"oha --data-file "C:\My Data\rows.csv""#);
        assert_eq!(t.data_file.as_deref(), Some(r"C:\My Data\rows.csv"));
        // What a shell escapes still reads as one word.
        apply_command(&mut t, r"oha --data-file my\ rows.csv");
        assert_eq!(t.data_file.as_deref(), Some("my rows.csv"));
        assert_eq!(split_words(r"-d 'it'\''s'"), ["-d", "it's"]);
    }

    #[test]
    fn commands_round_trip() {
        let mut t = LoadTest::new("x", CollectionId::new(), RequestId::new());
        let pasted = "ghz --insecure \\\n --call orders.v1.OrderService.CreateOrder \\\n -n 10000 -c 50 --rps 500 \\\n --connections 5 -t 20s --concurrency-start 10 --concurrency-end 50 --concurrency-step-duration=30s localhost:50051";
        assert_eq!(apply_command(&mut t, pasted).0, 8);
        assert_eq!(t.stop, StopWhen::Requests(10_000));
        assert_eq!(
            (t.concurrency, t.rate, t.connections, t.timeout_secs),
            (50, Some(500), 5, 20)
        );
        assert_eq!((t.ramp_from, t.ramp_secs), (Some(10), 30));

        let grpc = Request::new(
            "CreateOrder",
            RequestKind::Grpc(GrpcRequest {
                service: "orders.v1.OrderService".into(),
                method: "CreateOrder".into(),
                message: "{\n \"qty\": 1\n}".into(),
                ..Default::default()
            }),
        );
        let cmd = command_for(&t, &grpc, "localhost:50051", &[]);
        assert!(cmd.contains("--call orders.v1.OrderService.CreateOrder"), "{cmd}");
        assert!(cmd.contains("-n 10000 -c 50 --rps 500"), "{cmd}");
        assert!(cmd.contains("-d '{\"qty\":1}'"), "{cmd}");

        let mut back = LoadTest::new("y", CollectionId::new(), RequestId::new());
        apply_command(&mut back, &cmd);
        assert_eq!((back.stop, back.concurrency, back.rate), (t.stop, 50, Some(500)));

        let mut oha = LoadTest::new("z", CollectionId::new(), RequestId::new());
        assert_eq!(apply_command(&mut oha, "oha -z 2m -c 20 -q 100 'https://x'").0, 3);
        assert_eq!(oha.timeout_secs, 0, "oha without -t waits for ever");
        assert_eq!(apply_command(&mut oha, "oha -t 20s").0, 1);
        assert_eq!(oha.stop, StopWhen::Seconds(120));
        let http = Request::new(
            "Get user",
            RequestKind::Http(HttpRequest {
                method: HttpMethod::Post,
                ..Default::default()
            }),
        );
        let cmd = command_for(&oha, &http, "https://api/x", &[("X-Client".into(), "funnel".into())]);
        assert!(
            cmd.starts_with("oha \\\n-z 120s -c 20 -q 100 -t 20s \\\n-m POST"),
            "{cmd}"
        );

        // A form and a raw body are in it too, as they are sent.
        let with = |body: crate::request::Body| {
            let request = Request::new(
                "r",
                RequestKind::Http(HttpRequest {
                    body,
                    ..Default::default()
                }),
            );
            command_for(&oha, &request, "https://api/x", &[])
        };
        use crate::request::{Body, BodyKind, KeyValue};
        let cmd = with(Body {
            kind: BodyKind::Form,
            form: vec![
                KeyValue::new("a b", "c&{{d}}"),
                KeyValue::new("password", crate::masking::MASK),
            ],
            ..Default::default()
        });
        assert!(cmd.contains("-d 'a%20b=c%26{{d}}&password=••••'"), "{cmd}");
        let cmd = with(Body {
            kind: BodyKind::Raw,
            raw: "<a>it's</a>".into(),
            ..Default::default()
        });
        assert!(cmd.contains(r"-d '<a>it'\''s</a>'"), "{cmd}");

        apply_command(&mut oha, "ghz --rps 0.4");
        assert_eq!(oha.rate, Some(1), "0 would be no limit");
    }

    #[test]
    fn without_a_timeout_a_run_where_nothing_answered_still_says_so() {
        let mut stats = LoadStats::default();
        stats.record_cut(0.0, 5000.0, false);
        assert_eq!(stats.count(), 0, "with a timeout it may only have started late");
        stats.record_cut(0.0, 5000.0, true);
        stats.record_cut(0.0, 5000.0, true);
        assert_eq!(stats.count(), 2);
    }

    #[test]
    fn an_empty_timeout_or_connections_is_said_in_the_command() {
        let mut t = LoadTest::new("x", CollectionId::new(), RequestId::new());
        (t.concurrency, t.connections, t.timeout_secs) = (8, 0, 0);
        assert_eq!(t.connection_count(), 8);
        let grpc = Request::new("r", RequestKind::Grpc(Default::default()));
        let cmd = command_for(&t, &grpc, "localhost:50051", &[]);
        assert!(cmd.contains("--connections 8 -t 0s"), "{cmd}");
        let http = Request::new("r", RequestKind::Http(Default::default()));
        let cmd = command_for(&t, &http, "https://api/x", &[]);
        assert!(!cmd.contains("-t "), "{cmd}");
        t.connections = 3;
        assert_eq!(t.connection_count(), 3);
    }

    #[test]
    fn a_comment_line_in_a_pasted_command_is_skipped() {
        let mut t = LoadTest::new("t", CollectionId::new(), RequestId::new());
        // Its apostrophe would otherwise open a quote and swallow the rest.
        assert_eq!(apply_command(&mut t, "# don't run in prod\nghz -c 7 -n 100 x:1").0, 2);
        assert_eq!((t.concurrency, t.stop), (7, StopWhen::Requests(100)));
    }

    #[test]
    fn a_pasted_time_is_read_in_hours_minutes_and_seconds_or_not_at_all() {
        for (text, secs) in [
            ("90", 90),
            ("90s", 90),
            ("2m", 120),
            ("1h", 3600),
            ("1m30s", 90),
            ("1h30m", 5400),
            ("500ms", 1),
            ("1500ms", 2),
            ("0s", 0),
            (" 20s ", 20),
            ("1.5m", 90),
            ("1.5s", 2),
            (".5h", 1800),
            ("2min", 120),
            ("1hr30sec", 3630),
        ] {
            assert_eq!(duration_secs(text), Some(secs), "{text}");
        }
        // Not a time, or too long to count: no overflow, no half reading.
        for text in [
            "",
            "s",
            "abc",
            "1x",
            "2weeks",
            "2minn",
            "1.2.3s",
            "-5s",
            "5 s",
            "400000000000000000m",
            "99999999999999999999999999999999999999999s",
        ] {
            assert_eq!(duration_secs(text), None, "{text}");
        }
        let mut t = LoadTest::new("x", CollectionId::new(), RequestId::new());
        assert_eq!(apply_command(&mut t, "oha -z 1h -c 2").0, 2);
        assert_eq!(t.stop, StopWhen::Seconds(3600));
        assert_eq!(apply_command(&mut t, "oha -z 1m30s").0, 1);
        assert_eq!(t.stop, StopWhen::Seconds(90));
        // A time too long to count, or not a time, changes nothing, stops nothing, and is told.
        assert_eq!(
            apply_command(&mut t, "oha -z 400000000000000000m -c 3"),
            (1, vec!["-z 400000000000000000m".to_string()])
        );
        assert_eq!((t.stop, t.concurrency), (StopWhen::Seconds(90), 3));
        assert_eq!(
            apply_command(&mut t, "oha --duration=2weeks -c 3 -n"),
            (1, vec!["--duration=2weeks".to_string(), "-n".to_string()])
        );
        // hey's -q is for each worker, wherever -c is written.
        apply_command(&mut t, "hey -q 5 -c 4 -z 10s http://x");
        assert_eq!(t.rate, Some(20));
        apply_command(&mut t, "oha -q 5 -c 4");
        assert_eq!(t.rate, Some(5));
        // A timeout past 32 bits is the longest one, not "no timeout".
        assert_eq!(apply_command(&mut t, "oha -n 2 -t 4294967296s").0, 2);
        assert_eq!(t.timeout_secs, u32::MAX);
        // The estimate of a huge rate for a huge time is a huge number.
        apply_command(&mut t, "oha -z 9999999999999s -q 4000000000");
        assert_eq!(t.estimate(), (Some(u64::MAX), Some(9999999999999)));
    }

    #[test]
    fn a_random_int_goes_to_ghz_as_its_own_template() {
        let request = Request::new(
            "Inquiry",
            RequestKind::Grpc(crate::GrpcRequest {
                address: "localhost:8081".into(),
                service: "s.S".into(),
                method: "M".into(),
                message: "{\"batchNo\": \"{{$randomInt 2 99}}\"}".into(),
                ..Default::default()
            }),
        );
        let test = LoadTest::new("Load", Default::default(), request.id);
        let cmd = command_for(&test, &request, "localhost:8081", &[]);
        assert!(cmd.contains(r#"-d '{"batchNo":"{{randomInt 2 100}}"}'"#), "{cmd}");
    }
}
