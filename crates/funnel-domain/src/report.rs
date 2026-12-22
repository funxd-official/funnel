//! Test reports for sharing (screens 20–20.3): one model built from a load
//! run or a functional test run, turned into JSON, CSV, a chat summary, the
//! default file name and (in the infrastructure) a PDF.
//!
//! Privacy: environment values, secrets, tokens, auth headers and request
//! bodies never get here. Only the environment's name, variable names and
//! a shortened host do.

use crate::loadtest::{pct_label, LoadRun, LoadSummary, StopWhen};
use crate::response::format_ms;
use crate::testing::{CaseOutcome, TestRun};
use chrono::{DateTime, Local, Utc};

/// Which feature a report is about (it names the title and file).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReportKind {
    LoadTest,
    ScenarioTest,
}

impl ReportKind {
    pub fn feature(self) -> &'static str {
        match self {
            ReportKind::LoadTest => "Load Test",
            ReportKind::ScenarioTest => "Scenario Test",
        }
    }

    /// `Funnel Report - Load Test` (also the PDF's metadata title).
    pub fn title(self) -> String {
        format!("Funnel Report - {}", self.feature())
    }

    fn json_kind(self) -> &'static str {
        match self {
            ReportKind::LoadTest => "load_test",
            ReportKind::ScenarioTest => "scenario_test",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Passed,
    Failed,
    /// Stopped by the user before the end.
    Stopped,
    /// Couldn't start (bad URL, missing variable…).
    NotStarted,
}

impl Verdict {
    pub fn label(self) -> &'static str {
        match self {
            Verdict::Passed => "PASSED",
            Verdict::Failed => "FAILED",
            Verdict::Stopped => "STOPPED",
            Verdict::NotStarted => "DIDN'T START",
        }
    }

    fn json(self) -> &'static str {
        match self {
            Verdict::Passed => "passed",
            Verdict::Failed => "failed",
            Verdict::Stopped => "stopped",
            Verdict::NotStarted => "not_started",
        }
    }
}

/// A pass limit with what came out: `p95 < 300 ms ✓ 212 ms`.
#[derive(Clone, Debug, PartialEq)]
pub struct LimitCheck {
    /// `p95_ms`, `error_pct`.
    pub metric: &'static str,
    /// `p95 < 300 ms`.
    pub label: String,
    pub max: f64,
    pub actual: f64,
    /// `212 ms`, `1.2%`, or `not measured`.
    pub actual_label: String,
    pub pass: bool,
    /// False when the test didn't start or no call finished: nothing was
    /// judged, so the limit neither passed nor failed (`pass` is false).
    pub measured: bool,
}

/// One step of a scenario run (its last iteration's result).
#[derive(Clone, Debug, PartialEq)]
pub struct StepLine {
    pub name: String,
    /// `POST`, `RPC`, `WS`.
    pub badge: String,
    pub outcome: CaseOutcome,
    pub status: String,
    pub duration_ms: f64,
}

/// The first failed check: what was expected and what came back.
#[derive(Clone, Debug, PartialEq)]
pub struct FailedCheck {
    pub step: String,
    pub expected: String,
    pub actual: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ReportBody {
    Load {
        summary: LoadSummary,
        /// `(label, value)`: total requests or duration, concurrency, rate…
        config: Vec<(String, String)>,
        /// The command that repeats the test: `oha …` / `ghz …`, complete,
        /// secrets masked, one flag per line (each but the last ends in ` \`).
        command: Option<String>,
    },
    Scenario {
        steps: Vec<StepLine>,
        failed: Option<FailedCheck>,
        iterations: u32,
        passed: usize,
        failed_count: usize,
        skipped: usize,
        avg_ms: f64,
        p95_ms: f64,
        /// Variable names the steps use (never values).
        variables: Vec<String>,
    },
}

/// Everything a report shows, in any format.
#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    pub kind: ReportKind,
    pub name: String,
    pub run: u32,
    pub started_at: DateTime<Utc>,
    pub duration_ms: f64,
    pub verdict: Verdict,
    /// One plain sentence on why: "Errors were 1.2%, above the 1% limit."
    pub reason: String,
    /// `POST /v1/sessions` or the scenario's name.
    pub target: String,
    /// The environment's name only.
    pub environment: Option<String>,
    pub limits: Vec<LimitCheck>,
    pub body: ReportBody,
}

impl Report {
    /// A load test run. Host names are shortened in the command.
    /// The limit set on a metric (`p95_ms`, …), if any.
    pub fn limit(&self, metric: &str) -> Option<f64> {
        self.limits.iter().find(|l| l.metric == metric).map(|l| l.max)
    }

