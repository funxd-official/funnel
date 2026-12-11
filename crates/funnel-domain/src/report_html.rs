//! The HTML test report: one page that opens in any browser, offline. The
//! same sections as the PDF, with charts you can hover (or read as a
//! table), light and dark colors that follow the computer, and a light,
//! watermarked page when printed. Everything is inside the file: styles,
//! the inline SVG charts and a few lines of script. Fonts come from the
//! computer (IBM Plex Sans and JetBrains Mono when installed), so the file
//! stays small enough to send in a chat.
//!
//! Every text from the run is escaped: names, messages and the command are
//! shown, never run.

use crate::loadtest::{latency_within, pct_label, LoadSummary};
use crate::report::{thousands, LimitCheck, Report, ReportBody, ReportKind, StepLine, Verdict};
use crate::response::format_ms;
use crate::testing::CaseOutcome;
use chrono::{Local, Offset};
use std::fmt::Write;

/// The FXD mark (also drawn by the PDF), in its 1932 px drawing.
pub const FXD_PATHS: [&str; 5] = [
    "M453 595 L757 595 L871 737 L582 737 L582 921 L820 921 L869 987 L826 1047 L582 1047 L582 1382 L453 1382 Z",
    "M776 595 L1260 595 C1330 603 1410 630 1460 660 C1540 705 1586 830 1586 990 C1586 1150 1540 1260 1470 1310 \
     C1390 1365 1280 1380 1237 1380 L806 1380 L878 1273 L981 1131 L1022 1192 L1047 1235 L1225 1238 \
     C1300 1238 1390 1190 1420 1120 C1450 1060 1445 1000 1437 960 C1425 880 1390 810 1330 770 \
     C1280 742 1240 735 1210 735 L1044 735 L1027 765 L979 845 Z",
    "M733 757 L876 757 L980 878 L981 1095 L898 990 Z",
    "M898 990 L981 1095 L780 1373 L624 1374 Z",
    "M981 878 L1061 757 L1211 758 L1063 987 L1220 1213 L1061 1212 L981 1095 Z",
];

/// The report as one HTML file.
pub fn render(r: &Report, funnel_version: &str) -> String {
    let mut body = String::new();
    hero(&mut body, r);
    match &r.body {
        ReportBody::Load {
            summary,
            config,
            command,
        } => load(&mut body, r, summary, config, command.as_deref()),
        ReportBody::Scenario { .. } => scenario(&mut body, r),
    }
    let kind = match r.kind {
        ReportKind::LoadTest => "Load test report",
        ReportKind::ScenarioTest => "Scenario test report",
    };
    format!(
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <title>{title}</title>\n<style>{css}</style>\n</head>\n<body>\n\
         <div class=\"wm\" aria-hidden=\"true\"></div>\n\
         <header class=\"top\"><div class=\"wrap bar\">\
         <span class=\"brand\">{funnel}Funnel</span><span class=\"sep\" aria-hidden=\"true\"></span>\
         <span class=\"muted\">{kind}</span><span class=\"grow\"></span>\
         <span class=\"no-print tools\"><button class=\"btn\" id=\"theme\" type=\"button\">Dark</button>\
         <button class=\"btn\" id=\"print\" type=\"button\" aria-label=\"Print or save as PDF\">Print</button></span>\
         </div></header>\n<main class=\"wrap\">\n{body}\
         <footer class=\"foot\"><span class=\"made\">Made by Funnel {version} ·\
         <span class=\"made\">{fxd}FUNXD</span>· one file, opens without internet</span>\
         <span>Secrets and variable values are left out</span></footer>\n</main>\n\
         <script>{script}</script>\n</body>\n</html>\n",
        title = esc(&format!("{} #{} · {}", r.name, r.run, r.title())),
        css = css(),
        funnel = FUNNEL_MARK,
        version = esc(funnel_version),
        fxd = fxd_mark(),
        script = SCRIPT,
    )
}

// ---------------------------------------------------------------- top

fn hero(out: &mut String, r: &Report) {
    let (class, icon) = match r.verdict {
        Verdict::Passed => ("ok", ICON_OK),
        Verdict::Failed => ("err", ICON_X),
        Verdict::Stopped | Verdict::NotStarted => ("dim", ICON_DASH),
    };
    let _ = write!(
        out,
        "<section class=\"hero\"><div class=\"title\"><h1>{} <span class=\"muted light\">#{}</span></h1>\
         <span class=\"chip {class}\">{icon}{}</span></div><p class=\"reason\">{}</p><div class=\"meta\">",
        esc(&r.name),
        r.run,
        r.verdict.label(),
        esc(&r.reason),
    );
    if r.kind == ReportKind::LoadTest {
        let _ = write!(out, "<span>{}</span>", target(&r.target));
    }
    let _ = write!(
        out,
        "<span>Environment <b>{}</b></span>",
        esc(r.environment.as_deref().unwrap_or("none"))
    );
    if let ReportBody::Scenario { iterations, .. } = &r.body {
        let _ = write!(
            out,
            "<span>{iterations} iteration{}</span>",
            if *iterations == 1 { "" } else { "s" }
        );
    }
    let offset = r.started_at.with_timezone(&Local).offset().fix().local_minus_utc();
    let _ = write!(
        out,
        "<span>{} ({})</span><span>Took <b>{}</b></span></div></section>",
        esc(&r.when()),
        zone(offset),
        format_ms(r.duration_ms)
    );
    out.push('\n');
}

/// `POST /v1/sessions` with the method set apart; anything else as it is.
fn target(t: &str) -> String {
    match t.split_once(' ') {
        Some((method, rest)) if !method.is_empty() && method.chars().all(|c| c.is_ascii_uppercase()) => {
            format!("<span class=\"method\">{}</span> {}", esc(method), esc(rest))
        }
        _ => esc(t),
    }
}

/// `UTC+7`, `UTC+5:30`, `UTC-3`, `UTC`: the offset the run's time is shown in.
fn zone(offset_secs: i32) -> String {
    if offset_secs == 0 {
        return "UTC".into();
    }
    let sign = if offset_secs < 0 { '-' } else { '+' };
    let (h, m) = (offset_secs.abs() / 3600, offset_secs.abs() % 3600 / 60);
    if m == 0 {
        format!("UTC{sign}{h}")
    } else {
        format!("UTC{sign}{h}:{m:02}")
    }
}

