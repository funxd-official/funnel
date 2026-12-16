//! Tools (screens 45–48): Text Diff, Base64 text, Base64 to file
//! and File to Base64.

use super::common::{pane_header, split_resizable, Side, PAD};
use crate::actions::Action;
use crate::state::{
    AppState, Busy, DecodeTool, DiffItem, DiffMode, DiffResult, DiffTool, EncodeTool, Loaded, Marked, Note, Slot, Tool,
    ToolAction, ToolsState, EDIT_LIMIT,
};
use crate::ui::kit::icons::{self, Icon};
use crate::ui::kit::{
    banner, caret, checkbox, code_view_menu, dashed_rect, field_label, highlight, hline, input, muted, numbered_editor,
    plural, primary_button, primary_button_enabled, secondary_button, segmented, small_link, wrapped_editor,
    BannerKind, Lang, Place, LINE_HEIGHT,
};
use crate::ui::shell::menu;
use crate::ui::theme::{c, font, shortcut, stroke, tint, FILL_8};
use egui::{pos2, vec2, Align, Align2, Color32, Frame, Label, Layout, Margin, Rect, RichText, ScrollArea, Sense, Ui};
use funnel_domain::response::format_bytes;
use funnel_domain::tools::{Cell, FileType, RowKind};

/// How much of a long Base64 text is drawn; all of it is used and copied.
const SHOWN: usize = 4 * 1024;
const FOOTER_H: f32 = 48.0;

pub fn show(ui: &mut Ui, state: &mut AppState, out: &mut Vec<Action>) {
    let mut tool_out = Vec::new();
    let tools = &mut state.tools;
    if state.dialog.is_none() {
        stray_paste(ui, tools, &mut tool_out);
    }
    match tools.tool {
        Tool::TextDiff => text_diff(ui, tools, &mut tool_out),
        Tool::Codec => codec(ui, tools, &mut tool_out),
        Tool::Decode => decode(ui, tools, &mut tool_out),
        Tool::Encode => encode(ui, tools, &mut tool_out),
    }
    out.extend(tool_out.into_iter().map(Action::Tool));
}

/// The Paste links, ⌘V while nothing has the cursor, and text too large for
/// an editor to take in (it would lay all of it out, past any limit).
fn stray_paste(ui: &Ui, tools: &mut ToolsState, out: &mut Vec<ToolAction>) {
    let idle = ui.ctx().memory(|m| m.focused().is_none());
    let typing = tools.typing.take();
    let arrived = ui.input(|i| {
        i.events.iter().find_map(|e| match e {
            egui::Event::Paste(text) => Some(text.len()),
            _ => None,
        })
    });
    let Some(size) = arrived else {
        return;
    };
    let asked = tools.take_pasting().or(typing.filter(|_| size > EDIT_LIMIT));
    if asked.is_none() && !idle {
        return;
    }
    let pasted = ui.input_mut(|i| {
        let at = i.events.iter().position(|e| matches!(e, egui::Event::Paste(_)))?;
        match i.events.remove(at) {
            egui::Event::Paste(text) => Some(text),
            _ => None,
        }
    });
    if let Some(text) = pasted {
        let slot = asked.unwrap_or_else(|| tools.open_slot());
        out.push(ToolAction::Put(slot, text, "Pasted".into()));
    }
}

// ---------------------------------------------------------------- pieces

/// The rest of the panel, with a bar at its bottom while `show`. The body
/// sits in the same child either way, so an editor in it keeps the keyboard.
fn with_footer(ui: &mut Ui, show: bool, body: impl FnOnce(&mut Ui), footer: impl FnOnce(&mut Ui)) {
    let rect = ui.available_rect_before_wrap();
    let y = rect.max.y - if show { FOOTER_H } else { 0.0 };
    let mut top = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_max(rect.min, pos2(rect.max.x, y)))
            .layout(Layout::top_down(Align::Min)),
    );
    top.set_clip_rect(top.max_rect().intersect(ui.clip_rect()));
    body(&mut top);
    if !show {
        ui.allocate_rect(rect, Sense::hover());
        return;
    }
    ui.painter().hline(rect.x_range(), y, stroke(1.0, c::LINE));
    crate::ui::dialogs::toasts::keep_clear(ui.ctx(), Rect::from_min_max(pos2(rect.min.x, y), rect.max));
    let bar = Rect::from_min_max(
        pos2(rect.min.x + PAD as f32, y),
        pos2(rect.max.x - PAD as f32, rect.max.y),
    );
    let mut bottom = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(bar)
            .layout(Layout::left_to_right(Align::Center)),
    );
    footer(&mut bottom);
    ui.allocate_rect(rect, Sense::hover());
}

/// Where a control is, for the scripted runs (`clickon:`).
fn mark(ui: &Ui, name: &str, rect: Rect) {
    #[cfg(feature = "screenshot")]
    crate::debug::mark(ui.ctx(), name, rect);
    #[cfg(not(feature = "screenshot"))]
    let _ = (ui, name, rect);
}

/// The bar over a tool's two panes.
fn tool_bar(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 48.0), Sense::hover());
    ui.painter()
        .hline(rect.x_range(), rect.max.y - 0.5, stroke(1.0, c::LINE));
    let mut bar = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect.shrink2(vec2(PAD as f32, 0.0)))
            .layout(Layout::left_to_right(Align::Center)),
    );
    bar.spacing_mut().item_spacing.x = 14.0;
    add(&mut bar);
}

fn title(ui: &mut Ui, text: &str) {
    ui.add(Label::new(RichText::new(text).font(font::strong(font::BODY)).color(c::TEXT)).selectable(false));
}

fn dim(ui: &mut Ui, text: &str) {
    ui.add(
        Label::new(RichText::new(text).font(font::sans(font::BODY)).color(c::MUTED))
            .truncate()
            .selectable(false),
    );
}

/// Text in the middle of a pane with nothing in it yet.
fn centered(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let area = ui.max_rect().intersect(ui.clip_rect());
    let size = vec2(340.0_f32.min(area.width() - 24.0), 170.0);
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_center_size(area.center(), size))
            .layout(Layout::top_down(Align::Center)),
    );
    child.spacing_mut().item_spacing.y = 6.0;
    add(&mut child);
}

fn hint(ui: &mut Ui, icon: Option<Icon>, heading: &str, body: &str) {
    if let Some(icon) = icon {
        icons::tile(ui, icon, 56.0);
        ui.add_space(4.0);
    }
    ui.add(Label::new(RichText::new(heading).font(font::strong(13.5)).color(c::TEXT)).selectable(false));
    ui.add(
        Label::new(RichText::new(body).font(font::sans(font::BODY)).color(c::MUTED))
            .wrap()
            .selectable(false),
    );
}

fn spinner(ui: &mut Ui, busy: &Busy, out: &mut Vec<ToolAction>) {
    // It appears by itself once the work takes a while.
    ui.ctx().request_repaint_after(Busy::QUIET);
    if busy.visible() {
        centered(ui, |ui| {
            ui.add_space(40.0);
            ui.add(egui::Spinner::new().size(16.0).color(c::ACCENT));
            ui.label(RichText::new(&busy.label).font(font::sans(font::BODY)).color(c::SOFT));
            if secondary_button(ui, "Cancel Esc").clicked() {
                out.push(ToolAction::Cancel);
            }
        });
    }
}

fn note_banner(ui: &mut Ui, note: &Note, out: &mut Vec<ToolAction>) {
    let kind = if note.error {
        BannerKind::Error
    } else {
        BannerKind::Warning
    };
    Frame::new()
        .inner_margin(Margin {
            left: PAD,
            right: PAD,
            top: PAD,
            bottom: 6,
        })
        .show(ui, |ui| {
            let action = note.action.as_ref();
            let o = banner(
                ui,
                kind,
                note.label,
                &note.sentence,
                None,
                action.map(|(l, _)| l.as_str()),
                false,
            );
            if let Some((_, action)) = action.filter(|_| o.action) {
                out.push(action.clone());
            }
        });
}

