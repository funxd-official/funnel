//! WebSocket workspace (screens 07–08): message log, inspector, composer.

use super::common::labeled;
use super::Cx;
use crate::actions::Action;
use crate::state::{Tab, WsDir, WsEntry, WsFilter, WsStatus};
use crate::ui::kit::{
    caption, code_view, danger_outline_button, input_with_vars, message_editor, primary_button, segmented, small_link,
    Lang,
};
use crate::ui::theme::{c, font, shortcut, stroke, tint, BORDER_45, CONTROL_H, FILL_8};
use egui::{pos2, vec2, Align2, Frame, Margin, Rect, RichText, Sense, StrokeKind, Ui};
use funnel_domain::response::format_bytes;
use funnel_domain::RequestKind;
use serde_json::Value;

const ROW_H: f32 = 26.0;
const INSPECTOR_W: f32 = 340.0;

pub fn show(ui: &mut Ui, tab: &mut Tab, _cx: &Cx, out: &mut Vec<Action>) {
    bar(ui, tab, out);
    let rect = ui.available_rect_before_wrap();
    let split_x = rect.max.x - INSPECTOR_W;
    let left = Rect::from_min_max(rect.min, pos2(split_x, rect.max.y));
    let right = Rect::from_min_max(pos2(split_x + 1.0, rect.min.y), rect.max);
    ui.painter().vline(split_x + 0.5, rect.y_range(), stroke(1.0, c::LINE));

    let mut l = ui.new_child(egui::UiBuilder::new().max_rect(left));
    l.set_clip_rect(left);
    log(&mut l, tab);
    let mut r = ui.new_child(egui::UiBuilder::new().max_rect(right));
    r.set_clip_rect(right);
    inspector_and_compose(&mut r, tab, out);
    ui.allocate_rect(rect, Sense::hover());
}

fn bar(ui: &mut Ui, tab: &mut Tab, out: &mut Vec<Action>) {
    let tab_id = tab.id;
    let Tab { draft, view, .. } = tab;
    let RequestKind::WebSocket(req) = &mut draft.kind else {
        return;
    };
    Frame::new()
        .inner_margin(Margin {
            left: 14,
            right: 14,
            top: 10,
            bottom: 12,
        })
        .show(ui, |ui| {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                // Status pill + button need about 300 pt; the URL takes the rest.
                let url_w = (ui.available_width() - 320.0).max(0.0);
                labeled(ui, "URL", None, |ui| {
                    input_with_vars(ui, &mut req.url, url_w, "wss://example.com/socket", 13.0);
                });
                labeled(ui, "Status", None, |ui| {
                    ui.horizontal(|ui| {
                        status_pill(ui, &view.ws.status);
                        if view.ws.is_live() {
                            if danger_outline_button(ui, "Disconnect").clicked() {
                                out.push(Action::WsDisconnect(tab_id));
                            }
                        } else if primary_button(ui, "Connect").clicked() {
                            out.push(Action::WsConnect(tab_id));
                        }
                    });
                });
            });
        });
    crate::ui::kit::hline(ui);
}

fn status_pill(ui: &mut Ui, status: &WsStatus) {
    let (text, color) = match status {
        WsStatus::Idle => ("Not connected".to_string(), c::MUTED),
        WsStatus::Connecting => ("Connecting…".to_string(), c::ACCENT),
        WsStatus::Open { since } => {
            ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
            let s = since.elapsed().as_secs();
            (format!("Connected · {:02}:{:02}", s / 60, s % 60), c::OK)
        }
        WsStatus::Closed { reason } => (reason.clone(), c::MUTED),
    };
    let galley = ui.painter().layout_no_wrap(text, font::sans(font::BODY), color);
    let (rect, _) = ui.allocate_exact_size(vec2(galley.size().x + 32.0, CONTROL_H), Sense::hover());
    ui.painter().rect(
        rect,
        4,
        tint(color, FILL_8),
        stroke(1.0, tint(color, BORDER_45)),
        StrokeKind::Inside,
    );
    ui.painter()
        .circle_filled(rect.left_center() + vec2(12.0, 0.0), 3.5, color);
    ui.painter()
        .galley(rect.left_center() + vec2(22.0, -galley.size().y / 2.0), galley, color);
}