    pub fn from_load(run: &LoadRun) -> Self {
        let s = &run.summary;
        let verdict = if run.error.is_some() {
            Verdict::NotStarted
        } else if run.cancelled {
            Verdict::Stopped
        } else if run.passed() {
            Verdict::Passed
        } else {
            Verdict::Failed
        };
        let mut limits = Vec::new();
        let measured = run.error.is_none() && s.count > 0;
        let l = &run.config.limits;
        let latency = [
            ("avg_ms", "avg", l.avg_ms, s.avg_ms),
            ("p95_ms", "p95", l.p95_ms, s.percentile(95)),
            ("p99_ms", "p99", l.p99_ms, s.percentile(99)),
        ];
        for (metric, name, max, actual) in latency {
            if let Some(max) = max {
                limits.push(LimitCheck {
                    metric,
                    label: format!("{name} < {max} ms"),
                    max: max as f64,
                    actual: actual.round(),
                    actual_label: format_ms(actual),
                    pass: crate::loadtest::latency_within(actual, max),
                    measured,
                });
            }
        }
        if let Some(max) = run.config.limits.error_pct {
            let e = s.error_pct();
            let (actual_label, max_label) = crate::loadtest::error_labels(e, max);
            limits.push(LimitCheck {
                metric: "error_pct",
                label: format!("errors ≤ {max_label}"),
                max,
                actual: (e * 100.0).round() / 100.0,
                actual_label,
                pass: crate::loadtest::errors_within(e, max),
                measured,
            });
        }
        for l in limits.iter_mut().filter(|_| !measured) {
            l.pass = false;
            l.actual_label = "not measured".into();
        }
        let reason = load_reason(run, &limits);
        let c = &run.config;
        let mut config = vec![match c.stop {
            StopWhen::Requests(n) => ("Total requests".to_string(), thousands(n)),
            StopWhen::Seconds(secs) => ("Duration".to_string(), format!("{secs} s")),
        }];
        config.push(("Concurrency".into(), format!("{} workers", c.concurrency)));
        config.push((
            "Rate".into(),
            c.rate
                .map_or_else(|| "as fast as the server answers".into(), |r| format!("{r} req/s")),
        ));
        if let Some(from) = c.ramp_from.filter(|_| c.ramp_secs > 0) {
            config.push((
                "Ramp-up".into(),
                format!("{from} → {} workers over {} s", c.concurrency, c.ramp_secs),
            ));
        }
        let grpc = run.target.starts_with("RPC ");
        config.push((
            "Connection".into(),
            if grpc {
                format!(
                    "gRPC · {} connection{}",
                    c.connection_count(),
                    if c.connection_count() == 1 { "" } else { "s" }
                )
            } else {
                "HTTP keep-alive".into()
            },
        ));
        config.push((
            "Timeout".into(),
            if c.timeout_secs == 0 {
                "none".into()
            } else {
                format!("{} s", c.timeout_secs)
            },
        ));
        config.push((
            "Environment".into(),
            match &run.environment {
                Some(e) => format!("{e} · variable names only, no values"),
                None => "none".into(),
            },
        ));
        Self {
            kind: ReportKind::LoadTest,
            name: run.name.clone(),
            run: run.number,
            started_at: run.started_at,
            duration_ms: s.duration_ms,
            verdict,
            reason,
            target: run.target.clone(),
            environment: run.environment.clone(),
            limits,
            body: ReportBody::Load {
                summary: s.clone(),
                config,
                // The full command saved with the run (secrets masked); a run
                // from before has only its load settings.
                command: run.error.is_none().then(|| {
                    if run.command.is_empty() {
                        safe_command(run)
                    } else {
                        run.command.clone()
                    }
                }),
            },
        }
    }

