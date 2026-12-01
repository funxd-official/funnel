//! Tools: compare two texts, tidy JSON and SQL, Base64 ↔ text and files.

use crate::changes::{diff_slices, LineKind};
use base64::engine::{general_purpose, DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use base64::Engine as _;
use std::ops::Range;

/// The largest file Base64 tools open, and the largest Base64 text they take.
pub const FILE_LIMIT: usize = 20 * 1024 * 1024;
pub const BASE64_LIMIT: usize = FILE_LIMIT / 3 * 4 + 4096;

/// Why a text can't be used, and where. `at` is a char index into the text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub label: &'static str,
    pub message: String,
    pub at: usize,
}

/// `(line, column)` of a char index, both from 1.
pub fn line_column(text: &str, at: usize) -> (usize, usize) {
    let (mut line, mut column) = (1, 1);
    for ch in text.chars().take(at) {
        if ch == '\n' {
            line += 1;
            column = 1;
        } else {
            column += 1;
        }
    }
    (line, column)
}

// ---------------------------------------------------------------- JSON

/// JSON one value per line. Only the spacing changes (and the order of the
/// keys with `sort_keys`): numbers and strings keep their exact text.
pub fn format_json(text: &str, sort_keys: bool) -> Result<String, Problem> {
    let body = text.strip_prefix('\u{feff}').unwrap_or(text);
    let bom = text.chars().count() - body.chars().count();
    if let Err(e) = serde_json::from_str::<serde::de::IgnoredAny>(body) {
        let full = e.to_string();
        let reason = full.split(" at line ").next().unwrap_or(&full);
        let (line, column) = (e.line().max(1), e.column().max(1));
        return Err(Problem {
            label: "Invalid JSON",
            message: format!("Line {line}, column {column}: {reason}."),
            at: bom + offset_of(body, line, column),
        });
    }
    let mut reader = Reader { rest: body };
    let value = reader.value(0).ok_or(Problem {
        label: "Invalid JSON",
        message: "It is nested too deeply.".into(),
        at: 0,
    })?;
    let mut out = String::with_capacity(body.len() * 2);
    write_json(&value, sort_keys, 0, &mut out);
    Ok(out)
}

/// Char index of a line and serde's column (which counts bytes).
fn offset_of(text: &str, line: usize, column: usize) -> usize {
    let mut chars = 0;
    for (i, l) in text.split('\n').enumerate() {
        if i + 1 == line {
            let mut end = (column - 1).min(l.len());
            while !l.is_char_boundary(end) {
                end -= 1;
            }
            return chars + l[..end].chars().count();
        }
        chars += l.chars().count() + 1;
    }
    text.chars().count()
}

enum Json<'a> {
    /// A string, number or literal, as written.
    Atom(&'a str),
    Array(Vec<Json<'a>>),
    Object(Vec<(&'a str, Json<'a>)>),
}

/// Reads text already known to be valid JSON.
struct Reader<'a> {
    rest: &'a str,
}

impl<'a> Reader<'a> {
    /// Deeper than any real document, shallow enough for the stack.
    const MAX_DEPTH: usize = 512;

    fn skip(&mut self, extra: &[char]) {
        self.rest = self
            .rest
            .trim_start_matches(|c: char| matches!(c, ' ' | '\t' | '\n' | '\r') || extra.contains(&c));
    }

    fn take(&mut self, len: usize) -> &'a str {
        let (a, b) = self.rest.split_at(len);
        self.rest = b;
        a
    }

    fn atom(&mut self) -> &'a str {
        let bytes = self.rest.as_bytes();
        let len = if bytes.first() == Some(&b'"') {
            let mut i = 1;
            while i < bytes.len() && bytes[i] != b'"' {
                i += if bytes[i] == b'\\' { 2 } else { 1 };
            }
            i + 1
        } else {
            bytes
                .iter()
                .position(|b| matches!(b, b',' | b']' | b'}' | b' ' | b'\t' | b'\n' | b'\r'))
                .unwrap_or(bytes.len())
        };
        self.take(len)
    }

    /// `None` when nested deeper than [`Self::MAX_DEPTH`].
    fn value(&mut self, depth: usize) -> Option<Json<'a>> {
        if depth > Self::MAX_DEPTH {
            return None;
        }
        self.skip(&[]);
        match self.rest.as_bytes().first() {
            Some(b'[') => {
                self.take(1);
                let mut items = Vec::new();
                loop {
                    self.skip(&[',']);
                    if self.rest.starts_with(']') {
                        self.take(1);
                        return Some(Json::Array(items));
                    }
                    items.push(self.value(depth + 1)?);
                }
            }
            Some(b'{') => {
                self.take(1);
                let mut fields = Vec::new();
                loop {
                    self.skip(&[',']);
                    if self.rest.starts_with('}') {
                        self.take(1);
                        return Some(Json::Object(fields));
                    }
                    let key = self.atom();
                    self.skip(&[':']);
                    fields.push((key, self.value(depth + 1)?));
                }
            }
            _ => Some(Json::Atom(self.atom())),
        }
    }
}