fn check(ui: &mut Ui, on: &mut bool, label: &str) -> bool {
    let mut changed = checkbox(ui, on).changed();
    ui.spacing_mut().item_spacing.x = 7.0;
    let text = Label::new(RichText::new(label).font(font::sans(font::BODY)).color(c::SOFT)).sense(Sense::click());
    let text = ui.add(text);
    mark(ui, label, text.rect);
    if text.clicked() {
        *on = !*on;
        changed = true;
    }
    changed
}

/// Open file…, Paste, Clear at the right of a pane's header.
fn header_links(ui: &mut Ui, slot: Slot, has_text: bool, out: &mut Vec<ToolAction>) {
    if has_text && small_link(ui, "Clear", c::SOFT).clicked() {
        out.push(ToolAction::Clear(slot));
    }
    if small_link(ui, "Paste", c::SOFT).clicked() {
        out.push(ToolAction::Paste(slot));
    }
    if small_link(ui, "Open file…", c::SOFT).clicked() {
        out.push(ToolAction::Browse(slot));
    }
}

/// One slot's text: an editor, or a read-only view when it is very large.
/// Says what it needs while empty.
fn editor(
    ui: &mut Ui,
    tools: &mut ToolsState,
    slot: Slot,
    lang: Lang,
    wrap: bool,
    (icon, heading, body): (Icon, &str, &str),
    out: &mut Vec<ToolAction>,
) {
    let reading = tools.reading.iter().find(|(s, _)| *s == slot).map(|(_, b)| b.clone());
    if let Some(busy) = reading {
        spinner(ui, &busy, out);
        return;
    }
    let go_to = tools.focus.filter(|(s, _)| *s == slot).map(|(_, at)| at);
    if go_to.is_some() {
        tools.focus = None;
    }
    let base64 = slot == Slot::Decode || (slot == Slot::Codec && tools.codec.decode);
    let Some(input) = tools.input_mut(slot) else {
        return;
    };
    if let Some(note) = &input.note {
        note_banner(ui, note, out);
    } else {
        // A wrapping editor has this room inside it.
        ui.add_space(if wrap { 0.0 } else { 8.0 });
    }
    if input.text.len() > EDIT_LIMIT {
        let pane = pane_behind(ui, ("tool_large", slot as u8));
        let mut paste = false;
        let mut items = |ui: &mut Ui, _line: usize| paste |= input_items(ui, &input.text, slot, out);
        Frame::new().inner_margin(Margin::symmetric(PAD, 0)).show(ui, |ui| {
            if base64 {
                long_text(ui, &input.text).context_menu(|ui| items(ui, 0));
            } else {
                muted(ui, "Large text can't be edited here.");
                code_view_menu(ui, ("tool_view", slot as u8), &input.text, lang, Some(&mut items));
            }
        });
        pane.context_menu(|ui| items(ui, 0));
        // There is no cursor to paste at: it replaces the text.
        if paste {
            out.push(ToolAction::Paste(slot));
        }
        return;
    }
    let place = Place {
        go_to,
        wrong: input.note.as_ref().filter(|n| n.error).and_then(|n| n.at),
        reveal: false,
    };
    let pasted = ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Paste(_))));
    let height = ui.available_height();
    let salt = ("tool", slot as u8);
    let shown = if wrap {
        // In line with the heading and with the result next to it.
        Frame::new()
            .inner_margin(Margin::symmetric(PAD - 10, 0))
            .show(ui, |ui| wrapped_editor(ui, salt, &mut input.text, lang, height, place))
            .inner
    } else {
        numbered_editor(ui, salt, &mut input.text, lang, height, place)
    };
    let typing = shown.response.has_focus();
    if shown.response.changed() {
        input.note = None;
        if pasted {
            input.name = "Pasted".into();
        }
        out.push(if pasted {
            ToolAction::Pasted(slot)
        } else {
            ToolAction::Changed(slot)
        });
    }
    editor_menu(ui, &shown, &input.text, slot, out);
    let empty = input.text.is_empty() && input.note.is_none();
    if typing {
        tools.typing = Some(slot);
    }
    if empty {
        centered(ui, |ui| {
            hint(ui, Some(icon), heading, body);
            ui.add_space(6.0);
            if secondary_button(ui, "Open file…").clicked() {
                out.push(ToolAction::Browse(slot));
            }
        });
    }
}

/// A result to read, select and right-click, anywhere in its pane.
fn result_text(ui: &mut Ui, id: &str, text: &str, base64: bool, items: &mut dyn FnMut(&mut Ui)) {
    // The text only reaches as far down as its last line.
    let pane = pane_behind(ui, id);
    let mut menu = |ui: &mut Ui, _line: usize| {
        ui.spacing_mut().item_spacing.y = 0.0;
        items(ui);
    };
    if base64 && text.len() > EDIT_LIMIT {
        long_text(ui, text).context_menu(|ui| menu(ui, 0));
    } else {
        code_view_menu(ui, id, text, Lang::Plain, Some(&mut menu));
    }
    pane.context_menu(|ui| menu(ui, 0));
}

/// Right-click in an editor: what its header links do, and the selection.
fn editor_menu(ui: &Ui, shown: &egui::text_edit::TextEditOutput, text: &str, slot: Slot, out: &mut Vec<ToolAction>) {
    let resp = &shown.response;
    // A right press moves the cursor: keep the selection for the menu.
    let kept = resp.id.with("kept");
    if resp.hovered() && ui.input(|i| i.pointer.secondary_pressed()) {
        if let Some(range) = ui
            .data(|d| d.get_temp::<Option<egui::text::CCursorRange>>(kept))
            .flatten()
        {
            let mut state = shown.state.clone();
            state.cursor.set_char_range(Some(range));
            state.store(ui.ctx(), resp.id);
        }
    } else {
        let range = shown.state.cursor.char_range();
        ui.data_mut(|d| d.insert_temp(kept, range));
    }
    resp.context_menu(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let range = egui::TextEdit::load_state(ui.ctx(), resp.id).and_then(|s| s.cursor.char_range());
        let selected = range.map(|r| {
            let (a, b) = (r.primary.index, r.secondary.index);
            text.chars().skip(a.min(b)).take(a.abs_diff(b)).collect::<String>()
        });
        if let Some(selected) = selected.filter(|s| !s.is_empty()) {
            if menu::item(ui, "Copy selection", &shortcut("C"), true) {
                out.push(ToolAction::CopyText(selected));
            }
        }
        if input_items(ui, text, slot, out) {
            // Into the editor, at the cursor, as ⌘V does.
            ui.memory_mut(|m| m.request_focus(resp.id));
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::RequestPaste);
        }
    });
}

/// The rows every input's menu has. Returns true for Paste.
fn input_items(ui: &mut Ui, text: &str, slot: Slot, out: &mut Vec<ToolAction>) -> bool {
    ui.spacing_mut().item_spacing.y = 0.0;
    if menu::item(ui, "Copy all", "", !text.is_empty()) {
        out.push(ToolAction::CopyText(text.to_string()));
    }
    let paste = menu::item(ui, "Paste", &shortcut("V"), true);
    menu::sep(ui);
    if menu::item(ui, "Open file…", "", true) {
        out.push(ToolAction::Browse(slot));
    }
    if menu::item(ui, "Clear", "", !text.is_empty()) {
        out.push(ToolAction::Clear(slot));
    }
    paste
}

/// The space behind what a pane shows, to right-click.
fn pane_behind(ui: &Ui, id: impl std::hash::Hash) -> egui::Response {
    ui.interact(ui.available_rect_before_wrap(), ui.id().with(id), Sense::click())
}

fn copy_all(ui: &mut Ui, label: &str, ready: bool, out: &mut Vec<ToolAction>) {
    if menu::item(ui, label, &crate::platform::shift_shortcut("R"), ready) {
        out.push(ToolAction::CopyResult);
    }
}

/// The start of a long Base64 text.
fn long_text(ui: &mut Ui, text: &str) -> egui::Response {
    let mut end = SHOWN.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    ScrollArea::vertical()
        .id_salt("tool_long")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let mut job = egui::text::LayoutJob::simple(
                text[..end].to_owned(),
                font::mono(font::BODY),
                c::SOFT,
                ui.available_width(),
            );
            job.wrap.break_anywhere = true;
            ui.add_space(8.0);
            ui.add(Label::new(job).selectable(true))
        })
        .inner
}