    /// A functional (scenario) test run. `variables`: the names its steps use.
    pub fn from_test(run: &TestRun, variables: Vec<String>) -> Self {
        let sum = run.summary();
        let verdict = if run.cancelled {
            Verdict::Stopped
        } else if sum.failed > 0 {
            Verdict::Failed
        } else {
            Verdict::Passed
        };
        // One line per step: its last iteration (where a failure stops it).
        let mut steps: Vec<StepLine> = Vec::new();
        for c in &run.cases {
            let line = StepLine {
                name: c.request_name.clone(),
                badge: c.badge.clone(),
                outcome: c.outcome,
                status: c.status.clone(),
                duration_ms: c.duration_ms,
            };
            match steps.get_mut(c.step) {
                Some(s) => {
                    if s.outcome != CaseOutcome::Failed {
                        *s = line;
                    }
                }
                None => steps.push(line),
            }
        }
        let failed = run.cases.iter().find(|c| c.outcome == CaseOutcome::Failed).map(|c| {
            match c.assertions.iter().find(|a| !a.passed) {
                Some(a) => FailedCheck {
                    step: c.request_name.clone(),
                    expected: a.description.clone(),
                    actual: a.actual.clone(),
                },
                None => FailedCheck {
                    step: c.request_name.clone(),
                    expected: "a response".into(),
                    actual: c.error.clone().unwrap_or_else(|| c.status.clone()),
                },
            }
        });
        let reason = match (&verdict, &failed) {
            (Verdict::Stopped, _) => format!("Stopped after {} of the steps.", sum.passed + sum.failed),
            (_, Some(f)) => format!(
                "{} failed: expected {}, got {}. {} of {} cases passed.",
                f.step,
                f.expected,
                f.actual,
                sum.passed,
                sum.passed + sum.failed + sum.skipped
            ),
            _ => format!("All {} cases passed.", sum.passed),
        };
        Self {
            kind: ReportKind::ScenarioTest,
            name: run.suite_name.clone(),
            run: run.number,
            started_at: run.started_at,
            duration_ms: run.duration_ms,
            verdict,
            reason,
            target: run.suite_name.clone(),
            environment: run.environment.clone(),
            limits: Vec::new(),
            body: ReportBody::Scenario {
                steps,
                failed,
                iterations: run.iterations,
                passed: sum.passed,
                failed_count: sum.failed,
                skipped: sum.skipped,
                avg_ms: sum.avg_ms,
                p95_ms: sum.p95_ms,
                variables,
            },
        }
    }

    pub fn title(&self) -> String {
        self.kind.title()
    }

    /// `Create session · load · run #1`.
    pub fn subtitle(&self) -> String {
        let kind = match self.kind {
            ReportKind::LoadTest => "load",
            ReportKind::ScenarioTest => "test",
        };
        format!("{} · {kind} · run #{}", self.name, self.run)
    }

    /// `30 Oct 2026 · 16:59`, local time.
    pub fn when(&self) -> String {
        self.started_at
            .with_timezone(&Local)
            .format("%-d %b %Y · %H:%M")
            .to_string()
    }

    /// `Funnel Report - Load Test - Create session - 2026-10-30 1659.pdf`.
    pub fn file_name(&self, extension: &str) -> String {
        let stamp = self.started_at.with_timezone(&Local).format("%Y-%m-%d %H%M");
        // A file name gets 255 bytes: a long test name is cut, the rest stays.
        let most = self
            .name
            .char_indices()
            .map(|(at, c)| at + c.len_utf8())
            .take_while(|end| *end <= 120)
            .last()
            .unwrap_or(0);
        let name = format!(
            "Funnel Report - {} - {} - {stamp}",
            self.kind.feature(),
            &self.name[..most]
        );
        format!("{}.{extension}", safe_file_name(&name))
    }

    /// The JSON export (same data, for CI).
    pub fn to_json(&self, funnel_version: &str) -> serde_json::Value {
        let mut out = serde_json::json!({
            "funnel_version": funnel_version,
            "kind": self.kind.json_kind(),
            "title": self.title(),
            "name": self.name,
            "run": self.run,
            "started_at": self.started_at.with_timezone(&Local).to_rfc3339(),
            "verdict": self.verdict.json(),
            "reason": self.reason,
            "target": self.target,
            "environment": self.environment,
            "limits": self.limits.iter().map(|l| serde_json::json!({
                "metric": l.metric, "max": l.max, "pass": l.pass,
                "actual": if l.measured { serde_json::json!(l.actual) } else { serde_json::Value::Null },
            })).collect::<Vec<_>>(),
        });
        match &self.body {
            ReportBody::Load {
                summary: s,
                config,
                command,
            } => {
                out["summary"] = serde_json::json!({
                    "requests": s.count,
                    "failed": s.failed,
                    "duration_s": (s.duration_ms / 100.0).round() / 10.0,
                    "rps": s.rps.round(),
                    "avg_ms": s.avg_ms.round(),
                    "min_ms": s.fastest_ms.round(),
                    "max_ms": s.slowest_ms.round(),
                });
                out["percentiles_ms"] = s
                    .percentiles
                    .iter()
                    .map(|(p, v)| (format!("p{p}"), serde_json::json!(v.round())))
                    .collect::<serde_json::Map<_, _>>()
                    .into();
                out["histogram"] = s
                    .histogram
                    .iter()
                    .map(|(le, n)| serde_json::json!({ "le_ms": le.round(), "count": n }))
                    .collect::<Vec<_>>()
                    .into();
                out["status_codes"] = s
                    .statuses
                    .iter()
                    .map(|c| (c.label.clone(), serde_json::json!(c.count)))
                    .collect::<serde_json::Map<_, _>>()
                    .into();
                out["errors"] = s
                    .errors
                    .iter()
                    .map(|(m, n)| serde_json::json!({ "message": m, "count": n }))
                    .collect::<Vec<_>>()
                    .into();
                out["timeline"] = s
                    .timeline
                    .iter()
                    .enumerate()
                    .map(|(i, t)| {
                        let mut tick = serde_json::json!({ "second": i, "requests": t.calls, "failed": t.failed, "p95_ms": t.p95_ms.round() });
                        if let Some(p99) = t.p99_ms {
                            tick["p99_ms"] = p99.round().into();
                        }
                        tick
                    })
                    .collect::<Vec<_>>()
                    .into();
                out["config"] = config
                    .iter()
                    .map(|(k, v)| (k.to_lowercase().replace([' ', '-'], "_"), serde_json::json!(v)))
                    .collect::<serde_json::Map<_, _>>()
                    .into();
                out["command"] = serde_json::json!(command);
            }
            ReportBody::Scenario {
                steps,
                failed,
                iterations,
                passed,
                failed_count,
                skipped,
                avg_ms,
                p95_ms,
                variables,
            } => {
                out["summary"] = serde_json::json!({
                    "iterations": iterations,
                    "passed": passed,
                    "failed": failed_count,
                    "skipped": skipped,
                    "avg_ms": avg_ms.round(),
                    "p95_ms": p95_ms.round(),
                    "duration_s": (self.duration_ms / 100.0).round() / 10.0,
                });
                out["steps"] = steps
                    .iter()
                    .map(|s| {
                        serde_json::json!({
                            "name": s.name, "type": s.badge, "outcome": outcome(s.outcome),
                            "status": s.status, "duration_ms": s.duration_ms.round(),
                        })
                    })
                    .collect::<Vec<_>>()
                    .into();
                out["failed_check"] = match failed {
                    Some(f) => serde_json::json!({ "step": f.step, "expected": f.expected, "actual": f.actual }),
                    None => serde_json::Value::Null,
                };
                out["variables"] = serde_json::json!(variables);
            }
        }
        out
    }