fn write_json(value: &Json, sort: bool, depth: usize, out: &mut String) {
    let indent = |out: &mut String, n: usize| {
        out.push('\n');
        out.extend(std::iter::repeat_n("  ", n));
    };
    match value {
        Json::Atom(text) => out.push_str(text),
        Json::Array(items) if items.is_empty() => out.push_str("[]"),
        Json::Object(fields) if fields.is_empty() => out.push_str("{}"),
        Json::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                indent(out, depth + 1);
                write_json(item, sort, depth + 1, out);
            }
            indent(out, depth);
            out.push(']');
        }
        Json::Object(fields) => {
            let mut order: Vec<&(&str, Json)> = fields.iter().collect();
            if sort {
                order.sort_by_key(|(key, _)| *key);
            }
            out.push('{');
            for (i, (key, item)) in order.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                indent(out, depth + 1);
                out.push_str(key);
                out.push_str(": ");
                write_json(item, sort, depth + 1, out);
            }
            indent(out, depth);
            out.push('}');
        }
    }
}

// ---------------------------------------------------------------- SQL

/// SQL with one clause per line and keywords in capitals. Not a parser: only
/// quotes, brackets and comments that never close are reported, so every
/// dialect's own syntax passes.
pub fn format_sql(text: &str) -> Result<String, Problem> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    // `\'` is an escape in some dialects and a plain backslash in others.
    let spans = sql_literals(text, false).or_else(|p| sql_literals(text, true).map_err(|_| p))?;
    // The formatter never sees what is quoted: it doesn't know every
    // dialect's quotes and would put spaces inside them. A plain string
    // stands in (a name would make it read the whole rest of a long line).
    let mut mark = "funnel_q".to_string();
    while text.contains(&mark) {
        mark.push('q');
    }
    let chars: Vec<char> = text.chars().collect();
    let mut hidden = String::with_capacity(text.len());
    let mut at = 0;
    for (n, span) in spans.iter().enumerate() {
        hidden.extend(&chars[at..span.start]);
        hidden.push_str(&format!("'{mark}{n}'"));
        at = span.end;
    }
    hidden.extend(&chars[at..]);
    // The formatter reads each name up to the next space: a long line without
    // any takes it seconds, so it gets some (a list is spaced out anyway).
    let longest = |text: &str| text.split_whitespace().map(str::len).max().unwrap_or(0);
    if longest(&hidden) > 2_000 {
        hidden = hidden.replace(',', ", ");
        if longest(&hidden) > 5_000 {
            return Ok(text.to_string());
        }
    }
    let options = sqlformat::FormatOptions {
        uppercase: Some(true),
        ..Default::default()
    };
    // A bug in the formatter must not take the app down with it.
    let Ok(tidy) = std::panic::catch_unwind(|| sqlformat::format(&hidden, &sqlformat::QueryParams::None, &options))
    else {
        return Ok(text.to_string());
    };
    let mut out = String::with_capacity(tidy.len());
    let mut rest = tidy.as_str();
    for (n, span) in spans.iter().enumerate() {
        let name = format!("'{mark}{n}'");
        let Some((before, after)) = rest.split_once(&name) else {
            return Ok(text.to_string());
        };
        out.push_str(before);
        out.extend(&chars[span.clone()]);
        rest = after;
    }
    out.push_str(rest);
    // Only spacing and keyword case may differ; otherwise keep the text.
    let bare = |t: &str| {
        t.chars()
            .filter(|c| !c.is_whitespace())
            .flat_map(char::to_lowercase)
            .collect::<String>()
    };
    Ok(if bare(&out) == bare(text) {
        out
    } else {
        text.to_string()
    })
}