/// `24,558 characters`, and how much of them is drawn.
fn count_label(text: &str, drawn: usize) -> String {
    // Counting the characters of a long text on every frame takes too long.
    let count = thousands(match text.len() > EDIT_LIMIT {
        true => text.len(),
        false => text.chars().count(),
    });
    match text.len() > drawn {
        true => format!("{count} characters · showing the first {}", format_bytes(SHOWN)),
        false => format!("{count} characters"),
    }
}

fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let groups: Vec<&str> = digits
        .as_bytes()
        .rchunks(3)
        .rev()
        .filter_map(|g| std::str::from_utf8(g).ok())
        .collect();
    groups.join(",")
}

// ---------------------------------------------------------------- Text Diff

fn text_diff(ui: &mut Ui, tools: &mut ToolsState, out: &mut Vec<ToolAction>) {
    diff_bar(ui, &mut tools.diff, out);
    if let Some(busy) = tools.diff.busy.clone().filter(Busy::visible) {
        let rect = ui.available_rect_before_wrap();
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
        spinner(&mut child, &busy, out);
        return;
    }
    if tools.diff.busy.is_some() {
        ui.ctx().request_repaint_after(Busy::QUIET);
    }
    if tools.diff.result.is_some() {
        let saved = tools.split;
        if let Some(share) = diff_result(ui, &mut tools.diff, saved, out) {
            tools.split = share;
        }
        return;
    }
    let (lang, what) = match tools.diff.mode {
        DiffMode::Json => (Lang::Json, "JSON"),
        DiffMode::Sql => (Lang::Sql, "SQL"),
        DiffMode::Text => (Lang::Plain, "text"),
    };
    let body = format!("Paste or type {what} here, or drop a file.");
    let moved = split_resizable(ui, 0.5, tools.split, false, |ui, side| {
        let (slot, name, empty) = match side {
            Side::Left => (
                Slot::Left,
                "Left",
                (Icon::Tools, "Nothing to compare yet", body.as_str()),
            ),
            Side::Right => (Slot::Right, "Right", (Icon::File, "Add the other side", body.as_str())),
        };
        let input = match side {
            Side::Left => &tools.diff.left,
            Side::Right => &tools.diff.right,
        };
        let (from, has_text) = (input.name.clone(), !input.text.is_empty());
        let mode = tools.diff.mode;
        side_header(ui, name, &from, |ui| {
            header_links(ui, slot, has_text, out);
            if !has_text {
                return;
            }
            if small_link(ui, "Copy", c::SOFT).clicked() {
                out.extend(tools.input_mut(slot).map(|i| ToolAction::CopyText(i.text.clone())));
            }
            let length = tools.input_mut(slot).map_or(0, |i| i.text.len());
            let can_format = match mode {
                DiffMode::Json => true,
                // Large SQL is tidied by Compare, in the background.
                DiffMode::Sql => length <= EDIT_LIMIT,
                DiffMode::Text => false,
            };
            if can_format {
                let format = small_link(ui, "Format", c::SOFT);
                mark(ui, &format!("tool-format-{}", slot as u8), format.rect);
                if format.clicked() {
                    out.push(ToolAction::FormatSide(slot));
                }
            }
        });
        editor(ui, tools, slot, lang, false, empty, out);
    });
    if let Some(share) = moved {
        tools.split = share;
    }
}

/// `Left  orders.json` and, on the right, the actions, which keep their room.
fn side_header(ui: &mut Ui, name: &str, from: &str, actions: impl FnOnce(&mut Ui)) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 37.0), Sense::hover());
    ui.painter()
        .hline(rect.x_range(), rect.max.y - 0.5, stroke(1.0, c::LINE));
    let inner = rect.shrink2(vec2(PAD as f32, 0.0));
    let mut right = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::right_to_left(Align::Center)),
    );
    right.spacing_mut().item_spacing.x = 16.0;
    actions(&mut right);
    right.with_layout(Layout::left_to_right(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        title(ui, name);
        if !from.is_empty() {
            dim(ui, from);
        }
    });
}

fn diff_bar(ui: &mut Ui, diff: &mut DiffTool, out: &mut Vec<ToolAction>) {
    tool_bar(ui, |ui| {
        let modes = [
            (DiffMode::Json, "JSON"),
            (DiffMode::Sql, "SQL"),
            (DiffMode::Text, "Text"),
        ];
        let mut changed = segmented(ui, &mut diff.mode, &modes);
        if changed {
            // What was wrong as JSON may be fine as SQL.
            for input in [&mut diff.left, &mut diff.right] {
                input.note = input.note.take().filter(|n| n.at.is_none());
            }
        }
        if diff.mode != DiffMode::Text {
            changed |= ui
                .horizontal(|ui| check(ui, &mut diff.auto_format, "Auto format"))
                .inner;
        }
        if diff.mode == DiffMode::Json {
            changed |= ui
                .horizontal(|ui| check(ui, &mut diff.ignore_order, "Ignore key order"))
                .inner;
        }
        if changed {
            diff.busy = None;
            if diff.result.take().is_some() {
                out.push(ToolAction::Compare);
            }
        }
        let enter = shortcut("↵");
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if diff.result.is_some() {
                let edit = secondary_button(ui, &format!("Edit {enter}"));
                mark(ui, "tool-edit", edit.rect);
                if edit.clicked() {
                    out.push(ToolAction::Edit);
                }
            } else {
                let compare = primary_button_enabled(ui, &format!("Compare {enter}"), diff.can_compare());
                mark(ui, "tool-compare", compare.rect);
                if compare.clicked() && diff.can_compare() {
                    out.push(ToolAction::Compare);
                }
            }
            if secondary_button(ui, "Swap sides").on_hover_text("F6").clicked() {
                out.push(ToolAction::Swap);
            }
        });
    });
}

/// Returns where the divider was dragged to, as `split_resizable` does.
fn diff_result(ui: &mut Ui, diff: &mut DiffTool, saved: Option<f32>, out: &mut Vec<ToolAction>) -> Option<Option<f32>> {
    let result = diff.result.as_mut()?;
    if let Some((sentence, as_text)) = result.same {
        Frame::new().inner_margin(Margin::same(PAD)).show(ui, |ui| {
            let action = as_text.then_some("Compare as text");
            if banner(ui, BannerKind::Ok, "No differences", sentence, None, action, false).action {
                out.push(ToolAction::AsText);
            }
        });
        hline(ui);
    } else {
        summary(ui, result, out);
        if !result.comparison.is_aligned() {
            Frame::new().inner_margin(Margin::symmetric(PAD, 10)).show(ui, |ui| {
                banner(
                    ui,
                    BannerKind::Warning,
                    "Not aligned",
                    "Too many different lines to match up. Showing left as removed, right as added.",
                    None,
                    None,
                    false,
                );
            });
            hline(ui);
        }
    }
    let lang = match diff.mode {
        DiffMode::Json => Lang::Json,
        DiffMode::Sql => Lang::Sql,
        DiffMode::Text => Lang::Plain,
    };
    let whole = ui.available_rect_before_wrap();
    let clip = ui.clip_rect();
    // The rows run across both sides, so the left pane draws all of it.
    split_resizable(ui, 0.5, saved, false, |ui, side| {
        if side == Side::Right {
            return;
        }
        let half = ui.max_rect().width();
        let mut all = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(whole)
                .layout(Layout::top_down(Align::Min)),
        );
        all.set_clip_rect(whole.intersect(clip));
        all.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let sides = [("Left", &diff.left, half), ("Right", &diff.right, whole.width() - half)];
            for (name, input, width) in sides {
                ui.allocate_ui(vec2(width, 37.0), |ui| {
                    ui.set_width(width);
                    side_header(ui, name, &input.name, |_| {});
                });
            }
        });
        rows(&mut all, result, half, lang, out);
    })
}

