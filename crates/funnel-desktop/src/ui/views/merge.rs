//! Pull conflicts: Yours / Theirs per field (26), every block in the
//! readable diff style (27), and the merge editor (28).

use crate::actions::Action;
use crate::state::{GitState, MergeView};
use crate::ui::kit::{
    banner, caption, danger_outline_button, dashed_rect, elided, hline, plural, primary_button_enabled,
    secondary_button, segmented, sized_button, small_link, BannerKind,
};
use crate::ui::theme::{c, font, stroke, tint};
use egui::{pos2, vec2, Align2, Frame, Margin, RichText, ScrollArea, Sense, Ui};
use funnel_domain::merge::{Choice, Chunk, Conflict, MergeFile};

const PAD: i8 = 20;

/// Who is on each side: `main · not pushed`, `origin/main · Rina S.`.
pub struct Sides {
    pub branch: String,
    pub theirs: String,
    pub author: String,
}

impl Sides {
    pub fn of(git: &GitState) -> Sides {
        let repo = git.repo();
        let merging = repo.and_then(|r| r.merging.as_ref());
        Sides {
            branch: git.branch_label().unwrap_or_default(),
            theirs: merging.map(|m| m.theirs.clone()).unwrap_or_else(|| "the remote".into()),
            author: merging.map(|m| m.theirs_author.clone()).unwrap_or_default(),
        }
    }

    fn who(&self) -> String {
        if self.author.is_empty() {
            "a teammate".into()
        } else {
            self.author.clone()
        }
    }
}

pub fn show(ui: &mut Ui, who: &Sides, m: &mut MergeView, out: &mut Vec<Action>) {
    let Some(file) = m.files.get(m.selected).cloned() else {
        return;
    };
    let fi = m.selected;
    let name = m.labels.get(fi).map(|(_, n)| n.clone()).unwrap_or_default();

    let bar = egui::TopBottomPanel::bottom("merge_bar")
        .frame(
            Frame::new()
                .fill(c::MAIN)
                .stroke(stroke(1.0, c::LINE))
                .inner_margin(Margin::symmetric(PAD, 12)),
        )
        .show_separator_line(false)
        .resizable(false)
        .show_inside(ui, |ui| bottom_bar(ui, m, out));
    crate::ui::dialogs::toasts::keep_clear(ui.ctx(), bar.response.rect);

    Frame::new()
        .inner_margin(Margin {
            left: PAD,
            right: PAD,
            top: 14,
            bottom: 0,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 12.0;
            if !m.banner_closed && !m.editor {
                let n = file.total();
                let what = if n == 1 {
                    "the same field".to_string()
                } else {
                    format!("{n} blocks in this file")
                };
                let sentence = format!(
                    "You and {} both changed {what}. Pick which value to keep — nothing is lost until you finish.",
                    who.who()
                );
                if banner(ui, BannerKind::Error, "Pull paused", &sentence, None, None, true).closed {
                    out.push(Action::GitCloseBanner);
                }
            }
            if m.editor {
                editor_header(ui, m, &file, out);
            } else {
                readable_header(ui, m, &file, &name, out);
            }
        });

    if m.editor {
        editor(ui, who, fi, &file, m, out);
        return;
    }
    ScrollArea::vertical()
        .id_salt("merge_readable")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            Frame::new().inner_margin(Margin::symmetric(PAD, 12)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 0.0;
                let single = file.total() == 1 && file.conflicts().next().and_then(Conflict::field).is_some();
                if single {
                    two_cards(ui, who, fi, &file, m, out);
                } else {
                    blocks(ui, fi, &file, m, out);
                }
            });
        });
}

fn readable_header(ui: &mut Ui, m: &MergeView, file: &MergeFile, name: &str, out: &mut Vec<Action>) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        let chip = if file.total() == 1 {
            format!("CONFLICT {} OF {}", m.selected + 1, m.files.len())
        } else {
            format!("{} CONFLICTS", file.total())
        };
        let g = ui
            .painter()
            .layout_no_wrap(chip, font::mono_strong(font::CAPTION), c::ERR);
        let (r, _) = ui.allocate_exact_size(g.size() + vec2(12.0, 6.0), Sense::hover());
        ui.painter().rect_filled(r, 3, tint(c::ERR, 34));
        ui.painter().galley(r.center() - g.size() / 2.0, g, c::ERR);
        let max = ui.available_width() - 200.0;
        let n = elided(ui, name, font::strong(15.0), c::TEXT, max * 0.5);
        ui.label(n);
        let p = elided(ui, &file.path, font::mono(11.0), c::DIM, max * 0.5);
        ui.label(p);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let mut raw = m.editor;
            if segmented(ui, &mut raw, &[(false, "Readable"), (true, "Raw file")]) {
                out.push(Action::GitMergeEditor(raw));
            }
        });
    });
}

