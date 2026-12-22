//! Tools: what their buttons do. Comparing, decoding and reading files run
//! in the background; a result that arrives after Cancel is dropped.

use super::Controller;
use crate::actions::Action;
use crate::runtime::AppEvent;
use crate::state::{
    AppState, Busy, CodecTool, DiffMode, DiffResult, Input, Loaded, Note, Replaced, Section, Slot, Toast, Tool,
    ToolAction, EDIT_LIMIT,
};
use crate::ui::kit::Lang;
use funnel_domain::response::format_bytes;
use funnel_domain::tools::{self, FileType, Problem};
use funnel_domain::Settings;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

const TEXT_LIMIT: usize = Settings::DISPLAY_LIMIT_BYTES;

/// Something the background finished.
pub enum ToolEvent {
    Compared(u64, Box<Compared>),
    Read(u64, Slot, PathBuf, Result<Vec<u8>, ReadError>),
    Decoded(u64, Result<Opened, Problem>),
    Encoded(u64, String, Box<Opened>),
}

pub enum Compared {
    /// Why a side can't be read in this mode.
    Refused(Option<Problem>, Option<Problem>),
    Done {
        /// The texts tidied up, to put back into the editors.
        left: Option<String>,
        right: Option<String>,
        comparison: tools::Comparison,
        same: Option<(&'static str, bool)>,
    },
}

pub enum ReadError {
    TooLarge(u64),
    Failed(String),
}

/// Bytes and what they turned out to be, before the preview is a texture.
pub struct Opened {
    bytes: Vec<u8>,
    kind: Option<FileType>,
    size: Option<(u32, u32)>,
    preview: Option<egui::ColorImage>,
}

impl Opened {
    fn new(bytes: Vec<u8>) -> Self {
        let kind = FileType::detect(&bytes);
        let (size, preview) = match kind {
            Some(FileType::Png | FileType::Jpg) => preview(&bytes),
            _ => (None, None),
        };
        Self {
            bytes,
            kind,
            size,
            preview,
        }
    }

    fn load(self, ctx: &egui::Context) -> Loaded {
        Loaded {
            bytes: Arc::new(self.bytes),
            kind: self.kind,
            size: self.size,
            preview: self
                .preview
                .map(|image| ctx.load_texture("tool_preview", image, egui::TextureOptions::LINEAR)),
        }
    }
}

/// Dimensions, and a copy small enough to show. A file that claims to be
/// enormous keeps its dimensions and has no preview.
fn preview(bytes: &[u8]) -> (Option<(u32, u32)>, Option<egui::ColorImage>) {
    const SHOWN: u32 = 1024;
    let reader = || image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format();
    let size = reader().ok().and_then(|r| r.into_dimensions().ok());
    let image = reader().ok().and_then(|mut r| {
        let mut limits = image::Limits::default();
        limits.max_alloc = Some(256 * 1024 * 1024);
        r.limits(limits);
        r.decode().ok()
    });
    let shown = image.map(|i| {
        let i = if i.width().max(i.height()) > SHOWN {
            i.thumbnail(SHOWN, SHOWN)
        } else {
            i
        };
        let rgba = i.to_rgba8();
        egui::ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw())
    });
    (size, shown)
}

fn tidy(mode: DiffMode, text: &str) -> Result<String, Problem> {
    match mode {
        DiffMode::Json => tools::format_json(text, false),
        DiffMode::Sql => tools::format_sql(text),
        DiffMode::Text => Ok(text.to_string()),
    }
}

fn compare(mode: DiffMode, auto: bool, ignore_order: bool, left: &str, right: &str) -> Compared {
    let ignore_order = ignore_order && mode == DiffMode::Json;
    let pair = |l: Result<String, Problem>, r: Result<String, Problem>| match (l, r) {
        (Ok(l), Ok(r)) => Ok((l, r)),
        (l, r) => Err(Compared::Refused(l.err(), r.err())),
    };
    let tidied = match auto || ignore_order {
        true => match pair(tidy(mode, left), tidy(mode, right)) {
            Ok(both) => Some(both),
            Err(refused) => return refused,
        },
        false => None,
    };
    let (a, b) = match &tidied {
        Some((l, r)) => (l.as_str(), r.as_str()),
        None => (left, right),
    };
    let comparison = match ignore_order {
        true => match pair(tools::format_json(a, true), tools::format_json(b, true)) {
            Ok((l, r)) => tools::compare(&l, &r),
            Err(refused) => return refused,
        },
        false => tools::compare(a, b),
    };
    let same = comparison.is_same().then(|| {
        if left == right {
            ("Both sides are the same.", false)
        } else if left.lines().eq(right.lines()) {
            ("Only line endings differ.", false)
        } else if a != b {
            ("Only spacing and key order differ.", true)
        } else if mode == DiffMode::Sql {
            ("Only spacing and keyword case differ.", true)
        } else {
            ("Only spacing differs.", true)
        }
    });
    let (left, right) = tidied.filter(|_| auto && mode != DiffMode::Text).unzip();
    Compared::Done {
        left,
        right,
        comparison,
        same,
    }
}