fn summary(ui: &mut Ui, result: &mut DiffResult, out: &mut Vec<ToolAction>) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 37.0), Sense::hover());
    ui.painter().rect_filled(rect, 0, c::PANEL);
    ui.painter()
        .hline(rect.x_range(), rect.max.y - 0.5, stroke(1.0, c::LINE));
    let mut bar = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect.shrink2(vec2(PAD as f32, 0.0)))
            .layout(Layout::left_to_right(Align::Center)),
    );
    let ui = &mut bar;
    ui.spacing_mut().item_spacing.x = 14.0;
    let found = &result.comparison;
    for (text, color) in [
        (format!("{} changed", found.changed), c::ACCENT),
        (format!("+ {} added", found.added), c::OK),
        (format!("− {} removed", found.removed), c::ERR),
    ] {
        ui.label(RichText::new(text).font(font::sans(font::BODY)).color(color));
    }
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        for (arrow, tip, by) in [
            ("↓", "Next difference · F7", 1),
            ("↑", "Previous difference · Shift+F7", -1),
        ] {
            let resp = secondary_button(ui, arrow).on_hover_text(tip);
            mark(ui, if by > 0 { "tool-next" } else { "tool-previous" }, resp.rect);
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, tip));
            if resp.clicked() {
                result.step(by);
            }
        }
        ui.label(
            RichText::new(format!("{} of {}", result.at + 1, result.stops.len()))
                .font(font::mono(11.5))
                .color(c::MUTED),
        );
        if small_link(ui, "Copy result", c::SOFT).clicked() {
            out.push(ToolAction::CopyResult);
        }
    });
}

/// Longest line drawn.
/// shortcut: the rest of a longer line isn't shown (it is compared and copied); wrap rows if that bites.
const LINE_SHOWN: usize = 2000;
const GUTTER: f32 = 50.0;

fn rows(ui: &mut Ui, result: &mut DiffResult, half: f32, lang: Lang, out: &mut Vec<ToolAction>) {
    ui.spacing_mut().item_spacing.y = 0.0;
    let view = ui.available_rect_before_wrap();
    let stop = result.stops.get(result.at).copied();
    let mut area = ScrollArea::vertical().id_salt("tool_rows").auto_shrink([false, false]);
    if result.scroll {
        result.scroll = false;
        let line = result
            .items
            .iter()
            .position(|i| Some(*i) == stop.map(DiffItem::Row))
            .unwrap_or(0);
        area = area.vertical_scroll_offset((line as f32 * LINE_HEIGHT - view.height() / 3.0).max(0.0));
    }
    // Both sides move sideways together.
    if ui.rect_contains_pointer(view) {
        result.x -= ui.input(|i| i.smooth_scroll_delta.x);
    }
    let mut widest: f32 = 0.0;
    let mut opened = None;
    // Under the last row.
    let blank = ui.interact(view, ui.id().with("tool_rows_blank"), Sense::click());
    let (mut marked, mut marking) = (result.marked, result.marking);
    let (pointer, origin, held) = ui.input(|i| {
        (
            i.pointer.interact_pos(),
            i.pointer.press_origin(),
            i.pointer.primary_down(),
        )
    });
    marking &= held;
    area.show_rows(ui, LINE_HEIGHT, result.items.len(), |ui, range| {
        // Marking past the top or bottom scrolls; the pointer stays on a row.
        let seen = ui.clip_rect();
        let at = pointer.filter(|_| marking).map(|p| {
            let over = p.y - p.y.clamp(seen.top(), seen.bottom());
            if over != 0.0 {
                ui.scroll_with_delta(vec2(0.0, -over.clamp(-LINE_HEIGHT, LINE_HEIGHT)));
                ui.ctx().request_repaint();
            }
            pos2(p.x, p.y.clamp(seen.top(), (seen.bottom() - 1.0).max(seen.top())))
        });
        for item in &result.items[range] {
            let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), LINE_HEIGHT), Sense::click_and_drag());
            let (left, right) = rect.split_left_right_at_x(view.left() + half);
            // A press lets go of what was marked; a drag marks anew.
            if resp.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_pressed()) {
                marked = None;
            }
            match *item {
                DiffItem::Fold(first, count) => {
                    mark(ui, "tool-fold", left);
                    ui.painter().rect_filled(rect, 0, c::PANEL);
                    let color = if resp.hovered() { c::SOFT } else { c::DIM };
                    for side in [left, right] {
                        ui.painter().text(
                            side.left_center() + vec2(GUTTER, 0.0),
                            Align2::LEFT_CENTER,
                            format!("⋯ {}", plural(count, "unchanged line")),
                            font::sans(11.0),
                            color,
                        );
                    }
                    if let (Some(p), Some(m)) = (at, &mut marked) {
                        if rect.y_range().contains(p.y) {
                            m.to = (first, 0);
                        }
                    }
                    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        opened = Some(first);
                    }
                }
                DiffItem::Row(i) => {
                    let row = &result.comparison.rows[i];
                    let changed = row.kind != RowKind::Same;
                    let on = |side: bool| marked.filter(|m| m.right == side).and_then(|m| m.in_row(i));
                    let sign = |text, color| changed.then_some((text, color));
                    let (w1, left_at) = cell(
                        ui,
                        left,
                        row.left.as_ref(),
                        sign("−", c::ERR),
                        result.x,
                        lang,
                        on(false),
                    );
                    let (w2, right_at) = cell(
                        ui,
                        right,
                        row.right.as_ref(),
                        sign("+", c::OK),
                        result.x,
                        lang,
                        on(true),
                    );
                    let character = |x: f32, side: bool| if side { right_at(x) } else { left_at(x) };
                    if resp.drag_started_by(egui::PointerButton::Primary) {
                        if let Some(p) = origin {
                            let side = p.x >= right.left();
                            let from = (i, character(p.x, side));
                            marked = Some(Marked {
                                right: side,
                                from,
                                to: from,
                            });
                            marking = true;
                        }
                    }
                    if let (Some(p), Some(m)) = (pointer.filter(|_| marking).and(at.or(pointer)), &mut marked) {
                        if rect.y_range().contains(p.y) {
                            m.to = (i, character(p.x, m.right));
                        }
                    }
                    if resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
                    }
                    // How far each side still has to go to show its end.
                    let room = GUTTER + 20.0;
                    widest = widest.max(w1 + room - left.width()).max(w2 + room - right.width());
                    resp.context_menu(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        if let Some(text) = result.marked_text() {
                            if menu::item(ui, "Copy selection", &shortcut("C"), true) {
                                out.push(ToolAction::CopyText(text));
                            }
                        }
                        for (label, cell) in [("Copy left line", &row.left), ("Copy right line", &row.right)] {
                            let Some(cell) = cell else { continue };
                            if menu::item(ui, label, "", true) {
                                out.push(ToolAction::CopyText(cell.text.clone()));
                            }
                        }
                        menu::sep(ui);
                        copy_all(ui, "Copy result", true, out);
                    });
                    if stop == Some(i) {
                        let bar = Rect::from_min_size(left.min, vec2(2.0, LINE_HEIGHT));
                        ui.painter().rect_filled(bar, 0, c::ACCENT);
                    }
                }
            }
        }
    });
    ui.painter()
        .vline(view.left() + half, view.y_range(), stroke(1.0, c::LINE));
    if blank.clicked() {
        marked = None;
    }
    (result.marked, result.marking) = (marked, marking);
    // ⌘C, unless a text field has the keyboard.
    let copy = ui.input(|i| i.events.contains(&egui::Event::Copy));
    if copy && ui.memory(|m| m.focused().is_none()) {
        out.extend(result.marked_text().map(ToolAction::CopyText));
    }
    blank.context_menu(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        copy_all(ui, "Copy result", true, out);
    });
    result.x = result.x.clamp(0.0, widest.max(0.0));
    if let Some(first) = opened {
        result.opened.insert(first);
        result.fold();
    }
}