fn bottom_bar(ui: &mut Ui, m: &MergeView, out: &mut Vec<Action>) {
    let (total, left) = (m.total(), m.unresolved());
    ui.horizontal(|ui| {
        if m.editor {
            // Room for the two buttons.
            super::common::elided_text(
                ui,
                "Accept a block from either side, or edit Result directly. Both panes stay read-only.",
                font::sans(12.0),
                c::MUTED,
                235.0,
            );
        } else if left == 0 {
            ui.label(RichText::new("✓").font(font::sans(13.0)).color(c::OK));
            ui.label(
                RichText::new(format!("{} of {} resolved", total, plural(total, "conflict")))
                    .font(font::sans(12.5))
                    .color(c::TEXT),
            );
        } else {
            ui.label(RichText::new("●").font(font::sans(11.0)).color(c::ACCENT));
            let next = m
                .files
                .iter()
                .flat_map(|f| f.conflicts())
                .position(|c| c.choice.is_none())
                .map_or(String::new(), |i| format!(" · finish conflict {} to continue", i + 1));
            ui.label(
                RichText::new(format!("{} of {total} resolved{next}", total - left))
                    .font(font::sans(12.5))
                    .color(c::TEXT),
            );
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            let label = if m.editor { "Complete merge" } else { "Finish merge" };
            if primary_button_enabled(ui, label, left == 0).clicked() && left == 0 {
                out.push(Action::GitFinishMerge);
            }
            if danger_outline_button(ui, "Abort pull")
                .on_hover_text("Undo the pull: everything goes back to how it was before it")
                .clicked()
            {
                out.push(Action::GitAbortMerge);
            }
        });
    });
}

fn choose(file: usize, block: usize, choice: Choice) -> Action {
    Action::GitMergeChoose { file, block, choice }
}

// ------------------------------------------------------------------ 26

fn two_cards(ui: &mut Ui, who: &Sides, fi: usize, file: &MergeFile, m: &mut MergeView, out: &mut Vec<Action>) {
    let Some(conflict) = file.conflicts().next() else {
        return;
    };
    let Some((prefix, mine, theirs)) = conflict.field() else {
        return;
    };
    let w = ui.available_width();
    let card_w = (w - 40.0) / 2.0;
    let choice = conflict.choice.clone();
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let chosen = matches!(choice, Some(Choice::Ours));
        side_card(
            ui,
            card_w,
            "Yours",
            &format!("{} · not pushed", who.branch),
            &conflict.context,
            &mine,
            c::ACCENT,
            chosen,
            if chosen { "✓ Keep mine" } else { "Keep mine" },
            || out.push(choose(fi, 0, Choice::Ours)),
        );
        let (r, _) = ui.allocate_exact_size(vec2(40.0, 120.0), Sense::hover());
        ui.painter()
            .text(r.center(), Align2::CENTER_CENTER, "vs", font::sans(11.0), c::DIM);
        let chosen = matches!(choice, Some(Choice::Theirs));
        let author = if who.author.is_empty() {
            String::new()
        } else {
            format!(" · {}", who.author)
        };
        side_card(
            ui,
            card_w,
            "Theirs",
            &format!("{}{author}", who.theirs),
            &conflict.context,
            &theirs,
            c::INFO,
            chosen,
            if chosen { "✓ Use theirs" } else { "Use theirs" },
            || out.push(choose(fi, 0, Choice::Theirs)),
        );
    });
    ui.add_space(14.0);
    // "Edit manually": a different value for the same field.
    let key = (fi, 0);
    let custom = matches!(choice, Some(Choice::Custom(_)));
    if let Some(draft) = m.drafts.get_mut(&key) {
        Frame::new()
            .fill(c::PANEL)
            .stroke(stroke(1.0, c::LINE))
            .corner_radius(4)
            .inner_margin(Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    ui.label(RichText::new("CUSTOM").font(font::mono_strong(10.5)).color(c::MUTED));
                    let resp = ui.add(
                        egui::TextEdit::singleline(draft)
                            .font(font::mono(13.0))
                            .desired_width(200.0)
                            .margin(Margin::symmetric(8, 5)),
                    );
                    let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    let ready = !draft.trim().is_empty();
                    if (primary_button_enabled(ui, "Use value ↵", ready).clicked() || enter) && ready {
                        out.push(choose(fi, 0, Choice::Custom(format!("{prefix}{}", draft.trim()))));
                    }
                    if custom {
                        ui.label(RichText::new("✓ using this value").font(font::sans(11.5)).color(c::OK));
                    }
                });
            });
    } else {
        let w = ui.available_width();
        let (rect, resp) = ui.allocate_exact_size(vec2(w, 36.0), Sense::click());
        dashed_rect(ui, rect, c::LINE_STRONG);
        ui.painter().text(
            pos2(rect.left() + 14.0, rect.center().y),
            Align2::LEFT_CENTER,
            format!("Need something else? Edit manually to type a different value, e.g. {mine}."),
            font::sans(12.0),
            c::MUTED,
        );
        ui.painter().text(
            pos2(rect.right() - 14.0, rect.center().y),
            Align2::RIGHT_CENTER,
            "Edit manually",
            font::sans(12.0),
            c::ACCENT,
        );
        if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            m.drafts.insert(key, mine.clone());
        }
    }
    ui.add_space(12.0);
    ui.label(
        RichText::new("Everything else in this file merged automatically.")
            .font(font::sans(12.0))
            .color(c::MUTED),
    );
}