/// The parts of SQL to leave alone, as char ranges: quoted text and names,
/// `$$ … $$` and `{{variables}}`. An error when something never closes.
fn sql_literals(text: &str, backslash: bool) -> Result<Vec<Range<usize>>, Problem> {
    let chars: Vec<char> = text.chars().collect();
    let problem = |what: &'static str, label: &'static str, at: usize| {
        let (line, column) = line_column(text, at);
        Problem {
            label,
            message: format!("Line {line}, column {column}: this {what} never closes."),
            at,
        }
    };
    let find = |from: usize, needle: &[char]| (from..chars.len()).find(|&i| chars[i..].starts_with(needle));
    let mut spans = Vec::new();
    let mut open = Vec::new();
    let mut braces = true;
    let mut i = 0;
    while i < chars.len() {
        let start = i;
        match chars[i] {
            q @ ('\'' | '"' | '`') => {
                i += 1;
                loop {
                    match chars.get(i) {
                        None => return Err(problem("quote", "Unclosed quote", start)),
                        Some('\\') if backslash => i += 2,
                        // A doubled quote is the quote itself: it closes and reopens.
                        Some(c) if *c == q => break,
                        Some(_) => i += 1,
                    }
                }
                spans.push(start..i + 1);
            }
            '-' if chars.get(i + 1) == Some(&'-') => i = find(i, &['\n']).unwrap_or(chars.len()),
            '/' if chars.get(i + 1) == Some(&'*') => match find(i + 2, &['*', '/']) {
                Some(end) => i = end + 1,
                None => return Err(problem("comment", "Unclosed comment", i)),
            },
            '{' if braces && chars.get(i + 1) == Some(&'{') => match find(i + 2, &['}', '}']) {
                Some(end) => {
                    i = end + 1;
                    spans.push(start..end + 2);
                }
                // None further on either.
                None => braces = false,
            },
            // PostgreSQL: $$ … $$ and $tag$ … $tag$.
            '$' => {
                let end = (i + 1..chars.len()).find(|&k| !(chars[k].is_alphanumeric() || chars[k] == '_'));
                if let Some(end) = end.filter(|&k| chars[k] == '$' && !chars[i + 1].is_ascii_digit()) {
                    match find(end + 1, &chars[i..=end]) {
                        Some(close) => i = close + (end - i),
                        None => return Err(problem("quote", "Unclosed quote", i)),
                    }
                    spans.push(start..i + 1);
                }
            }
            '(' => open.push(i),
            ')' => {
                open.pop();
            }
            _ => {}
        }
        i += 1;
    }
    match open.pop() {
        Some(at) => Err(problem("bracket", "Unclosed bracket", at)),
        None => Ok(whole_names(&chars, spans)),
    }
}

/// With what they are written together with: `N'x'`, `'it''s'`, `o."name"`.
fn whole_names(chars: &[char], spans: Vec<Range<usize>>) -> Vec<Range<usize>> {
    let joined = |c: &char| c.is_alphanumeric() || matches!(c, '_' | '.');
    let mut out: Vec<Range<usize>> = Vec::new();
    for span in spans {
        let before = chars[..span.start].iter().rev().take_while(|c| joined(c)).count();
        let after = chars[span.end..].iter().take_while(|c| joined(c)).count();
        let span = span.start - before..span.end + after;
        match out.last_mut() {
            Some(last) if span.start <= last.end => last.end = span.end,
            _ => out.push(span),
        }
    }
    out
}

// ---------------------------------------------------------------- diff

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    Same,
    Changed,
    Added,
    Removed,
    /// Too many different lines to match up: the sides just follow each other.
    Unaligned,
}

/// One line of one side, with the char ranges that differ from the other.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cell {
    pub number: usize,
    pub text: String,
    pub marks: Vec<Range<usize>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub kind: RowKind,
    pub left: Option<Cell>,
    pub right: Option<Cell>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Comparison {
    pub rows: Vec<Row>,
    pub changed: usize,
    pub added: usize,
    pub removed: usize,
}

impl Comparison {
    pub fn is_same(&self) -> bool {
        self.rows.iter().all(|r| r.kind == RowKind::Same)
    }

    pub fn is_aligned(&self) -> bool {
        self.rows.iter().all(|r| r.kind != RowKind::Unaligned)
    }