/// One side of a row; returns how wide its text is, and which character is
/// at an x position.
fn cell(
    ui: &Ui,
    rect: Rect,
    cell: Option<&Cell>,
    sign: Option<(&str, Color32)>,
    x: f32,
    lang: Lang,
    marked: Option<std::ops::Range<usize>>,
) -> (f32, impl Fn(f32) -> usize) {
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let Some(cell) = cell else {
        painter.rect_filled(rect, 0, c::PANEL);
        return (0.0, char_at(None));
    };
    if let Some((_, color)) = sign {
        painter.rect_filled(rect, 0, tint(color, FILL_8));
    }
    let shown: String = match cell.text.char_indices().nth(LINE_SHOWN) {
        Some((end, _)) => format!("{}…", &cell.text[..end]),
        None => cell.text.clone(),
    };
    let galley = ui.fonts(|f| f.layout_job(highlight(&shown, lang, &font::mono(font::BODY))));
    let text_rect = Rect::from_min_max(pos2(rect.min.x + GUTTER, rect.min.y), rect.max);
    let text = painter.with_clip_rect(text_rect.intersect(painter.clip_rect()));
    // A row's line height leaves its extra room under the letters.
    let origin = pos2(text_rect.min.x - x, rect.center().y - galley.size().y / 2.0 + 2.5);
    let at = |i: usize| {
        let cursor = egui::text::CCursor::new(i.min(LINE_SHOWN));
        origin.x + galley.pos_from_ccursor(cursor).min.x
    };
    if let Some((_, color)) = sign {
        for mark in &cell.marks {
            let r = Rect::from_x_y_ranges(at(mark.start)..=at(mark.end), rect.y_range().shrink(2.0));
            text.rect_filled(r, 2, tint(color, 75));
        }
    }
    if let Some(range) = marked {
        // To the end of the line and a little more when it goes on below.
        let more = if range.end == usize::MAX { 6.0 } else { 0.0 };
        let r = Rect::from_x_y_ranges(at(range.start)..=at(range.end) + more, rect.y_range());
        text.rect_filled(r, 0, ui.visuals().selection.bg_fill);
    }
    let width = galley.size().x;
    text.galley(origin, galley.clone(), c::TEXT);
    painter.text(
        pos2(rect.min.x + 28.0, rect.center().y),
        Align2::RIGHT_CENTER,
        cell.number.to_string(),
        font::mono(11.5),
        c::DIM,
    );
    if let Some((sign, color)) = sign {
        painter.text(
            pos2(rect.min.x + 36.0, rect.center().y),
            Align2::LEFT_CENTER,
            sign,
            font::mono(font::BODY),
            color,
        );
    }
    (width, char_at(Some((galley, origin.x))))
}

/// The end of a line that isn't drawn whole stands for all the rest of it.
fn char_at(shown: Option<(std::sync::Arc<egui::Galley>, f32)>) -> impl Fn(f32) -> usize {
    move |x| {
        let index = shown.as_ref().map_or(0, |(galley, left)| {
            galley.cursor_from_pos(vec2(x - left, 1.0)).ccursor.index
        });
        if index > LINE_SHOWN {
            usize::MAX
        } else {
            index
        }
    }
}

// ---------------------------------------------------------------- Base64 text

/// `70 characters · 72 B` for text; Base64 is one byte each.
fn text_size(text: &str, base64: Option<usize>) -> String {
    match base64 {
        Some(drawn) => count_label(text, drawn),
        None => format!("{} · {}", count_label(text, usize::MAX), format_bytes(text.len())),
    }
}

fn codec(ui: &mut Ui, tools: &mut ToolsState, out: &mut Vec<ToolAction>) {
    tool_bar(ui, |ui| {
        let codec = &mut tools.codec;
        if segmented(ui, &mut codec.decode, &[(false, "Encode"), (true, "Decode")]) {
            out.push(ToolAction::Recode);
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let swap = ui
                .add_enabled_ui(!codec.output.is_empty(), |ui| secondary_button(ui, "Swap F6"))
                .inner
                .on_hover_text("Use the result as the input, the other way round");
            mark(ui, "tool-swap", swap.rect);
            if swap.clicked() {
                out.push(ToolAction::Swap);
            }
        });
    });
    let decode = tools.codec.decode;
    let moved = split_resizable(ui, 0.5, tools.split, false, |ui, side| match side {
        Side::Left => {
            let input = &tools.codec.input;
            let (has_text, from) = (!input.text.is_empty(), input.name.clone());
            let size = if has_text {
                text_size(&input.text, decode.then_some(EDIT_LIMIT))
            } else {
                String::new()
            };
            side_header(ui, if decode { "Base64" } else { "Text" }, &from, |ui| {
                header_links(ui, Slot::Codec, has_text, out)
            });
            let empty = match decode {
                false => (Icon::Swap, "Type text to encode", "Or paste it, or drop a text file."),
                true => (
                    Icon::Swap,
                    "Paste Base64 to decode",
                    "Plain Base64 or a data URL. You can also drop a text file.",
                ),
            };
            with_footer(
                ui,
                has_text,
                |ui| editor(ui, tools, Slot::Codec, Lang::Plain, true, empty, out),
                |ui| dim(ui, &size),
            );
        }
        Side::Right => codec_result(ui, tools, out),
    });
    if let Some(share) = moved {
        tools.split = share;
    }
}

fn codec_items(ui: &mut Ui, ready: bool, out: &mut Vec<ToolAction>) {
    ui.spacing_mut().item_spacing.y = 0.0;
    copy_all(ui, "Copy all", ready, out);
    if menu::item(ui, "Use as input", "F6", ready) {
        out.push(ToolAction::Swap);
    }
}

fn codec_result(ui: &mut Ui, tools: &ToolsState, out: &mut Vec<ToolAction>) {
    let codec = &tools.codec;
    side_header(ui, if codec.decode { "Text" } else { "Base64" }, "Result", |_| {});
    let ready = !codec.output.is_empty();
    let pane = pane_behind(ui, "tool_codec_pane");
    if !ready {
        pane.context_menu(|ui| codec_items(ui, ready, out));
    }
    let body = |ui: &mut Ui| {
        if let Some(note) = &codec.note {
            note_banner(ui, note, out);
        } else if !ready {
            centered(ui, |ui| {
                ui.add_space(70.0);
                dim(
                    ui,
                    match (codec.input.blocked(), codec.decode) {
                        (true, _) => "Nothing to show until the Base64 is valid.",
                        (_, true) => "The text shows up here.",
                        (_, false) => "The Base64 shows up here.",
                    },
                );
            });
        } else {
            Frame::new().inner_margin(Margin::symmetric(PAD, 8)).show(ui, |ui| {
                let mut items = |ui: &mut Ui| codec_items(ui, ready, out);
                result_text(ui, "tool_codec_result", &codec.output, !codec.decode, &mut items);
            });
        }
    };
    let mut copy = false;
    with_footer(ui, !codec.input.text.is_empty(), body, |ui| {
        let keys = crate::platform::shift_shortcut("R");
        copy = primary_button_enabled(ui, &format!("Copy {keys}"), ready).clicked() && ready;
        if ready {
            dim(ui, &text_size(&codec.output, (!codec.decode).then_some(EDIT_LIMIT)));
        }
    });
    if copy {
        out.push(ToolAction::CopyResult);
    }
}

// ---------------------------------------------------------------- Base64 to file

fn decode(ui: &mut Ui, tools: &mut ToolsState, out: &mut Vec<ToolAction>) {
    let moved = split_resizable(ui, 0.5, tools.split, false, |ui, side| match side {
        Side::Left => {
            let input = &tools.decode.input;
            let (has_text, from) = (!input.text.is_empty(), input.name.clone());
            let count = count_label(&input.text, EDIT_LIMIT);
            side_header(ui, "Base64 or data URL", if has_text { &from } else { "" }, |ui| {
                header_links(ui, Slot::Decode, has_text, out)
            });
            let body = |ui: &mut Ui| {
                let empty = (
                    Icon::File,
                    "Paste Base64 here",
                    "Plain Base64 or a data URL. You can also drop a text file.",
                );
                editor(ui, tools, Slot::Decode, Lang::Plain, true, empty, out);
            };
            with_footer(ui, has_text, body, |ui| dim(ui, &count));
        }
        Side::Right => {
            side_header(ui, "File", "", |_| {});
            let pane = pane_behind(ui, "tool_decoded_pane");
            let ready = tools.decode.loaded.is_some();
            decoded(ui, &mut tools.decode, out);
            pane.context_menu(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                if menu::item(ui, "Save as…", &shortcut("S"), ready) {
                    out.push(ToolAction::Save);
                }
            });
        }
    });
    if let Some(share) = moved {
        tools.split = share;
    }
}