fn log(ui: &mut Ui, tab: &mut Tab) {
    let ws = &mut tab.view.ws;
    Frame::new().inner_margin(Margin::symmetric(14, 8)).show(ui, |ui| {
        // In a narrow pane the kinds of message get a line of their own.
        let one_row = ui.available_width() >= 570.0;
        let kinds = |ui: &mut Ui, filter: &mut WsFilter| {
            segmented(
                ui,
                filter,
                &[
                    (WsFilter::All, "All"),
                    (WsFilter::Sent, "Sent"),
                    (WsFilter::Received, "Received"),
                    (WsFilter::Errors, "Errors"),
                ],
            );
        };
        ui.horizontal(|ui| {
            let width = (ui.available_width() - 140.0).clamp(80.0, 200.0);
            ui.add_sized(
                [width, CONTROL_H],
                egui::TextEdit::singleline(&mut ws.query)
                    .font(font::mono(11.5))
                    .margin(Margin::symmetric(8, 6))
                    .hint_text(RichText::new("filter: text in message").color(c::DIM)),
            );
            if one_row {
                kinds(ui, &mut ws.filter);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                auto_scroll_mark(ui, !ws.paused);
                ui.label(RichText::new("·").font(font::sans(12.0)).color(c::DIM));
                if small_link(ui, if ws.paused { "Resume" } else { "Pause" }, c::MUTED).clicked() {
                    ws.paused = !ws.paused;
                }
            });
        });
        if !one_row {
            ui.add_space(6.0);
            kinds(ui, &mut ws.filter);
        }
    });
    crate::ui::kit::hline(ui);

    let query = ws.query.trim().to_lowercase();
    let visible: Vec<usize> = ws
        .log
        .iter()
        .enumerate()
        .filter(|(_, e)| ws.filter.accepts(e.dir) && (query.is_empty() || e.text.to_lowercase().contains(&query)))
        .map(|(i, _)| i)
        .collect();
    if visible.is_empty() {
        ui.add_space(60.0);
        ui.vertical_centered(|ui| {
            let text = if ws.log.is_empty() {
                "Connect to start the message log."
            } else {
                "No messages match this filter."
            };
            ui.label(RichText::new(text).font(font::sans(12.0)).color(c::MUTED));
        });
        return;
    }
    let mut clicked = None;
    egui::ScrollArea::vertical()
        .id_salt(("ws_log", tab.id.0))
        .auto_shrink([false, false])
        .stick_to_bottom(!ws.paused)
        .show_rows(ui, ROW_H, visible.len(), |ui, range| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for &i in &visible[range] {
                let e = &ws.log[i];
                if row(ui, e, ws.selected == Some(e.id)) {
                    clicked = Some(e.id);
                }
            }
        });
    if let Some(id) = clicked {
        ws.selected = Some(id);
    }
}

/// "Auto-scroll ✓", with the check painted so it looks the same on every OS.
fn auto_scroll_mark(ui: &mut Ui, on: bool) {
    let color = if on { c::MUTED } else { c::DIM };
    let label = ui
        .painter()
        .layout_no_wrap("Auto-scroll".into(), font::sans(font::SMALL + 0.5), color);
    let (rect, _) = ui.allocate_exact_size(vec2(label.size().x + 14.0, label.size().y), Sense::hover());
    let text_pos = pos2(rect.min.x, rect.center().y - label.size().y / 2.0);
    ui.painter().galley(text_pos, label, color);
    if on {
        let o = pos2(rect.max.x - 9.0, rect.center().y);
        let s = stroke(1.4, c::OK);
        ui.painter().line_segment([o + vec2(0.0, 0.0), o + vec2(2.5, 2.5)], s);
        ui.painter().line_segment([o + vec2(2.5, 2.5), o + vec2(7.0, -3.0)], s);
    }
}