fn stats(out: &mut String, items: &[(&str, String, bool)]) {
    out.push_str("<section class=\"stats\" aria-label=\"Summary\">");
    for (label, value, bad) in items {
        let _ = write!(
            out,
            "<div><span class=\"muted small\">{label}</span><span class=\"num big{}\">{}</span></div>",
            if *bad { " bad" } else { "" },
            esc(value)
        );
    }
    out.push_str("</section>\n");
}

// ---------------------------------------------------------------- load test

fn load(out: &mut String, r: &Report, s: &LoadSummary, config: &[(String, String)], command: Option<&str>) {
    limits(out, &r.limits);
    stats(
        out,
        &[
            ("Requests", thousands(s.count), false),
            ("Total time", format_ms(s.duration_ms), false),
            ("Requests / s", format!("{}", s.rps.round()), false),
            ("Average", format_ms(s.avg_ms), false),
            ("Fastest", format_ms(s.fastest_ms), false),
            ("Slowest", format_ms(s.slowest_ms), false),
        ],
    );
    let p95 = r.limit("p95_ms");
    let p99 = r.limit("p99_ms");
    if !s.timeline.is_empty() {
        timeline(out, s, p95, p99);
    }
    if !s.histogram.is_empty() || !s.percentiles.is_empty() {
        out.push_str("<div class=\"row\">");
        if !s.histogram.is_empty() {
            let marks: Vec<(String, f64)> = r
                .limits
                .iter()
                .filter(|l| l.metric.ends_with("_ms"))
                .map(|l| (l.label.clone(), l.max))
                .collect();
            let _ = write!(
                out,
                "<section class=\"card wide\"><h2>Response time histogram</h2>{}</section>",
                histogram(&s.histogram, s.fastest_ms, &marks)
            );
        }
        if !s.percentiles.is_empty() {
            percentiles(out, s, p95, p99);
        }
        out.push_str("</div>\n");
    }
    if !s.statuses.is_empty() || !s.errors.is_empty() {
        out.push_str("<div class=\"row\">");
        if !s.statuses.is_empty() {
            statuses(out, s);
        }
        if !s.errors.is_empty() {
            out.push_str(
                "<section class=\"card\"><h2>Top errors</h2><div class=\"scroll\"><table class=\"t\">\
                 <thead><tr><th scope=\"col\">Message</th><th scope=\"col\" class=\"n\">Calls</th></tr></thead><tbody>",
            );
            for (message, n) in &s.errors {
                let _ = write!(
                    out,
                    "<tr><td>{}</td><td class=\"n\">{}</td></tr>",
                    esc(message),
                    thousands(*n)
                );
            }
            out.push_str("</tbody></table></div></section>");
        }
        out.push_str("</div>\n");
    }
    out.push_str(
        "<section class=\"card\"><h2>Test config</h2><div class=\"scroll\"><table class=\"t\">\
         <thead><tr><th scope=\"col\">Setting</th><th scope=\"col\">Value</th></tr></thead><tbody>",
    );
    for (k, v) in config {
        let _ = write!(out, "<tr><td class=\"soft\">{}</td><td>{}</td></tr>", esc(k), esc(v));
    }
    out.push_str("</tbody></table></div>");
    if let Some(command) = command {
        let _ = write!(
            out,
            "<div class=\"cmdhead\"><span class=\"soft\">Run it again</span>\
             <button class=\"btn no-print\" id=\"copy\" type=\"button\">Copy</button></div>\
             <pre id=\"cmd\">{}</pre>",
            esc(command)
        );
    }
    out.push_str("</section>\n");
}

fn limits(out: &mut String, limits: &[LimitCheck]) {
    if limits.is_empty() {
        out.push_str("<p class=\"soft\">Pass limits: none set</p>\n");
        return;
    }
    out.push_str("<section class=\"limits\" aria-label=\"Pass limits\">");
    for l in limits {
        let (class, icon, word, tone) = match (l.measured, l.pass) {
            (false, _) => ("", ICON_DASH, "Not judged", ""),
            (true, true) => ("", ICON_OK, "Pass", "ok"),
            (true, false) => (" fail", ICON_X, "Fail", "err"),
        };
        let _ = write!(
            out,
            "<div class=\"card limit{class}\"><span class=\"lhead\"><span class=\"muted small\">{}</span>\
             <span class=\"verdict {tone}\">{icon}{word}</span></span><span class=\"num big{}\">{}</span></div>",
            esc(&l.label),
            if l.measured { "" } else { " muted" },
            esc(&l.actual_label),
        );
    }
    out.push_str("</section>\n");
}

fn timeline(out: &mut String, s: &LoadSummary, p95: Option<f64>, p99: Option<f64>) {
    let calls: Vec<f64> = s.timeline.iter().map(|t| t.calls as f64).collect();
    let lines = s.latency_timelines(p95, p99);
    out.push_str(
        "<section class=\"card\"><div class=\"cardhead\"><h2>Second by second</h2>\
         <span class=\"seg no-print\" role=\"group\" aria-label=\"Show as\">\
         <button type=\"button\" data-view=\"charts\" aria-pressed=\"true\">Charts</button>\
         <button type=\"button\" data-view=\"table\" aria-pressed=\"false\">Table</button></span></div>\
         <div id=\"charts\" class=\"charts\">",
    );
    let _ = write!(
        out,
        "<figure><figcaption>Requests per second</figcaption>{}</figure>",
        bar_chart(&calls, "requests")
    );
    for (p, limit, values) in &lines {
        let caption = match limit {
            Some(l) => format!("p{p} latency, with the {} limit", format_ms(*l)),
            None => format!("p{p} latency"),
        };
        let _ = write!(
            out,
            "<figure><figcaption>{caption}</figcaption>{}</figure>",
            line_chart(values, *limit, &format!("p{p}"))
        );
    }
    out.push_str("</div><div id=\"table\" class=\"scroll\" hidden><table class=\"t\"><thead><tr>");
    out.push_str("<th scope=\"col\">Second</th><th scope=\"col\" class=\"n\">Requests</th><th scope=\"col\" class=\"n\">Failed</th>");
    for (p, _, _) in &lines {
        let _ = write!(out, "<th scope=\"col\" class=\"n\">p{p}</th>");
    }
    out.push_str("</tr></thead><tbody>");
    for (i, t) in s.timeline.iter().enumerate() {
        let _ = write!(
            out,
            "<tr><td>{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td>",
            i + 1,
            thousands(t.calls),
            thousands(t.failed)
        );
        for (_, limit, values) in &lines {
            let v = values.get(i).copied().unwrap_or(0.0);
            let bad = limit.is_some_and(|l| !under(v, l));
            let _ = write!(
                out,
                "<td class=\"n{}\">{}</td>",
                if bad { " bad" } else { "" },
                format_ms(v)
            );
        }
        out.push_str("</tr>");
    }
    out.push_str("</tbody></table></div></section>\n");
}