fn decoded(ui: &mut Ui, tool: &mut DecodeTool, out: &mut Vec<ToolAction>) {
    if let Some(busy) = &tool.busy {
        spinner(ui, busy, out);
        return;
    }
    let Some(loaded) = &tool.loaded else {
        centered(ui, |ui| {
            ui.add_space(60.0);
            if tool.input.text.is_empty() {
                let body = "Funnel finds out what it is once there is Base64 on the left.";
                hint(ui, None, "No file yet", body);
            } else {
                dim(ui, "Nothing to show until the text is valid.");
            }
        });
        return;
    };
    let (detected, size, bytes) = (loaded.kind, loaded.size, loaded.bytes.len());
    let chosen = tool.kind;
    let mut name = std::mem::take(&mut tool.name);
    let mut save = false;
    with_footer(
        ui,
        true,
        |ui| {
            match (detected, chosen) {
                (Some(d), Some(k)) if d != k && k != FileType::Other => {
                    let note = Note::warning(
                        "Type",
                        format!(
                            "These bytes look like {}, not {}. Saving as .{} won't convert them.",
                            d.label(),
                            k.label(),
                            k.extension()
                        ),
                    )
                    .action(format!("Use {}", d.label()), ToolAction::SetKind(None));
                    note_banner(ui, &note, out);
                }
                (None, None) => {
                    let note = Note::warning("Unknown", "No known file type. It will be saved as .bin.");
                    note_banner(ui, &note, out);
                }
                _ => {}
            }
            let fields = 124.0;
            let rect = ui.available_rect_before_wrap();
            let top = Rect::from_min_max(
                rect.min + vec2(14.0, 14.0),
                pos2(rect.max.x - 14.0, rect.max.y - fields),
            );
            preview(ui, top, loaded);
            let below = Rect::from_min_max(pos2(top.min.x, top.max.y + 14.0), pos2(top.max.x, rect.max.y));
            // Type and File name are what a save is checked against: a toast stays off them.
            crate::ui::dialogs::toasts::keep_clear(ui.ctx(), below);
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(below)
                    .layout(Layout::top_down(Align::Min)),
            );
            let ui = &mut child;
            ui.spacing_mut().item_spacing.y = 4.0;
            let third = (below.width() - 28.0) / 3.0;
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 14.0;
                column(ui, third, "Type", |ui| {
                    let auto = format!("Auto · {}", detected.unwrap_or(FileType::Other).label());
                    let selected = chosen.map_or(auto.clone(), |k| k.label().to_string());
                    egui::ComboBox::from_id_salt("tool_type")
                        .icon(caret)
                        .width(third.min(130.0))
                        .selected_text(selected)
                        .show_ui(ui, |ui| {
                            if ui.selectable_label(chosen.is_none(), auto).clicked() {
                                out.push(ToolAction::SetKind(None));
                            }
                            for kind in FileType::ALL {
                                if ui.selectable_label(chosen == Some(kind), kind.label()).clicked() {
                                    out.push(ToolAction::SetKind(Some(kind)));
                                }
                            }
                        });
                });
                column(ui, third, "Size", |ui| value(ui, &format_bytes(bytes)));
                if let Some((w, h)) = size {
                    column(ui, third, "Dimensions", |ui| value(ui, &format!("{w} × {h}")));
                } else if let Some(d) = detected.filter(|_| chosen.is_some()) {
                    column(ui, third, "Detected", |ui| value(ui, d.label()));
                }
            });
            ui.add_space(6.0);
            field_label(ui, "File name");
            input(ui, &mut name, below.width() - 20.0, true, "decoded");
        },
        |ui| {
            if primary_button(ui, &format!("Save as… {}", shortcut("S"))).clicked() {
                save = true;
            }
        },
    );
    if save {
        out.push(ToolAction::Save);
    }
    tool.name = name;
}

fn column(ui: &mut Ui, width: f32, label: &str, add: impl FnOnce(&mut Ui)) {
    ui.allocate_ui_with_layout(vec2(width, 46.0), Layout::top_down(Align::Min), |ui| {
        ui.set_width(width);
        ui.spacing_mut().item_spacing.y = 4.0;
        field_label(ui, label);
        add(ui);
    });
}

fn value(ui: &mut Ui, text: &str) {
    ui.add_space(6.0);
    ui.label(RichText::new(text).font(font::mono(font::BODY)).color(c::TEXT));
}

/// The image on a checkerboard, or what the file is.
fn preview(ui: &mut Ui, rect: Rect, loaded: &Loaded) {
    if rect.height() < 24.0 {
        return;
    }
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    painter.rect_filled(rect, 4, c::CHROME);
    if let Some(texture) = &loaded.preview {
        let square = 8.0;
        let (cols, rows) = (
            (rect.width() / square) as usize + 1,
            (rect.height() / square) as usize + 1,
        );
        for (x, y) in (0..rows).flat_map(|y| (0..cols).map(move |x| (x, y))) {
            if (x + y) % 2 == 0 {
                let min = rect.min + vec2(x as f32, y as f32) * square;
                painter.rect_filled(Rect::from_min_size(min, vec2(square, square)), 0, c::PANEL);
            }
        }
        let size = texture.size_vec2();
        let room = (rect.size() - vec2(24.0, 24.0)).max(vec2(8.0, 8.0));
        let scale = (room.x / size.x).min(room.y / size.y).min(1.0);
        let at = Rect::from_center_size(rect.center(), size * scale);
        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        painter.image(texture.id(), at, uv, Color32::WHITE);
    } else {
        let (what, why) = match loaded.kind {
            Some(FileType::Png | FileType::Jpg) => ("Image", "It can't be shown. It can still be saved."),
            Some(FileType::Gif | FileType::Webp) => ("Image", "No preview for this type. Save it to open it."),
            Some(FileType::Pdf) => ("PDF document", "No preview for this type. Save it to open it."),
            Some(FileType::Xlsx | FileType::Xls) => ("Excel workbook", "No preview for this type. Save it to open it."),
            _ => ("File", "No preview for this type. Save it to open it."),
        };
        if rect.height() > 120.0 {
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
            child.set_clip_rect(rect.intersect(ui.clip_rect()));
            centered(&mut child, |ui| {
                ui.add_space(20.0);
                hint(ui, Some(Icon::File), what, why);
            });
        }
    }
    painter.rect_stroke(rect, 4, stroke(1.0, c::LINE), egui::StrokeKind::Inside);
}

// ---------------------------------------------------------------- File to Base64

fn encode(ui: &mut Ui, tools: &mut ToolsState, out: &mut Vec<ToolAction>) {
    let reading = tools
        .reading
        .iter()
        .find(|(s, _)| *s == Slot::Encode)
        .map(|(_, b)| b.clone());
    let moved = split_resizable(ui, 0.5, tools.split, false, |ui, side| match side {
        Side::Left => {
            let pane = pane_behind(ui, "tool_file_pane");
            let has_file = tools.encode.loaded.is_some();
            file_side(ui, &tools.encode, reading.as_ref(), out);
            pane.context_menu(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                if menu::item(ui, "Choose file…", "", true) {
                    out.push(ToolAction::Browse(Slot::Encode));
                }
                if menu::item(ui, "Clear", "", has_file) {
                    out.push(ToolAction::Clear(Slot::Encode));
                }
            });
        }
        Side::Right => encoded(ui, &mut tools.encode, out),
    });
    if let Some(share) = moved {
        tools.split = share;
    }
}

