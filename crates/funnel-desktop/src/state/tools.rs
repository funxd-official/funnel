//! Tools: Text Diff, Base64 text, Base64 to file, File to Base64.
//! Everything here stays in memory and is gone when Funnel closes.

use funnel_domain::tools::{Comparison, FileType, RowKind};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Text up to this size is edited in place; larger text is shown read-only
/// (the editor lays out all of it on every frame).
pub const EDIT_LIMIT: usize = 256 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tool {
    #[default]
    TextDiff,
    Codec,
    Decode,
    Encode,
}

impl Tool {
    pub fn title(self) -> &'static str {
        match self {
            Tool::TextDiff => "Text Diff",
            Tool::Codec => "Base64 text",
            Tool::Decode => "Base64 to file",
            Tool::Encode => "File to Base64",
        }
    }
}

/// Where text or a file goes in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Left,
    Right,
    /// Base64 text: what is encoded or decoded.
    Codec,
    /// Base64 to file.
    Decode,
    /// File to Base64.
    Encode,
}

impl Slot {
    pub fn name(self) -> &'static str {
        match self {
            Slot::Left => "Left side",
            Slot::Right => "Right side",
            Slot::Codec => "Text",
            Slot::Decode => "Base64",
            Slot::Encode => "File",
        }
    }
}

#[derive(Clone, Debug)]
pub enum ToolAction {
    Show(Tool),
    Compare,
    /// Back from the result to the two editors.
    Edit,
    AsText,
    /// Text Diff: the sides. Base64 text: the result becomes the input.
    Swap,
    /// Encode or Decode was picked.
    Recode,
    /// Tidy one side.
    FormatSide(Slot),
    /// Tidy both.
    Format,
    /// The next (1) or previous (-1) difference.
    Step(isize),
    CopyResult,
    CopyText(String),
    /// Choose a file for this slot.
    Browse(Slot),
    OpenFile(Slot, PathBuf),
    Drop(Vec<PathBuf>),
    /// Ask the system for the clipboard; it arrives as a paste event.
    Paste(Slot),
    /// Put this text in, in place of what is there.
    Put(Slot, String, String),
    /// Something was pasted into this slot's editor.
    Pasted(Slot),
    Changed(Slot),
    Clear(Slot),
    /// Put back what a Clear or Put replaced.
    Restore(Arc<Replaced>),
    /// Put the cursor at this character.
    GoTo(Slot, usize),
    Cancel,
    SetKind(Option<FileType>),
    Save,
    EncodeOptions,
    /// Right-click › Open body in Text Diff: the body, its name, cut short.
    DiffBody(String, String, bool),
    /// Right-click › Decode Base64.
    DecodeValue(String),
    /// Base64 text found a file: continue in Base64 to file.
    OpenAsFile,
}

/// What an input held, for Undo. Shared: the toast is cloned every frame.
#[derive(Debug)]
pub struct Replaced {
    pub slot: Slot,
    pub input: Input,
    /// Which way Base64 text went.
    pub decode: bool,
    /// What Base64 to file called it.
    pub kind: Option<FileType>,
    pub file_name: String,
}

/// A banner over an input.
#[derive(Clone, Debug)]
pub struct Note {
    pub error: bool,
    pub label: &'static str,
    pub sentence: String,
    pub action: Option<(String, ToolAction)>,
    /// The character it is about.
    pub at: Option<usize>,
}

impl Note {
    pub fn error(label: &'static str, sentence: impl Into<String>) -> Self {
        Self {
            error: true,
            label,
            sentence: sentence.into(),
            action: None,
            at: None,
        }
    }

    pub fn warning(label: &'static str, sentence: impl Into<String>) -> Self {
        Self {
            error: false,
            ..Self::error(label, sentence)
        }
    }

    pub fn action(mut self, label: impl Into<String>, action: ToolAction) -> Self {
        self.action = Some((label.into(), action));
        self
    }
}

#[derive(Clone, Debug, Default)]
pub struct Input {
    pub text: String,
    /// A file name, "Pasted", the request it came from.
    pub name: String,
    pub note: Option<Note>,
}

impl Input {
    pub fn blocked(&self) -> bool {
        self.note.as_ref().is_some_and(|n| n.error)
    }
}

/// Work on a background thread.
#[derive(Clone, Debug)]
pub struct Busy {
    pub job: u64,
    pub label: String,
    pub since: Instant,
}