    /// Rows to stop at, one per difference (an unaligned block is one).
    pub fn stops(&self) -> Vec<usize> {
        (0..self.rows.len())
            .filter(|&i| match self.rows[i].kind {
                RowKind::Same => false,
                RowKind::Unaligned => i == 0 || self.rows[i - 1].kind != RowKind::Unaligned,
                _ => true,
            })
            .collect()
    }

    /// The whole result as text, `-` and `+` before changed lines.
    pub fn to_text(&self) -> String {
        let mut out = String::new();
        let mut line = |sign: char, cell: &Cell| {
            out.push(sign);
            out.push(' ');
            out.push_str(&cell.text);
            out.push('\n');
        };
        let mut i = 0;
        while i < self.rows.len() {
            if self.rows[i].kind == RowKind::Same {
                self.rows[i].left.iter().for_each(|c| line(' ', c));
                i += 1;
                continue;
            }
            let end = (i..self.rows.len())
                .find(|&k| self.rows[k].kind == RowKind::Same)
                .unwrap_or(self.rows.len());
            let block = &self.rows[i..end];
            block.iter().filter_map(|r| r.left.as_ref()).for_each(|c| line('-', c));
            block.iter().filter_map(|r| r.right.as_ref()).for_each(|c| line('+', c));
            i = end;
        }
        out
    }
}

/// Compare line by line, and word by word inside changed lines. Line endings
/// (CRLF or LF) don't count.
pub fn compare(left: &str, right: &str) -> Comparison {
    let a: Vec<&str> = left.lines().collect();
    let b: Vec<&str> = right.lines().collect();
    let mut out = Comparison::default();
    let cell = |number: usize, text: &str, marks| {
        Some(Cell {
            number: number + 1,
            text: text.to_string(),
            marks,
        })
    };
    let Some(steps) = diff_slices(&a, &b) else {
        out.removed = a.len();
        out.added = b.len();
        out.rows = (0..a.len().max(b.len()))
            .map(|i| Row {
                kind: RowKind::Unaligned,
                left: a.get(i).and_then(|t| cell(i, t, Vec::new())),
                right: b.get(i).and_then(|t| cell(i, t, Vec::new())),
            })
            .collect();
        return out;
    };
    let (mut i, mut j, mut k) = (0, 0, 0);
    while k < steps.len() {
        if steps[k] == LineKind::Same {
            out.rows.push(Row {
                kind: RowKind::Same,
                left: cell(i, a[i], Vec::new()),
                right: cell(j, b[j], Vec::new()),
            });
            (i, j, k) = (i + 1, j + 1, k + 1);
            continue;
        }
        let (mut del, mut add) = (i, j);
        while k < steps.len() && steps[k] != LineKind::Same {
            if steps[k] == LineKind::Removed {
                del += 1;
            } else {
                add += 1;
            }
            k += 1;
        }
        let lone = del - i == 1 && add - j == 1;
        while i < del || j < add {
            if i < del && j < add && (lone || first_word(a[i]) == first_word(b[j])) {
                let (ma, mb) = word_marks(a[i], b[j]);
                out.rows.push(Row {
                    kind: RowKind::Changed,
                    left: cell(i, a[i], ma),
                    right: cell(j, b[j], mb),
                });
                out.changed += 1;
                (i, j) = (i + 1, j + 1);
            } else if j < add && !a[i..del].iter().any(|l| first_word(l) == first_word(b[j])) {
                out.rows.push(Row {
                    kind: RowKind::Added,
                    left: None,
                    right: cell(j, b[j], Vec::new()),
                });
                out.added += 1;
                j += 1;
            } else if i < del {
                out.rows.push(Row {
                    kind: RowKind::Removed,
                    left: cell(i, a[i], Vec::new()),
                    right: None,
                });
                out.removed += 1;
                i += 1;
            } else {
                out.rows.push(Row {
                    kind: RowKind::Added,
                    left: None,
                    right: cell(j, b[j], Vec::new()),
                });
                out.added += 1;
                j += 1;
            }
        }
    }
    out
}

/// What a line is about: its key or first word.
fn first_word(line: &str) -> &str {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let start = line.find(is_word).unwrap_or(line.len());
    let rest = &line[start..];
    let end = rest.find(|c| !is_word(c)).unwrap_or(rest.len());
    if end == 0 {
        line.trim()
    } else {
        &rest[..end]
    }
}