fn file_side(ui: &mut Ui, tool: &EncodeTool, reading: Option<&Busy>, out: &mut Vec<ToolAction>) {
    let has_file = tool.loaded.is_some();
    side_header(ui, "File", if has_file { &tool.name } else { "" }, |ui| {
        if has_file {
            if small_link(ui, "Clear", c::SOFT).clicked() {
                out.push(ToolAction::Clear(Slot::Encode));
            }
            if small_link(ui, "Choose another…", c::SOFT).clicked() {
                out.push(ToolAction::Browse(Slot::Encode));
            }
        }
    });
    if let Some(busy) = reading {
        spinner(ui, busy, out);
        return;
    }
    if let Some(note) = &tool.note {
        note_banner(ui, note, out);
    }
    let rect = ui.available_rect_before_wrap().shrink(14.0);
    if let Some(loaded) = &tool.loaded {
        let top = Rect::from_min_max(rect.min, pos2(rect.max.x, rect.max.y - 50.0));
        preview(ui, top, loaded);
        let below = Rect::from_min_max(pos2(rect.min.x, top.max.y + 14.0), rect.max);
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(below)
                .layout(Layout::left_to_right(Align::Min)),
        );
        let third = (below.width() - 28.0) / 3.0;
        child.spacing_mut().item_spacing.x = 14.0;
        let kind = loaded.kind.unwrap_or(FileType::Other);
        column(&mut child, third, "Type", |ui| value(ui, kind.label()));
        column(&mut child, third, "Size", |ui| {
            value(ui, &format_bytes(loaded.bytes.len()))
        });
        if let Some((w, h)) = loaded.size {
            column(&mut child, third, "Dimensions", |ui| value(ui, &format!("{w} × {h}")));
        }
        return;
    }
    let over = ui.input(|i| !i.raw.hovered_files.is_empty());
    if over {
        ui.painter().rect_filled(rect, 4, tint(c::ACCENT, FILL_8));
    }
    dashed_rect(ui, rect, if over { c::ACCENT } else { c::LINE_STRONG });
    centered(ui, |ui| {
        if over {
            hint(ui, Some(Icon::Upload), "Drop to encode", "");
            return;
        }
        let body = "Image, PDF, Excel or any file up to 20 MB.";
        hint(ui, Some(Icon::Upload), "Drop a file here", body);
        ui.add_space(6.0);
        if primary_button(ui, "Choose file…").clicked() {
            out.push(ToolAction::Browse(Slot::Encode));
        }
    });
}