    /// One plain block for chat (Slack, WhatsApp, a ticket).
    pub fn summary_text(&self) -> String {
        let mut lines = vec![
            format!("{} · {} #{}", self.title(), self.name, self.run),
            format!("{}: {}", self.verdict.label(), self.reason),
        ];
        match &self.body {
            ReportBody::Load { summary: s, .. } => lines.push(format!(
                "{} requests in {} · {} req/s · avg {} · p95 {} · p99 {} · errors {}",
                thousands(s.count),
                format_ms(s.duration_ms),
                s.rps.round(),
                format_ms(s.avg_ms),
                format_ms(s.percentile(95)),
                format_ms(s.percentile(99)),
                pct_label(s.error_pct())
            )),
            ReportBody::Scenario {
                passed,
                failed_count,
                skipped,
                avg_ms,
                ..
            } => lines.push(format!(
                "{passed} passed · {failed_count} failed · {skipped} skipped · avg {}",
                format_ms(*avg_ms)
            )),
        }
        let env = self
            .environment
            .as_deref()
            .map(|e| format!(" · {e}"))
            .unwrap_or_default();
        lines.push(format!("{}{env} · {}", self.target, self.when()));
        lines.join("\n")
    }

    /// The load test as `ghz` / `oha` print it in a terminal: the command,
    /// then the numbers. `None` for a scenario or a run without calls.
    pub fn terminal_text(&self) -> Option<String> {
        let ReportBody::Load {
            summary: s, command, ..
        } = &self.body
        else {
            return None;
        };
        if s.count == 0 {
            return None;
        }
        let ms = |v: f64| format!("{v:.2} ms");
        let mut out = Vec::new();
        if let Some(command) = command {
            out.push(format!("❯ {command}\n"));
        }
        out.push("Summary:".into());
        for (label, value) in [
            ("Count:", s.count.to_string()),
            ("Total:", ms(s.duration_ms)),
            ("Slowest:", ms(s.slowest_ms)),
            ("Fastest:", ms(s.fastest_ms)),
            ("Average:", ms(s.avg_ms)),
            ("Requests/sec:", format!("{:.2}", s.rps)),
        ] {
            out.push(format!("  {label:<13} {value}"));
        }
        if !s.histogram.is_empty() {
            out.push("\nResponse time histogram:".into());
            let rows: Vec<(String, String, u64)> = s
                .histogram
                .iter()
                .map(|(le, n)| (format!("{le:.3}"), format!("[{n}]"), *n))
                .collect();
            let width = |f: &dyn Fn(&(String, String, u64)) -> usize| rows.iter().map(f).max().unwrap_or(0);
            let (le_w, n_w) = (width(&|r| r.0.len()), width(&|r| r.1.len()));
            let most = s.histogram.iter().map(|(_, n)| *n).max().unwrap_or(0).max(1);
            for (le, label, n) in &rows {
                let bar = "∎".repeat((*n as f64 / most as f64 * 40.0).round() as usize);
                out.push(format!("  {le:<le_w$} {label:<n_w$} |{bar}"));
            }
        }
        if !s.percentiles.is_empty() {
            out.push("\nLatency distribution:".into());
            for (p, v) in &s.percentiles {
                out.push(format!("  {p} % in {}", ms(*v)));
            }
        }
        if !s.statuses.is_empty() {
            out.push("\nStatus code distribution:".into());
            let labels: Vec<String> = s.statuses.iter().map(|st| format!("[{}]", st.label)).collect();
            let w = labels.iter().map(|l| l.chars().count()).max().unwrap_or(0);
            for (label, st) in labels.iter().zip(&s.statuses) {
                out.push(format!("  {label:<w$}   {} responses", st.count));
            }
        }
        if !s.errors.is_empty() {
            out.push("\nError distribution:".into());
            for (message, n) in &s.errors {
                out.push(format!("  [{n}]   {message}"));
            }
        }
        Some(out.join("\n"))
    }
}