impl Busy {
    pub fn new(job: u64, label: impl Into<String>) -> Self {
        Self {
            job,
            label: label.into(),
            since: Instant::now(),
        }
    }

    /// Quick work shows nothing.
    pub const QUIET: Duration = Duration::from_millis(300);

    pub fn visible(&self) -> bool {
        self.since.elapsed() >= Self::QUIET
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DiffMode {
    #[default]
    Json,
    Sql,
    Text,
}

/// One line of the result on screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffItem {
    Row(usize),
    /// Unchanged rows folded away: the first one and how many.
    Fold(usize, usize),
}

/// Text marked in one side of a result, as (row, character).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Marked {
    pub right: bool,
    pub from: (usize, usize),
    pub to: (usize, usize),
}

impl Marked {
    /// The characters of `row` that are marked.
    pub fn in_row(&self, row: usize) -> Option<std::ops::Range<usize>> {
        let (a, b) = (self.from.min(self.to), self.from.max(self.to));
        (a != b && (a.0..=b.0).contains(&row)).then(|| {
            let start = if row == a.0 { a.1 } else { 0 };
            let end = if row == b.0 { b.1 } else { usize::MAX };
            start..end
        })
    }
}

pub struct DiffResult {
    pub comparison: Comparison,
    /// What to say when nothing differs, and whether comparing the plain
    /// text would show more.
    pub same: Option<(&'static str, bool)>,
    pub stops: Vec<usize>,
    /// Which stop is being looked at.
    pub at: usize,
    /// Scroll to it on the next frame.
    pub scroll: bool,
    /// Sideways scroll, shared by both sides.
    pub x: f32,
    pub marked: Option<Marked>,
    /// The mouse is marking text now.
    pub marking: bool,
    pub opened: HashSet<usize>,
    pub items: Vec<DiffItem>,
}

impl DiffResult {
    /// Unchanged lines kept around a difference, as in Git.
    const CONTEXT: usize = 3;

    pub fn new(comparison: Comparison, same: Option<(&'static str, bool)>) -> Self {
        let mut result = Self {
            stops: comparison.stops(),
            comparison,
            same,
            at: 0,
            scroll: true,
            x: 0.0,
            marked: None,
            marking: false,
            opened: HashSet::new(),
            items: Vec::new(),
        };
        result.fold();
        result
    }

    /// Rebuild the list on screen.
    pub fn fold(&mut self) {
        let rows = &self.comparison.rows;
        let mut items = Vec::new();
        let mut i = 0;
        while i < rows.len() {
            if rows[i].kind != RowKind::Same {
                items.push(DiffItem::Row(i));
                i += 1;
                continue;
            }
            let end = (i..rows.len())
                .find(|&k| rows[k].kind != RowKind::Same)
                .unwrap_or(rows.len());
            let first = if i == 0 { 0 } else { i + Self::CONTEXT };
            let last = if end == rows.len() {
                end
            } else {
                end.saturating_sub(Self::CONTEXT)
            };
            // One folded line would take the room of the line itself.
            if last > first + 1 && !self.opened.contains(&first) {
                items.extend((i..first).map(DiffItem::Row));
                items.push(DiffItem::Fold(first, last - first));
                items.extend((last..end).map(DiffItem::Row));
            } else {
                items.extend((i..end).map(DiffItem::Row));
            }
            i = end;
        }
        self.items = items;
    }

    /// The marked text: no line numbers or signs, folded lines included.
    pub fn marked_text(&self) -> Option<String> {
        let marked = self.marked?;
        let lines: Vec<String> = (0..self.comparison.rows.len())
            .filter_map(|i| {
                let range = marked.in_row(i)?;
                let row = &self.comparison.rows[i];
                let cell = if marked.right { &row.right } else { &row.left };
                let len = range.end.saturating_sub(range.start);
                Some(cell.as_ref()?.text.chars().skip(range.start).take(len).collect())
            })
            .collect();
        Some(lines.join("\n")).filter(|t| !t.is_empty())
    }

    pub fn step(&mut self, by: isize) {
        let n = self.stops.len();
        if n > 0 {
            self.at = (self.at as isize + by).rem_euclid(n as isize) as usize;
            self.scroll = true;
        }
    }
}

pub struct DiffTool {
    pub mode: DiffMode,
    pub auto_format: bool,
    pub ignore_order: bool,
    pub left: Input,
    pub right: Input,
    pub busy: Option<Busy>,
    pub result: Option<DiffResult>,
}

impl Default for DiffTool {
    fn default() -> Self {
        Self {
            mode: DiffMode::Json,
            auto_format: true,
            ignore_order: true,
            left: Input::default(),
            right: Input::default(),
            busy: None,
            result: None,
        }
    }
}

impl DiffTool {
    pub fn can_compare(&self) -> bool {
        let ready = |i: &Input| !i.text.trim().is_empty() && !i.blocked();
        ready(&self.left) && ready(&self.right) && self.busy.is_none()
    }
}

#[derive(Default)]
pub struct CodecTool {
    pub decode: bool,
    pub input: Input,
    pub output: String,
    /// Why there is no output to show.
    pub note: Option<Note>,
}

/// A decoded (or opened) file.
pub struct Loaded {
    pub bytes: Arc<Vec<u8>>,
    pub kind: Option<FileType>,
    pub size: Option<(u32, u32)>,
    pub preview: Option<egui::TextureHandle>,
}

#[derive(Default)]
pub struct DecodeTool {
    pub input: Input,
    /// Chosen by hand; `None` follows the bytes.
    pub kind: Option<FileType>,
    pub name: String,
    pub loaded: Option<Loaded>,
    pub busy: Option<Busy>,
}

impl DecodeTool {
    /// Another file: not the type and name picked for the one before.
    pub fn forget_file(&mut self) {
        self.kind = None;
        self.name.clear();
    }