/// The same rule as the pass limits: a value passes below its limit.
fn under(ms: f64, limit: f64) -> bool {
    latency_within(ms, limit as u32)
}

fn percentiles(out: &mut String, s: &LoadSummary, p95: Option<f64>, p99: Option<f64>) {
    // Percentiles with a limit are marked; with none, p95 as in the PDF.
    let marked = |p: u8| matches!((p, p95, p99), (95, Some(_), _) | (99, _, Some(_)) | (95, None, None));
    out.push_str(
        "<section class=\"card\"><h2>Latency percentiles</h2><table class=\"t\">\
         <thead><tr><th scope=\"col\">Percentile</th><th scope=\"col\" class=\"n\">Time</th></tr></thead><tbody>",
    );
    for (p, v) in &s.percentiles {
        let limit = match p {
            95 => p95,
            99 => p99,
            _ => None,
        };
        let bad = limit.is_some_and(|l| !under(*v, l));
        let strong = if marked(*p) { " class=\"strong\"" } else { "" };
        let _ = write!(
            out,
            "<tr{strong}><th scope=\"row\">p{p}</th><td class=\"n{}\">{}</td></tr>",
            if bad { " bad" } else { "" },
            format_ms(*v)
        );
    }
    out.push_str("</tbody></table></section>");
}

fn statuses(out: &mut String, s: &LoadSummary) {
    let total: u64 = s.statuses.iter().map(|st| st.count).sum::<u64>().max(1);
    let _ = write!(
        out,
        "<section class=\"card wide\"><h2>Status codes <span class=\"muted light\">· errors {}</span></h2>\
         <div class=\"scroll\"><table class=\"t\"><thead><tr><th scope=\"col\">Status</th>\
         <th scope=\"col\" class=\"n\">Calls</th><th scope=\"col\" class=\"share\">Share</th></tr></thead><tbody>",
        pct_label(s.error_pct())
    );
    for st in &s.statuses {
        let share = st.count as f64 * 100.0 / total as f64;
        let _ = write!(
            out,
            "<tr><td><span class=\"status {}\">{}{}</span></td><td class=\"n\">{}</td>\
             <td><span class=\"sharebar\"><span class=\"track\"><span style=\"width:{:.1}%\"></span></span>\
             <span class=\"num small soft\">{}</span></span></td></tr>",
            if st.ok { "ok" } else { "err" },
            if st.ok { ICON_OK } else { ICON_X },
            esc(&st.label),
            thousands(st.count),
            share,
            pct_label(share),
        );
    }
    out.push_str("</tbody></table></div></section>");
}

// ---------------------------------------------------------------- charts

/// Plot area of every chart, in its 520 × 170 drawing.
const X0: f64 = 40.0;
const X1: f64 = 512.0;
const BASE: f64 = 130.0;
const TOP: f64 = 24.0;

/// 1, 2 or 5 times a power of ten, at or above `v`.
fn nice_max(v: f64) -> f64 {
    if v <= 0.0 || !v.is_finite() {
        return 1.0;
    }
    let p = 10f64.powf(v.log10().floor());
    [1.0, 2.0, 5.0, 10.0]
        .into_iter()
        .map(|m| m * p)
        .find(|m| *m >= v)
        .unwrap_or(10.0 * p)
}

fn y_of(v: f64, max: f64) -> f64 {
    BASE - v / max * (BASE - TOP)
}

/// A number on an axis or in a tooltip: whole when it is, else as few
/// decimals as tell it apart (two below 1).
fn num(v: f64) -> String {
    if v.fract() == 0.0 {
        format!("{v:.0}")
    } else if v.abs() < 1.0 {
        format!("{v:.2}")
    } else {
        format!("{v:.1}")
    }
}

fn svg_open(label: &str) -> String {
    format!(
        "<div class=\"chart\"><svg viewBox=\"0 0 520 170\" width=\"100%\" role=\"img\" aria-label=\"{}\">",
        esc(label)
    )
}

/// Grid at 0, half and the top, labelled on the left.
fn y_axis(max: f64) -> String {
    let mut s = String::new();
    for v in [0.0, max / 2.0, max] {
        let y = y_of(v, max);
        let class = if v == 0.0 { "axis" } else { "grid" };
        let _ = write!(
            s,
            "<line class=\"{class}\" x1=\"{X0}\" y1=\"{y:.1}\" x2=\"{X1}\" y2=\"{y:.1}\"></line>\
             <text class=\"lbl\" x=\"{}\" y=\"{:.1}\" text-anchor=\"end\">{}</text>",
            X0 - 8.0,
            y + 4.0,
            num(v)
        );
    }
    s
}

/// Second numbers under the plot, about a dozen at most.
fn x_labels(n: usize) -> String {
    let mut s = String::new();
    let slot = (X1 - X0) / n as f64;
    let every = n.div_ceil(12).max(1);
    for i in (0..n).filter(|i| i % every == 0) {
        let _ = write!(
            s,
            "<text class=\"lbl\" x=\"{:.1}\" y=\"148\" text-anchor=\"middle\">{}</text>",
            X0 + slot * (i as f64 + 0.5),
            i + 1
        );
    }
    s.push_str("<text class=\"lbl\" x=\"276\" y=\"166\" text-anchor=\"middle\">second</text>");
    s
}

/// A bar standing on the baseline, its top corners rounded when it's wide enough.
fn bar(x: f64, w: f64, h: f64) -> String {
    let y = BASE - h;
    let r = 4f64.min(h / 2.0).min(w / 2.0);
    if r < 1.0 {
        return format!("M{x:.1} {BASE}V{y:.1}H{:.1}V{BASE}Z", x + w);
    }
    format!(
        "M{x:.1} {BASE}V{:.1}Q{x:.1} {y:.1} {:.1} {y:.1}H{:.1}Q{:.1} {y:.1} {:.1} {:.1}V{BASE}Z",
        y + r,
        x + r,
        x + w - r,
        x + w,
        x + w,
        y + r
    )
}

