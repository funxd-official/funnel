//! Metadata › Presets ▾ › Manage presets… / Save as preset…: the named sets
//! of gRPC metadata on this computer. Nothing changes until Save.

use super::{footer, modal};
use crate::actions::Action;
use crate::state::MetadataPresetsDialog;
use crate::ui::kit::{input, kv_table, link, muted, primary_button_enabled, secondary_button, small_link, KvColumns};
use crate::ui::theme::{c, font};
use egui::{pos2, vec2, Align2, Frame, Id, Margin, RichText, ScrollArea, Sense, Ui};
use funnel_domain::{presets_problem, MetadataPreset};

const LIST_W: f32 = 180.0;
const BODY_H: f32 = 320.0;

/// Returns true when the dialog should close.
pub fn show(ctx: &egui::Context, d: &mut MetadataPresetsDialog, out: &mut Vec<Action>) -> bool {
    let mut save = false;
    let close = modal(
        ctx,
        "metadata_presets",
        720.0,
        "Metadata presets",
        Some("Kept on this computer, not shared through Git."),
        |ui| {
            Frame::new()
                .inner_margin(Margin {
                    left: 20,
                    right: 20,
                    top: 0,
                    bottom: 14,
                })
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 18.0;
                        ui.allocate_ui_with_layout(
                            vec2(LIST_W, BODY_H),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| {
                                ui.set_min_size(vec2(LIST_W, BODY_H));
                                list(ui, d);
                            },
                        );
                        ui.vertical(|ui| {
                            ui.set_min_size(vec2(ui.available_width(), BODY_H));
                            ui.spacing_mut().item_spacing.y = 6.0;
                            preset(ui, d);
                        });
                    });
                });
            let problem = presets_problem(&d.presets);
            footer(
                ui,
                |ui| {
                    if let Some(problem) = &problem {
                        ui.label(RichText::new(problem).font(font::sans(font::SMALL)).color(c::MUTED));
                    }
                },
                |ui| {
                    if primary_button_enabled(ui, "Save", problem.is_none()).clicked() && problem.is_none() {
                        save = true;
                    }
                    if secondary_button(ui, "Cancel").clicked() {
                        out.push(Action::CloseDialog);
                    }
                },
            );
        },
    );
    if save {
        out.push(Action::SaveMetadataPresets);
    }
    close
}

fn list(ui: &mut Ui, d: &mut MetadataPresetsDialog) {
    ScrollArea::vertical()
        .id_salt("preset_list")
        .max_height(BODY_H - 30.0)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            for (i, p) in d.presets.iter().enumerate() {
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
                let on = i == d.selected;
                if on || resp.hovered() {
                    ui.painter().rect_filled(rect, 3, if on { c::LINE } else { c::INPUT });
                }
                let name = p.name.trim();
                let (text, color) = if name.is_empty() {
                    ("Unnamed", c::DIM)
                } else {
                    (name, c::TEXT)
                };
                ui.painter().with_clip_rect(rect.shrink(4.0)).text(
                    pos2(rect.min.x + 10.0, rect.center().y),
                    Align2::LEFT_CENTER,
                    text,
                    font::sans(font::BODY),
                    color,
                );
                if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    d.selected = i;
                }
            }
        });
    ui.add_space(6.0);
    let new = small_link(ui, "+ New preset", c::SOFT);
    #[cfg(feature = "screenshot")]
    crate::debug::mark(ui.ctx(), "new-preset", new.rect);
    if new.clicked() {
        d.presets.push(MetadataPreset::default());
        d.selected = d.presets.len() - 1;
        d.focus_name = true;
    }
}

fn preset(ui: &mut Ui, d: &mut MetadataPresetsDialog) {
    let selected = d.selected;
    let Some(p) = d.presets.get_mut(selected) else {
        ui.add_space(8.0);
        muted(
            ui,
            "A preset fills a gRPC request's metadata in one click, e.g. one per role or channel.",
        );
        return;
    };
    let mut remove = false;
    ui.horizontal(|ui| {
        ui.label(RichText::new("Name").font(font::sans(12.0)).color(c::SOFT));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            remove = link(ui, "Delete preset", c::ERR).clicked();
        });
    });
    // Its own fields per preset, so the cursor of one isn't left in another.
    ui.push_id(("preset", selected), |ui| {
        let name = input(ui, &mut p.name, ui.available_width(), false, "e.g. Teller");
        if std::mem::take(&mut d.focus_name) {
            name.request_focus();
        }
        ui.add_space(4.0);
        ui.label(RichText::new("Metadata").font(font::sans(12.0)).color(c::SOFT));
        ScrollArea::vertical()
            .max_height(BODY_H - 110.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                kv_table(
                    ui,
                    Id::new(("preset_rows", selected)),
                    &mut p.rows,
                    KvColumns::default(),
                    &[],
                    "+ Add metadata",
                );
            });
        muted(
            ui,
            "{{variables}} work in values, filled in from the active environment on every send.",
        );
    });
    if remove {
        d.presets.remove(selected);
        d.selected = selected.min(d.presets.len().saturating_sub(1));
    }
}