    pub fn kind(&self) -> FileType {
        let detected = self.loaded.as_ref().and_then(|l| l.kind);
        self.kind.or(detected).unwrap_or(FileType::Other)
    }

    /// The file name follows the type, until someone names it otherwise.
    pub fn name_after_kind(&mut self) {
        let stem = match self.name.rsplit_once('.') {
            Some((stem, ext)) if FileType::ALL.iter().any(|k| k.extension() == ext) => stem,
            _ if self.name.is_empty() => "decoded",
            _ => return,
        };
        self.name = format!("{stem}.{}", self.kind().extension());
    }

    /// The name a save uses: only the part after the last `/` or `\` (a typed
    /// `..\..\x.pdf` would otherwise save outside the chosen folder), spaces and
    /// dots around it dropped (Windows refuses a name ending in them),
    /// "decoded.<ext>" when nothing is left. Tabs, line breaks and other
    /// control characters are dropped: a name pasted from a spreadsheet cell
    /// ends in one, and Windows refuses the file ("os error 123").
    pub fn save_name(&self) -> String {
        let name: String = self.name.chars().filter(|c| !c.is_control()).collect();
        let name = name.rsplit(['/', '\\']).next().unwrap_or_default();
        match name.trim().trim_end_matches(['.', ' ']) {
            n if n.trim_matches(['.', ' ']).is_empty() => format!("decoded.{}", self.kind().extension()),
            n => n.to_string(),
        }
    }
}

#[derive(Default)]
pub struct EncodeTool {
    pub name: String,
    pub loaded: Option<Loaded>,
    pub plain: bool,
    /// Characters per line; 0 keeps it on one line.
    pub wrap: usize,
    pub output: String,
    pub note: Option<Note>,
}

#[derive(Default)]
pub struct ToolsState {
    pub tool: Tool,
    pub diff: DiffTool,
    pub codec: CodecTool,
    pub decode: DecodeTool,
    pub encode: EncodeTool,
    /// Files being read.
    pub reading: Vec<(Slot, Busy)>,
    /// The editor that has the keyboard.
    pub typing: Option<Slot>,
    /// Where the divider was dragged to (`None`: the middle).
    pub split: Option<f32>,
    /// Put the cursor here on the next frame.
    pub focus: Option<(Slot, usize)>,
    /// The clipboard was asked for, to go here. It never comes when it has
    /// no text, so this holds only for a moment.
    pub pasting: Option<(Slot, Instant)>,
}

impl ToolsState {
    /// The text a slot holds (`None` for File to Base64, which has none).
    pub fn input_mut(&mut self, slot: Slot) -> Option<&mut Input> {
        Some(match slot {
            Slot::Left => &mut self.diff.left,
            Slot::Right => &mut self.diff.right,
            Slot::Codec => &mut self.codec.input,
            Slot::Decode => &mut self.decode.input,
            Slot::Encode => return None,
        })
    }