fn bar_chart(values: &[f64], unit: &str) -> String {
    let max = nice_max(values.iter().copied().fold(0.0, f64::max));
    let slot = (X1 - X0) / values.len() as f64;
    let w = (slot * 0.66).max(1.0);
    let mut s = svg_open(&format!("Requests per second over {} seconds", values.len()));
    s.push_str(&y_axis(max));
    for (i, v) in values.iter().enumerate() {
        let x = X0 + slot * i as f64 + (slot - w) / 2.0;
        let _ = write!(
            s,
            "<path class=\"s\" d=\"{}\"><title>Second {}: {} {unit}</title></path>",
            bar(x, w, (v / max * (BASE - TOP)).max(0.0)),
            i + 1,
            num(*v)
        );
    }
    s.push_str(&x_labels(values.len()));
    s.push_str("</svg></div>");
    s
}

fn line_chart(values: &[f64], limit: Option<f64>, name: &str) -> String {
    let top = values.iter().copied().fold(limit.unwrap_or(0.0), f64::max);
    let max = nice_max(top);
    let slot = (X1 - X0) / values.len() as f64;
    let over = limit.map_or(0, |l| values.iter().filter(|v| !under(**v, l)).count());
    let label = match limit {
        Some(l) => format!(
            "{name} latency per second; {over} of {} seconds at or above {}",
            values.len(),
            format_ms(l)
        ),
        None => format!("{name} latency per second"),
    };
    let mut s = svg_open(&label);
    s.push_str(&y_axis(max));
    if let Some(l) = limit {
        let y = y_of(l, max);
        let _ = write!(
            s,
            "<line class=\"lim\" x1=\"{X0}\" y1=\"{y:.1}\" x2=\"{X1}\" y2=\"{y:.1}\"></line>\
             <text class=\"liml\" x=\"{}\" y=\"{:.1}\">limit {}</text>",
            X0 + 8.0,
            y - 6.0,
            format_ms(l)
        );
    }
    let points: Vec<(f64, f64)> = values
        .iter()
        .enumerate()
        .map(|(i, v)| (X0 + slot * (i as f64 + 0.5), y_of(*v, max)))
        .collect();
    let line: Vec<String> = points.iter().map(|(x, y)| format!("{x:.1},{y:.1}")).collect();
    let _ = write!(s, "<polyline class=\"ln\" points=\"{}\"></polyline>", line.join(" "));
    // Dots to hover while they don't crowd; the table has every second.
    if values.len() <= 60 {
        for (i, ((x, y), v)) in points.iter().zip(values).enumerate() {
            let _ = write!(
                s,
                "<circle class=\"dot\" cx=\"{x:.1}\" cy=\"{y:.1}\" r=\"4\"><title>Second {}: {name} {}</title></circle>",
                i + 1,
                format_ms(*v)
            );
        }
    }
    s.push_str(&x_labels(values.len()));
    s.push_str("</svg></div>");
    s
}