#[allow(clippy::too_many_arguments)]
fn side_card(
    ui: &mut Ui,
    w: f32,
    title: &str,
    sub: &str,
    context: &str,
    value: &str,
    color: egui::Color32,
    chosen: bool,
    button: &str,
    on_click: impl FnOnce(),
) {
    ui.allocate_ui_with_layout(vec2(w, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
        side_card_body(ui, w, title, sub, context, value, color, chosen, button, on_click)
    });
}

#[allow(clippy::too_many_arguments)]
fn side_card_body(
    ui: &mut Ui,
    w: f32,
    title: &str,
    sub: &str,
    context: &str,
    value: &str,
    color: egui::Color32,
    chosen: bool,
    button: &str,
    on_click: impl FnOnce(),
) {
    Frame::new()
        .fill(if chosen { tint(color, 14) } else { c::PANEL })
        .stroke(stroke(1.0, if chosen { color } else { c::LINE }))
        .corner_radius(5)
        .show(ui, |ui| {
            ui.set_width(w);
            ui.spacing_mut().item_spacing.y = 0.0;
            Frame::new().inner_margin(Margin::symmetric(12, 10)).show(ui, |ui| {
                ui.set_width(w - 24.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(title).font(font::strong(12.5)).color(c::TEXT));
                    ui.label(RichText::new(sub).font(font::sans(11.0)).color(c::DIM));
                });
            });
            hline(ui);
            Frame::new().inner_margin(Margin::symmetric(12, 12)).show(ui, |ui| {
                ui.set_width(w - 24.0);
                ui.spacing_mut().item_spacing.y = 6.0;
                ui.label(RichText::new(context).font(font::sans(11.0)).color(c::DIM));
                let shown = value.trim().trim_matches(['\'', '"']);
                let g = elided(ui, shown, font::mono_strong(22.0), color, w - 24.0);
                ui.label(g).on_hover_text(value);
            });
            hline(ui);
            Frame::new().inner_margin(Margin::symmetric(12, 10)).show(ui, |ui| {
                ui.set_width(w - 24.0);
                if sized_button(ui, button, w - 24.0, chosen, true).clicked() {
                    on_click();
                }
            });
        });
}

// ------------------------------------------------------------------ 27