    /// Where the clipboard that was just asked for goes.
    pub fn take_pasting(&mut self) -> Option<Slot> {
        self.pasting
            .take()
            .filter(|(_, at)| at.elapsed() < Duration::from_secs(1))
            .map(|(slot, _)| slot)
    }

    /// Where a paste or a dropped file goes when nothing has the cursor.
    pub fn open_slot(&self) -> Slot {
        match self.tool {
            Tool::TextDiff if self.diff.left.text.is_empty() => Slot::Left,
            Tool::TextDiff => Slot::Right,
            Tool::Codec => Slot::Codec,
            Tool::Decode => Slot::Decode,
            Tool::Encode => Slot::Encode,
        }
    }

    pub fn is_busy(&self) -> bool {
        match self.tool {
            Tool::TextDiff => self.diff.busy.is_some() || self.is_reading(&[Slot::Left, Slot::Right]),
            Tool::Codec => self.is_reading(&[Slot::Codec]),
            Tool::Decode => self.decode.busy.is_some() || self.is_reading(&[Slot::Decode]),
            Tool::Encode => self.is_reading(&[Slot::Encode]),
        }
    }

    fn is_reading(&self, slots: &[Slot]) -> bool {
        self.reading.iter().any(|(s, _)| slots.contains(s))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use funnel_domain::tools::compare;

    #[test]
    fn unchanged_runs_fold_and_open() {
        let left: Vec<String> = (0..40).map(|i| format!("l{i}")).collect();
        let mut right = left.clone();
        right[20] = "x".into();
        let mut r = DiffResult::new(compare(&left.join("\n"), &right.join("\n")), None);
        assert_eq!(r.items.first(), Some(&DiffItem::Fold(0, 17)));
        assert_eq!(r.items.last(), Some(&DiffItem::Fold(24, 16)));
        assert_eq!(r.items.len(), 9);
        r.opened.insert(0);
        r.fold();
        assert_eq!(r.items.len(), 8 + 17);
    }

    #[test]
    fn marked_text_stays_on_its_side_and_takes_folded_lines_along() {
        let left: Vec<String> = (0..30).map(|i| format!("l{i}")).collect();
        let mut right = left.clone();
        right[0] = "only right".into();
        right[29] = "l29 ☕ end".into();
        let mut r = DiffResult::new(compare(&left.join("\n"), &right.join("\n")), None);
        let last = r.comparison.rows.len() - 1;
        // Backwards is the same as forwards.
        r.marked = Some(Marked {
            right: true,
            from: (last, 5),
            to: (0, 5),
        });
        let text = r.marked_text().unwrap();
        assert!(
            text.starts_with("right\nl1\n") && text.ends_with("l28\nl29 ☕"),
            "{text}"
        );
        assert_eq!(text.lines().count(), 30);
        // A click marks nothing, and neither does a side without the line.
        r.marked = Some(Marked {
            right: true,
            from: (1, 2),
            to: (1, 2),
        });
        assert_eq!(r.marked_text(), None);
    }

    #[test]
    fn the_file_name_follows_the_type_until_renamed() {
        let mut d = DecodeTool {
            kind: Some(FileType::Pdf),
            ..Default::default()
        };
        d.name_after_kind();
        assert_eq!(d.name, "decoded.pdf");
        d.kind = Some(FileType::Xlsx);
        d.name_after_kind();
        assert_eq!(d.name, "decoded.xlsx");
        d.name = "report.final".into();
        d.kind = Some(FileType::Png);
        d.name_after_kind();
        assert_eq!(d.name, "report.final");
    }

    #[test]
    fn a_blank_name_saves_as_decoded() {
        let mut d = DecodeTool {
            kind: Some(FileType::Pdf),
            ..Default::default()
        };
        for (typed, saved) in [
            ("   ", "decoded.pdf"),
            (" . ", "decoded.pdf"),
            ("", "decoded.pdf"),
            (" a.pdf. ", "a.pdf"),
            ("..\\..\\escape.pdf", "escape.pdf"),
            ("sub/escape2.pdf", "escape2.pdf"),
            ("../", "decoded.pdf"),
            ("..", "decoded.pdf"),
            // Pasted from a spreadsheet cell: a tab inside, a line break after.
            ("a\tb.pdf\r\n", "ab.pdf"),
            ("\t\n", "decoded.pdf"),
        ] {
            d.name = typed.into();
            assert_eq!(d.save_name(), saved, "{typed:?}");
        }
    }
}