fn words(line: &str) -> Vec<&str> {
    let class = |c: char| match c {
        c if c.is_alphanumeric() || c == '_' => 0,
        c if c.is_whitespace() => 1,
        _ => 2,
    };
    let mut out = Vec::new();
    let mut start = 0;
    let mut last = None;
    for (i, ch) in line.char_indices() {
        let now = class(ch);
        // Punctuation stays one character each.
        if last.is_some_and(|l| l != now || now == 2) {
            out.push(&line[start..i]);
            start = i;
        }
        last = Some(now);
    }
    if start < line.len() {
        out.push(&line[start..]);
    }
    out
}

/// Word comparison is per line; past this many pairs the whole line is marked.
const WORD_LIMIT: usize = 250_000;

fn word_marks(left: &str, right: &str) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
    let (a, b) = (words(left), words(right));
    let whole = |t: &str| std::iter::once(0..t.chars().count()).collect::<Vec<_>>();
    let steps = match a.len() * b.len() <= WORD_LIMIT {
        true => diff_slices(&a, &b),
        false => None,
    };
    let Some(steps) = steps else {
        return (whole(left), whole(right));
    };
    let (mut ma, mut mb) = (Vec::new(), Vec::new());
    let (mut i, mut j, mut x, mut y) = (0, 0, 0, 0);
    let mark = |list: &mut Vec<Range<usize>>, from: usize, to: usize| match list.last_mut() {
        Some(last) if last.end == from => last.end = to,
        _ => list.push(from..to),
    };
    for step in steps {
        if step != LineKind::Added {
            let to = x + a[i].chars().count();
            if step == LineKind::Removed {
                mark(&mut ma, x, to);
            }
            (i, x) = (i + 1, to);
        }
        if step != LineKind::Removed {
            let to = y + b[j].chars().count();
            if step == LineKind::Added {
                mark(&mut mb, y, to);
            }
            (j, y) = (j + 1, to);
        }
    }
    (ma, mb)
}

// ---------------------------------------------------------------- Base64

pub fn encode(bytes: &[u8]) -> String {
    general_purpose::STANDARD.encode(bytes)
}

/// Base64, URL-safe Base64 or a data URL; spaces and line breaks are skipped.
pub fn decode(text: &str) -> Result<Vec<u8>, Problem> {
    let start = data_url_body(text).unwrap_or(0);
    let skipped = text[..start].chars().count();
    let mut clean = Vec::with_capacity(text.len() - start);
    let mut padding = None;
    let refuse = |at: usize, ch: char| {
        let (line, column) = line_column(text, at);
        let place = match line {
            1 => format!("Character {}", at + 1),
            _ => format!("Character {} (line {line}, column {column})", at + 1),
        };
        Problem {
            label: "Not Base64",
            message: format!("{place}: \"{ch}\" isn't allowed."),
            at,
        }
    };
    for (i, ch) in text[start..].chars().enumerate() {
        let at = skipped + i;
        match ch {
            c if c.is_whitespace() || c == '\u{feff}' => {}
            '=' => padding = padding.or(Some(at)),
            // Nothing follows the padding.
            _ if padding.is_some() => return Err(refuse(padding.unwrap_or(at), '=')),
            '-' => clean.push(b'+'),
            '_' => clean.push(b'/'),
            c if c.is_ascii_alphanumeric() || matches!(c, '+' | '/') => clean.push(c as u8),
            c => return Err(refuse(at, c)),
        }
    }
    let cut = Problem {
        label: "Cut short",
        message: "The text stops in the middle of a byte. Paste the rest.".into(),
        at: text.chars().count(),
    };
    if clean.len() % 4 == 1 {
        return Err(cut);
    }
    let engine = GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        GeneralPurposeConfig::new()
            .with_decode_padding_mode(DecodePaddingMode::RequireNone)
            .with_decode_allow_trailing_bits(true),
    );
    engine.decode(clean).map_err(|_| cut)
}

/// Where the Base64 of a `data:image/png;base64,…` URL starts (a byte index).
fn data_url_body(text: &str) -> Option<usize> {
    let lead = text.len() - text.trim_start().len();
    let head = &text[lead..];
    if !head.get(..5)?.eq_ignore_ascii_case("data:") {
        return None;
    }
    let comma = head.find(',')?;
    head[..comma]
        .to_ascii_lowercase()
        .ends_with(";base64")
        .then_some(lead + comma + 1)
}

