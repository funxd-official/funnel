//! The PDF test report (screen 20.3): A4 portrait, white, two pages, with
//! the Funnel mark in the header, "Page X of Y" in the footer and a tiled
//! FXD watermark behind everything. Vector throughout (krilla), fonts
//! embedded and subset.

use funnel_domain::loadtest::{pct_label, LoadSummary};
use funnel_domain::report::{thousands, LimitCheck, Report, ReportBody, StepLine, Verdict};
use funnel_domain::response::format_ms;
use funnel_domain::testing::CaseOutcome;
use krilla::color::rgb;
use krilla::geom::{PathBuilder, Point, Rect, Transform};
use krilla::metadata::Metadata;
use krilla::num::NormalizedF32;
use krilla::page::PageSettings;
use krilla::paint::{Fill, FillRule, Stroke, StrokeDash};
use krilla::surface::Surface;
use krilla::text::{Font, TextDirection};
use krilla::Document;
use skrifa::instance::{LocationRef, Size};
use skrifa::MetadataProvider;

/// The fonts the report is set in (the app's own: IBM Plex Sans and
/// JetBrains Mono).
#[derive(Clone, Copy)]
pub struct ReportFonts {
    pub sans: &'static [u8],
    pub sans_bold: &'static [u8],
    pub mono: &'static [u8],
    pub mono_bold: &'static [u8],
}

/// The adapter behind the application's `ReportPdf` port.
pub struct PdfReports {
    pub fonts: ReportFonts,
    pub version: String,
    pub hostname: String,
}

impl funnel_application::ports::ReportPdf for PdfReports {
    fn pdf(&self, report: &Report) -> Result<Vec<u8>, String> {
        render(
            report,
            self.fonts,
            &PdfInfo {
                version: &self.version,
                hostname: &self.hostname,
            },
        )
    }
}

/// What the footer and metadata say about this copy of Funnel.
pub struct PdfInfo<'a> {
    pub version: &'a str,
    /// The computer's name only, never the user.
    pub hostname: &'a str,
}

const W: f32 = 595.28;
const H: f32 = 841.89;
const M: f32 = 48.0;
const CONTENT_W: f32 = W - 2.0 * M;

fn ink() -> rgb::Color {
    rgb::Color::new(0x1a, 0x1b, 0x1d)
}
fn dim() -> rgb::Color {
    rgb::Color::new(0x6b, 0x6e, 0x74)
}
fn line() -> rgb::Color {
    rgb::Color::new(0xdc, 0xde, 0xe1)
}
fn green() -> rgb::Color {
    rgb::Color::new(0x2f, 0x8f, 0x4e)
}
fn red() -> rgb::Color {
    rgb::Color::new(0xc8, 0x42, 0x3a)
}
fn amber() -> rgb::Color {
    rgb::Color::new(0xb7, 0x79, 0x1f)
}
fn teal() -> rgb::Color {
    rgb::Color::new(0x14, 0x8a, 0x9c)
}
fn bar_amber() -> rgb::Color {
    rgb::Color::new(0xd1, 0x9a, 0x45)
}
fn drop_amber() -> rgb::Color {
    rgb::Color::new(0xdb, 0xae, 0x66)
}

/// Build the PDF.
pub fn render(report: &Report, fonts: ReportFonts, info: &PdfInfo) -> Result<Vec<u8>, String> {
    let f = Fonts::load(fonts)?;
    // A long command can need more pages; the first pass counts them so
    // the footer can say "Page X of Y".
    let (_, pages) = build(report, &f, info, None)?;
    let (bytes, _) = build(report, &f, info, Some(pages))?;
    Ok(bytes)
}

fn build(report: &Report, f: &Fonts, info: &PdfInfo, total: Option<usize>) -> Result<(Vec<u8>, usize), String> {
    let mut doc = Document::new();
    doc.set_metadata(
        Metadata::new()
            .title(report.title())
            .authors(vec!["Funnel".into()])
            .creator(format!("Funnel {}", info.version))
            .producer(format!("Funnel {}", info.version)),
    );
    let total = total.unwrap_or(0);
    let mut number = 0;
    let mut page = |doc: &mut Document, body: &mut dyn FnMut(&mut Canvas)| -> Result<(), String> {
        number += 1;
        let mut p = doc.start_page_with(PageSettings::from_wh(W, H).ok_or("Bad page size.")?);
        let mut s = p.surface();
        watermark(&mut s);
        header(&mut s, f, report);
        let mut c = Canvas { s: &mut s, f, y: 104.0 };
        body(&mut c);
        footer(&mut s, f, info, number, total);
        s.finish();
        p.finish();
        Ok(())
    };
    match &report.body {
        ReportBody::Load {
            summary,
            config,
            command,
        } => {
            page(&mut doc, &mut |c| load_page_one(c, report, summary))?;
            let rows = command.as_deref().map(|cmd| command_rows(f, cmd)).unwrap_or_default();
            let mut done = 0;
            page(&mut doc, &mut |c| {
                load_page_two(c, report, summary, config);
                if !rows.is_empty() {
                    done = c.command(&rows, false);
                }
            })?;
            // "Command to repeat this test (continued)" on as many pages as it needs.
            while done < rows.len() {
                // "(continued)" only once part of it is on an earlier page.
                let continued = done > 0;
                let before = done;
                page(&mut doc, &mut |c| done += c.command(&rows[done..], continued))?;
                if done == before {
                    break; // a page that fits nothing would never end
                }
            }
        }
        ReportBody::Scenario { .. } => {
            page(&mut doc, &mut |c| scenario_page_one(c, report))?;
            page(&mut doc, &mut |c| scenario_page_two(c, report))?;
        }
    }
    let bytes = doc
        .finish()
        .map_err(|e| format!("The PDF couldn't be written: {e:?}"))?;
    Ok((bytes, number))
}