/// Work out the result of Base64 text.
fn recode(codec: &mut CodecTool) {
    codec.output.clear();
    codec.note = None;
    codec.input.note = None;
    let text = &codec.input.text;
    if text.is_empty() {
        return;
    }
    if !codec.decode {
        codec.output = tools::encode(text.as_bytes());
        return;
    }
    match tools::decode(text) {
        Ok(bytes) => match tools::as_text(&bytes) {
            Some(decoded) => codec.output = decoded.to_string(),
            None => {
                let what = match FileType::detect(&bytes) {
                    Some(kind) => format!("These bytes look like {}.", kind.label()),
                    None => "These bytes aren't text.".into(),
                };
                codec.note = Some(Note::warning("Not text", what).action("Open as file", ToolAction::OpenAsFile));
            }
        },
        Err(p) => codec.input.note = Some(problem_note(p, Slot::Codec)),
    }
}

/// How much text a slot takes.
fn limit_of(state: &AppState, slot: Slot) -> usize {
    match slot {
        Slot::Decode => tools::BASE64_LIMIT,
        Slot::Codec if state.tools.codec.decode => tools::BASE64_LIMIT,
        Slot::Encode => tools::FILE_LIMIT,
        _ => TEXT_LIMIT,
    }
}

fn problem_note(p: Problem, slot: Slot) -> Note {
    let mut note = Note::error(p.label, p.message);
    if p.label == "Not Base64" {
        note = note.action("Go to it", ToolAction::GoTo(slot, p.at));
    }
    note.at = Some(p.at);
    note
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

impl Controller {
    pub(super) fn tool(&mut self, state: &mut AppState, action: ToolAction) {
        match action {
            ToolAction::Show(tool) => {
                state.section = Section::Tools;
                state.tools.tool = tool;
                state.tools.pasting = None;
                let typing = tool != Tool::Encode && !(tool == Tool::TextDiff && state.tools.diff.result.is_some());
                if typing {
                    state.tools.focus = Some((state.tools.open_slot(), 0));
                }
            }
            ToolAction::Compare => self.compare(state),
            ToolAction::Edit => {
                state.tools.diff.result = None;
                state.tools.focus = Some((Slot::Left, 0));
            }
            ToolAction::AsText => {
                let diff = &mut state.tools.diff;
                diff.mode = DiffMode::Text;
                diff.left.note = None;
                diff.right.note = None;
                diff.result = None;
                diff.busy = None;
                self.compare(state);
            }
            ToolAction::Swap if state.tools.tool == Tool::Codec => {
                let codec = &mut state.tools.codec;
                if !codec.output.is_empty() {
                    codec.input = Input {
                        text: std::mem::take(&mut codec.output),
                        ..Default::default()
                    };
                    codec.decode = !codec.decode;
                    recode(codec);
                }
            }
            ToolAction::Recode => recode(&mut state.tools.codec),
            ToolAction::Swap => {
                let diff = &mut state.tools.diff;
                std::mem::swap(&mut diff.left, &mut diff.right);
                diff.busy = None;
                if diff.result.take().is_some() {
                    self.compare(state);
                }
            }
            ToolAction::Format => {
                state.tools.diff.busy = None;
                for slot in [Slot::Left, Slot::Right] {
                    format_side(state, slot, true);
                }
            }
            ToolAction::FormatSide(slot) => {
                state.tools.diff.busy = None;
                format_side(state, slot, true);
            }
            ToolAction::Step(by) => {
                if let Some(r) = &mut state.tools.diff.result {
                    r.step(by);
                }
            }
            ToolAction::CopyResult => {
                if let Some(text) = copied(state) {
                    self.copy(state, text);
                }
            }
            ToolAction::CopyText(text) => self.copy(state, text),
            ToolAction::Browse(slot) => {
                if let Some(path) = rfd::FileDialog::new().pick_file() {
                    self.open_tool_file(state, slot, path);
                }
            }
            ToolAction::OpenFile(slot, path) => {
                state.tools.tool = match slot {
                    Slot::Left | Slot::Right => Tool::TextDiff,
                    Slot::Codec => Tool::Codec,
                    Slot::Decode => Tool::Decode,
                    Slot::Encode => Tool::Encode,
                };
                self.open_tool_file(state, slot, path);
            }
            ToolAction::Drop(paths) => {
                let mut paths = paths.into_iter();
                if let Some(first) = paths.next() {
                    let slot = state.tools.open_slot();
                    self.open_tool_file(state, slot, first);
                    // Two files at once: one for each side.
                    if let (Slot::Left, Some(second)) = (slot, paths.next()) {
                        self.open_tool_file(state, Slot::Right, second);
                    }
                }
            }
            ToolAction::Paste(slot) => {
                state.tools.pasting = Some((slot, Instant::now()));
                self.runtime
                    .ctx()
                    .send_viewport_cmd(egui::ViewportCommand::RequestPaste);
            }
            ToolAction::Put(slot, text, name) => self.put(state, slot, text, name),
            ToolAction::Pasted(slot) => {
                let diff = &state.tools.diff;
                if matches!(slot, Slot::Left | Slot::Right) && diff.auto_format {
                    format_side(state, slot, false);
                }
                if slot == Slot::Decode {
                    state.tools.decode.forget_file();
                }
                self.changed(state, slot);
            }
            ToolAction::Changed(slot) => self.changed(state, slot),
            ToolAction::Clear(slot) => {
                if slot == Slot::Encode {
                    state.tools.encode.loaded = None;
                    state.tools.encode.output.clear();
                    state.tools.encode.note = None;
                } else {
                    self.put(state, slot, String::new(), String::new());
                }
            }
            ToolAction::Restore(old) => {
                match old.slot {
                    Slot::Left | Slot::Right => state.tools.diff.result = None,
                    Slot::Codec => state.tools.codec.decode = old.decode,
                    Slot::Decode => {
                        state.tools.decode.kind = old.kind;
                        state.tools.decode.name.clone_from(&old.file_name);
                    }
                    Slot::Encode => {}
                }
                if let Some(input) = state.tools.input_mut(old.slot) {
                    *input = old.input.clone();
                }
                self.changed(state, old.slot);
            }
            ToolAction::GoTo(slot, at) => state.tools.focus = Some((slot, at)),
            ToolAction::Cancel => {
                let tools = &mut state.tools;
                match tools.tool {
                    Tool::TextDiff => {
                        tools.diff.busy = None;
                        tools.reading.retain(|(s, _)| !matches!(s, Slot::Left | Slot::Right));
                    }
                    Tool::Codec => tools.reading.retain(|(s, _)| *s != Slot::Codec),
                    Tool::Decode => {
                        tools.decode.busy = None;
                        tools.reading.retain(|(s, _)| *s != Slot::Decode);
                    }
                    Tool::Encode => tools.reading.retain(|(s, _)| *s != Slot::Encode),
                }
            }
            ToolAction::SetKind(kind) => {
                state.tools.decode.kind = kind;
                state.tools.decode.name_after_kind();
            }
            ToolAction::Save => self.save_decoded(state),
            ToolAction::EncodeOptions => encode_output(state),
            ToolAction::DiffBody(text, name, cut) => {
                state.section = Section::Tools;
                state.tools.tool = Tool::TextDiff;
                let diff = &mut state.tools.diff;
                diff.result = None;
                // HTML, plain text and JSON that was cut aren't broken JSON.
                if diff.mode == DiffMode::Json && (cut || Lang::guess(&text) != Lang::Json) {
                    diff.mode = DiffMode::Text;
                    for input in [&mut diff.left, &mut diff.right] {
                        input.note = input.note.take().filter(|n| n.at.is_none());
                    }
                }
                let slot = state.tools.open_slot();
                self.put(state, slot, text, name);
                if let Some(input) = state.tools.input_mut(slot).filter(|i| cut && !i.blocked()) {
                    let first = format_bytes(TEXT_LIMIT);
                    input.note = Some(Note::warning(
                        "Large",
                        format!("Only the first {first} of this response is here."),
                    ));
                }
                if state.tools.diff.can_compare() {
                    self.compare(state);
                }
            }
            ToolAction::DecodeValue(value) => {
                let is_text = tools::decode(&value).is_ok_and(|b| tools::as_text(&b).is_some());
                let (tool, slot) = match is_text {
                    true => (Tool::Codec, Slot::Codec),
                    false => (Tool::Decode, Slot::Decode),
                };
                state.section = Section::Tools;
                state.tools.tool = tool;
                let was = state.tools.codec.decode;
                state.tools.codec.decode |= is_text;
                self.replace(state, slot, value, String::new(), was);
            }
            ToolAction::OpenAsFile => {
                let value = state.tools.codec.input.text.clone();
                state.tools.tool = Tool::Decode;
                self.put(state, Slot::Decode, value, String::new());
            }
        }
    }

    fn copy(&mut self, state: &mut AppState, text: String) {
        let ctx = self.runtime.ctx();
        // Scripted runs (e2e) can't read the clipboard: keep a copy too.
        #[cfg(feature = "screenshot")]
        ctx.data_mut(|d| d.insert_temp(egui::Id::new("tool_copied"), text.clone()));
        ctx.copy_text(text);
        state.toast("Copied to clipboard");
    }

    /// Replace a slot's text; what was there can be brought back.
    fn put(&mut self, state: &mut AppState, slot: Slot, text: String, name: String) {
        let decode = state.tools.codec.decode;
        self.replace(state, slot, text, name, decode);
    }

    /// [`Self::put`], with the way Base64 text went before.
    fn replace(&mut self, state: &mut AppState, slot: Slot, text: String, name: String, decode: bool) {
        let limit = limit_of(state, slot);
        let (kind, file_name) = (state.tools.decode.kind, state.tools.decode.name.clone());
        let Some(input) = state.tools.input_mut(slot) else {
            return;
        };
        if text.len() > limit {
            input.note = Some(Note::error(
                "Too large",
                format!(
                    "The text is {}. The limit is {}.",
                    format_bytes(text.len()),
                    format_bytes(limit)
                ),
            ));
            return;
        }
        let cleared = text.is_empty();
        let old = std::mem::replace(input, Input { text, name, note: None });
        if !old.text.is_empty() {
            state.toasts.push(Toast {
                title: format!("{} {}", slot.name(), if cleared { "cleared" } else { "replaced" }),
                detail: None,
                undo: None,
                action: Some((
                    "Undo".into(),
                    Action::Tool(ToolAction::Restore(Arc::new(Replaced {
                        slot,
                        input: Input { note: None, ..old },
                        decode,
                        kind,
                        file_name,
                    }))),
                )),
                created: Instant::now(),
                ttl: Duration::from_secs(8),
                error: false,
                links: Vec::new(),
                note: None,
            });
        }
        if slot == Slot::Decode {
            state.tools.decode.forget_file();
        }
        if matches!(slot, Slot::Left | Slot::Right) {
            state.tools.diff.result = None;
            if state.tools.diff.auto_format && !cleared {
                format_side(state, slot, false);
            }
        }
        self.changed(state, slot);
    }

    fn changed(&mut self, state: &mut AppState, slot: Slot) {
        // Emptied by hand: it no longer comes from anywhere.
        if let Some(input) = state.tools.input_mut(slot).filter(|i| i.text.is_empty()) {
            input.name.clear();
        }
        match slot {
            // A comparison under way is about the old text.
            Slot::Left | Slot::Right => state.tools.diff.busy = None,
            Slot::Encode => {}
            Slot::Codec => recode(&mut state.tools.codec),
            Slot::Decode => self.decode(state),
        }
    }

    fn compare(&mut self, state: &mut AppState) {
        if !state.tools.diff.can_compare() {
            return;
        }
        let job = state.next_job_id();
        let diff = &mut state.tools.diff;
        let (left, right) = (diff.left.text.clone(), diff.right.text.clone());
        let (mode, auto, order) = (diff.mode, diff.auto_format, diff.ignore_order);
        let lines = left.lines().count() + right.lines().count();
        diff.busy = Some(Busy::new(job, format!("Comparing {lines} lines…")));
        let emit = self.runtime.emitter();
        self.runtime.spawn_blocking(move || {
            let done = compare(mode, auto, order, &left, &right);
            emit.emit(AppEvent::Tool(ToolEvent::Compared(job, Box::new(done))));
        });
    }

    fn decode(&mut self, state: &mut AppState) {
        let job = state.next_job_id();
        let decode = &mut state.tools.decode;
        decode.busy = None;
        decode.loaded = None;
        decode.input.note = None;
        if decode.input.text.trim().is_empty() {
            return;
        }
        decode.busy = Some(Busy::new(job, "Decoding…"));
        let text = decode.input.text.clone();
        let emit = self.runtime.emitter();
        self.runtime.spawn_blocking(move || {
            let result = tools::decode(&text).map(Opened::new);
            emit.emit(AppEvent::Tool(ToolEvent::Decoded(job, result)));
        });
    }

    fn open_tool_file(&mut self, state: &mut AppState, slot: Slot, path: PathBuf) {
        let limit = limit_of(state, slot) as u64;
        let job = state.next_job_id();
        state.tools.reading.retain(|(s, _)| *s != slot);
        let busy = Busy::new(job, format!("Reading {}…", file_name(&path)));
        state.tools.reading.push((slot, busy));
        let emit = self.runtime.emitter();
        self.runtime.spawn_blocking(move || {
            emit.emit(AppEvent::Tool(match (slot, read_file(&path, limit)) {
                (Slot::Encode, Ok(bytes)) => ToolEvent::Encoded(job, file_name(&path), Box::new(Opened::new(bytes))),
                (_, result) => ToolEvent::Read(job, slot, path, result),
            }));
        });
    }

    fn save_decoded(&mut self, state: &mut AppState) {
        let decode = &state.tools.decode;
        let Some(loaded) = &decode.loaded else {
            return;
        };
        let name = decode.save_name();
        let path = match super::report::scripted_report_dir() {
            Some(dir) => dir.join(&name),
            None => {
                let mut dialog = rfd::FileDialog::new().set_file_name(&name);
                if let Some(folder) = funnel_infrastructure::paths::downloads_dir() {
                    dialog = dialog.set_directory(folder);
                }
                match dialog.save_file() {
                    Some(path) => path,
                    None => return, // cancelled
                }
            }
        };
        match std::fs::write(&path, loaded.bytes.as_slice()) {
            Ok(()) => {
                let toast = super::report::saved_toast("File saved", path, 0, loaded.bytes.len() as u64);
                state.toasts.push(toast);
            }
            Err(e) => state.toast_error(format!("Couldn't save: {e}")),
        }
    }

    pub(super) fn on_tool_event(&mut self, state: &mut AppState, event: ToolEvent) {
        match event {
            ToolEvent::Compared(job, done) => {
                let tools = &mut state.tools;
                let diff = &mut tools.diff;
                if diff.busy.as_ref().is_none_or(|b| b.job != job) {
                    return;
                }
                diff.busy = None;
                match *done {
                    Compared::Refused(left, right) => {
                        let place = match (&left, &right) {
                            (Some(p), _) => Some((Slot::Left, p.at)),
                            (_, Some(p)) => Some((Slot::Right, p.at)),
                            _ => None,
                        };
                        let note =
                            |p: Problem| problem_note(p, Slot::Left).action("Compare as text", ToolAction::AsText);
                        diff.left.note = left.map(note);
                        diff.right.note = right.map(note);
                        tools.focus = place;
                    }
                    Compared::Done {
                        left,
                        right,
                        comparison,
                        same,
                    } => {
                        for (input, text) in [(&mut diff.left, left), (&mut diff.right, right)] {
                            if let Some(text) = text {
                                input.text = text;
                            }
                        }
                        diff.result = Some(DiffResult::new(comparison, same));
                    }
                }
            }
            ToolEvent::Decoded(job, result) => {
                let ctx = self.runtime.ctx();
                let decode = &mut state.tools.decode;
                if decode.busy.as_ref().is_none_or(|b| b.job != job) {
                    return;
                }
                decode.busy = None;
                match result {
                    Ok(opened) => {
                        decode.loaded = Some(opened.load(ctx));
                        decode.name_after_kind();
                    }
                    Err(p) => decode.input.note = Some(problem_note(p, Slot::Decode)),
                }
            }
            ToolEvent::Encoded(job, name, opened) => {
                if !finished_reading(state, job, Slot::Encode) {
                    return;
                }
                let loaded = opened.load(self.runtime.ctx());
                let encode = &mut state.tools.encode;
                encode.name = name;
                encode.note = None;
                encode.loaded = Some(loaded);
                encode_output(state);
            }
            ToolEvent::Read(job, slot, path, result) => {
                if finished_reading(state, job, slot) {
                    self.file_read(state, slot, path, result);
                }
            }
        }
    }

    fn file_read(&mut self, state: &mut AppState, slot: Slot, path: PathBuf, result: Result<Vec<u8>, ReadError>) {
        let name = file_name(&path);
        let note = match result {
            Ok(bytes) => match String::from_utf8(bytes) {
                Ok(text) => {
                    let text = text.strip_prefix('\u{feff}').map(str::to_string).unwrap_or(text);
                    self.put(state, slot, text, name);
                    return;
                }
                Err(_) => Note::error("Not text", format!("{name} isn't UTF-8 text.")),
            },
            Err(ReadError::TooLarge(size)) => {
                let size = format_bytes(size as usize);
                let most = format_bytes(limit_of(state, slot));
                let limit = match slot {
                    Slot::Left | Slot::Right => format!("Text Diff opens files up to {most}."),
                    Slot::Codec => format!("The limit for text is {most}."),
                    _ => format!("The limit is {most}."),
                };
                Note::error("Too large", format!("{name} is {size}. {limit}"))
            }
            Err(ReadError::Failed(e)) => {
                state.toast_error(format!("Couldn't open: {e}"));
                return;
            }
        };
        let note = match slot {
            Slot::Codec if !state.tools.codec.decode => {
                note.action("Use File to Base64", ToolAction::OpenFile(Slot::Encode, path))
            }
            _ => note.action("Choose another…", ToolAction::Browse(slot)),
        };
        match state.tools.input_mut(slot) {
            Some(input) => input.note = Some(note),
            None => state.tools.encode.note = Some(note),
        }
    }
}

/// Whether this read is still wanted.
fn finished_reading(state: &mut AppState, job: u64, slot: Slot) -> bool {
    let before = state.tools.reading.len();
    state.tools.reading.retain(|(s, b)| !(*s == slot && b.job == job));
    state.tools.reading.len() < before
}

/// Tidy one side in place, or say why it can't be. Large text waits for
/// Compare, which does it in the background, unless it is `asked` for; large
/// SQL always waits.
fn format_side(state: &mut AppState, slot: Slot, asked: bool) {
    let mode = state.tools.diff.mode;
    let Some(input) = state.tools.input_mut(slot) else {
        return;
    };
    if mode == DiffMode::Text || input.text.trim().is_empty() {
        return;
    }
    let limit = match mode {
        DiffMode::Json if asked => TEXT_LIMIT,
        _ => EDIT_LIMIT,
    };
    if input.text.len() > limit {
        return;
    }
    match tidy(mode, &input.text) {
        Ok(text) => {
            input.text = text;
            input.note = None;
        }
        Err(p) => input.note = Some(problem_note(p, slot).action("Compare as text", ToolAction::AsText)),
    }
}

fn encode_output(state: &mut AppState) {
    let encode = &mut state.tools.encode;
    let Some(loaded) = &encode.loaded else {
        return;
    };
    let mut body = tools::encode(&loaded.bytes);
    if encode.wrap > 0 {
        body = tools::wrap_base64(&body, encode.wrap);
    }
    encode.output = match encode.plain {
        true => body,
        false => format!("data:{};base64,{body}", loaded.kind.unwrap_or(FileType::Other).mime()),
    };
}

/// What ⇧⌘R copies in the tool on screen.
fn copied(state: &AppState) -> Option<String> {
    let tools = &state.tools;
    let text = match tools.tool {
        Tool::TextDiff => tools.diff.result.as_ref()?.comparison.to_text(),
        Tool::Codec => tools.codec.output.clone(),
        Tool::Decode => return None,
        Tool::Encode => tools.encode.output.clone(),
    };
    (!text.is_empty()).then_some(text)
}

/// A file's bytes, `limit` at most.
fn read_file(path: &Path, limit: u64) -> Result<Vec<u8>, ReadError> {
    let failed = |e: std::io::Error| ReadError::Failed(e.to_string());
    let not_a_file = || {
        ReadError::Failed(format!(
            "{} is a folder, a device or a pipe, not a file.",
            file_name(path)
        ))
    };
    let about = match std::fs::metadata(path) {
        Ok(about) => about,
        // Windows has nothing to say about a device (NUL, COM1) but "Incorrect function".
        Err(_) if is_device(path) => return Err(not_a_file()),
        Err(e) => return Err(failed(e)),
    };
    // Opening a pipe nobody writes to never returns, and then Funnel can't quit.
    if !about.is_file() {
        return Err(not_a_file());
    }
    if about.len() > limit {
        return Err(ReadError::TooLarge(about.len()));
    }
    // Never more than the limit, whatever the size said.
    let mut bytes = Vec::new();
    let file = std::fs::File::open(path).map_err(failed)?;
    // On Windows a named pipe (\\.\pipe\name) passes for a file until here.
    if !on_disk(&file) {
        return Err(not_a_file());
    }
    std::io::Read::read_to_end(&mut std::io::Read::take(file, limit + 1), &mut bytes).map_err(failed)?;
    if bytes.len() as u64 > limit {
        return Err(ReadError::TooLarge(bytes.len() as u64));
    }
    Ok(bytes)
}

/// Whether an open file is one on a disk, not a device or a pipe.
#[cfg(windows)]
fn on_disk(file: &std::fs::File) -> bool {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{GetFileType, FILE_TYPE_DISK};
    // SAFETY: asks about a handle that is open for as long as `file` lives.
    unsafe { GetFileType(file.as_raw_handle() as _) == FILE_TYPE_DISK }
}

#[cfg(not(windows))]
fn on_disk(_: &std::fs::File) -> bool {
    true // `is_file` already told a pipe or a device from a file
}

/// A device such as NUL or COM1, which Windows gives no metadata for.
#[cfg(windows)]
fn is_device(path: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    // No access asked for: this only looks at what it is and never waits for data.
    std::fs::OpenOptions::new()
        .access_mode(0)
        .open(path)
        .is_ok_and(|file| !on_disk(&file))
}

#[cfg(not(windows))]
fn is_device(_: &Path) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_regular_file_is_opened() {
        let dir = std::env::temp_dir();
        assert!(matches!(read_file(&dir, 10), Err(ReadError::Failed(e)) if e.ends_with("not a file.")));
        let file = dir.join(format!("funnel-tool-{}.txt", std::process::id()));
        std::fs::write(&file, "abc").unwrap();
        assert_eq!(read_file(&file, 3).ok(), Some(b"abc".to_vec()));
        assert!(matches!(read_file(&file, 2), Err(ReadError::TooLarge(3))));
        let _ = std::fs::remove_file(file);
    }

    /// Windows says "Incorrect function" about a device; Funnel says what it is.
    #[cfg(windows)]
    #[test]
    fn a_windows_device_is_not_a_file() {
        for device in ["NUL", r"\\.\NUL"] {
            assert!(
                matches!(read_file(Path::new(device), 10), Err(ReadError::Failed(e)) if e.ends_with("not a file.")),
                "{device}"
            );
        }
        let missing = std::env::temp_dir().join(format!("funnel-tool-missing-{}.txt", std::process::id()));
        assert!(matches!(read_file(&missing, 10), Err(ReadError::Failed(e)) if !e.ends_with("not a file.")));
    }

    fn done(c: Compared) -> (tools::Comparison, Option<(&'static str, bool)>) {
        match c {
            Compared::Done { comparison, same, .. } => (comparison, same),
            Compared::Refused(..) => panic!("refused"),
        }
    }

    #[test]
    fn says_what_is_the_same() {
        use DiffMode::*;
        let says = |mode, auto, order, l: &str, r: &str| done(compare(mode, auto, order, l, r)).1;
        assert_eq!(
            says(Json, true, true, "{}", "{}"),
            Some(("Both sides are the same.", false))
        );
        assert_eq!(
            says(Json, true, true, "{\"a\":1,\"b\":2}", "{\"b\":2,\"a\":1}"),
            Some(("Only spacing and key order differ.", true))
        );
        assert_eq!(says(Json, true, false, "{\"a\":1,\"b\":2}", "{\"b\":2,\"a\":1}"), None);
        assert_eq!(
            says(Json, false, true, "[1]", "[ 1 ]"),
            Some(("Only spacing differs.", true))
        );
        assert_eq!(
            says(Sql, true, true, "select 1", "SELECT\n1"),
            Some(("Only spacing and keyword case differ.", true))
        );
        assert_eq!(
            says(Text, true, true, "a\r\n", "a\n"),
            Some(("Only line endings differ.", false))
        );
        assert_eq!(says(Text, true, true, "a", "b"), None);
    }

    #[test]
    fn a_broken_side_is_refused_and_left_alone() {
        let Compared::Refused(left, right) = compare(DiffMode::Json, true, true, "{", "{}") else {
            panic!("compared");
        };
        assert!(left.is_some() && right.is_none());
        // Text mode takes anything.
        assert_eq!(done(compare(DiffMode::Text, true, true, "{", "{}")).0.changed, 1);
    }

    #[test]
    fn base64_text_works_both_ways() {
        let mut c = CodecTool::default();
        c.input.text = "hi ☕".into();
        recode(&mut c);
        assert_eq!(c.output, "aGkg4piV");
        c.decode = true;
        c.input.text = "aGkg4piV".into();
        recode(&mut c);
        assert_eq!(c.output, "hi ☕");
        // A wrong character empties the old result.
        c.input.text.push('%');
        recode(&mut c);
        assert!(c.output.is_empty() && c.input.blocked());
        c.input.text = "iVBORw0KGgo=".into();
        recode(&mut c);
        assert_eq!(
            c.note.as_ref().map(|n| n.sentence.as_str()),
            Some("These bytes look like PNG.")
        );
        // The same text in the other direction is fine again.
        c.decode = false;
        recode(&mut c);
        assert!(c.note.is_none() && !c.input.blocked() && !c.output.is_empty());
    }

    #[test]
    fn previews_are_small_and_broken_images_have_none() {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::new(2000, 10)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let opened = Opened::new(png.into_inner());
        assert_eq!(opened.size, Some((2000, 10)));
        assert!(opened.preview.unwrap().width() <= 1024);
        let broken = Opened::new(b"\x89PNG\r\n\x1a\nnope".to_vec());
        assert_eq!((broken.kind, broken.size), (Some(FileType::Png), None));
        assert!(broken.preview.is_none());
    }

    fn app() -> (Controller, AppState) {
        let home = tempfile::tempdir().unwrap();
        crate::controller::test_app(home.path())
    }

    /// Let the background finish what the tool on screen started.
    fn finish(c: &mut Controller, state: &mut AppState) {
        let begun = Instant::now();
        while state.tools.is_busy() {
            assert!(begun.elapsed() < Duration::from_secs(10));
            for event in c.runtime.drain() {
                if let AppEvent::Tool(event) = event {
                    c.on_tool_event(state, event);
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn undo(c: &mut Controller, state: &mut AppState) {
        match state.toasts.pop().and_then(|t| t.action) {
            Some((_, Action::Tool(action))) => c.tool(state, action),
            _ => panic!("nothing to undo"),
        }
    }

    #[test]
    fn undo_brings_back_the_direction_and_leaves_other_tools_alone() {
        let (mut c, mut state) = app();
        state.tools.diff.result = Some(DiffResult::new(tools::compare("a", "b"), None));
        state.tools.codec.input.text = "hello".into();
        c.tool(
            &mut state,
            ToolAction::DecodeValue(tools::encode(b"{\"user\":\"dina\"}")),
        );
        assert!(state.tools.codec.decode);
        assert_eq!(state.tools.codec.output, "{\"user\":\"dina\"}");
        undo(&mut c, &mut state);
        assert!(!state.tools.codec.decode && !state.tools.codec.input.blocked());
        assert_eq!(state.tools.codec.output, tools::encode(b"hello"));
        assert!(state.tools.diff.result.is_some());
    }

    #[test]
    fn another_file_has_its_own_type_and_name() {
        let (mut c, mut state) = app();
        let put = |text: String| ToolAction::Put(Slot::Decode, text, "Pasted".into());
        state.tools.tool = Tool::Decode;
        c.tool(&mut state, put(tools::encode(b"%PDF-1.7 ...")));
        finish(&mut c, &mut state);
        c.tool(&mut state, ToolAction::SetKind(Some(FileType::Xlsx)));
        state.tools.decode.name = "Laporan.xlsx".into();
        c.tool(&mut state, put(tools::encode(b"GIF89a......")));
        finish(&mut c, &mut state);
        assert_eq!(state.tools.decode.kind(), FileType::Gif);
        assert_eq!(state.tools.decode.name, "decoded.gif");
        // Undo brings back what the other one was called.
        undo(&mut c, &mut state);
        finish(&mut c, &mut state);
        assert_eq!(state.tools.decode.kind(), FileType::Xlsx);
        assert_eq!(state.tools.decode.name, "Laporan.xlsx");
        // ⌘V in the editor is another file too.
        state.tools.decode.input.text = tools::encode(b"GIF89a......");
        c.tool(&mut state, ToolAction::Pasted(Slot::Decode));
        finish(&mut c, &mut state);
        assert_eq!(state.tools.decode.name, "decoded.gif");
    }

    #[test]
    fn two_responses_are_compared_whatever_they_are() {
        for (one, two, cut, mode) in [
            ("<p>a</p>", "<p>b</p>", false, DiffMode::Text),
            ("{\"a\":1}", "{\"a\":2}", false, DiffMode::Json),
            ("{\"a\":[1,", "{\"a\":[2,", true, DiffMode::Text),
        ] {
            let (mut c, mut state) = app();
            let body = |text: &str| ToolAction::DiffBody(text.into(), "Get page".into(), cut);
            c.tool(&mut state, body(one));
            assert!(state.tools.diff.result.is_none() && !state.tools.is_busy());
            c.tool(&mut state, body(two));
            finish(&mut c, &mut state);
            assert_eq!(state.tools.diff.mode, mode);
            assert_eq!(state.tools.diff.result.as_ref().map(|r| r.comparison.changed), Some(1));
        }
    }

    #[test]
    fn a_tool_that_is_left_forgets_the_paste_it_asked_for() {
        let (mut c, mut state) = app();
        c.tool(&mut state, ToolAction::Paste(Slot::Right));
        assert!(state.tools.pasting.is_some());
        c.tool(&mut state, ToolAction::Show(Tool::Codec));
        assert!(state.tools.pasting.is_none());
    }
}