fn blocks(ui: &mut Ui, fi: usize, file: &MergeFile, m: &mut MergeView, out: &mut Vec<Action>) {
    for (bi, conflict) in file.conflicts().enumerate() {
        if bi > 0 {
            ui.add_space(16.0);
        }
        let open = conflict.choice.is_none();
        ui.horizontal(|ui| {
            caption(ui, &conflict.context);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                match &conflict.choice {
                    None => {
                        let g = ui
                            .painter()
                            .layout_no_wrap("Choose one".into(), font::sans(11.0), c::ACCENT);
                        let (r, _) = ui.allocate_exact_size(g.size() + vec2(14.0, 6.0), Sense::hover());
                        ui.painter().rect_filled(r, 9, tint(c::ACCENT, 34));
                        ui.painter().galley(r.center() - g.size() / 2.0, g, c::ACCENT);
                    }
                    Some(choice) => {
                        if small_link(ui, "Change", c::MUTED).clicked() {
                            out.push(Action::GitMergeReopen { file: fi, block: bi });
                        }
                        let how = match choice {
                            Choice::Ours => "keeping yours",
                            Choice::Theirs => "using theirs",
                            Choice::Both => "keeping both",
                            Choice::Custom(_) => "custom value",
                        };
                        ui.label(
                            RichText::new(format!("✓ Resolved · {how}"))
                                .font(font::sans(11.5))
                                .color(c::OK),
                        );
                    }
                }
            });
        });
        ui.add_space(6.0);
        let border = if open { c::ACCENT } else { c::LINE };
        Frame::new()
            .fill(c::CHROME)
            .stroke(stroke(1.0, border))
            .corner_radius(4)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 0.0;
                let field = conflict.field();
                let used = |ours: bool| match &conflict.choice {
                    None => true,
                    Some(Choice::Ours) => ours,
                    Some(Choice::Theirs) => !ours,
                    Some(Choice::Both) => true,
                    Some(Choice::Custom(_)) => false,
                };
                side_rows(ui, "YOURS", &conflict.ours, c::ACCENT, used(true), open);
                side_rows(ui, "THEIRS", &conflict.theirs, c::INFO, used(false), open);
                if let Some(Choice::Custom(text)) = &conflict.choice {
                    side_rows(
                        ui,
                        "CUSTOM",
                        &text.lines().map(str::to_string).collect::<Vec<_>>(),
                        c::OK,
                        true,
                        false,
                    );
                }
                if !open {
                    return;
                }
                let key = (fi, bi);
                let initial = field
                    .as_ref()
                    .map_or_else(|| conflict.ours.join("\n"), |(_, o, _)| o.clone());
                let draft = m.drafts.entry(key).or_insert(initial);
                hline(ui);
                Frame::new().inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_top(|ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(62.0, 24.0), Sense::hover());
                        ui.painter().text(
                            r.left_center(),
                            Align2::LEFT_CENTER,
                            "CUSTOM",
                            font::mono_strong(10.5),
                            c::MUTED,
                        );
                        if field.is_some() {
                            ui.add(
                                egui::TextEdit::singleline(draft)
                                    .font(font::mono(12.5))
                                    .desired_width(140.0)
                                    .margin(Margin::symmetric(8, 4)),
                            );
                        } else {
                            ui.add(
                                egui::TextEdit::multiline(draft)
                                    .font(font::mono(12.5))
                                    .desired_width(ui.available_width())
                                    .desired_rows(2)
                                    .margin(Margin::symmetric(8, 4)),
                            );
                        }
                    });
                });
                hline(ui);
                Frame::new().inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        if secondary_button(ui, "Keep yours").clicked() {
                            out.push(choose(fi, bi, Choice::Ours));
                        }
                        if secondary_button(ui, "Use theirs").clicked() {
                            out.push(choose(fi, bi, Choice::Theirs));
                        }
                        let ready = !draft.trim().is_empty();
                        if primary_button_enabled(ui, "Use value ↵", ready).clicked() && ready {
                            let text = match &field {
                                Some((prefix, _, _)) => format!("{prefix}{}", draft.trim()),
                                None => draft.clone(),
                            };
                            out.push(choose(fi, bi, Choice::Custom(text)));
                        }
                        if let Some((_, o, t)) = &field {
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(
                                    RichText::new(format!("mine {o} · theirs {t}"))
                                        .font(font::sans(11.0))
                                        .color(c::DIM),
                                );
                            });
                        }
                    });
                });
            });
    }
}

/// `YOURS  timeout: 60 s` rows; struck through when not used.
fn side_rows(ui: &mut Ui, label: &str, lines: &[String], color: egui::Color32, used: bool, open: bool) {
    let fill = if used && !open {
        tint(c::OK, 16)
    } else if open {
        tint(color, 14)
    } else {
        egui::Color32::TRANSPARENT
    };
    Frame::new()
        .fill(fill)
        .inner_margin(Margin::symmetric(12, 7))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(62.0, 16.0), Sense::hover());
                ui.painter().text(
                    r.left_center(),
                    Align2::LEFT_CENTER,
                    label,
                    font::mono_strong(10.5),
                    if used { color } else { color.gamma_multiply(0.5) },
                );
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    if lines.is_empty() {
                        ui.label(RichText::new("(nothing)").font(font::sans(12.0)).color(c::DIM));
                    }
                    for l in lines {
                        let mut t = RichText::new(l.trim_start()).font(font::mono(12.5));
                        t = if used {
                            t.color(c::TEXT)
                        } else {
                            t.color(c::DIM).strikethrough()
                        };
                        ui.label(t);
                    }
                });
            });
        });
}