/// The command's lines numbered, long ones wrapped (never cut): `(number
/// on its first row, text)`.
fn command_rows(f: &Fonts, command: &str) -> Vec<(Option<usize>, String)> {
    let char_w = f.mono.width("M", CMD_SIZE).max(1.0);
    let per_row = ((CONTENT_W - CMD_GUTTER - 20.0) / char_w).floor().max(20.0) as usize;
    let mut rows = Vec::new();
    for (i, line) in command.lines().enumerate() {
        let chars: Vec<char> = line.chars().collect();
        if chars.is_empty() {
            rows.push((Some(i + 1), String::new()));
            continue;
        }
        for (j, chunk) in chars.chunks(per_row).enumerate() {
            rows.push(((j == 0).then_some(i + 1), chunk.iter().collect()));
        }
    }
    rows
}

const CMD_SIZE: f32 = 7.5;
const CMD_ROW: f32 = 11.0;
const CMD_GUTTER: f32 = 24.0;

// ---------------------------------------------------------------- fonts

struct Face {
    font: Font,
    bytes: &'static [u8],
}

impl Face {
    fn new(bytes: &'static [u8]) -> Result<Self, String> {
        let font = Font::new(bytes.into(), 0).ok_or("A report font can't be read.")?;
        skrifa::FontRef::new(bytes).map_err(|_| "A report font can't be read.")?;
        Ok(Self { font, bytes })
    }

    /// Width of `text` at `size` points.
    fn width(&self, text: &str, size: f32) -> f32 {
        let Ok(f) = skrifa::FontRef::new(self.bytes) else {
            return text.chars().count() as f32 * size * 0.5;
        };
        let cmap = f.charmap();
        let gm = f.glyph_metrics(Size::new(size), LocationRef::default());
        text.chars()
            .map(|ch| cmap.map(ch).and_then(|g| gm.advance_width(g)).unwrap_or(size * 0.5))
            .sum()
    }
}

struct Fonts {
    sans: Face,
    bold: Face,
    mono: Face,
    mono_bold: Face,
}

impl Fonts {
    fn load(f: ReportFonts) -> Result<Self, String> {
        Ok(Self {
            sans: Face::new(f.sans)?,
            bold: Face::new(f.sans_bold)?,
            mono: Face::new(f.mono)?,
            mono_bold: Face::new(f.mono_bold)?,
        })
    }
}

// ---------------------------------------------------------------- drawing

fn fill(color: rgb::Color) -> Fill {
    Fill {
        paint: color.into(),
        opacity: NormalizedF32::ONE,
        rule: FillRule::NonZero,
    }
}

fn stroke(color: rgb::Color, width: f32) -> Stroke {
    Stroke {
        paint: color.into(),
        width,
        ..Default::default()
    }
}

fn rect_path(x: f32, y: f32, w: f32, h: f32) -> Option<krilla::geom::Path> {
    let mut pb = PathBuilder::new();
    pb.push_rect(Rect::from_xywh(x, y, w.max(0.01), h.max(0.01))?);
    pb.finish()
}

