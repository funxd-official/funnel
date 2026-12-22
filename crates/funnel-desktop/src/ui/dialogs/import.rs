//! Import (screen 02): one door for every format, with a preview.

use super::{footer, modal};
use crate::actions::Action;
use crate::controller::Controller;
use crate::state::{AppState, Dialog, ImportTarget};
use crate::ui::kit::{
    caption, dashed_rect, field_label, input_with_vars, primary_button_enabled, secondary_button, small_link,
};
use crate::ui::theme::{c, font, stroke, CONTROL_H};
use egui::{pos2, vec2, Align2, Frame, Margin, RichText, Sense};
use funnel_application::import::ImportSource;

/// Returns true when the dialog should close.
pub fn show(ctx: &egui::Context, state: &mut AppState, controller: &mut Controller, out: &mut Vec<Action>) -> bool {
    let collections: Vec<(funnel_domain::CollectionId, String)> =
        state.collections.iter().map(|c| (c.id, c.name.clone())).collect();
    let summary = match &state.dialog {
        Some(Dialog::Import(d)) => controller.import_summary(d),
        _ => return true,
    };
    let Some(Dialog::Import(dialog)) = &mut state.dialog else {
        return true;
    };
    let mut paste_changed = false;
    let close = modal(
        ctx,
        "import",
        640.0,
        "Import",
        Some("Drop files or folders, or paste a command. Funnel detects the format."),
        |ui| {
            crate::ui::kit::hline(ui);
            Frame::new().inner_margin(Margin::symmetric(20, 14)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 10.0;
                // Drop zone.
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 66.0), Sense::click());
                let hovering_files = ui.ctx().input(|i| !i.raw.hovered_files.is_empty());
                dashed_rect(
                    ui,
                    rect,
                    if hovering_files || resp.hovered() {
                        c::ACCENT
                    } else {
                        c::LINE_STRONG
                    },
                );
                let icon = egui::Rect::from_min_size(rect.min + vec2(16.0, 15.0), vec2(36.0, 36.0));
                ui.painter()
                    .rect(icon, 6, c::PANEL, stroke(1.0, c::LINE), egui::StrokeKind::Inside);
                crate::ui::kit::icons::paint(
                    ui.painter(),
                    crate::ui::kit::icons::Icon::Upload,
                    icon.center(),
                    c::MUTED,
                );
                let mut job = egui::text::LayoutJob::default();
                job.append(
                    "Drop files here, or ",
                    0.0,
                    egui::TextFormat::simple(font::sans(13.0), c::TEXT),
                );
                job.append("browse…", 0.0, egui::TextFormat::simple(font::sans(13.0), c::ACCENT));
                let g = ui.fonts(|f| f.layout_job(job));
                ui.painter()
                    .galley(pos2(rect.min.x + 66.0, rect.min.y + 16.0), g, c::TEXT);
                ui.painter().text(
                    pos2(rect.min.x + 66.0, rect.min.y + 44.0),
                    Align2::LEFT_CENTER,
                    ".proto · collection .json · .env · cURL in a text file",
                    font::sans(11.0),
                    c::DIM,
                );
                if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    out.push(Action::BrowseImportFiles);
                }

                let r = ui.add(
                    egui::TextEdit::multiline(&mut dialog.paste)
                        .font(font::mono(12.0))
                        .desired_rows(1)
                        .desired_width(ui.available_width())
                        .margin(Margin::symmetric(10, 8))
                        .hint_text(RichText::new("Paste cURL here…").color(c::DIM)),
                );
                paste_changed = r.changed();

                // From a running server (gRPC reflection): the server describes itself.
                field_label(ui, "Or load gRPC services from a running server");
                ui.allocate_ui_with_layout(
                    vec2(ui.available_width(), CONTROL_H),
                    egui::Layout::right_to_left(egui::Align::Center),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let server = &mut dialog.server;
                        let label = if server.loading { "Loading…" } else { "Load services" };
                        let load = secondary_button(ui, label).clicked();
                        let tls = if server.tls { "TLS on" } else { "TLS off" };
                        if small_link(ui, tls, if server.tls { c::OK } else { c::MUTED })
                            .on_hover_text("Use TLS for this server")
                            .clicked()
                        {
                            server.tls = !server.tls;
                        }
                        let r = input_with_vars(
                            ui,
                            &mut server.address,
                            ui.available_width(),
                            "localhost:8081 or {{host}}",
                            font::BODY,
                        );
                        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        if load || enter {
                            out.push(Action::ImportFromServer);
                        }
                    },
                );

                let sources: Vec<&ImportSource> = dialog
                    .sources
                    .iter()
                    .chain(dialog.pasted.iter())
                    .chain(dialog.server.sources.iter())
                    .collect();
                if !sources.is_empty() {
                    caption(
                        ui,
                        &format!("Detected · {}", crate::ui::kit::plural(sources.len(), "source")),
                    );
                    Frame::new()
                        .stroke(stroke(1.0, c::LINE))
                        .corner_radius(4)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.spacing_mut().item_spacing.y = 0.0;
                            for (i, s) in sources.iter().enumerate() {
                                if i > 0 {
                                    crate::ui::kit::hline(ui);
                                }
                                if source_row(ui, s) {
                                    out.push(Action::RemoveImportSource(i));
                                }
                                // A missing import: point at the folder that has it.
                                let missing = s
                                    .error
                                    .as_deref()
                                    .and_then(|e| e.strip_prefix("Can't find "))
                                    .and_then(|e| e.split_once(": it isn't next to"))
                                    .map(|(import, _)| import.to_string());
                                if let Some(import) = missing {
                                    let top = import.split('/').next().unwrap_or(&import).to_string();
                                    Frame::new()
                                        .inner_margin(Margin {
                                            left: 124,
                                            right: 12,
                                            top: 0,
                                            bottom: 10,
                                        })
                                        .show(ui, |ui| {
                                            let label = format!("Choose the folder that has {top}/…");
                                            let font = font::sans(font::SMALL + 0.5);
                                            let w = ui.available_width();
                                            if crate::ui::kit::link_within(ui, &label, c::ACCENT, font, w)
                                                .on_hover_text(format!(
                                                    "The folder that {import} is inside, like protoc -I"
                                                ))
                                                .clicked()
                                            {
                                                out.push(Action::ChooseProtoFolder);
                                            }
                                        });
                                }
                            }
                        });
                }

                field_label(ui, "Import into");
                let selected = match &dialog.target {
                    ImportTarget::Existing(id) => collections
                        .iter()
                        .find(|(c, _)| c == id)
                        .map(|(_, n)| n.clone())
                        .unwrap_or_default(),
                    ImportTarget::New => "New collection…".into(),
                };
                egui::ComboBox::from_id_salt("import_into")
                    .icon(crate::ui::kit::caret)
                    .selected_text(selected)
                    .width(ui.available_width())
                    .truncate()
                    .show_ui(ui, |ui| {
                        for (id, name) in &collections {
                            ui.selectable_value(&mut dialog.target, ImportTarget::Existing(*id), name);
                        }
                        ui.selectable_value(&mut dialog.target, ImportTarget::New, "New collection…");
                    });
                if dialog.target == ImportTarget::New {
                    field_label(ui, "Collection name");
                    crate::ui::kit::input(ui, &mut dialog.new_name, ui.available_width(), false, "Collection name");
                }
            });
            let can_import = dialog
                .sources
                .iter()
                .chain(dialog.pasted.iter())
                .chain(dialog.server.sources.iter())
                .any(|s| s.is_importable());
            footer(
                ui,
                |ui| {
                    ui.label(RichText::new(&summary).font(font::sans(12.0)).color(c::SOFT));
                },
                |ui| {
                    let resp = primary_button_enabled(ui, "Import all", can_import);
                    if resp.clicked() && can_import {
                        out.push(Action::ApplyImport);
                    }
                    if secondary_button(ui, "Cancel").clicked() {
                        out.push(Action::CloseDialog);
                    }
                },
            );
        },
    );
    if paste_changed {
        controller.refresh_import_paste(state);
    }
    close
}