// ------------------------------------------------------------------ 28

fn editor_header(ui: &mut Ui, m: &MergeView, file: &MergeFile, out: &mut Vec<Action>) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        let name = file.path.rsplit('/').next().unwrap_or(&file.path);
        let reserve = if m.files.len() > 1 { 430.0 } else { 300.0 };
        super::common::elided_title(ui, &format!("Merging {name}"), 15.0, reserve);
        let left = file.unresolved();
        let text = format!("{left} of {} left", plural(file.total(), "conflict"));
        let g = ui.painter().layout_no_wrap(text, font::sans(11.0), c::ERR);
        let (r, _) = ui.allocate_exact_size(g.size() + vec2(14.0, 6.0), Sense::hover());
        ui.painter().rect_filled(r, 9, tint(c::ERR, 34));
        ui.painter().galley(r.center() - g.size() / 2.0, g, c::ERR);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let mut raw = m.editor;
            if segmented(ui, &mut raw, &[(false, "Readable"), (true, "Raw file")]) {
                out.push(Action::GitMergeEditor(raw));
            }
            let n = m.files.len();
            if n > 1 {
                if secondary_button(ui, "↓ Next file").clicked() {
                    out.push(Action::GitMergeSelect((m.selected + 1) % n));
                }
                if secondary_button(ui, "↑").clicked() {
                    out.push(Action::GitMergeSelect((m.selected + n - 1) % n));
                }
            }
        });
    });
}

/// Unchanged lines shown around each block; the rest fold away.
const CONTEXT: usize = 4;

/// Which lines of an unchanged chunk stay visible: the ones next to a block.
fn near_block(i: usize, len: usize, chunk: usize, chunks: usize) -> bool {
    (chunk > 0 && i < CONTEXT) || (chunk + 1 < chunks && i + CONTEXT >= len)
}

enum Row {
    /// `(line number, text, Some(block) for conflict lines)`
    Line(usize, String, Option<usize>),
    /// So many unchanged lines, folded.
    Fold(usize),
}

/// The rows of one side, with far-away unchanged lines folded.
fn side_lines(file: &MergeFile, ours: bool) -> Vec<Row> {
    let mut out = Vec::new();
    let mut n = 0;
    let mut block = 0;
    let chunks = file.chunks.len();
    for (ci, chunk) in file.chunks.iter().enumerate() {
        match chunk {
            Chunk::Same(lines) => {
                let mut folded = 0;
                for (i, l) in lines.iter().enumerate() {
                    n += 1;
                    if near_block(i, lines.len(), ci, chunks) {
                        if folded > 0 {
                            out.push(Row::Fold(std::mem::take(&mut folded)));
                        }
                        out.push(Row::Line(n, l.clone(), None));
                    } else {
                        folded += 1;
                    }
                }
                if folded > 0 {
                    out.push(Row::Fold(folded));
                }
            }
            Chunk::Conflict(c) => {
                for l in if ours { &c.ours } else { &c.theirs } {
                    n += 1;
                    out.push(Row::Line(n, l.clone(), Some(block)));
                }
                block += 1;
            }
        }
    }
    out
}

fn fold_row(ui: &mut Ui, n: usize) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
    ui.painter().text(
        pos2(rect.left() + 48.0, rect.center().y),
        Align2::LEFT_CENTER,
        format!("⋯ {}", plural(n, "unchanged line")),
        font::sans(11.0),
        c::DIM,
    );
}

fn code_line(ui: &mut Ui, n: usize, text: &str, fill: egui::Color32, bar: Option<egui::Color32>) {
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(w, 21.0), Sense::hover());
    if fill != egui::Color32::TRANSPARENT {
        ui.painter().rect_filled(rect, 0, fill);
    }
    if let Some(b) = bar {
        ui.painter()
            .rect_filled(egui::Rect::from_min_size(rect.min, vec2(3.0, rect.height())), 0, b);
    }
    ui.painter().text(
        pos2(rect.left() + 34.0, rect.center().y),
        Align2::RIGHT_CENTER,
        n.to_string(),
        font::mono(11.5),
        c::DIM,
    );
    let g = elided(ui, text, font::mono(12.5), c::TEXT, w - 60.0);
    ui.painter()
        .galley(pos2(rect.left() + 48.0, rect.center().y - g.size().y / 2.0), g, c::TEXT);
}