/// Buckets `(upper bound ms, calls)` from `start` (the fastest call), with
/// each latency limit marked where it falls.
fn histogram(buckets: &[(f64, u64)], start: f64, limits: &[(String, f64)]) -> String {
    let n = buckets.len();
    let max = nice_max(buckets.iter().map(|(_, c)| *c as f64).fold(0.0, f64::max));
    let slot = (X1 - X0) / n as f64;
    let mut s = svg_open("Response times: calls per time bucket");
    s.push_str(&y_axis(max));
    let mut low = start;
    for (i, (le, count)) in buckets.iter().enumerate() {
        let h = *count as f64 / max * (BASE - TOP);
        let _ = write!(
            s,
            "<path class=\"s\" d=\"{}\"><title>{}–{}: {} calls</title></path>",
            bar(
                X0 + slot * i as f64 + 1.0,
                (slot - 2.0).max(1.0),
                if *count > 0 { h.max(1.5) } else { 0.0 }
            ),
            format_ms(low),
            format_ms(*le),
            thousands(*count)
        );
        low = *le;
    }
    let every = n.div_ceil(6).max(1);
    for (i, (le, _)) in buckets.iter().enumerate().filter(|(i, _)| (i + 1) % every == 0) {
        let x = X0 + slot * (i as f64 + 1.0);
        let _ = write!(
            s,
            "<line class=\"axis\" x1=\"{x:.1}\" y1=\"{BASE}\" x2=\"{x:.1}\" y2=\"{}\"></line>\
             <text class=\"lbl\" x=\"{x:.1}\" y=\"148\" text-anchor=\"middle\">{}</text>",
            BASE + 4.0,
            num(*le)
        );
    }
    for (k, (label, limit)) in limits.iter().enumerate() {
        // Where the limit falls inside its bucket; past the last one, not drawn.
        let Some(i) = buckets.iter().position(|(le, _)| *le >= *limit) else {
            continue;
        };
        let from = if i == 0 { start } else { buckets[i - 1].0 };
        let span = buckets[i].0 - from;
        let frac = if span > 0.0 {
            ((limit - from) / span).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let x = X0 + slot * (i as f64 + frac);
        let ty = TOP + 4.0 + 13.0 * k as f64;
        let (anchor, tx) = if x > 400.0 {
            ("end", x - 6.0)
        } else {
            ("start", x + 6.0)
        };
        let _ = write!(
            s,
            "<line class=\"lim\" x1=\"{x:.1}\" y1=\"{}\" x2=\"{x:.1}\" y2=\"{BASE}\"></line>\
             <text class=\"liml\" x=\"{tx:.1}\" y=\"{ty:.1}\" text-anchor=\"{anchor}\">{}</text>",
            TOP - 6.0,
            esc(label)
        );
    }
    s.push_str(
        "<text class=\"lbl\" x=\"276\" y=\"166\" text-anchor=\"middle\">response time (ms) · bars count calls</text>\
         </svg></div>",
    );
    s
}

// ---------------------------------------------------------------- scenario test

fn scenario(out: &mut String, r: &Report) {
    let ReportBody::Scenario {
        steps,
        failed,
        passed,
        failed_count,
        skipped,
        avg_ms,
        p95_ms,
        variables,
        ..
    } = &r.body
    else {
        return;
    };
    stats(
        out,
        &[
            ("Passed", passed.to_string(), false),
            ("Failed", failed_count.to_string(), *failed_count > 0),
            ("Skipped", skipped.to_string(), false),
            ("Average", format_ms(*avg_ms), false),
            ("p95", format_ms(*p95_ms), false),
            ("Total time", format_ms(r.duration_ms), false),
        ],
    );
    step_table(out, steps);
    if let Some(f) = failed {
        let _ = write!(
            out,
            "<section class=\"card failcard\"><h2>Failed check <span class=\"muted light\">· {}</span></h2>\
             <pre><span class=\"muted\">expected</span>  {}\n<span class=\"muted\">got     </span>  \
             <span class=\"bad\">{}</span></pre></section>\n",
            esc(&f.step),
            esc(&f.expected),
            esc(&f.actual)
        );
    }
    out.push_str("<section class=\"card\"><h2>Variables used</h2>");
    if variables.is_empty() {
        out.push_str("<p class=\"soft\">none</p>");
    } else {
        out.push_str("<div class=\"chips\">");
        for v in variables {
            let _ = write!(out, "<span class=\"num\">{{{{{}}}}}</span>", esc(v));
        }
        out.push_str("</div>");
    }
    out.push_str("<p class=\"muted small\">Names only. Values stay on the computer that ran the test.</p></section>\n");
}

fn step_table(out: &mut String, steps: &[StepLine]) {
    out.push_str(
        "<section class=\"card\"><h2>Steps</h2><div class=\"scroll\"><table class=\"t\"><thead><tr>\
         <th scope=\"col\">#</th><th scope=\"col\">Step</th><th scope=\"col\">Type</th><th scope=\"col\">Status</th>\
         <th scope=\"col\" class=\"n\">Time</th><th scope=\"col\">Result</th></tr></thead><tbody>",
    );
    for (i, st) in steps.iter().enumerate() {
        let (row, result) = match st.outcome {
            CaseOutcome::Passed => ("", format!("<span class=\"verdict ok\">{ICON_OK}Passed</span>")),
            CaseOutcome::Failed => (
                " class=\"failrow\"",
                format!("<span class=\"verdict err\">{ICON_X}Failed</span>"),
            ),
            CaseOutcome::Skipped => (
                " class=\"skip\"",
                format!("<span class=\"verdict\">{ICON_DASH}Skipped</span>"),
            ),
        };
        let skipped = st.outcome == CaseOutcome::Skipped;
        let _ = write!(
            out,
            "<tr{row}><td class=\"muted\">{}</td><td>{}</td><td class=\"num small method\">{}</td>\
             <td class=\"num\">{}</td><td class=\"n\">{}</td><td>{result}</td></tr>",
            i + 1,
            esc(&st.name),
            esc(&st.badge),
            if skipped { "—".into() } else { esc(&st.status) },
            if skipped {
                "—".into()
            } else {
                format_ms(st.duration_ms)
            },
        );
    }
    out.push_str(
        "</tbody></table></div><p class=\"muted small\">A failed step skips the rest of its iteration.</p></section>\n",
    );
}

// ---------------------------------------------------------------- pieces

/// Text from the run, safe inside an element or a quoted attribute.
fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

const ICON_OK: &str =
    "<svg class=\"ic\" viewBox=\"0 0 24 24\" aria-hidden=\"true\"><path d=\"M5 12.5l4.5 4.5L19 7\"></path></svg>";
const ICON_X: &str =
    "<svg class=\"ic\" viewBox=\"0 0 24 24\" aria-hidden=\"true\"><path d=\"M6 6l12 12M18 6L6 18\"></path></svg>";
const ICON_DASH: &str =
    "<svg class=\"ic\" viewBox=\"0 0 24 24\" aria-hidden=\"true\"><path d=\"M5 12h14\"></path></svg>";

/// The Funnel mark: the F in the text colour, its drop in amber.
const FUNNEL_MARK: &str = "<svg class=\"mark\" width=\"21\" height=\"20\" viewBox=\"10 10 62 60\" aria-hidden=\"true\">\
<path d=\"M10 10 H72 L63 24 H10 Z\"></path><path d=\"M10 33 H54 L46 46 H10 Z\"></path>\
<rect x=\"10\" y=\"10\" width=\"14\" height=\"44\"></rect><rect class=\"drop\" x=\"10\" y=\"58\" width=\"14\" height=\"12\"></rect></svg>";

fn fxd_mark() -> String {
    let paths: String = FXD_PATHS.iter().map(|d| format!("<path d=\"{d}\"></path>")).collect();
    format!(
        "<svg class=\"fxd\" width=\"20\" height=\"14\" viewBox=\"440 585 1160 805\" aria-hidden=\"true\">{paths}</svg>"
    )
}

/// The print watermark: the FXD mark tiled and tilted, very faint.
fn watermark_tile() -> String {
    let scale = 64.0 / 1133.0;
    let mark = |x: f64, y: f64| {
        let paths: String = FXD_PATHS.iter().map(|d| format!("<path d='{d}'/>")).collect();
        format!("<g transform='translate({x} {y}) rotate(-24) scale({scale:.4}) translate(-1020 -990)'>{paths}</g>")
    };
    let svg = format!(
        "<svg xmlns='http://www.w3.org/2000/svg' width='150' height='300' fill='#1d1e20' fill-opacity='0.022'>{}{}{}</svg>",
        mark(75.0, 75.0),
        mark(0.0, 225.0),
        mark(150.0, 225.0)
    );
    svg.replace('<', "%3C").replace('>', "%3E").replace('#', "%23")
}

const LIGHT: &str = "color-scheme:light;--main:#fbfbfa;--panel:#fff;--input:#ecebe8;--line:#e1dfdb;--strong:#cfccc6;\
--text:#1d1e20;--soft:#45474b;--muted:#5f6267;--accent:#8f5405;--ok:#17733a;--err:#bf3428;--errbg:#f9e7e5;\
--series:#0088a8;--code:#f0efed";
const DARK: &str = "color-scheme:dark;--main:#141516;--panel:#18191b;--input:#232427;--line:#2e3034;--strong:#3a3c40;\
--text:#d6d7d9;--soft:#a9abaf;--muted:#8a8d92;--accent:#e4ac59;--ok:#7ccd8e;--err:#f07f77;\
--errbg:rgba(240,127,119,.14);--series:#28a9c0;--code:#101112";

fn css() -> String {
    format!(
        ":root{{{LIGHT}}}\
@media (prefers-color-scheme:dark){{:root:not([data-theme=light]){{{DARK}}}}}\
:root[data-theme=dark]{{{DARK}}}\
*{{box-sizing:border-box}}\
body{{margin:0;background:var(--main);color:var(--text);font:14px/1.45 'IBM Plex Sans',system-ui,-apple-system,'Segoe UI',sans-serif}}\
.num,pre,.lbl,.liml,.method{{font-family:'JetBrains Mono',ui-monospace,Menlo,Consolas,monospace;font-variant-numeric:tabular-nums}}\
.wrap{{max-width:1120px;margin:0 auto;padding:0 24px}}\
.top{{background:var(--panel);border-bottom:1px solid var(--line)}}\
.bar{{display:flex;flex-wrap:wrap;align-items:center;gap:10px 12px;padding-top:12px;padding-bottom:12px}}\
.brand{{display:inline-flex;align-items:center;gap:8px;font-weight:600;font-size:15px}}\
.mark{{display:block;fill:currentColor}}.mark .drop{{fill:#e4ac59}}\
.sep{{width:1px;height:16px;background:var(--line)}}.grow{{flex:1}}\
.tools{{display:inline-flex;gap:8px}}\
.btn{{font:inherit;font-size:13px;color:var(--soft);background:transparent;border:1px solid var(--strong);border-radius:5px;height:32px;padding:0 12px;cursor:pointer}}\
.btn:hover{{color:var(--text)}}\
button:focus-visible{{outline:2px solid #e4ac59;outline-offset:2px}}\
main{{display:flex;flex-direction:column;gap:24px;padding-top:28px;padding-bottom:40px}}\
.muted{{color:var(--muted)}}.soft{{color:var(--soft)}}.light{{font-weight:400}}.small{{font-size:12.5px}}\
.bad{{color:var(--err)}}b{{font-weight:600}}\
.hero{{display:flex;flex-direction:column;gap:10px}}\
.title{{display:flex;flex-wrap:wrap;align-items:center;gap:12px}}\
h1{{margin:0;font-size:26px;font-weight:600;line-height:1.2;overflow-wrap:anywhere}}\
h2{{margin:0;font-size:15px;font-weight:600}}\
.chip{{display:inline-flex;align-items:center;gap:6px;height:26px;padding:0 10px;border-radius:13px;font-size:12px;font-weight:600;letter-spacing:.4px}}\
.chip.ok{{color:var(--ok);background:color-mix(in srgb,var(--ok) 14%,transparent)}}\
.chip.err{{color:var(--err);background:var(--errbg)}}\
.chip.dim{{color:var(--soft);background:var(--input)}}\
.ic{{width:13px;height:13px;flex:none;fill:none;stroke:currentColor;stroke-width:3;stroke-linecap:round;stroke-linejoin:round}}\
.reason{{margin:0;font-size:16px;overflow-wrap:anywhere}}\
.meta{{display:flex;flex-wrap:wrap;gap:6px 18px;color:var(--soft);font-size:13px}}.meta b{{color:var(--text);font-weight:400}}\
.method{{color:var(--accent);font-weight:600;font-size:12px}}\
.card{{border:1px solid var(--line);border-radius:8px;background:var(--panel);padding:16px 18px;display:flex;flex-direction:column;gap:12px;min-width:0}}\
.limits{{display:flex;flex-wrap:wrap;gap:12px}}\
.limit{{flex:1 1 220px;gap:4px;padding:14px 16px}}.limit.fail{{border-color:var(--err)}}\
.lhead{{display:flex;justify-content:space-between;align-items:center;gap:8px}}\
.verdict{{display:inline-flex;align-items:center;gap:5px;font-weight:600;font-size:12.5px;color:var(--muted)}}\
.verdict.ok,.status.ok .ic{{color:var(--ok)}}.verdict.err,.status.err .ic{{color:var(--err)}}\
.big{{font-size:20px}}.limit .big{{font-size:22px;font-weight:600}}\
.stats{{display:grid;grid-template-columns:repeat(6,minmax(0,1fr));gap:1px;background:var(--line);border:1px solid var(--line);border-radius:8px;overflow:hidden}}\
.stats>div{{background:var(--panel);padding:14px 16px;display:flex;flex-direction:column;gap:2px;min-width:0}}\
@media (max-width:900px){{.stats{{grid-template-columns:repeat(3,minmax(0,1fr))}}}}\
@media (max-width:520px){{.stats{{grid-template-columns:repeat(2,minmax(0,1fr))}}.wrap{{padding:0 16px}}}}\
.row{{display:flex;flex-wrap:wrap;gap:20px}}.row>.card{{flex:1 1 300px}}.row>.wide{{flex:1 1 440px}}\
.cardhead{{display:flex;flex-wrap:wrap;justify-content:space-between;align-items:center;gap:8px}}\
.seg{{display:inline-flex;border:1px solid var(--strong);border-radius:5px;padding:2px}}\
.seg button{{font:inherit;font-size:12.5px;color:var(--soft);background:transparent;border:0;border-radius:3px;padding:4px 10px;cursor:pointer}}\
.seg button[aria-pressed=true]{{color:var(--text);background:var(--input)}}\
.charts{{display:flex;flex-wrap:wrap;gap:20px}}\
figure{{margin:0;flex:1 1 440px;min-width:0;display:flex;flex-direction:column;gap:6px}}\
figcaption{{color:var(--soft);font-size:13px}}\
.chart{{overflow-x:auto}}.chart svg{{display:block;min-width:440px;max-width:560px}}\
.lbl{{font-size:10.5px;fill:var(--muted)}}.liml{{font-size:10.5px;fill:var(--soft)}}\
.grid{{stroke:var(--line)}}.axis{{stroke:var(--strong)}}\
.s{{fill:var(--series)}}.s:hover,.dot:hover{{opacity:.75}}\
.ln{{fill:none;stroke:var(--series);stroke-width:2;stroke-linejoin:round}}\
.dot{{fill:var(--series);stroke:var(--panel);stroke-width:2}}\
.lim{{stroke:var(--soft);stroke-width:1.5;stroke-dasharray:5 4}}\
.scroll{{overflow-x:auto}}[hidden]{{display:none!important}}\
.t{{width:100%;border-collapse:separate;border-spacing:0;font-size:13px}}\
.t thead th{{font-size:10.5px;font-weight:600;letter-spacing:.6px;text-transform:uppercase;color:var(--muted);text-align:left;padding:0 12px 8px;border-bottom:1px solid var(--line);white-space:nowrap}}\
.t td,.t tbody th{{padding:9px 12px;border-bottom:1px solid var(--line);text-align:left;font-weight:400;overflow-wrap:anywhere}}\
.t tbody tr:last-child td,.t tbody tr:last-child th{{border-bottom:0}}\
.t .n{{text-align:right;font-family:'JetBrains Mono',ui-monospace,Menlo,Consolas,monospace;font-variant-numeric:tabular-nums;white-space:nowrap}}\
.t tr.strong th,.t tr.strong td{{font-weight:600}}\
.t .share{{width:30%}}\
.status{{display:inline-flex;align-items:center;gap:7px}}\
.sharebar{{display:flex;align-items:center;gap:8px}}\
.track{{flex:1;height:6px;border-radius:3px;background:var(--input);min-width:40px}}\
.track span{{display:block;height:6px;border-radius:3px;background:var(--series);min-width:2px}}\
.sharebar .num{{width:48px;text-align:right}}\
.failrow td{{background:var(--errbg)}}.skip td{{color:var(--muted)}}\
.failcard{{border-color:var(--err)}}\
pre{{margin:0;padding:12px 14px;border-radius:6px;background:var(--code);border:1px solid var(--line);font-size:12.5px;line-height:1.6;white-space:pre-wrap;word-break:break-all}}\
.cmdhead{{display:flex;justify-content:space-between;align-items:center;gap:8px;font-size:13px}}\
.chips{{display:flex;flex-wrap:wrap;gap:8px}}.chips span{{font-size:12.5px;padding:3px 9px;border-radius:4px;background:var(--input)}}\
.card p{{margin:0}}\
.foot{{display:flex;flex-wrap:wrap;justify-content:space-between;gap:8px;color:var(--muted);font-size:12.5px;padding-top:4px}}\
.made{{display:inline-flex;flex-wrap:wrap;align-items:center;gap:5px}}.fxd{{display:block;fill:currentColor}}\
.wm{{display:none;position:fixed;inset:0;pointer-events:none;z-index:10;background-image:url(\"data:image/svg+xml,{tile}\");background-size:150px 300px}}\
@media print{{:root:root:root{{{LIGHT};--main:#fff}}\
*{{-webkit-print-color-adjust:exact;print-color-adjust:exact}}\
.no-print{{display:none!important}}.wm{{display:block}}\
figure,tr,pre,.limit,.stats{{break-inside:avoid}}main{{padding-top:16px}}}}",
        tile = watermark_tile()
    )
}

/// Theme, print, charts or table, and copy the command. Works from a file.
const SCRIPT: &str = r#"(function(){
var d=document.documentElement,theme=document.getElementById('theme');
function dark(){var t=d.getAttribute('data-theme');return t?t==='dark':matchMedia('(prefers-color-scheme: dark)').matches}
function label(){theme.textContent=dark()?'Light':'Dark';theme.setAttribute('aria-label',dark()?'Show in light colors':'Show in dark colors')}
theme.onclick=function(){d.setAttribute('data-theme',dark()?'light':'dark');label()};label();
document.getElementById('print').onclick=function(){window.print()};
var views=document.querySelectorAll('[data-view]');
views.forEach(function(b){b.onclick=function(){var t=b.getAttribute('data-view')==='table';
document.getElementById('charts').hidden=t;document.getElementById('table').hidden=!t;
views.forEach(function(x){x.setAttribute('aria-pressed',String(x===b))})}});
var copy=document.getElementById('copy');
if(copy){copy.onclick=function(){var cmd=document.getElementById('cmd');
function done(){copy.textContent='Copied'}
function select(){var r=document.createRange();r.selectNodeContents(cmd);var s=getSelection();s.removeAllRanges();s.addRange(r);
try{if(document.execCommand('copy'))done()}catch(e){}}
if(navigator.clipboard&&window.isSecureContext){navigator.clipboard.writeText(cmd.textContent).then(done,select)}else{select()}}}
})();"#;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loadtest::{StatusCount, Tick};
    use crate::report::FailedCheck;
    use chrono::{TimeZone, Utc};

    fn load_report() -> Report {
        let summary = LoadSummary {
            count: 1000,
            failed: 12,
            duration_ms: 8400.0,
            rps: 119.0,
            avg_ms: 82.0,
            fastest_ms: 31.0,
            slowest_ms: 612.0,
            percentiles: vec![(50, 71.0), (95, 164.0), (99, 342.0)],
            histogram: vec![(89.0, 412), (147.0, 388), (300.0, 190), (612.0, 10)],
            statuses: vec![
                StatusCount {
                    label: "200 OK".into(),
                    ok: true,
                    count: 988,
                },
                StatusCount {
                    label: "503 <Unavailable>".into(),
                    ok: false,
                    count: 12,
                },
            ],
            errors: vec![("closed the \"connection\" & left".into(), 3)],
            timeline: vec![
                Tick {
                    calls: 104,
                    failed: 0,
                    p95_ms: 150.0,
                    p99_ms: Some(190.0),
                    error: None,
                },
                Tick {
                    calls: 124,
                    failed: 3,
                    p95_ms: 200.0,
                    p99_ms: Some(360.0),
                    error: None,
                },
            ],
            samples: Vec::new(),
        };
        Report {
            kind: ReportKind::LoadTest,
            name: "Create <script>alert(1)</script>".into(),
            run: 12,
            started_at: Utc.with_ymd_and_hms(2026, 12, 11, 6, 50, 0).unwrap(),
            duration_ms: 8400.0,
            verdict: Verdict::Failed,
            reason: "p99 was 342 ms, above the 300 ms limit.".into(),
            target: "POST /v1/sessions?a=1&b=2".into(),
            environment: Some("Staging".into()),
            limits: vec![LimitCheck {
                metric: "p99_ms",
                label: "p99 < 300 ms".into(),
                max: 300.0,
                actual: 342.0,
                actual_label: "342 ms".into(),
                pass: false,
                measured: true,
            }],
            body: ReportBody::Load {
                summary,
                config: vec![("Concurrency".into(), "10 workers".into())],
                command: Some("oha -n 1000 \\\n  -H 'authorization: ••••' \\\n  'https://staging/v1'".into()),
            },
        }
    }

    #[test]
    fn a_load_report_has_every_section_and_escapes_what_the_run_said() {
        let html = render(&load_report(), "1.8.0");
        assert!(html.starts_with("<!doctype html>"));
        for part in [
            "Second by second",
            "Requests per second",
            "p99 latency, with the 300 ms limit",
            "Response time histogram",
            "Latency percentiles",
            "Status codes",
            "Top errors",
            "Test config",
            "id=\"cmd\"",
            "Made by Funnel 1.8.0",
            "FUNXD",
            "name=\"viewport\"",
        ] {
            assert!(html.contains(part), "missing {part}");
        }
        assert!(!html.contains("<script>alert"), "a name must never become markup");
        assert!(html.contains("Create &lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(html.contains("503 &lt;Unavailable&gt;"));
        assert!(html.contains("closed the &quot;connection&quot; &amp; left"));
        assert!(html.contains("<span class=\"method\">POST</span> /v1/sessions?a=1&amp;b=2"));
        // The second over its limit is marked in the table, the one under isn't.
        assert!(html.contains("<td class=\"n bad\">360 ms</td>"));
        assert!(html.contains("<td class=\"n\">190 ms</td>"));
        // One script, the report's own.
        assert_eq!(html.matches("<script>").count(), 1);
    }

    #[test]
    fn a_scenario_report_has_its_steps_and_the_failed_check() {
        let report = Report {
            kind: ReportKind::ScenarioTest,
            name: "Checkout".into(),
            run: 7,
            started_at: Utc.with_ymd_and_hms(2026, 12, 11, 7, 5, 0).unwrap(),
            duration_ms: 600.0,
            verdict: Verdict::Failed,
            reason: "Pay order failed.".into(),
            target: "Checkout".into(),
            environment: None,
            limits: Vec::new(),
            body: ReportBody::Scenario {
                steps: vec![
                    StepLine {
                        name: "Pay <order>".into(),
                        badge: "POST".into(),
                        outcome: CaseOutcome::Failed,
                        status: "402".into(),
                        duration_ms: 120.0,
                    },
                    StepLine {
                        name: "Receipt".into(),
                        badge: "GET".into(),
                        outcome: CaseOutcome::Skipped,
                        status: String::new(),
                        duration_ms: 0.0,
                    },
                ],
                failed: Some(FailedCheck {
                    step: "Pay <order>".into(),
                    expected: "status is 200".into(),
                    actual: "402".into(),
                }),
                iterations: 1,
                passed: 0,
                failed_count: 1,
                skipped: 1,
                avg_ms: 120.0,
                p95_ms: 120.0,
                variables: vec!["token".into()],
            },
        };
        let html = render(&report, "1.8.0");
        assert!(html.contains("Scenario test report"));
        assert!(html.contains("Pay &lt;order&gt;"));
        assert!(html.contains("class=\"failrow\""));
        assert!(html.contains("Skipped</span>"));
        assert!(html.contains("{{token}}"));
        assert!(html.contains("Environment <b>none</b>"));
        assert!(html.contains("1 iteration<"));
        // No load-test parts, and no script hooks it doesn't have.
        assert!(!html.contains("Second by second") && !html.contains("id=\"cmd\""));
    }

    #[test]
    fn a_run_without_calls_still_renders() {
        let mut r = load_report();
        r.verdict = Verdict::NotStarted;
        r.limits.clear();
        r.body = ReportBody::Load {
            summary: LoadSummary::default(),
            config: Vec::new(),
            command: None,
        };
        let html = render(&r, "1.8.0");
        assert!(html.contains("DIDN&#39;T START") || html.contains("DIDN'T START"));
        assert!(!html.contains("Second by second") && !html.contains("Status codes"));
    }

    #[test]
    fn a_limit_that_measured_nothing_is_neither_green_nor_red() {
        let mut r = load_report();
        r.limits[0].measured = false;
        r.limits[0].actual_label = "not measured".into();
        let html = render(&r, "1.8.0");
        assert!(html.contains("Not judged") && html.contains("not measured"));
        assert!(!html.contains("limit fail") && !html.contains(">Pass<"));
    }

    #[test]
    fn zones_and_axes_read_short() {
        assert_eq!(zone(7 * 3600), "UTC+7");
        assert_eq!(zone(5 * 3600 + 1800), "UTC+5:30");
        assert_eq!(zone(-3 * 3600), "UTC-3");
        assert_eq!(zone(0), "UTC");
        assert_eq!(nice_max(126.0), 200.0);
        assert_eq!(nice_max(410.0), 500.0);
        assert_eq!(nice_max(0.0), 1.0);
        assert_eq!(nice_max(1.0), 1.0);
    }

    #[test]
    fn a_limit_is_drawn_inside_its_bucket() {
        let svg = histogram(
            &[(100.0, 5), (200.0, 3), (400.0, 1)],
            0.0,
            &[("p99 < 300 ms".into(), 300.0)],
        );
        // Bucket 3 (200–400) holds 300: halfway across it.
        let slot = (X1 - X0) / 3.0;
        assert!(svg.contains(&format!("x1=\"{:.1}\"", X0 + slot * 2.5)));
        // A limit past the last bucket isn't drawn.
        let none = histogram(&[(100.0, 5)], 0.0, &[("p99 < 300 ms".into(), 300.0)]);
        assert!(!none.contains("class=\"lim\""));
        // Buckets start at the fastest call: 50 ms in 31–89 is a third in,
        // and a limit under the fastest call sits on the left edge.
        let real = histogram(
            &[(89.0, 5), (147.0, 3)],
            31.0,
            &[("a".into(), 50.0), ("b".into(), 20.0)],
        );
        let slot = (X1 - X0) / 2.0;
        assert!(real.contains(&format!("x1=\"{:.1}\"", X0 + slot * (19.0 / 58.0))));
        assert!(real.contains(&format!("x1=\"{X0:.1}\"")));
        assert!(real.contains("31 ms–89 ms"));
    }

    #[test]
    fn a_second_at_its_limit_fails_and_only_limited_percentiles_stand_out() {
        let mut r = load_report();
        r.limits[0].metric = "p95_ms";
        r.limits[0].max = 200.0;
        let html = render(&r, "1.8.0");
        // 200 ms with a 200 ms limit is not under it.
        assert!(html.contains("<td class=\"n bad\">200 ms</td>"));
        assert!(html.contains("<tr class=\"strong\"><th scope=\"row\">p95</th>"));
        assert!(html.contains("<tr><th scope=\"row\">p99</th>"));
        // No limits: said so, not left out.
        r.limits.clear();
        assert!(render(&r, "1.8.0").contains("Pass limits: none set"));
    }
}