/// Decoded bytes as text, when that is what they are.
pub fn as_text(bytes: &[u8]) -> Option<&str> {
    let text = std::str::from_utf8(bytes).ok()?;
    let readable = |c: char| !c.is_control() || matches!(c, '\n' | '\r' | '\t');
    text.chars().all(readable).then_some(text)
}

/// Worth offering "Decode Base64" for: a data URL, or Base64 that is long
/// enough not to be a word and turns into text or a known file.
pub fn looks_like_base64(value: &str) -> bool {
    if data_url_body(value).is_some() {
        return true;
    }
    let value = value.trim();
    value.len() >= 16
        && !value.contains(char::is_whitespace)
        && decode(value).is_ok_and(|b| FileType::detect(&b).is_some() || as_text(&b).is_some())
}

/// Break Base64 into lines of `width` characters (64 for PEM, 76 for MIME).
pub fn wrap_base64(text: &str, width: usize) -> String {
    let lines: Vec<&str> = text
        .as_bytes()
        .chunks(width.max(1))
        .filter_map(|c| std::str::from_utf8(c).ok())
        .collect();
    lines.join("\n")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileType {
    Png,
    Jpg,
    Gif,
    Webp,
    Pdf,
    Xlsx,
    Xls,
    Other,
}

impl FileType {
    pub const ALL: [FileType; 8] = [
        FileType::Png,
        FileType::Jpg,
        FileType::Gif,
        FileType::Webp,
        FileType::Pdf,
        FileType::Xlsx,
        FileType::Xls,
        FileType::Other,
    ];

    pub fn label(self) -> &'static str {
        match self {
            FileType::Png => "PNG",
            FileType::Jpg => "JPG",
            FileType::Gif => "GIF",
            FileType::Webp => "WebP",
            FileType::Pdf => "PDF",
            FileType::Xlsx => "XLSX",
            FileType::Xls => "XLS",
            FileType::Other => "Other",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            FileType::Png => "png",
            FileType::Jpg => "jpg",
            FileType::Gif => "gif",
            FileType::Webp => "webp",
            FileType::Pdf => "pdf",
            FileType::Xlsx => "xlsx",
            FileType::Xls => "xls",
            FileType::Other => "bin",
        }
    }

    pub fn mime(self) -> &'static str {
        match self {
            FileType::Png => "image/png",
            FileType::Jpg => "image/jpeg",
            FileType::Gif => "image/gif",
            FileType::Webp => "image/webp",
            FileType::Pdf => "application/pdf",
            FileType::Xlsx => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            FileType::Xls => "application/vnd.ms-excel",
            FileType::Other => "application/octet-stream",
        }
    }

    /// From the bytes themselves, never from a name.
    pub fn detect(bytes: &[u8]) -> Option<FileType> {
        let has = |needle: &[u8]| bytes.windows(needle.len()).any(|w| w == needle);
        match bytes {
            [0x89, b'P', b'N', b'G', ..] => Some(FileType::Png),
            [0xff, 0xd8, 0xff, ..] => Some(FileType::Jpg),
            [b'G', b'I', b'F', b'8', ..] => Some(FileType::Gif),
            [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some(FileType::Webp),
            [b'%', b'P', b'D', b'F', b'-', ..] => Some(FileType::Pdf),
            // A zip (or an OLE file) is Excel only when it holds a workbook.
            [b'P', b'K', 3, 4, ..] => has(b"xl/workbook").then_some(FileType::Xlsx),
            [0xd0, 0xcf, 0x11, 0xe0, ..] => {
                (has(b"W\0o\0r\0k\0b\0o\0o\0k\0") || has(b"B\0o\0o\0k\0")).then_some(FileType::Xls)
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_keeps_order_and_exact_numbers() {
        let text = "{\"b\":1.10,\"a\":[ ],\"big\":123456789012345678901234567890,\"s\":\"x \\\" , }\"}";
        assert_eq!(
            format_json(text, false).unwrap(),
            "{\n  \"b\": 1.10,\n  \"a\": [],\n  \"big\": 123456789012345678901234567890,\n  \"s\": \"x \\\" , }\"\n}"
        );
        let sorted = format_json("{\"b\":{\"z\":1,\"y\":[{\"d\":1,\"c\":2}]},\"a\":2}", true).unwrap();
        assert_eq!(
            sorted,
            format_json("{\"a\":2,\"b\":{\"y\":[{\"c\":2,\"d\":1}],\"z\":1}}", true).unwrap()
        );
        assert_eq!(format_json("\u{feff} 12 ", false).unwrap(), "12");
    }

    #[test]
    fn json_problems_have_a_place() {
        let text = "{\n  \"id\": \"é\"\n  \"tier\": 1\n}";
        let p = format_json(text, false).unwrap_err();
        assert_eq!(p.message, "Line 3, column 3: expected `,` or `}`.");
        assert_eq!(line_column(text, p.at), (3, 3));
        assert!(format_json("", false).is_err());
        assert!(format_json(&"[".repeat(5000), false).is_err());
        let deep = format!("{}{}", "[".repeat(100_000), "]".repeat(100_000));
        assert_eq!(
            format_json(&deep, false).unwrap_err().message,
            "It is nested too deeply."
        );
    }

    #[test]
    fn sql_is_tidied_and_checked() {
        let a = format_sql("select id , total from orders where note='a  b' -- x").unwrap();
        assert!(a.starts_with("SELECT\n  id,\n  total\nFROM\n  orders"), "{a}");
        assert!(a.contains("'a  b'"), "{a}");
        assert_eq!(a, format_sql(&a).unwrap());

        let p = format_sql("SELECT id\nFROM o\nWHERE o.status = 'pending").unwrap_err();
        assert_eq!(
            (p.label, p.message.as_str()),
            ("Unclosed quote", "Line 3, column 18: this quote never closes.")
        );
        assert_eq!(format_sql("SELECT (1").unwrap_err().label, "Unclosed bracket");
        assert_eq!(format_sql("SELECT 1 /* x").unwrap_err().label, "Unclosed comment");
        for fine in [
            "SELECT 'it''s'",
            "SELECT 'it\\'s'",
            "SELECT 'C:\\'",
            "SELECT $$it's$$",
            "SELECT $f$ ' $f$, $1",
            "SELECT 1 -- it's",
            "SELECT \"a'b\", `c\"d`",
            "",
            "$",
        ] {
            assert!(format_sql(fine).is_ok(), "{fine}");
        }
        // What is quoted comes out exactly as it went in.
        let odd = "select $$it's  a$$, 'it''s', 'C:\\', \"a'b\", N'x' , {{id}}, funnel_q from t -- it's";
        let tidy = format_sql(odd).unwrap();
        for part in [
            "$$it's  a$$",
            "'it''s'",
            "'C:\\'",
            "\"a'b\"",
            "N'x'",
            "{{id}}",
            "funnel_q",
            "-- it's",
            "FROM\n  t",
        ] {
            assert!(tidy.contains(part), "{part}: {tidy}");
        }
        let tidy = format_sql("select o.\"a b\",{{t}}.x,\"c\".\"d\" from {{t}}").unwrap();
        for part in ["o.\"a b\"", "{{t}}.x", "\"c\".\"d\""] {
            assert!(tidy.contains(part), "{part}: {tidy}");
        }
        let many: Vec<String> = (0..25).map(|i| format!("'v{i}'")).collect();
        let tidy = format_sql(&format!("select {}", many.join(","))).unwrap();
        assert!(many.iter().all(|v| tidy.contains(v)), "{tidy}");
    }

    #[test]
    fn a_long_line_of_values_is_quick() {
        let rows = vec!["(1,'a',2.5)"; 8000].join(",");
        let begun = std::time::Instant::now();
        assert!(format_sql(&format!("insert into t values {rows}")).is_ok());
        let names = vec!["(a,b_c,d)"; 3200].join(",");
        assert!(format_sql(&format!("insert into t values {names}")).is_ok());
        let sum = format!("select {}", vec!["a"; 100_000].join("+"));
        assert_eq!(format_sql(&sum).unwrap(), sum);
        assert!(format_sql(&"{{ ".repeat(20_000)).is_ok());
        assert!(begun.elapsed().as_secs() < 5, "{:?}", begun.elapsed());
    }

    #[test]
    fn sql_never_panics_on_odd_text() {
        for odd in [
            "''''", "$$", "{{id}}", "é'ü'", "@", "?", ":x", "#", "[a]", "((()))", "\0", "--", "$é$",
        ] {
            let _ = format_sql(odd);
        }
    }

    #[test]
    fn rows_pair_changed_lines_and_mark_words() {
        let c = compare("a\nretry: 30\nstatus: \"new\"\nz", "a\nstatus: \"paid\"\nnote: 1\nz");
        let kinds: Vec<_> = c.rows.iter().map(|r| r.kind).collect();
        use RowKind::*;
        assert_eq!(kinds, vec![Same, Removed, Changed, Added, Same]);
        assert_eq!((c.changed, c.added, c.removed), (1, 1, 1));
        let left = c.rows[2].left.as_ref().unwrap();
        assert_eq!((left.number, left.marks[0].clone()), (3, 9..12));
        assert_eq!(c.rows[2].right.as_ref().unwrap().marks[0], 9..13);
        assert_eq!(c.stops(), vec![1, 2, 3]);
        assert_eq!(
            c.to_text(),
            "  a\n- retry: 30\n- status: \"new\"\n+ status: \"paid\"\n+ note: 1\n  z\n"
        );
        assert!(compare("a\r\nb\r\n", "a\nb").is_same());
        assert!(compare("", "").rows.is_empty());
    }

    #[test]
    fn a_small_change_in_a_huge_text_still_lines_up() {
        let lines: Vec<String> = (0..50_000).map(|i| format!("line {i}")).collect();
        let left = lines.join("\n");
        let right = left.replace("line 40000\n", "row 40000\n");
        let c = compare(&left, &right);
        assert!(c.is_aligned());
        assert_eq!((c.changed, c.stops()), (1, vec![40_000]));

        let other = lines.iter().map(|l| format!("{l}!")).collect::<Vec<_>>().join("\n");
        let c = compare(&left, &other);
        assert!(!c.is_aligned());
        assert_eq!((c.removed, c.added, c.stops()), (50_000, 50_000, vec![0]));
    }

    #[test]
    fn base64_takes_every_usual_form() {
        for text in [
            "aGk+",
            "aGk-",
            " aG\nk+\r\n",
            "data:text/plain;base64,aGk+",
            "DATA:;BASE64,aGk+",
        ] {
            assert_eq!(decode(text).unwrap(), b"hi>", "{text}");
        }
        assert_eq!(decode("YQ==").unwrap(), b"a");
        assert_eq!(decode("YQ").unwrap(), b"a");
        assert_eq!(decode("YR==").unwrap(), b"a");
        assert_eq!(decode("").unwrap(), b"");
        assert_eq!(decode(&encode("☕".as_bytes())).unwrap(), "☕".as_bytes());
        assert_eq!(wrap_base64("abcdefg", 3), "abc\ndef\ng");
    }

    #[test]
    fn bad_base64_says_where() {
        let p = decode("YWJj\nYW%j").unwrap_err();
        assert_eq!(p.message, "Character 8 (line 2, column 3): \"%\" isn't allowed.");
        assert_eq!(p.at, 7);
        assert_eq!(decode("é").unwrap_err().at, 0);
        assert_eq!(decode("YQ==YQ==").unwrap_err().at, 2);
        assert_eq!(decode("YWJjY").unwrap_err().label, "Cut short");
        assert_eq!(decode("data:text/plain,hi").unwrap_err().at, 4);
    }

    #[test]
    fn only_real_base64_is_offered() {
        assert!(looks_like_base64(&encode(b"{\"user\":\"dina\"}")));
        assert!(looks_like_base64(&encode(b"\x89PNG\r\n\x1a\n0123456789")));
        assert!(looks_like_base64("data:image/png;base64,AAAA"));
        for word in [
            "test",
            "ord_8F2K",
            "cus_20418_abcdefgh",
            "018f3c1e-7d2a-7b1c-9d1e-2f3a4b5c6d7e",
        ] {
            assert!(!looks_like_base64(word), "{word}");
        }
    }

    #[test]
    fn types_come_from_the_bytes() {
        assert_eq!(FileType::detect(b"%PDF-1.7"), Some(FileType::Pdf));
        assert_eq!(FileType::detect(b"PK\x03\x04..xl/workbook.xml"), Some(FileType::Xlsx));
        assert_eq!(FileType::detect(b"PK\x03\x04..word/document.xml"), None);
        assert_eq!(FileType::detect(b"hello"), None);
        assert_eq!(as_text(b"a\tb\n"), Some("a\tb\n"));
        assert_eq!(as_text(b"a\0b"), None);
    }
}