/// One CSV row: `time_ms,step,status,latency_ms,bytes,error`.
#[derive(Clone, Debug, PartialEq)]
pub struct CsvRow {
    /// Since the run started.
    pub time_ms: f64,
    pub step: String,
    pub status: String,
    pub latency_ms: f64,
    /// Unknown when the transport doesn't report it.
    pub bytes: Option<u64>,
    pub error: String,
}

pub const CSV_HEADER: &str = "time_ms,step,status,latency_ms,bytes,error";

/// CSV text from rows (quoted where needed).
pub fn to_csv(rows: &[CsvRow]) -> String {
    let mut out = String::from(CSV_HEADER);
    out.push('\n');
    for r in rows {
        out.push_str(&format!(
            "{},{},{},{},{},{}\n",
            r.time_ms.round(),
            csv_field(&r.step),
            csv_field(&r.status),
            (r.latency_ms * 10.0).round() / 10.0,
            r.bytes.map(|b| b.to_string()).unwrap_or_default(),
            csv_field(&r.error)
        ));
    }
    out
}

/// A functional run as CSV rows: one per case, in the order they ran.
pub fn test_csv_rows(run: &TestRun) -> Vec<CsvRow> {
    let mut t = 0.0;
    run.cases
        .iter()
        .map(|c| {
            let at = t;
            t += c.duration_ms;
            let error = match (&c.error, c.assertions.iter().find(|a| !a.passed)) {
                (Some(e), _) => e.clone(),
                (None, Some(a)) => format!("expected {}, got {}", a.description, a.actual),
                (None, None) if c.outcome == CaseOutcome::Skipped => "skipped".into(),
                _ => String::new(),
            };
            let step = if run.iterations > 1 {
                format!("{} #{}", c.request_name, c.iteration)
            } else {
                c.request_name.clone()
            };
            CsvRow {
                time_ms: at,
                step,
                status: c.status.clone(),
                latency_ms: c.duration_ms,
                // The report keeps a piece of a failed body, not its size.
                bytes: None,
                error,
            }
        })
        .collect()
}

fn csv_field(s: &str) -> String {
    // Excel runs a cell that starts like a formula; `'` makes it text.
    let s = &match s.chars().next() {
        Some('=' | '+' | '-' | '@' | '\t' | '\r') => format!("'{s}"),
        _ => s.to_string(),
    };
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

fn outcome(o: CaseOutcome) -> &'static str {
    match o {
        CaseOutcome::Passed => "passed",
        CaseOutcome::Failed => "failed",
        CaseOutcome::Skipped => "skipped",
    }
}

/// "Errors were 1.2%, above the 1% limit. 84 requests got 429 Too Many
/// Requests and 36 got 503 Service Unavailable. Latency passed."
const NO_CALL_FINISHED: &str = "No call finished before the test ended, so there is nothing to judge.";