fn encoded(ui: &mut Ui, tool: &mut EncodeTool, out: &mut Vec<ToolAction>) {
    let has_output = !tool.output.is_empty();
    pane_header(
        ui,
        |ui| {
            title(ui, "Base64");
            if has_output {
                muted(ui, format!("{} characters", thousands(tool.output.len())));
            }
        },
        |_| {},
    );
    tool_bar(ui, |ui| {
        dim(ui, "Wrap lines");
        let mut changed = segmented(ui, &mut tool.wrap, &[(0, "Off"), (64, "64"), (76, "76")]);
        let mut data_url = !tool.plain;
        if ui.horizontal(|ui| check(ui, &mut data_url, "Data URL")).inner {
            tool.plain = !data_url;
            changed = true;
        }
        if changed {
            out.push(ToolAction::EncodeOptions);
        }
    });
    if !has_output {
        pane_behind(ui, "tool_encoded_pane").context_menu(|ui| copy_all(ui, "Copy all", false, out));
        centered(ui, |ui| {
            ui.add_space(60.0);
            hint(ui, None, "No Base64 yet", "Choose a file on the left.");
        });
        return;
    }
    let mut copy = false;
    with_footer(
        ui,
        true,
        |ui| {
            Frame::new().inner_margin(Margin::symmetric(PAD, 8)).show(ui, |ui| {
                let mut items = |ui: &mut Ui| copy_all(ui, "Copy all", true, out);
                result_text(ui, "tool_encode_result", &tool.output, true, &mut items);
            });
        },
        |ui| {
            let keys = crate::platform::shift_shortcut("R");
            copy = primary_button(ui, &format!("Copy {keys}")).clicked();
            if tool.output.len() > EDIT_LIMIT {
                let first = format_bytes(SHOWN);
                dim(ui, &format!("Showing the first {first}. Copy takes all of it."));
            }
        },
    );
    if copy {
        out.push(ToolAction::CopyResult);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Section;
    use egui::Event;

    fn frame(ctx: &egui::Context, state: &mut AppState, events: Vec<Event>) -> Vec<Action> {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1024.0, 640.0))),
            events,
            ..Default::default()
        };
        let mut out = Vec::new();
        let _ = ctx.run(input, |ctx| crate::ui::views::central(ctx, state, &mut out));
        out
    }

    fn start(tool: Tool) -> (egui::Context, AppState) {
        let ctx = egui::Context::default();
        crate::ui::theme::install(&ctx);
        let mut state = AppState::new(Vec::new(), Default::default(), Default::default(), String::new());
        state.section = Section::Tools;
        state.tools.tool = tool;
        (ctx, state)
    }

    #[test]
    fn counts_read_in_groups() {
        assert_eq!(
            [0, 999, 1000, 24558, 1204812].map(thousands).join(" "),
            "0 999 1,000 24,558 1,204,812"
        );
    }

    #[test]
    fn typing_keeps_the_keyboard_while_banners_and_footers_come_and_go() {
        let (ctx, mut state) = start(Tool::Codec);
        state.tools.codec.decode = true;
        state.tools.focus = Some((Slot::Codec, 0));
        frame(&ctx, &mut state, vec![]);
        for ch in ["a", "G", "%", "k", "="] {
            frame(&ctx, &mut state, vec![Event::Text(ch.into())]);
            let codec = &mut state.tools.codec;
            codec.input.note = (ch == "%").then(|| Note::error("Not Base64", "x"));
            codec.output = if ch == "=" { "hi".into() } else { String::new() };
        }
        assert_eq!(state.tools.codec.input.text, "aG%k=");
        assert!(state.tools.codec.input.note.is_none());
    }

    #[test]
    fn a_large_paste_goes_through_the_limit_not_into_the_editor() {
        let (ctx, mut state) = start(Tool::TextDiff);
        state.tools.focus = Some((Slot::Right, 0));
        frame(&ctx, &mut state, vec![]);
        frame(&ctx, &mut state, vec![Event::Text("a".into())]);
        let out = frame(&ctx, &mut state, vec![Event::Paste("x".repeat(EDIT_LIMIT + 1))]);
        assert!(
            matches!(out[..], [Action::Tool(ToolAction::Put(Slot::Right, ..))]),
            "{}",
            out.len()
        );
        assert_eq!(state.tools.diff.right.text, "a");
    }

    #[test]
    fn a_paste_lands_where_it_was_asked_for() {
        let paste = || vec![Event::Paste("[1]".into())];
        let (ctx, mut state) = start(Tool::TextDiff);
        state.tools.focus = Some((Slot::Left, 0));
        frame(&ctx, &mut state, vec![]);
        // In the editor that has the cursor.
        let out = frame(&ctx, &mut state, paste());
        assert!(
            matches!(out[..], [Action::Tool(ToolAction::Pasted(Slot::Left))]),
            "{out:?}"
        );
        // The Paste link of the other side.
        state.tools.pasting = Some((Slot::Right, std::time::Instant::now()));
        let out = frame(&ctx, &mut state, paste());
        assert!(
            matches!(out[..], [Action::Tool(ToolAction::Put(Slot::Right, ..))]),
            "{out:?}"
        );
        assert_eq!(state.tools.diff.left.text, "[1]");
        // One that never came (an image was copied) is forgotten.
        let long_ago = std::time::Instant::now() - std::time::Duration::from_secs(5);
        state.tools.pasting = Some((Slot::Right, long_ago));
        state.tools.focus = Some((Slot::Left, 0));
        frame(&ctx, &mut state, vec![]);
        let out = frame(&ctx, &mut state, paste());
        assert!(
            matches!(out[..], [Action::Tool(ToolAction::Pasted(Slot::Left))]),
            "{out:?}"
        );
        assert_eq!(state.tools.pasting, None);
        state.tools.diff.left.text = "[1]".into();
        // Nothing has the cursor.
        let (ctx, mut state) = start(Tool::Decode);
        frame(&ctx, &mut state, vec![]);
        let out = frame(&ctx, &mut state, paste());
        assert!(
            matches!(out[..], [Action::Tool(ToolAction::Put(Slot::Decode, ..))]),
            "{out:?}"
        );
    }

    fn press(at: egui::Pos2, button: egui::PointerButton, pressed: bool) -> Event {
        Event::PointerButton {
            pos: at,
            button,
            pressed,
            modifiers: Default::default(),
        }
    }

    /// Text Diff with a result, and Base64 text with one.
    fn with_results() -> [(egui::Context, AppState); 2] {
        let diff = start(Tool::TextDiff);
        let mut codec = start(Tool::Codec);
        let (ctx, mut state) = diff;
        let found = funnel_domain::tools::compare("left one\nsame", "left two\nsame");
        state.tools.diff.result = Some(DiffResult::new(found, None));
        codec.1.tools.codec.input.text = "hi".into();
        codec.1.tools.codec.output = "aGk=".into();
        [(ctx, state), codec]
    }

    #[test]
    fn the_divider_can_be_dragged_over_a_result_too() {
        use egui::PointerButton::Primary;
        for (ctx, mut state) in with_results() {
            let (from, to) = (pos2(512.0, 300.0), pos2(640.0, 300.0));
            frame(&ctx, &mut state, vec![Event::PointerMoved(from)]);
            frame(&ctx, &mut state, vec![press(from, Primary, true)]);
            frame(&ctx, &mut state, vec![Event::PointerMoved(to)]);
            frame(&ctx, &mut state, vec![press(to, Primary, false)]);
            assert_eq!(state.tools.split, Some(0.625), "{:?}", state.tools.tool);
        }
    }

    /// Right-click at a place, then click the menu's row (0 is the first).
    fn pick(ctx: &egui::Context, state: &mut AppState, at: egui::Pos2, row: usize) -> Vec<Action> {
        use egui::PointerButton::{Primary, Secondary};
        frame(ctx, state, vec![Event::PointerMoved(at)]);
        frame(ctx, state, vec![press(at, Secondary, true)]);
        frame(ctx, state, vec![press(at, Secondary, false)]);
        frame(ctx, state, vec![]);
        let row = at + vec2(40.0, 20.0 + 26.0 * row as f32);
        frame(ctx, state, vec![Event::PointerMoved(row)]);
        frame(ctx, state, vec![press(row, Primary, true)]);
        frame(ctx, state, vec![press(row, Primary, false)])
    }

    #[test]
    fn a_result_has_a_menu_on_its_text_and_on_the_empty_space_below() {
        let copies_result = |a: &Action| matches!(a, Action::Tool(ToolAction::CopyResult));
        let copies_line = |a: &Action| matches!(a, Action::Tool(ToolAction::CopyText(t)) if t == "left one");
        for (tool, at, wanted) in [
            (0, pos2(200.0, 132.0), &copies_line as &dyn Fn(&Action) -> bool),
            (0, pos2(200.0, 450.0), &copies_result),
            (1, pos2(560.0, 106.0), &copies_result),
            (1, pos2(700.0, 406.0), &copies_result),
        ] {
            let (ctx, mut state) = with_results().into_iter().nth(tool).unwrap();
            let out = pick(&ctx, &mut state, at, 0);
            assert!(matches!(&out[..], [a] if wanted(a)), "{tool} {at:?}: {out:?}");
        }
    }

    #[test]
    fn inputs_have_a_menu_that_keeps_the_selection() {
        let (ctx, mut state) = with_results().into_iter().nth(1).unwrap();
        // Anywhere in the pane.
        let out = pick(&ctx, &mut state, pos2(100.0, 400.0), 0);
        assert!(
            matches!(&out[..], [Action::Tool(ToolAction::CopyText(t))] if t == "hi"),
            "{out:?}"
        );
        // With everything selected the first row copies the selection.
        state.tools.focus = Some((Slot::Codec, 0));
        frame(&ctx, &mut state, vec![]);
        let all = Event::Key {
            key: egui::Key::A,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        };
        frame(&ctx, &mut state, vec![all]);
        frame(&ctx, &mut state, vec![]);
        state.tools.codec.input.text.push_str(" more");
        let out = pick(&ctx, &mut state, pos2(100.0, 400.0), 0);
        assert!(
            matches!(&out[..], [Action::Tool(ToolAction::CopyText(t))] if t == "hi"),
            "{out:?}"
        );
        let out = pick(&ctx, &mut state, pos2(100.0, 400.0), 1);
        assert!(
            matches!(&out[..], [Action::Tool(ToolAction::CopyText(t))] if t == "hi more"),
            "{out:?}"
        );
    }

    fn drag(ctx: &egui::Context, state: &mut AppState, from: egui::Pos2, to: egui::Pos2) {
        use egui::PointerButton::Primary;
        frame(ctx, state, vec![Event::PointerMoved(from)]);
        frame(ctx, state, vec![press(from, Primary, true)]);
        frame(ctx, state, vec![Event::PointerMoved(from + (to - from) / 2.0)]);
        frame(ctx, state, vec![Event::PointerMoved(to)]);
        frame(ctx, state, vec![press(to, Primary, false)]);
    }

    #[test]
    fn a_result_can_be_marked_on_either_side_and_copied() {
        // The text of the right side starts 50 px into it.
        let start = |x: f32| pos2(x + GUTTER, 132.0);
        let letters = |n: f32| vec2(n * 7.5, 0.0);
        for (x, words, two) in [(0.0, "left one", "left one\nsa"), (512.0, "left two", "left two\nsa")] {
            let (ctx, mut state) = with_results().into_iter().next().unwrap();
            drag(&ctx, &mut state, start(x), start(x) + letters(4.0));
            let out = frame(&ctx, &mut state, vec![Event::Copy]);
            assert!(
                matches!(&out[..], [Action::Tool(ToolAction::CopyText(t))] if t == "left"),
                "{out:?}"
            );
            // Right-click keeps it; its first row copies it.
            let out = pick(&ctx, &mut state, start(x) + letters(2.0), 0);
            assert!(
                matches!(&out[..], [Action::Tool(ToolAction::CopyText(t))] if t == "left"),
                "{out:?}"
            );
            // Over two lines, also when the pointer ends on the other side's half.
            drag(
                &ctx,
                &mut state,
                start(x),
                start(x) + letters(2.0) + vec2(0.0, LINE_HEIGHT),
            );
            let out = frame(&ctx, &mut state, vec![Event::Copy]);
            assert!(
                matches!(&out[..], [Action::Tool(ToolAction::CopyText(t))] if t == two),
                "{words}: {out:?}"
            );
            // A click lets go.
            let at = start(x);
            frame(&ctx, &mut state, vec![press(at, egui::PointerButton::Primary, true)]);
            frame(&ctx, &mut state, vec![press(at, egui::PointerButton::Primary, false)]);
            assert!(frame(&ctx, &mut state, vec![Event::Copy]).is_empty());
        }
    }

    #[test]
    fn large_text_has_the_menu_too() {
        let (ctx, mut state) = start(Tool::TextDiff);
        state.tools.diff.left.text = "line\n".repeat(EDIT_LIMIT / 4);
        for at in [pos2(100.0, 300.0), pos2(400.0, 500.0)] {
            let out = pick(&ctx, &mut state, at, 1);
            assert!(
                matches!(&out[..], [Action::Tool(ToolAction::Paste(Slot::Left))]),
                "{out:?}"
            );
        }
    }

    #[test]
    fn the_file_sides_have_a_menu() {
        let loaded = || Loaded {
            bytes: std::sync::Arc::new(vec![1]),
            kind: None,
            size: None,
            preview: None,
        };
        let (ctx, mut state) = start(Tool::Decode);
        state.tools.decode.input.text = "AQ==".into();
        state.tools.decode.loaded = Some(loaded());
        for at in [pos2(800.0, 200.0), pos2(1000.0, 420.0)] {
            let out = pick(&ctx, &mut state, at - vec2(60.0, 0.0), 0);
            assert!(matches!(&out[..], [Action::Tool(ToolAction::Save)]), "{at:?} {out:?}");
        }
        let (ctx, mut state) = start(Tool::Encode);
        for file in [None, Some(loaded())] {
            state.tools.encode.loaded = file;
            let out = pick(&ctx, &mut state, pos2(60.0, 200.0), 0);
            assert!(
                matches!(&out[..], [Action::Tool(ToolAction::Browse(Slot::Encode))]),
                "{out:?}"
            );
        }
    }
}