fn editor(ui: &mut Ui, who: &Sides, fi: usize, file: &MergeFile, m: &mut MergeView, out: &mut Vec<Action>) {
    let h = ui.available_height();
    let top_h = (h * 0.45).max(160.0);
    let w = ui.available_width();
    ui.add_space(10.0);
    hline(ui);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let half = w / 2.0;
        for (ours, title, sub, color) in [
            (false, "Theirs", format!("{} · {}", who.theirs, who.who()), c::INFO),
            (true, "Yours", format!("{} · you", who.branch), c::ACCENT),
        ] {
            ui.allocate_ui_with_layout(vec2(half, top_h), egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_width(half);
                pane_title(ui, title, &sub, color);
                ScrollArea::vertical()
                    .id_salt(("merge_side", ours))
                    .max_height(top_h - 30.0)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        let mut last_block = None;
                        for row in side_lines(file, ours) {
                            let (n, text, block) = match row {
                                Row::Fold(k) => {
                                    fold_row(ui, k);
                                    last_block = None;
                                    continue;
                                }
                                Row::Line(n, text, block) => (n, text, block),
                            };
                            if let Some(b) = block {
                                if last_block != Some(b) {
                                    let conflict = file.conflicts().nth(b).cloned();
                                    let accepted = match conflict.as_ref().and_then(|c| c.choice.as_ref()) {
                                        Some(Choice::Ours) => ours,
                                        Some(Choice::Theirs) => !ours,
                                        Some(Choice::Both) => true,
                                        _ => false,
                                    };
                                    ui.horizontal(|ui| {
                                        ui.add_space(48.0);
                                        let label = if accepted {
                                            "☑ Accepted".to_string()
                                        } else {
                                            format!("☐ Accept {title}")
                                        };
                                        let color = if accepted { c::INFO } else { c::SOFT };
                                        if small_link(ui, &label, color).clicked() && !accepted {
                                            let choice = if ours { Choice::Ours } else { Choice::Theirs };
                                            out.push(choose(fi, b, choice));
                                        }
                                    });
                                }
                                code_line(ui, n, &text, tint(color, 26), Some(color));
                            } else {
                                code_line(ui, n, &text, egui::Color32::TRANSPARENT, None);
                            }
                            last_block = block;
                        }
                    });
            });
            if !ours {
                let x = ui.cursor().left();
                ui.painter()
                    .vline(x, ui.cursor().top()..=ui.cursor().top() + top_h, stroke(1.0, c::LINE));
            }
        }
    });
    hline(ui);
    // Result: what the file becomes.
    let left = file.unresolved();
    ui.horizontal(|ui| {
        ui.add_space(f32::from(PAD) - 6.0);
        let (r, _) = ui.allocate_exact_size(vec2(8.0, 26.0), Sense::hover());
        ui.painter().circle_filled(r.center(), 3.5, c::OK);
        ui.label(RichText::new("Result").font(font::strong(12.5)).color(c::TEXT));
        super::common::elided_text(
            ui,
            &format!("{} · editable", file.path),
            font::mono(11.0),
            c::DIM,
            350.0,
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(f32::from(PAD));
            let (text, color) = if left == 0 {
                ("✓ Every block is resolved".to_string(), c::OK)
            } else {
                (
                    format!(
                        "{} to resolve before the file can be validated",
                        plural(left, "conflict")
                    ),
                    c::ACCENT,
                )
            };
            ui.label(RichText::new(text).font(font::sans(11.5)).color(color));
        });
    });
    ScrollArea::vertical()
        .id_salt("merge_result")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut n = 0;
            let mut block = 0;
            let chunks = file.chunks.len();
            for (ci, chunk) in file.chunks.iter().enumerate() {
                match chunk {
                    Chunk::Same(lines) => {
                        let mut folded = 0;
                        for (i, l) in lines.iter().enumerate() {
                            n += 1;
                            if near_block(i, lines.len(), ci, chunks) {
                                if folded > 0 {
                                    fold_row(ui, std::mem::take(&mut folded));
                                }
                                code_line(ui, n, l, egui::Color32::TRANSPARENT, None);
                            } else {
                                folded += 1;
                            }
                        }
                        if folded > 0 {
                            fold_row(ui, folded);
                        }
                    }
                    Chunk::Conflict(conflict) => {
                        let b = block;
                        block += 1;
                        match conflict.resolved() {
                            Some(lines) if !m.drafts.contains_key(&(fi, b)) || conflict.choice.is_some() => {
                                let color = match conflict.choice {
                                    Some(Choice::Ours) => c::ACCENT,
                                    Some(Choice::Theirs) => c::INFO,
                                    _ => c::OK,
                                };
                                for l in &lines {
                                    n += 1;
                                    code_line(ui, n, l, tint(color, 26), Some(color));
                                }
                            }
                            _ => {
                                result_actions(ui, fi, b, conflict, m, out);
                                n += 1;
                                let (rect, _) =
                                    ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
                                ui.painter().rect_filled(rect, 0, tint(c::ERR, 30));
                                ui.painter().rect_filled(
                                    egui::Rect::from_min_size(rect.min, vec2(3.0, rect.height())),
                                    0,
                                    c::ERR,
                                );
                                ui.painter().text(
                                    pos2(rect.left() + 34.0, rect.center().y),
                                    Align2::RIGHT_CENTER,
                                    n.to_string(),
                                    font::mono(11.5),
                                    c::DIM,
                                );
                                let indent: String = conflict
                                    .ours
                                    .first()
                                    .map(|l| l.chars().take_while(|c| c.is_whitespace()).collect())
                                    .unwrap_or_default();
                                let key = conflict.field().map(|(p, _, _)| p).unwrap_or(indent);
                                ui.painter().text(
                                    pos2(rect.left() + 48.0, rect.center().y),
                                    Align2::LEFT_CENTER,
                                    format!("{key}◆ unresolved — pick a side or type a value"),
                                    font::mono(12.5),
                                    c::ERR,
                                );
                            }
                        }
                    }
                }
            }
            ui.add_space(12.0);
        });
}