fn load_reason(run: &LoadRun, limits: &[LimitCheck]) -> String {
    if let Some(e) = &run.error {
        return format!("The test couldn't start: {e}");
    }
    let s = &run.summary;
    if run.cancelled {
        return format!("Stopped after {} requests.", thousands(s.count));
    }
    if s.count == 0 {
        return NO_CALL_FINISHED.into();
    }
    let mut parts = Vec::new();
    for l in limits.iter().filter(|l| !l.pass) {
        parts.push(match l.metric {
            "error_pct" => format!(
                "Errors were {}, above the {} limit.",
                l.actual_label,
                crate::loadtest::limit_label(l.max)
            ),
            "avg_ms" => format!("Average latency was {}, above the {} ms limit.", l.actual_label, l.max),
            "p99_ms" => format!("p99 latency was {}, above the {} ms limit.", l.actual_label, l.max),
            _ => format!("p95 latency was {}, above the {} ms limit.", l.actual_label, l.max),
        });
    }
    // What went wrong, when a limit failed: "84 requests got 429 Too Many
    // Requests and 36 got 503 Service Unavailable."
    if limits.iter().any(|l| !l.pass) {
        let bad: Vec<String> = s
            .statuses
            .iter()
            .filter(|c| !c.ok)
            .take(3)
            .enumerate()
            .map(|(i, c)| {
                let what = if i == 0 { " requests" } else { "" };
                format!("{}{what} got {}", thousands(c.count), c.label)
            })
            .collect();
        if let Some((last, rest)) = bad.split_last() {
            parts.push(if rest.is_empty() {
                format!("{last}.")
            } else {
                format!("{} and {last}.", rest.join(", "))
            });
        }
    }
    for l in limits.iter().filter(|l| l.pass) {
        parts.push(match l.metric {
            "error_pct" => format!("Errors passed ({}).", l.actual_label),
            "avg_ms" => format!("Average latency passed ({}).", l.actual_label),
            "p99_ms" => format!("p99 latency passed ({}).", l.actual_label),
            _ => format!("p95 latency passed ({}).", l.actual_label),
        });
    }
    if parts.is_empty() {
        format!(
            "{} requests, {} failed. No pass limits were set.",
            thousands(s.count),
            pct_label(s.error_pct())
        )
    } else {
        parts.join(" ")
    }
}

/// `oha -n 10000 -c 50 -m POST 'https://staging…/v1/sessions'`: the load
/// settings only, no headers or body, the host shortened.
fn safe_command(run: &LoadRun) -> String {
    let c = &run.config;
    let stop = match c.stop {
        StopWhen::Requests(n) => format!("-n {n}"),
        StopWhen::Seconds(s) => format!("-z {s}s"),
    };
    let host = short_host(&run.host);
    if let Some(call) = run.target.strip_prefix("RPC ") {
        let rate = c.rate.map(|r| format!(" --rps {r}")).unwrap_or_default();
        format!(
            "ghz --call {} {stop} -c {}{rate} --connections {} {host}",
            call.replace('/', "."),
            c.concurrency,
            c.connection_count()
        )
    } else {
        let (method, path) = run.target.split_once(' ').unwrap_or(("GET", run.target.as_str()));
        let rate = c.rate.map(|r| format!(" -q {r}")).unwrap_or_default();
        let m = if method == "GET" {
            String::new()
        } else {
            format!(" -m {method}")
        };
        let scheme = if run.scheme.is_empty() {
            "https"
        } else {
            run.scheme.as_str()
        };
        format!("oha {stop} -c {}{rate}{m} '{scheme}://{host}{path}'", c.concurrency)
    }
}

/// `staging.api.example.com` → `staging…`; `localhost:8080` stays.
pub fn short_host(host: &str) -> String {
    let host = host
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .split('/')
        .next()
        .unwrap_or_default();
    let (name, _port) = host.split_once(':').unwrap_or((host, ""));
    match name.split_once('.') {
        Some((first, _)) if name.parse::<std::net::IpAddr>().is_err() => format!("{first}…"),
        _ => host.to_string(),
    }
}