fn rounded(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<krilla::geom::Path> {
    let r = r.min(w / 2.0).min(h / 2.0);
    let k = 0.5523 * r;
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    pb.close();
    pb.finish()
}

fn fill_rect(s: &mut Surface, x: f32, y: f32, w: f32, h: f32, color: rgb::Color) {
    if let Some(p) = rect_path(x, y, w, h) {
        s.set_stroke(None);
        s.set_fill(Some(fill(color)));
        s.draw_path(&p);
    }
}

fn box_path(s: &mut Surface, path: Option<krilla::geom::Path>, bg: Option<rgb::Color>, border: Option<rgb::Color>) {
    let Some(p) = path else { return };
    s.set_fill(bg.map(fill));
    s.set_stroke(border.map(|c| stroke(c, 0.6)));
    s.draw_path(&p);
    s.set_stroke(None);
}

fn hline(s: &mut Surface, x1: f32, x2: f32, y: f32, color: rgb::Color, width: f32) {
    let mut pb = PathBuilder::new();
    pb.move_to(x1, y);
    pb.line_to(x2, y);
    if let Some(p) = pb.finish() {
        s.set_fill(None);
        s.set_stroke(Some(stroke(color, width)));
        s.draw_path(&p);
        s.set_stroke(None);
    }
}

fn text(s: &mut Surface, face: &Face, size: f32, color: rgb::Color, x: f32, baseline: f32, t: &str) {
    if t.is_empty() {
        return;
    }
    s.set_stroke(None);
    s.set_fill(Some(fill(color)));
    s.draw_text(
        Point::from_xy(x, baseline),
        face.font.clone(),
        size,
        t,
        false,
        TextDirection::Auto,
    );
}

fn text_right(s: &mut Surface, face: &Face, size: f32, color: rgb::Color, right: f32, baseline: f32, t: &str) {
    let w = face.width(t, size);
    text(s, face, size, color, right - w, baseline, t);
}

/// Cut `t` with "…" so it fits `max` points.
fn fit(face: &Face, size: f32, t: &str, max: f32) -> String {
    if face.width(t, size) <= max {
        return t.to_string();
    }
    let mut room = max - face.width("…", size);
    let mut end = 0;
    for (at, ch) in t.char_indices() {
        room -= face.width(&t[at..at + ch.len_utf8()], size);
        if room < 0.0 {
            break;
        }
        end = at + ch.len_utf8();
    }
    format!("{}…", t[..end].trim_end())
}

/// Break `t` into lines no wider than `max`.
fn wrap(face: &Face, size: f32, t: &str, max: f32) -> Vec<String> {
    let mut lines = Vec::new();
    let mut cur = String::new();
    for word in t.split_whitespace() {
        // A word wider than the line would run off the page.
        let word = fit(face, size, word, max);
        let next = if cur.is_empty() {
            word.clone()
        } else {
            format!("{cur} {word}")
        };
        if face.width(&next, size) > max && !cur.is_empty() {
            lines.push(std::mem::take(&mut cur));
            cur = word;
        } else {
            cur = next;
        }
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}

fn check_mark(s: &mut Surface, x: f32, y: f32, ok: bool) {
    let mut pb = PathBuilder::new();
    if ok {
        pb.move_to(x, y);
        pb.line_to(x + 2.6, y + 2.6);
        pb.line_to(x + 7.0, y - 3.2);
    } else {
        pb.move_to(x + 0.6, y - 2.6);
        pb.line_to(x + 5.6, y + 2.4);
        pb.move_to(x + 5.6, y - 2.6);
        pb.line_to(x + 0.6, y + 2.4);
    }
    if let Some(p) = pb.finish() {
        s.set_fill(None);
        s.set_stroke(Some(stroke(if ok { green() } else { red() }, 1.3)));
        s.draw_path(&p);
        s.set_stroke(None);
    }
}

fn dot(s: &mut Surface, x: f32, y: f32, color: rgb::Color) {
    let r = 2.2;
    let k = 0.5523 * r;
    let mut pb = PathBuilder::new();
    pb.move_to(x, y - r);
    pb.cubic_to(x + k, y - r, x + r, y - k, x + r, y);
    pb.cubic_to(x + r, y + k, x + k, y + r, x, y + r);
    pb.cubic_to(x - k, y + r, x - r, y + k, x - r, y);
    pb.cubic_to(x - r, y - k, x - k, y - r, x, y - r);
    pb.close();
    if let Some(p) = pb.finish() {
        s.set_stroke(None);
        s.set_fill(Some(fill(color)));
        s.draw_path(&p);
    }
}

// ---------------------------------------------------------------- marks

/// The Funnel mark (2a, F-funnel): `height` points tall, top-left at x, y.
fn funnel_mark(s: &mut Surface, x: f32, y: f32, height: f32) {
    const PARTS: [[[f32; 2]; 4]; 4] = [
        [[0.0, 0.0], [4.46, 0.0], [3.85, 1.0], [0.0, 1.0]],
        [[1.0, 1.69], [3.17, 1.69], [2.62, 2.63], [1.0, 2.63]],
        [[0.0, 0.0], [1.0, 0.0], [1.0, 3.19], [0.0, 3.19]],
        [[0.0, 3.5], [1.0, 3.5], [1.0, 4.35], [0.0, 4.35]],
    ];
    let u = height / 4.35;
    for (i, poly) in PARTS.iter().enumerate() {
        let mut pb = PathBuilder::new();
        pb.move_to(x + poly[0][0] * u, y + poly[0][1] * u);
        for p in &poly[1..] {
            pb.line_to(x + p[0] * u, y + p[1] * u);
        }
        pb.close();
        if let Some(path) = pb.finish() {
            s.set_stroke(None);
            s.set_fill(Some(fill(if i == 3 { drop_amber() } else { ink() })));
            s.draw_path(&path);
        }
    }
}

/// The FXD mark, traced from the brand artwork
/// (crates/funnel-desktop/assets/brand/logo-fxd.svg, from logo-fxd.png),
/// coordinates in its 1932 px drawing.
const FXD_PATHS: [&str; 5] = [
    "M453 595 L757 595 L871 737 L582 737 L582 921 L820 921 L869 987 L826 1047 L582 1047 L582 1382 L453 1382 Z",
    "M776 595 L1260 595 C1330 603 1410 630 1460 660 C1540 705 1586 830 1586 990 C1586 1150 1540 1260 1470 1310 \
     C1390 1365 1280 1380 1237 1380 L806 1380 L878 1273 L981 1131 L1022 1192 L1047 1235 L1225 1238 \
     C1300 1238 1390 1190 1420 1120 C1450 1060 1445 1000 1437 960 C1425 880 1390 810 1330 770 \
     C1280 742 1240 735 1210 735 L1044 735 L1027 765 L979 845 Z",
    "M733 757 L876 757 L980 878 L981 1095 L898 990 Z",
    "M898 990 L981 1095 L780 1373 L624 1374 Z",
    "M981 878 L1061 757 L1211 758 L1063 987 L1220 1213 L1061 1212 L981 1095 Z",
];
const FXD_CENTER: (f32, f32) = (1020.0, 990.0);
const FXD_WIDTH: f32 = 1133.0;

/// An absolute `M L C Z` path (what FXD_PATHS use) as a krilla path.
fn svg_path(d: &str, transform: impl Fn(f32, f32) -> (f32, f32)) -> Option<krilla::geom::Path> {
    let mut pb = PathBuilder::new();
    let mut nums: Vec<f32> = Vec::new();
    let mut cmd = ' ';
    let flush = |pb: &mut PathBuilder, cmd: char, nums: &mut Vec<f32>| {
        match cmd {
            'M' if nums.len() >= 2 => {
                let (x, y) = transform(nums[0], nums[1]);
                pb.move_to(x, y);
            }
            'L' if nums.len() >= 2 => {
                let (x, y) = transform(nums[0], nums[1]);
                pb.line_to(x, y);
            }
            'C' if nums.len() >= 6 => {
                let (a, b) = transform(nums[0], nums[1]);
                let (c, d) = transform(nums[2], nums[3]);
                let (e, f) = transform(nums[4], nums[5]);
                pb.cubic_to(a, b, c, d, e, f);
            }
            _ => {}
        }
        nums.clear();
    };
    for token in d.split_whitespace() {
        match token {
            "M" | "L" | "C" => {
                flush(&mut pb, cmd, &mut nums);
                cmd = token.chars().next().unwrap_or(' ');
            }
            "Z" => {
                flush(&mut pb, cmd, &mut nums);
                pb.close();
                cmd = ' ';
            }
            t => {
                let (head, rest) = t.split_at(t.find(|c: char| c.is_ascii_digit() || c == '-').unwrap_or(0));
                if let Some(c) = head.chars().next().filter(|c| c.is_ascii_alphabetic()) {
                    flush(&mut pb, cmd, &mut nums);
                    cmd = c;
                }
                if let Ok(n) = rest.parse() {
                    nums.push(n);
                    let need = if cmd == 'C' { 6 } else { 2 };
                    if nums.len() == need {
                        flush(&mut pb, cmd, &mut nums);
                    }
                }
            }
        }
    }
    pb.finish()
}

/// FXD marks repeated over the whole page, 64 px wide, rotated −24°, at
/// 3.5% opacity, behind the content: hard to crop or remove, easy to read
/// through.
fn watermark(s: &mut Surface) {
    const SIZE: f32 = 64.0;
    const STEP: f32 = 150.0;
    let scale = SIZE / FXD_WIDTH;
    s.push_opacity(NormalizedF32::new(0.035).expect("in range"));
    let mut row = 0;
    let mut y = -STEP;
    while y < H + STEP {
        let mut x = -STEP + if row % 2 == 1 { STEP / 2.0 } else { 0.0 };
        while x < W + STEP {
            s.push_transform(&Transform::from_rotate_at(-24.0, x, y));
            for d in FXD_PATHS {
                let path = svg_path(d, |px, py| {
                    (x + (px - FXD_CENTER.0) * scale, y + (py - FXD_CENTER.1) * scale)
                });
                if let Some(p) = path {
                    s.set_stroke(None);
                    s.set_fill(Some(fill(ink())));
                    s.draw_path(&p);
                }
            }
            s.pop();
            x += STEP;
        }
        y += STEP;
        row += 1;
    }
    s.pop();
}

// ---------------------------------------------------------------- frame

fn header(s: &mut Surface, f: &Fonts, r: &Report) {
    funnel_mark(s, M, 44.0, 20.0);
    // One line, always: shortened before it reaches the date.
    let when = r.when();
    let room = W - M - f.sans.width(&when, 8.0) - 16.0 - (M + 28.0);
    text(
        s,
        &f.bold,
        17.0,
        ink(),
        M + 28.0,
        56.0,
        &fit(&f.bold, 17.0, &r.title(), room),
    );
    text(s, &f.sans, 8.5, dim(), M + 28.0, 69.0, &r.subtitle());
    text_right(s, &f.sans, 8.0, dim(), W - M, 56.0, &when);
    hline(s, M, W - M, 82.0, ink(), 0.8);
}

fn footer(s: &mut Surface, f: &Fonts, info: &PdfInfo, page: usize, total: usize) {
    hline(s, M, W - M, H - 50.0, line(), 0.6);
    let left = format!("Generated by Funnel {} · FUNXD · {}", info.version, info.hostname);
    text(s, &f.sans, 7.5, dim(), M, H - 36.0, &left);
    text_right(
        s,
        &f.sans,
        7.5,
        dim(),
        W - M,
        H - 36.0,
        &format!("Page {page} of {}", total.max(page)),
    );
}

/// Draws top to bottom, keeping track of the next free line.
struct Canvas<'a, 'b> {
    s: &'a mut Surface<'b>,
    f: &'a Fonts,
    y: f32,
}

impl Canvas<'_, '_> {
    /// `TARGET`, `SUMMARY`: small, spaced, dim.
    fn caption(&mut self, label: &str) {
        let spaced: String = label.to_uppercase().chars().map(|c| format!("{c}\u{2009}")).collect();
        text(self.s, &self.f.bold, 7.0, dim(), M, self.y + 7.0, spaced.trim_end());
        self.y += 15.0;
    }

    fn gap(&mut self, h: f32) {
        self.y += h;
    }

    /// `label   value` rows (Target, Test config).
    fn row(&mut self, label: &str, value: &str) {
        text(self.s, &self.f.sans, 8.5, dim(), M, self.y + 8.0, label);
        let v = fit(&self.f.sans, 8.5, value, CONTENT_W - 110.0);
        text(self.s, &self.f.sans, 8.5, ink(), M + 110.0, self.y + 8.0, &v);
        self.y += 15.0;
    }

    fn verdict(&mut self, r: &Report) {
        let (color, bg) = match r.verdict {
            Verdict::Passed => (green(), rgb::Color::new(0xea, 0xf5, 0xee)),
            Verdict::Failed | Verdict::NotStarted => (red(), rgb::Color::new(0xfb, 0xec, 0xeb)),
            Verdict::Stopped => (amber(), rgb::Color::new(0xfb, 0xf3, 0xe6)),
        };
        let label = r.verdict.label();
        let label_w = self.f.bold.width(label, 9.0) + 12.0;
        let lines = wrap(&self.f.sans, 9.0, &r.reason, CONTENT_W - 28.0 - label_w);
        let h = 18.0 + lines.len() as f32 * 13.0;
        box_path(self.s, rounded(M, self.y, CONTENT_W, h, 4.0), Some(bg), Some(color));
        text(self.s, &self.f.bold, 9.0, color, M + 14.0, self.y + 17.0, label);
        for (i, line) in lines.iter().enumerate() {
            text(
                self.s,
                &self.f.sans,
                9.0,
                ink(),
                M + 14.0 + label_w,
                self.y + 17.0 + i as f32 * 13.0,
                line,
            );
        }
        self.y += h + 18.0;
    }

    /// Pass limits on one line: `p95 < 300 ms ✓ 212 ms · errors ≤ 1% ✕ 1.2%`.
    fn limits(&mut self, limits: &[LimitCheck]) {
        text(self.s, &self.f.sans, 8.5, dim(), M, self.y + 8.0, "Pass limits");
        let mut x = M + 110.0;
        if limits.is_empty() {
            text(self.s, &self.f.sans, 8.5, ink(), x, self.y + 8.0, "none set");
        }
        for (i, l) in limits.iter().enumerate() {
            if i > 0 {
                text(self.s, &self.f.sans, 8.5, dim(), x, self.y + 8.0, "·");
                x += 10.0;
            }
            text(self.s, &self.f.sans, 8.5, ink(), x, self.y + 8.0, &l.label);
            x += self.f.sans.width(&l.label, 8.5) + 5.0;
            check_mark(self.s, x, self.y + 5.0, l.pass);
            x += 10.0;
            let color = if l.pass { green() } else { red() };
            text(self.s, &self.f.bold, 8.5, color, x, self.y + 8.0, &l.actual_label);
            x += self.f.bold.width(&l.actual_label, 8.5) + 8.0;
        }
        self.y += 15.0;
    }

    /// Metric cards, three per row.
    fn cards(&mut self, items: &[(String, String)]) {
        let gap = 8.0;
        let w = (CONTENT_W - 2.0 * gap) / 3.0;
        for (i, (label, value)) in items.iter().enumerate() {
            let col = (i % 3) as f32;
            let row = (i / 3) as f32;
            let x = M + col * (w + gap);
            let y = self.y + row * 52.0;
            box_path(self.s, rounded(x, y, w, 44.0, 3.0), None, Some(line()));
            text(self.s, &self.f.sans, 7.5, dim(), x + 10.0, y + 15.0, label);
            text(self.s, &self.f.bold, 13.0, ink(), x + 10.0, y + 34.0, value);
        }
        let rows = items.len().div_ceil(3) as f32;
        self.y += rows * 52.0 + 10.0;
    }

    /// Horizontal bars: `12 ms ▇▇▇ 140`.
    fn histogram(&mut self, buckets: &[(f64, u64)]) {
        let max = buckets.iter().map(|(_, n)| *n).max().unwrap_or(1).max(1) as f32;
        let bar_x = M + 46.0;
        let bar_w = CONTENT_W - 46.0 - 52.0;
        for (le, n) in buckets.iter().take(14) {
            text_right(
                self.s,
                &self.f.mono,
                7.5,
                dim(),
                bar_x - 8.0,
                self.y + 7.5,
                &format_ms(*le),
            );
            fill_rect(self.s, bar_x, self.y + 1.5, bar_w * (*n as f32 / max), 7.0, teal());
            text_right(self.s, &self.f.mono, 7.5, ink(), W - M, self.y + 7.5, &thousands(*n));
            self.y += 12.5;
        }
        self.y += 10.0;
    }

    /// p10 … p99 in a row of cells, the `marked` ones highlighted.
    fn percentiles(&mut self, values: &[(u8, f64)], marked: &[u8]) {
        if values.is_empty() {
            return;
        }
        let w = CONTENT_W / values.len() as f32;
        box_path(self.s, rounded(M, self.y, CONTENT_W, 36.0, 3.0), None, Some(line()));
        for (i, (p, v)) in values.iter().enumerate() {
            let x = M + i as f32 * w;
            if marked.contains(p) {
                fill_rect(
                    self.s,
                    x + 0.5,
                    self.y + 0.5,
                    w - 1.0,
                    35.0,
                    rgb::Color::new(0xee, 0xf6, 0xf0),
                );
            }
            if i > 0 {
                let mut pb = PathBuilder::new();
                pb.move_to(x, self.y);
                pb.line_to(x, self.y + 36.0);
                if let Some(path) = pb.finish() {
                    self.s.set_fill(None);
                    self.s.set_stroke(Some(stroke(line(), 0.6)));
                    self.s.draw_path(&path);
                    self.s.set_stroke(None);
                }
            }
            let label = format!("p{p}");
            let cx = x + w / 2.0;
            let lw = self.f.sans.width(&label, 7.5);
            text(self.s, &self.f.sans, 7.5, dim(), cx - lw / 2.0, self.y + 14.0, &label);
            let value = format_ms(*v);
            let vw = self.f.bold.width(&value, 9.0);
            text(self.s, &self.f.bold, 9.0, ink(), cx - vw / 2.0, self.y + 28.0, &value);
        }
        self.y += 48.0;
    }

    /// Vertical bars over time, with an optional dashed limit line.
    fn bars(&mut self, values: &[f64], color: rgb::Color, limit: Option<f64>, end_label: &str) {
        let h = 74.0;
        let max = values
            .iter()
            .copied()
            .fold(limit.unwrap_or(0.0) * 1.15, f64::max)
            .max(1.0) as f32;
        let n = values.len().max(1) as f32;
        let slot = CONTENT_W / n;
        let gap = (slot * 0.18).min(3.0);
        for (i, v) in values.iter().enumerate() {
            let bh = h * (*v as f32 / max);
            fill_rect(
                self.s,
                M + i as f32 * slot + gap / 2.0,
                self.y + h - bh,
                slot - gap,
                bh,
                color,
            );
        }
        if let Some(l) = limit {
            let ly = self.y + h - h * (l as f32 / max);
            let mut pb = PathBuilder::new();
            pb.move_to(M, ly);
            pb.line_to(W - M, ly);
            if let Some(p) = pb.finish() {
                self.s.set_fill(None);
                self.s.set_stroke(Some(Stroke {
                    dash: Some(StrokeDash {
                        array: vec![3.0, 2.0],
                        offset: 0.0,
                    }),
                    ..stroke(ink(), 0.7)
                }));
                self.s.draw_path(&p);
                self.s.set_stroke(None);
            }
        }
        hline(self.s, M, W - M, self.y + h, line(), 0.5);
        text(self.s, &self.f.mono, 7.0, dim(), M, self.y + h + 10.0, "0:00");
        text_right(self.s, &self.f.mono, 7.0, dim(), W - M, self.y + h + 10.0, end_label);
        self.y += h + 26.0;
    }

    /// `● label ……… count` rows with a line under each.
    fn counted(&mut self, items: &[(rgb::Color, String, u64)]) {
        for (color, label, count) in items {
            dot(self.s, M + 3.0, self.y + 5.5, *color);
            let l = fit(&self.f.sans, 8.5, label, CONTENT_W - 80.0);
            text(self.s, &self.f.sans, 8.5, ink(), M + 14.0, self.y + 8.5, &l);
            text_right(
                self.s,
                &self.f.sans,
                8.5,
                ink(),
                W - M,
                self.y + 8.5,
                &thousands(*count),
            );
            hline(self.s, M, W - M, self.y + 16.0, line(), 0.5);
            self.y += 21.0;
        }
        self.y += 8.0;
    }

    /// "Command to repeat this test": numbered rows in a box, as many as
    /// fit above the footer. Returns how many were drawn; on a fresh page
    /// the heading says "(continued)". Too little room for three rows:
    /// nothing is drawn here and the whole command starts on the next page.
    fn command(&mut self, rows: &[(Option<usize>, String)], continued: bool) -> usize {
        let bottom = H - 66.0;
        let head = if continued { 15.0 } else { 23.0 };
        let fits = ((bottom - self.y - head - 14.0) / CMD_ROW).floor().max(0.0) as usize;
        if !continued && fits < 3 {
            return 0;
        }
        let n = fits.min(rows.len());
        if n == 0 {
            return 0;
        }
        if !continued {
            self.gap(8.0);
        }
        self.caption(if continued {
            "Command to repeat this test (continued)"
        } else {
            "Command to repeat this test"
        });
        let h = n as f32 * CMD_ROW + 12.0;
        box_path(
            self.s,
            rounded(M, self.y, CONTENT_W, h, 3.0),
            Some(rgb::Color::new(0xf5, 0xf6, 0xf7)),
            Some(line()),
        );
        for (i, (number, text_row)) in rows.iter().take(n).enumerate() {
            let base = self.y + 6.0 + (i as f32 + 1.0) * CMD_ROW - 2.5;
            if let Some(num) = number {
                text_right(
                    self.s,
                    &self.f.mono,
                    CMD_SIZE,
                    dim(),
                    M + CMD_GUTTER - 4.0,
                    base,
                    &num.to_string(),
                );
            }
            text(
                self.s,
                &self.f.mono,
                CMD_SIZE,
                ink(),
                M + CMD_GUTTER + 6.0,
                base,
                text_row,
            );
        }
        self.y += h + 10.0;
        n
    }
}

fn status_color(label: &str, ok: bool) -> rgb::Color {
    if ok {
        green()
    } else if label.starts_with('4') {
        amber()
    } else {
        red()
    }
}

// ---------------------------------------------------------------- load test

fn load_page_one(c: &mut Canvas, r: &Report, s: &LoadSummary) {
    c.verdict(r);
    c.caption("Target");
    c.row("Request", &r.target);
    c.row("Environment", r.environment.as_deref().unwrap_or("none"));
    c.limits(&r.limits);
    c.gap(10.0);
    c.caption("Summary");
    c.cards(&[
        ("Requests".into(), thousands(s.count)),
        ("Total time".into(), format_ms(s.duration_ms)),
        ("Requests / s".into(), format!("{}", s.rps.round())),
        ("Average".into(), format_ms(s.avg_ms)),
        ("Fastest".into(), format_ms(s.fastest_ms)),
        ("Slowest".into(), format_ms(s.slowest_ms)),
    ]);
    if !s.histogram.is_empty() {
        c.caption("Response time histogram");
        c.histogram(&s.histogram);
    }
    if !s.percentiles.is_empty() {
        c.caption("Latency percentiles");
        // Percentiles with a limit are marked; with none, p95 as before.
        let marked: Vec<u8> = [(95, "p95_ms"), (99, "p99_ms")]
            .into_iter()
            .filter(|(_, m)| limit_of(r, m).is_some())
            .map(|(p, _)| p)
            .collect();
        c.percentiles(&s.percentiles, if marked.is_empty() { &[95] } else { &marked });
    }
}

fn limit_of(r: &Report, metric: &str) -> Option<f64> {
    r.limits.iter().find(|l| l.metric == metric).map(|l| l.max)
}

fn load_page_two(c: &mut Canvas, r: &Report, s: &LoadSummary, config: &[(String, String)]) {
    let secs = s.timeline.len();
    let end = format!("{}:{:02}", secs / 60, secs % 60);
    if !s.timeline.is_empty() {
        c.caption("Throughput · req/s");
        let calls: Vec<f64> = s.timeline.iter().map(|t| t.calls as f64).collect();
        c.bars(&calls, teal(), None, &end);
        for (p, limit, latency) in s.latency_timelines(limit_of(r, "p95_ms"), limit_of(r, "p99_ms")) {
            c.caption(&match limit {
                Some(l) => format!("p{p} latency · limit {l} ms"),
                None => format!("p{p} latency"),
            });
            c.bars(&latency, bar_amber(), limit, &end);
        }
    }
    if !s.statuses.is_empty() {
        c.caption(&format!("Status codes · errors {}", pct_label(s.error_pct())));
        let items: Vec<_> = s
            .statuses
            .iter()
            .take(6)
            .map(|st| (status_color(&st.label, st.ok), st.label.clone(), st.count))
            .collect();
        c.counted(&items);
    }
    if !s.errors.is_empty() {
        c.caption("Top errors");
        let items: Vec<_> = s
            .errors
            .iter()
            .take(5)
            .map(|(m, n)| (status_color(m, false), m.clone(), *n))
            .collect();
        c.counted(&items);
    }
    c.caption("Test config");
    for (k, v) in config {
        c.row(k, v);
    }
}

// ---------------------------------------------------------------- scenario test

fn scenario_page_one(c: &mut Canvas, r: &Report) {
    let ReportBody::Scenario {
        steps,
        failed,
        iterations,
        passed,
        failed_count,
        skipped,
        avg_ms,
        p95_ms,
        ..
    } = &r.body
    else {
        return;
    };
    c.verdict(r);
    c.caption("Target");
    c.row("Scenario", &r.target);
    c.row("Environment", r.environment.as_deref().unwrap_or("none"));
    c.row("Iterations", &iterations.to_string());
    c.gap(10.0);
    c.caption("Summary");
    c.cards(&[
        ("Passed".into(), passed.to_string()),
        ("Failed".into(), failed_count.to_string()),
        ("Skipped".into(), skipped.to_string()),
        ("Average".into(), format_ms(*avg_ms)),
        ("p95".into(), format_ms(*p95_ms)),
        ("Total time".into(), format_ms(r.duration_ms)),
    ]);
    c.caption("Steps");
    step_rows(c, steps, 16);
    if let Some(f) = failed {
        c.gap(6.0);
        c.caption("Failed check");
        let h = 46.0;
        box_path(
            c.s,
            rounded(M, c.y, CONTENT_W, h, 3.0),
            Some(rgb::Color::new(0xfb, 0xec, 0xeb)),
            Some(red()),
        );
        text(
            c.s,
            &c.f.bold,
            8.5,
            ink(),
            M + 12.0,
            c.y + 14.0,
            &fit(&c.f.bold, 8.5, &f.step, CONTENT_W - 24.0),
        );
        let expected = fit(&c.f.mono, 8.0, &format!("expected  {}", f.expected), CONTENT_W - 24.0);
        let actual = fit(&c.f.mono, 8.0, &format!("got       {}", f.actual), CONTENT_W - 24.0);
        text(c.s, &c.f.mono, 8.0, green(), M + 12.0, c.y + 27.0, &expected);
        text(c.s, &c.f.mono, 8.0, red(), M + 12.0, c.y + 39.0, &actual);
        c.y += h + 12.0;
    }
}

fn step_rows(c: &mut Canvas, steps: &[StepLine], max: usize) {
    for st in steps.iter().take(max) {
        match st.outcome {
            CaseOutcome::Passed => check_mark(c.s, M, c.y + 5.0, true),
            CaseOutcome::Failed => check_mark(c.s, M, c.y + 5.0, false),
            CaseOutcome::Skipped => text(c.s, &c.f.sans, 8.5, dim(), M + 1.0, c.y + 8.5, "–"),
        }
        text(c.s, &c.f.mono_bold, 7.0, dim(), M + 14.0, c.y + 8.0, &st.badge);
        let name = fit(&c.f.sans, 8.5, &st.name, CONTENT_W - 160.0);
        text(c.s, &c.f.sans, 8.5, ink(), M + 48.0, c.y + 8.5, &name);
        let status = if st.outcome == CaseOutcome::Skipped {
            "skipped".to_string()
        } else {
            st.status.clone()
        };
        text_right(c.s, &c.f.sans, 8.5, dim(), W - M - 60.0, c.y + 8.5, &status);
        if st.outcome != CaseOutcome::Skipped {
            text_right(c.s, &c.f.sans, 8.5, ink(), W - M, c.y + 8.5, &format_ms(st.duration_ms));
        }
        hline(c.s, M, W - M, c.y + 14.0, line(), 0.5);
        c.y += 19.0;
    }
    if steps.len() > max {
        text(
            c.s,
            &c.f.sans,
            8.0,
            dim(),
            M,
            c.y + 8.0,
            &format!("… {} more steps", steps.len() - max),
        );
        c.y += 16.0;
    }
    c.y += 6.0;
}

fn scenario_page_two(c: &mut Canvas, r: &Report) {
    let ReportBody::Scenario { steps, variables, .. } = &r.body else {
        return;
    };
    c.caption("Time per step");
    let max = steps.iter().map(|s| s.duration_ms).fold(1.0, f64::max) as f32;
    let label_w = 150.0;
    for st in steps.iter().take(24) {
        let name = fit(&c.f.sans, 8.0, &st.name, label_w - 8.0);
        text(c.s, &c.f.sans, 8.0, ink(), M, c.y + 7.5, &name);
        let color = match st.outcome {
            CaseOutcome::Failed => red(),
            CaseOutcome::Skipped => line(),
            CaseOutcome::Passed => teal(),
        };
        if st.outcome == CaseOutcome::Skipped {
            text_right(c.s, &c.f.sans, 7.5, dim(), W - M, c.y + 7.5, "skipped");
        } else {
            let w = (CONTENT_W - label_w - 52.0) * (st.duration_ms as f32 / max);
            fill_rect(c.s, M + label_w, c.y + 1.5, w, 7.0, color);
            text_right(c.s, &c.f.mono, 7.5, ink(), W - M, c.y + 7.5, &format_ms(st.duration_ms));
        }
        c.y += 12.5;
    }
    c.gap(14.0);
    c.caption("Variables used");
    if variables.is_empty() {
        c.row("", "none");
    } else {
        let list = variables
            .iter()
            .map(|v| format!("{{{{{v}}}}}"))
            .collect::<Vec<_>>()
            .join("  ");
        for line in wrap(&c.f.mono, 8.0, &list, CONTENT_W) {
            text(c.s, &c.f.mono, 8.0, ink(), M, c.y + 8.0, &line);
            c.y += 13.0;
        }
    }
    c.gap(6.0);
    c.row(
        "Environment",
        &match &r.environment {
            Some(e) => format!("{e} · variable names only, no values"),
            None => "none".into(),
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use funnel_domain::loadtest::{Limits, LoadRun, LoadRunId, LoadTest, LoadTestId, StatusCount, Tick};

    const FONTS: ReportFonts = ReportFonts {
        sans: include_bytes!("../../funnel-desktop/assets/fonts/IBMPlexSans-Regular.ttf"),
        sans_bold: include_bytes!("../../funnel-desktop/assets/fonts/IBMPlexSans-SemiBold.ttf"),
        mono: include_bytes!("../../funnel-desktop/assets/fonts/JetBrainsMono-Regular.ttf"),
        mono_bold: include_bytes!("../../funnel-desktop/assets/fonts/JetBrainsMono-SemiBold.ttf"),
    };

    fn load_run() -> LoadRun {
        let mut config: LoadTest = serde_json::from_value(serde_json::json!({
            "id": LoadTestId::new(), "name": "Create session", "collection": funnel_domain::CollectionId::new(),
            "request": funnel_domain::RequestId::new(), "stop": {"requests": 10000}, "concurrency": 50, "timeout_secs": 20
        }))
        .unwrap();
        config.limits = Limits {
            avg_ms: Some(3000),
            p95_ms: Some(300),
            error_pct: Some(1.0),
            ..Default::default()
        };
        let hist = [
            (12.0, 140),
            (40.0, 2210),
            (68.0, 3920),
            (96.0, 2150),
            (124.0, 840),
            (152.0, 390),
            (180.0, 190),
            (300.0, 90),
            (612.0, 70),
        ];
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
                percentiles: vec![
                    (10, 34.0),
                    (25, 52.0),
                    (50, 71.0),
                    (75, 98.0),
                    (90, 146.0),
                    (95, 212.0),
                    (99, 498.0),
                ],
                histogram: hist.to_vec(),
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
                errors: vec![
                    ("429 rate limit exceeded (60/min per IP)".into(), 84),
                    ("503 upstream auth-db timeout".into(), 36),
                ],
                timeline: (0..21)
                    .map(|i| Tick {
                        calls: 380 + (i * 37 % 90) as u64,
                        failed: 5,
                        p95_ms: 150.0 + (i * 53 % 80) as f64,
                        p99_ms: Some(190.0 + (i * 53 % 80) as f64),
                        error: None,
                    })
                    .collect(),
                samples: Vec::new(),
            },
            cancelled: false,
            error: None,
            not_saved: None,
        }
    }

    #[test]
    fn a_load_report_is_a_two_page_pdf() {
        let report = Report::from_load(&load_run());
        let pdf = render(
            &report,
            FONTS,
            &PdfInfo {
                version: "1.2.4",
                hostname: "imam-macbook",
            },
        )
        .unwrap();
        if let Ok(dir) = std::env::var("REPORT_PDF_OUT") {
            std::fs::write(format!("{dir}/load.pdf"), &pdf).unwrap();
        }
        assert!(pdf.starts_with(b"%PDF-"));
        assert!(pdf.len() > 10_000, "fonts and pages are in it");
    }

    #[test]
    fn a_scenario_report_has_steps_and_the_failed_check() {
        use funnel_domain::testing::{AssertionResult, CaseResult, RunId, SuiteId, TestRun};
        let case = |step: usize, name: &str, badge: &str, outcome: CaseOutcome, status: &str, ms: f64| CaseResult {
            step,
            iteration: 0,
            request_name: name.into(),
            badge: badge.into(),
            outcome,
            status: status.into(),
            duration_ms: ms,
            assertions: if outcome == CaseOutcome::Failed {
                vec![AssertionResult {
                    description: "status is 200".into(),
                    passed: false,
                    actual: "503".into(),
                }]
            } else {
                Vec::new()
            },
            error: None,
            body: None,
        };
        let run = TestRun {
            id: RunId::new(),
            suite: SuiteId::new(),
            suite_name: "Checkout end-to-end".into(),
            number: 12,
            started_at: "2026-10-30T09:59:00Z".parse().unwrap(),
            duration_ms: 1840.0,
            environment: Some("Staging".into()),
            iterations: 1,
            cases: vec![
                case(0, "Create session", "POST", CaseOutcome::Passed, "200", 142.0),
                case(1, "Get cart", "GET", CaseOutcome::Passed, "200", 64.0),
                case(2, "CreateOrder", "RPC", CaseOutcome::Failed, "UNAVAILABLE", 1210.0),
                case(3, "Pay order", "POST", CaseOutcome::Skipped, "", 0.0),
            ],
            cancelled: false,
        };
        let report = Report::from_test(&run, vec!["host".into(), "token".into(), "cart_id".into()]);
        let pdf = render(
            &report,
            FONTS,
            &PdfInfo {
                version: "1.2.4",
                hostname: "imam-macbook",
            },
        )
        .unwrap();
        if let Ok(dir) = std::env::var("REPORT_PDF_OUT") {
            std::fs::write(format!("{dir}/scenario.pdf"), &pdf).unwrap();
        }
        assert!(pdf.starts_with(b"%PDF-"));
    }

    fn long_command() -> String {
        let body: String = (0..400)
            .map(|i| format!("\"field_{i}\":\"value number {i}\""))
            .collect::<Vec<_>>()
            .join(",");
        format!(
            "oha \\\n-n 10000 -c 50 -t 20s \\\n-m POST \\\n-H 'Authorization: ••••' \\\n-H 'Cookie: ••••' \\\n-d '{{{body}}}' \\\n'https://api.example.com/v1/sessions'"
        )
    }

    #[test]
    fn long_text_is_cut_to_the_line_quickly() {
        let f = Fonts::load(FONTS).unwrap();
        let long = "wide é ".repeat(20_000);
        let begun = std::time::Instant::now();
        let cut = fit(&f.sans, 9.0, &long, 200.0);
        assert!(begun.elapsed().as_secs() < 5, "{:?}", begun.elapsed());
        assert!(cut.ends_with('…') && f.sans.width(&cut, 9.0) <= 200.0 && f.sans.width(&cut, 9.0) > 170.0);
        assert_eq!(fit(&f.sans, 9.0, "short", 200.0), "short");
        let lines = wrap(&f.sans, 9.0, &format!("a {}", "x".repeat(500)), 200.0);
        assert!(lines.iter().all(|l| f.sans.width(l, 9.0) <= 200.0));
    }

    #[test]
    fn command_rows_wrap_but_never_cut() {
        let f = Fonts::load(FONTS).unwrap();
        let cmd = long_command();
        let rows = command_rows(&f, &cmd);
        let numbered: Vec<usize> = rows.iter().filter_map(|r| r.0).collect();
        assert_eq!(
            numbered,
            (1..=cmd.lines().count()).collect::<Vec<_>>(),
            "one number per command line"
        );
        assert!(rows.len() > cmd.lines().count(), "the body wraps over several rows");
        // Put back together, the rows are the command exactly.
        let mut rebuilt = String::new();
        for (i, (n, text)) in rows.iter().enumerate() {
            if n.is_some() && i > 0 {
                rebuilt.push('\n');
            }
            rebuilt.push_str(text);
        }
        assert_eq!(rebuilt, cmd);
    }

    #[test]
    fn a_short_command_fits_on_page_two_and_a_long_one_continues() {
        let f = Fonts::load(FONTS).unwrap();
        let info = PdfInfo {
            version: "1.2.4",
            hostname: "imam-macbook",
        };
        let mut run = load_run();
        run.command = "oha \\\n-n 10000 -c 50 \\\n'https://api.example.com/v1/sessions'".into();
        let (_, pages) = build(&Report::from_load(&run), &f, &info, None).unwrap();
        assert_eq!(pages, 2);
        run.command = long_command();
        let report = Report::from_load(&run);
        let (_, pages) = build(&report, &f, &info, None).unwrap();
        assert!(pages >= 3, "{pages} pages");
        let pdf = render(&report, FONTS, &info).unwrap();
        if let Ok(dir) = std::env::var("REPORT_PDF_OUT") {
            std::fs::write(format!("{dir}/long.pdf"), &pdf).unwrap();
        }
    }

    #[test]
    fn the_fxd_paths_parse() {
        for d in FXD_PATHS {
            assert!(svg_path(d, |x, y| (x, y)).is_some(), "{d}");
        }
    }
}