fn pane_title(ui: &mut Ui, title: &str, sub: &str, color: egui::Color32) {
    ui.horizontal(|ui| {
        ui.add_space(14.0);
        let (r, _) = ui.allocate_exact_size(vec2(8.0, 28.0), Sense::hover());
        ui.painter()
            .rect_filled(egui::Rect::from_center_size(r.center(), vec2(7.0, 7.0)), 1, color);
        ui.add_space(6.0);
        ui.label(RichText::new(title).font(font::strong(12.5)).color(c::TEXT));
        ui.add_space(8.0);
        super::common::elided_text(ui, sub, font::sans(11.0), c::DIM, 12.0);
    });
}

/// `Accept Yours | Accept Theirs | Accept Both | Edit` above an open block,
/// and the editor when Edit is on.
fn result_actions(ui: &mut Ui, fi: usize, b: usize, conflict: &Conflict, m: &mut MergeView, out: &mut Vec<Action>) {
    ui.horizontal(|ui| {
        ui.add_space(48.0);
        ui.spacing_mut().item_spacing.x = 6.0;
        for (label, choice) in [
            ("Accept Yours", Some(Choice::Ours)),
            ("Accept Theirs", Some(Choice::Theirs)),
            ("Accept Both", Some(Choice::Both)),
            ("Edit", None),
        ] {
            if small_link(ui, label, c::SOFT).clicked() {
                match choice {
                    Some(choice) => out.push(choose(fi, b, choice)),
                    None => {
                        m.drafts.entry((fi, b)).or_insert_with(|| conflict.ours.join("\n"));
                    }
                }
            }
            if label != "Edit" {
                ui.label(RichText::new("|").font(font::sans(11.0)).color(c::DIM));
            }
        }
    });
    if let Some(draft) = m.drafts.get_mut(&(fi, b)) {
        Frame::new().inner_margin(Margin::symmetric(48, 4)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(
                egui::TextEdit::multiline(draft)
                    .font(font::mono(12.5))
                    .desired_width(ui.available_width())
                    .desired_rows(2)
                    .margin(Margin::symmetric(8, 4)),
            );
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if primary_button_enabled(ui, "Use this", true).clicked() {
                    out.push(choose(fi, b, Choice::Custom(draft.clone())));
                }
            });
        });
    }
}