/// One detected source; true when its Remove was clicked.
fn source_row(ui: &mut egui::Ui, s: &ImportSource) -> bool {
    let (rect, row) = ui.allocate_exact_size(vec2(ui.available_width(), 50.0), Sense::hover());
    // The row cuts a long one.
    if let Some(why) = s.error.as_ref().or(s.warning.as_ref()) {
        row.on_hover_text(why);
    }
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect.shrink2(vec2(12.0, 0.0)))
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    let removed = small_link(&mut child, "Remove", c::DIM)
        .on_hover_text("Remove from this import")
        .clicked();
    let remove_w = child.min_rect().width() + 12.0;
    let mark_at = pos2(rect.min.x + 18.0, rect.center().y);
    if s.error.is_some() {
        ui.painter()
            .text(mark_at, Align2::CENTER_CENTER, "×", font::strong(13.0), c::ERR);
    } else if s.warning.is_some() {
        ui.painter()
            .text(mark_at, Align2::CENTER_CENTER, "!", font::strong(13.0), c::ACCENT);
    } else {
        crate::ui::kit::icons::mark(ui.painter(), mark_at, true, c::OK);
    }
    let badge_color = match s.kind.badge() {
        ".proto" | "gRPC server" => c::RPC,
        "Unknown" => c::DIM,
        _ => c::OK,
    };
    ui.painter().text(
        pos2(rect.min.x + 40.0, rect.center().y),
        Align2::LEFT_CENTER,
        s.kind.badge(),
        font::mono_strong(10.5),
        badge_color,
    );
    let x = rect.min.x + 124.0;
    let clip = egui::Rect::from_min_max(pos2(x, rect.min.y), rect.max - vec2(12.0 + remove_w, 0.0));
    let p = ui.painter().with_clip_rect(clip);
    p.text(
        pos2(x, rect.min.y + 17.0),
        Align2::LEFT_CENTER,
        &s.title,
        font::sans(12.5),
        c::TEXT,
    );
    let (detail, color) = match (&s.error, &s.warning) {
        (Some(e), _) => (e.clone(), c::ERR),
        (None, Some(w)) => (format!("{} · {w}", s.detail), c::ACCENT),
        (None, None) => (s.detail.clone(), c::DIM),
    };
    p.text(
        pos2(x, rect.min.y + 34.0),
        Align2::LEFT_CENTER,
        detail,
        font::sans(11.0),
        color,
    );
    removed
}