fn row(ui: &mut Ui, e: &WsEntry, selected: bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
    if selected {
        ui.painter().rect_filled(rect, 0, c::INPUT);
        ui.painter()
            .rect_filled(Rect::from_min_size(rect.min, vec2(2.0, rect.height())), 0, c::INFO);
    } else if resp.hovered() {
        ui.painter().rect_filled(rect, 0, c::INPUT.gamma_multiply(0.5));
    }
    let y = rect.center().y;
    ui.painter().text(
        pos2(rect.min.x + 14.0, y),
        Align2::LEFT_CENTER,
        e.at.format("%H:%M:%S%.3f").to_string(),
        font::mono(11.5),
        c::DIM,
    );
    let (arrow, arrow_color, text_color) = match e.dir {
        WsDir::Sent => ("↑", c::ACCENT, c::TEXT),
        WsDir::Received => ("↓", c::INFO, c::TEXT),
        WsDir::Error => ("!", c::ERR, c::ERR),
        WsDir::Ping => ("♥", c::DIM, c::MUTED),
        WsDir::Info => ("·", c::DIM, c::MUTED),
    };
    ui.painter().text(
        pos2(rect.min.x + 120.0, y),
        Align2::CENTER_CENTER,
        arrow,
        font::mono(12.0),
        arrow_color,
    );
    let text_rect = Rect::from_min_max(
        pos2(rect.min.x + 140.0, rect.min.y),
        pos2(rect.max.x - 60.0, rect.max.y),
    );
    let line = e.text.replace('\n', " ");
    ui.painter().with_clip_rect(text_rect).text(
        pos2(text_rect.min.x, y),
        Align2::LEFT_CENTER,
        line,
        font::mono(12.0),
        text_color,
    );
    if matches!(e.dir, WsDir::Sent | WsDir::Received) {
        ui.painter().text(
            pos2(rect.max.x - 14.0, y),
            Align2::RIGHT_CENTER,
            format_bytes(e.text.len()),
            font::mono(11.0),
            c::DIM,
        );
    }
    resp.clicked()
}

fn inspector_and_compose(ui: &mut Ui, tab: &mut Tab, out: &mut Vec<Action>) {
    let tab_id = tab.id;
    let rect = ui.max_rect();
    let compose_h = 200.0;
    let top = Rect::from_min_max(rect.min, pos2(rect.max.x, rect.max.y - compose_h));
    let bottom = Rect::from_min_max(pos2(rect.min.x, rect.max.y - compose_h), rect.max);
    ui.painter().hline(bottom.x_range(), bottom.min.y, stroke(1.0, c::LINE));

    let mut t = ui.new_child(egui::UiBuilder::new().max_rect(top.shrink(16.0)));
    inspector(&mut t, tab);

    let mut b = ui.new_child(egui::UiBuilder::new().max_rect(bottom.shrink(16.0)));
    let Tab { draft, view, .. } = tab;
    let RequestKind::WebSocket(req) = &mut draft.kind else {
        return;
    };
    b.horizontal(|ui| {
        caption(ui, "Compose");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let popup = ui.make_persistent_id("saved_msgs");
            let resp = small_link(ui, "Saved messages ▾", c::MUTED);
            if resp.clicked() {
                ui.memory_mut(|m| m.toggle_popup(popup));
            }
            egui::popup_below_widget(ui, popup, &resp, egui::PopupCloseBehavior::CloseOnClick, |ui| {
                ui.set_min_width(260.0);
                if ui.button("Save current message").clicked() && !req.compose.trim().is_empty() {
                    req.saved_messages.push(req.compose.clone());
                }
                for m in req.saved_messages.clone() {
                    let label: String = m.chars().take(40).collect();
                    if ui
                        .selectable_label(false, RichText::new(label).font(font::mono(11.5)))
                        .clicked()
                    {
                        req.compose = m;
                    }
                }
            });
        });
    });
    b.add_space(6.0);
    let editor_h = 100.0;
    Frame::new()
        .fill(c::MAIN)
        .stroke(stroke(1.0, c::LINE))
        .corner_radius(4)
        .show(&mut b, |ui| {
            ui.set_height(editor_h);
            message_editor(ui, ("ws_compose", tab_id.0), &mut req.compose, Lang::Json, editor_h);
        });
    b.add_space(8.0);
    b.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let enabled = view.ws.conn.is_some();
        let label = format!("Send {}", shortcut("↵"));
        let resp = primary_button(ui, &label);
        if resp.clicked() {
            out.push(if enabled {
                Action::WsSend(tab_id)
            } else {
                Action::WsConnect(tab_id)
            });
        }
        if !enabled {
            ui.label(RichText::new("Connect first").font(font::sans(11.5)).color(c::DIM));
        }
    });
}