/// `10,000`.
pub fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// A name as a file name: characters file systems refuse become `-`.
pub fn safe_file_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() {
                '-'
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.');
    if trimmed.is_empty() {
        "Funnel Report".into()
    } else {
        trimmed.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loadtest::{Limits, LoadRunId, LoadTest, LoadTestId, StatusCount, Tick};

    fn load_run() -> LoadRun {
        let mut config: LoadTest = serde_json::from_value(serde_json::json!({
            "id": LoadTestId::new(), "name": "Create session", "collection": crate::CollectionId::new(),
            "request": crate::RequestId::new(), "stop": {"requests": 10000}, "concurrency": 50, "timeout_secs": 20
        }))
        .unwrap();
        config.limits = Limits {
            avg_ms: Some(3000),
            p95_ms: Some(300),
            error_pct: Some(1.0),
            ..Default::default()
        };
        LoadRun {
            id: LoadRunId::new(),
            test: config.id,
            name: "Create session".into(),
            number: 1,
            started_at: "2026-10-30T09:59:00Z".parse().unwrap(),
            environment: Some("Staging".into()),
            target: "POST /v1/sessions".into(),
            host: "staging.api.example.com".into(),
            scheme: "https".into(),
            command: String::new(),
            config,
            summary: LoadSummary {
                count: 10_000,
                failed: 120,
                duration_ms: 21_400.0,
                rps: 467.3,
                avg_ms: 84.2,
                fastest_ms: 9.0,
                slowest_ms: 1210.0,
                percentiles: vec![(50, 71.0), (95, 212.0), (99, 498.0)],
                histogram: vec![(12.0, 140), (40.0, 2210)],
                statuses: vec![
                    StatusCount {
                        label: "200 OK".into(),
                        ok: true,
                        count: 9880,
                    },
                    StatusCount {
                        label: "429 Too Many Requests".into(),
                        ok: false,
                        count: 84,
                    },
                    StatusCount {
                        label: "503 Service Unavailable".into(),
                        ok: false,
                        count: 36,
                    },
                ],
                errors: vec![("429 rate limit exceeded".into(), 84)],
                timeline: vec![Tick {
                    calls: 450,
                    failed: 5,
                    p95_ms: 200.0,
                    p99_ms: Some(260.0),
                    error: None,
                }],
                samples: Vec::new(),
            },
            cancelled: false,
            error: None,
            not_saved: None,
        }
    }

    #[test]
    fn a_run_where_no_call_finished_fails_everywhere() {
        let mut run = load_run();
        run.summary = LoadSummary::default();
        let r = Report::from_load(&run);
        assert_eq!(r.verdict, Verdict::Failed);
        assert_eq!(r.reason, NO_CALL_FINISHED);
        assert!(!run.passed());
        assert_eq!(run.headline(), "Failed · no call finished");
    }

    #[test]
    fn limits_of_a_run_that_measured_nothing_are_not_judged() {
        let mut run = load_run();
        run.summary = LoadSummary::default();
        run.error = Some("connection refused".into());
        let r = Report::from_load(&run);
        assert_eq!(r.verdict, Verdict::NotStarted);
        assert_eq!(r.limits.len(), 3, "the limits that were set are still listed");
        assert!(r
            .limits
            .iter()
            .all(|l| !l.measured && !l.pass && l.actual_label == "not measured"));
        let j = r.to_json("1.0");
        assert!(j["limits"][0]["actual"].is_null() && j["limits"][0]["pass"] == false);
        // A run that measured something is judged as before.
        assert!(Report::from_load(&load_run()).limits.iter().all(|l| l.measured));
    }

    #[test]
    fn a_failed_load_run_says_why_in_plain_words() {
        let r = Report::from_load(&load_run());
        assert_eq!(r.verdict, Verdict::Failed);
        assert_eq!(r.title(), "Funnel Report - Load Test");
        assert_eq!(
            r.reason,
            "Errors were 1.2%, above the 1% limit. 84 requests got 429 Too Many Requests and 36 got 503 Service \
             Unavailable. Average latency passed (84 ms). p95 latency passed (212 ms)."
        );
        assert_eq!(r.limits.len(), 3);
        assert_eq!(r.limits[0].metric, "avg_ms");
        assert!(r.limits[0].pass && r.limits[1].pass && !r.limits[2].pass);
    }

    #[test]
    fn the_saved_command_is_used_whole() {
        let mut run = load_run();
        run.command = "oha \\\n-n 10000 -c 50 \\\n-H 'Authorization: ••••' \\\n-d '{\"a\":1}' \\\n'https://x/y'".into();
        let r = Report::from_load(&run);
        let ReportBody::Load { command, .. } = &r.body else {
            panic!()
        };
        assert_eq!(command.as_deref(), Some(run.command.as_str()));
        assert_eq!(
            r.to_json("1").get("command").and_then(|c| c.as_str()),
            Some(run.command.as_str())
        );
    }

    #[test]
    fn the_command_has_no_full_host_headers_or_body() {
        let r = Report::from_load(&load_run());
        let ReportBody::Load { command, .. } = &r.body else {
            panic!()
        };
        assert_eq!(
            command.as_deref(),
            Some("oha -n 10000 -c 50 -m POST 'https://staging…/v1/sessions'")
        );
        assert_eq!(short_host("localhost:8080"), "localhost:8080");
        assert_eq!(short_host("10.0.0.5:50051"), "10.0.0.5:50051");
        assert_eq!(short_host("https://api.shop.io/x"), "api…");
    }

    #[test]
    fn json_follows_the_documented_shape() {
        let j = Report::from_load(&load_run()).to_json("1.2.4");
        assert_eq!(j["kind"], "load_test");
        assert_eq!(j["verdict"], "failed");
        assert_eq!(j["summary"]["requests"], 10_000);
        assert_eq!(j["summary"]["duration_s"], 21.4);
        assert_eq!(j["percentiles_ms"]["p95"], 212.0);
        assert_eq!(j["status_codes"]["429 Too Many Requests"], 84);
        assert_eq!(j["limits"][0]["metric"], "avg_ms");
        assert_eq!(j["limits"][2]["metric"], "error_pct");
        assert_eq!(j["limits"][2]["pass"], false);
        assert_eq!(j["environment"], "Staging");
        assert!(
            !j.to_string().contains("staging.api.example.com"),
            "the full host never shows"
        );
    }

    #[test]
    fn file_names_and_csv_are_safe() {
        let mut run = load_run();
        run.name = "Create/session: v2?".into();
        let name = Report::from_load(&run).file_name("pdf");
        assert!(name.starts_with("Funnel Report - Load Test - Create-session- v2- - "));
        assert!(name.ends_with(".pdf"));
        // A name longer than a file name may be is cut, at a whole character.
        run.name = "é".repeat(300);
        let name = Report::from_load(&run).file_name("html");
        assert!(
            name.len() < 200 && name.contains(&"é".repeat(60)) && name.ends_with(".html"),
            "{name}"
        );
        let csv = to_csv(&[CsvRow {
            time_ms: 12.4,
            step: "Create, session".into(),
            status: "503".into(),
            latency_ms: 41.26,
            bytes: None,
            error: "said \"no\"".into(),
        }]);
        assert_eq!(
            csv,
            "time_ms,step,status,latency_ms,bytes,error\n12,\"Create, session\",503,41.3,,\"said \"\"no\"\"\"\n"
        );
        assert_eq!(csv_field("=HYPERLINK(1)"), "'=HYPERLINK(1)");
        assert_eq!(csv_field("Get user"), "Get user");
        assert_eq!(thousands(1234567), "1,234,567");
    }

    #[test]
    fn csv_counts_iterations_as_the_screen_does() {
        let answer = Err(crate::RequestError::Cancelled);
        let case =
            |n| crate::testing::CaseResult::from_response(0, n, "Get user", "GET", &[], &Default::default(), &answer);
        let run = TestRun {
            id: crate::testing::RunId::new(),
            suite: crate::testing::SuiteId::new(),
            suite_name: "s".into(),
            number: 1,
            started_at: Utc::now(),
            duration_ms: 1.0,
            environment: None,
            iterations: 2,
            cases: vec![case(1), case(2)],
            cancelled: false,
        };
        let steps: Vec<String> = test_csv_rows(&run).into_iter().map(|r| r.step).collect();
        assert_eq!(steps, ["Get user #1", "Get user #2"]);
    }

    #[test]
    fn the_file_name_follows_the_pattern() {
        let run = load_run();
        let stamp = run.started_at.with_timezone(&Local).format("%Y-%m-%d %H%M").to_string();
        let r = Report::from_load(&run);
        assert_eq!(
            r.file_name("pdf"),
            format!("Funnel Report - Load Test - Create session - {stamp}.pdf")
        );
        assert_eq!(
            r.file_name("json"),
            format!("Funnel Report - Load Test - Create session - {stamp}.json")
        );
        assert!(stamp.len() == 15 && stamp.as_bytes()[10] == b' ', "YYYY-MM-DD HHmm");
        assert_eq!(safe_file_name("a/b\\c:d*e?f\"g<h>i|j"), "a-b-c-d-e-f-g-h-i-j");
        assert_eq!(safe_file_name("  ..  "), "Funnel Report");
    }

    #[test]
    fn the_reason_names_the_error_limit_as_typed() {
        let mut run = load_run();
        run.config.limits.error_pct = Some(1.15);
        let r = Report::from_load(&run);
        assert!(
            r.reason.starts_with("Errors were 1.20%, above the 1.15% limit."),
            "{}",
            r.reason
        );
        assert_eq!(r.limits.last().unwrap().label, "errors ≤ 1.15%");
    }

    #[test]
    fn the_terminal_text_reads_like_ghz() {
        let mut run = load_run();
        run.command = "oha \\\n-n 10000".into();
        run.summary.histogram = vec![(9.5, 1), (12.0, 20), (1210.0, 0)];
        let text = Report::from_load(&run).terminal_text().unwrap();
        assert!(
            text.starts_with("❯ oha \\\n-n 10000\n\nSummary:\n  Count:        10000\n"),
            "{text}"
        );
        let bars = [
            "  9.500    [1]  |∎∎".to_string(),
            format!("  12.000   [20] |{}", "∎".repeat(40)),
            "  1210.000 [0]  |".to_string(),
        ];
        assert!(text.contains(&bars.join("\n")), "{text}");
        assert!(text.contains("\nLatency distribution:\n"), "{text}");
        assert!(text.contains("\nStatus code distribution:\n  ["), "{text}");
        run.summary = Default::default();
        assert_eq!(Report::from_load(&run).terminal_text(), None, "nothing was sent");
    }

    #[test]
    fn the_chat_summary_is_short() {
        let text = Report::from_load(&load_run()).summary_text();
        assert_eq!(text.lines().count(), 4);
        assert!(text.starts_with("Funnel Report - Load Test · Create session #1\nFAILED: Errors were 1.2%"));
        assert!(text.contains("10,000 requests in 21.4 s"));
        assert!(text.contains(" · p95 212 ms · p99 "));
    }
}