fn inspector(ui: &mut Ui, tab: &mut Tab) {
    let ws = &mut tab.view.ws;
    let selected = ws.selected_entry();
    ui.horizontal(|ui| {
        caption(ui, "Inspector");
        if let Some(e) = selected {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new(format!("#{:04} · {}", e.id, format_bytes(e.text.len())))
                        .font(font::mono(11.0))
                        .color(c::DIM),
                );
            });
        }
    });
    ui.add_space(8.0);
    let Some(entry) = selected else {
        ui.label(
            RichText::new("Click a message to inspect it.")
                .font(font::sans(12.0))
                .color(c::MUTED),
        );
        return;
    };
    let text = entry.text.clone();
    let previous = ws.previous_received(entry.id).map(|p| p.text.clone());
    let mut raw = ws.inspector_raw;
    segmented(ui, &mut raw, &[(false, "Tree"), (true, "Raw")]);
    ws.inspector_raw = raw;
    ui.add_space(8.0);
    let parsed = serde_json::from_str::<Value>(&text).ok();
    match (raw, parsed) {
        (false, Some(v)) => {
            let prev = previous.and_then(|p| serde_json::from_str::<Value>(&p).ok());
            egui::ScrollArea::vertical()
                .id_salt("inspector")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    tree(ui, "root", &v, prev.as_ref(), 0);
                });
        }
        _ => {
            let pretty = funnel_domain::json::pretty(&text).unwrap_or(text);
            code_view(ui, "inspector_raw", &pretty, Lang::guess(&pretty));
        }
    }
}

/// JSON tree; values that changed since the previous received message are
/// highlighted (numbers show the delta).
fn tree(ui: &mut Ui, key: &str, v: &Value, prev: Option<&Value>, depth: usize) {
    let indent = depth as f32 * 14.0;
    match v {
        Value::Object(map) => {
            line(ui, indent, key, &format!("{{{}}}", map.len()), c::DIM, false, None);
            for (k, child) in map {
                tree(ui, k, child, prev.and_then(|p| p.get(k)), depth + 1);
            }
        }
        Value::Array(items) => {
            line(ui, indent, key, &format!("[{}]", items.len()), c::DIM, false, None);
            for (i, child) in items.iter().enumerate().take(200) {
                tree(ui, &i.to_string(), child, prev.and_then(|p| p.get(i)), depth + 1);
            }
        }
        scalar => {
            let color = match scalar {
                Value::String(_) => c::OK,
                Value::Number(_) | Value::Bool(_) | Value::Null => c::ACCENT,
                _ => c::TEXT,
            };
            let changed = prev.is_some_and(|p| p != scalar);
            let delta = match (scalar, prev) {
                (Value::Number(a), Some(Value::Number(b))) => {
                    a.as_f64().zip(b.as_f64()).map(|(a, b)| format!("{:+.2}", a - b))
                }
                (Value::String(a), Some(Value::String(b))) => a
                    .parse::<f64>()
                    .ok()
                    .zip(b.parse::<f64>().ok())
                    .map(|(a, b)| format!("{:+.2}", a - b)),
                _ => None,
            };
            let note = if changed {
                Some(delta.unwrap_or_else(|| "changed".into()))
            } else {
                None
            };
            line(ui, indent, key, &scalar.to_string(), color, changed, note);
        }
    }
}

fn line(ui: &mut Ui, indent: f32, key: &str, value: &str, color: egui::Color32, highlight: bool, note: Option<String>) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 23.0), Sense::hover());
    if highlight {
        ui.painter().rect_filled(rect, 0, tint(c::ACCENT, 22));
    }
    let key_g = ui.painter().layout_no_wrap(
        key.to_string(),
        font::mono(12.0),
        if key == "root" { c::TEXT } else { c::INFO },
    );
    let kw = key_g.size().x;
    ui.painter().galley(
        pos2(rect.min.x + 6.0 + indent, rect.center().y - key_g.size().y / 2.0),
        key_g,
        c::INFO,
    );
    let val_g = ui.painter().layout_no_wrap(value.to_string(), font::mono(12.0), color);
    let vw = val_g.size().x;
    let vx = rect.min.x + 14.0 + indent + kw;
    ui.painter()
        .with_clip_rect(rect)
        .galley(pos2(vx, rect.center().y - val_g.size().y / 2.0), val_g, color);
    if let Some(n) = note {
        ui.painter().text(
            pos2(vx + vw + 8.0, rect.center().y),
            Align2::LEFT_CENTER,
            n,
            font::mono(10.5),
            c::ACCENT,
        );
    }
}
