//! Pieces shared by the REST, gRPC and WebSocket workspaces.

use crate::actions::Action;
use crate::state::KvJson;
use crate::ui::kit::{elided_job, field_label, input, input_with_vars, mono, muted, toggle};
use crate::ui::theme::{c, font, stroke};
use egui::text::LayoutJob;
use egui::{pos2, vec2, Align2, Frame, Margin, Rect, RichText, Sense, Ui};
use funnel_domain::variables::mask_value;
use funnel_domain::{kv_from_json, kv_to_json, ApiKeyLocation, Auth, KeyValue, VariableScope};

pub const PAD: i8 = 14;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

/// Split the remaining area into a left and right pane with a divider.
/// `pane` is called once per side, so it can borrow the same state.
pub fn split(ui: &mut Ui, ratio: f32, pane: impl FnMut(&mut Ui, Side)) {
    let rect = ui.available_rect_before_wrap();
    let x = (rect.min.x + rect.width() * ratio).round();
    panes(ui, rect, x, false, pane);
}

/// Neither pane gets narrower than this while dragging the divider.
pub const MIN_PANE_W: f32 = 320.0;
/// The same with the response below the request.
pub const MIN_PANE_H: f32 = 160.0;

/// Like `split`, but the divider can be dragged; double-click puts it back.
/// The response is next to the request, or `below` it. `saved` is the
/// remembered share of the request pane (`None` = `ratio`). Returns the new
/// share when a drag ends (`Some(None)` after a reset).
pub fn split_resizable(
    ui: &mut Ui,
    ratio: f32,
    saved: Option<f32>,
    below: bool,
    pane: impl FnMut(&mut Ui, Side),
) -> Option<Option<f32>> {
    let rect = ui.available_rect_before_wrap();
    let id = egui::Id::new(if below { "pane_split_below" } else { "pane_split" });
    let (start, length, min) = if below {
        (rect.min.y, rect.height(), MIN_PANE_H)
    } else {
        (rect.min.x, rect.width(), MIN_PANE_W)
    };
    // While dragging, the divider follows the pointer before it's saved.
    let live = ui.data(|d| d.get_temp::<f32>(id));
    let share = clamp_share(live.or(saved).unwrap_or(ratio), length, min);
    let at = (start + length * share).round();
    panes(ui, rect, at, below, pane);
    ui.data_mut(|d| d.insert_temp(id.with(if below { "y" } else { "x" }), at));

    let handle = if below {
        Rect::from_x_y_ranges(rect.x_range(), at - 3.0..=at + 4.0)
    } else {
        Rect::from_x_y_ranges(at - 3.0..=at + 4.0, rect.y_range())
    };
    let resp = ui.interact(handle, id, Sense::click_and_drag());
    if resp.hovered() || resp.dragged() {
        ui.ctx().set_cursor_icon(if below {
            egui::CursorIcon::ResizeVertical
        } else {
            egui::CursorIcon::ResizeHorizontal
        });
        let color = stroke(1.0, if resp.dragged() { c::ACCENT } else { c::DIM });
        if below {
            ui.painter().hline(rect.x_range(), at + 0.5, color);
        } else {
            ui.painter().vline(at + 0.5, rect.y_range(), color);
        }
    }
    if resp.double_clicked() {
        ui.data_mut(|d| d.remove::<f32>(id));
        return Some(None);
    }
    if resp.dragged() {
        if let Some(p) = resp.interact_pointer_pos() {
            let pointer = if below { p.y } else { p.x };
            let share = clamp_share((pointer - start) / length, length, min);
            ui.data_mut(|d| d.insert_temp(id, share));
        }
    }
    if resp.drag_stopped() {
        let share = ui.data_mut(|d| d.remove_temp::<f32>(id));
        return share.map(Some);
    }
    None
}

/// Keep both panes at least `min` long when there's room for it.
fn clamp_share(share: f32, length: f32, min: f32) -> f32 {
    let min = min / length;
    if min >= 0.5 {
        0.5
    } else {
        share.clamp(min, 1.0 - min)
    }
}

fn panes(ui: &mut Ui, rect: Rect, at: f32, below: bool, mut pane: impl FnMut(&mut Ui, Side)) {
    let (first, second) = if below {
        ui.painter().hline(rect.x_range(), at + 0.5, stroke(1.0, c::LINE));
        (
            Rect::from_min_max(rect.min, pos2(rect.max.x, at)),
            Rect::from_min_max(pos2(rect.min.x, at + 1.0), rect.max),
        )
    } else {
        ui.painter().vline(at + 0.5, rect.y_range(), stroke(1.0, c::LINE));
        (
            Rect::from_min_max(rect.min, pos2(at, rect.max.y)),
            Rect::from_min_max(pos2(at + 1.0, rect.min.y), rect.max),
        )
    };
    for (area, side) in [(first, Side::Left), (second, Side::Right)] {
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(area)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        child.set_clip_rect(area);
        pane(&mut child, side);
    }
    ui.allocate_rect(rect, Sense::hover());
}

/// A report header: `actions` on the right keep their size, `text` on the
/// left gets the width they leave (use [`elided_line`] for its lines).
pub fn header_row(
    ui: &mut Ui,
    out: &mut Vec<Action>,
    text: impl FnOnce(&mut Ui, &mut Vec<Action>),
    actions: impl FnOnce(&mut Ui, &mut Vec<Action>),
) {
    const GAP: f32 = 16.0;
    // The actions are laid out after the text: last frame's width says how much they need.
    let id = ui.id().with("header_actions");
    let needed = ui.data(|d| d.get_temp::<f32>(id)).unwrap_or(0.0);
    let text_w = (ui.available_width() - needed - GAP).max(120.0);
    let text_right = ui
        .allocate_ui(vec2(text_w, 0.0), |ui| {
            ui.horizontal(|ui| {
                ui.set_max_width(text_w);
                text(ui, out)
            });
        })
        .response
        .rect
        .right();
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let right = ui.cursor().right();
        actions(ui, out);
        let used = right - ui.cursor().right();
        // Scripted runs check that the text stops before the actions.
        #[cfg(feature = "screenshot")]
        ui.data_mut(|d| d.insert_temp(egui::Id::new("header_gap"), right - used - text_right));
        #[cfg(not(feature = "screenshot"))]
        let _ = text_right;
        if (used - needed).abs() > 0.5 {
            ui.data_mut(|d| d.insert_temp(id, used));
            ui.ctx().request_repaint();
        }
    });
}

/// One line that never runs past `max_width`: cut with "…", all of it on hover.
pub fn elided_line(ui: &mut Ui, job: LayoutJob, max_width: f32) {
    let galley = elided_job(ui, job, max_width);
    let (cut, full) = (galley.elided, galley.job.text.clone());
    let (rect, resp) = ui.allocate_exact_size(galley.size(), Sense::hover());
    ui.painter().galley(rect.min, galley, c::TEXT);
    if cut {
        resp.on_hover_text(full);
    }
}

/// [`elided_line`] for a title, leaving `reserve` px for what follows it.
pub fn elided_title(ui: &mut Ui, title: &str, size: f32, reserve: f32) {
    let job = LayoutJob::simple_singleline(title.to_owned(), font::strong(size), c::TEXT);
    elided_line(ui, job, ui.available_width() - reserve);
}

/// Pane header (36 px): tabs on the left, small actions on the right. When
/// both don't fit in one row, the actions get a row of their own below the
/// tabs instead of being drawn over them.
pub fn pane_header(ui: &mut Ui, tabs: impl FnOnce(&mut Ui), actions: impl FnOnce(&mut Ui)) {
    // Widths from the last frame decide the layout of this one.
    let id = ui.id().with(("pane_header_widths", ui.cursor().min.x as i32));
    let (tabs_w, actions_w): (f32, f32) = ui.data(|d| d.get_temp(id)).unwrap_or_default();
    let width = ui.available_width();
    let pad = PAD as f32;
    let two_rows = actions_w > 0.0 && tabs_w + actions_w + 24.0 > width - 2.0 * pad;
    let height = if two_rows { 37.0 + 32.0 } else { 37.0 };
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    ui.painter()
        .hline(rect.x_range(), rect.max.y - 0.5, stroke(1.0, c::LINE));
    let inner = rect.shrink2(vec2(pad, 0.0));
    let (tabs_rect, actions_rect) = if two_rows {
        let (top, bottom) = inner.split_top_bottom_at_y(inner.min.y + 37.0);
        ui.painter()
            .hline(rect.x_range(), top.max.y - 0.5, stroke(1.0, c::LINE));
        (top, bottom)
    } else {
        (inner, inner)
    };
    let mut row = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(tabs_rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    row.set_clip_rect(tabs_rect.intersect(ui.clip_rect()));
    tabs(&mut row);
    let new_tabs_w = row.min_rect().width();
    let mut right = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(actions_rect)
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    right.spacing_mut().item_spacing.x = 16.0;
    actions(&mut right);
    let new_actions_w = right.min_rect().width();
    if (new_tabs_w - tabs_w).abs() > 0.5 || (new_actions_w - actions_w).abs() > 0.5 {
        ui.data_mut(|d| d.insert_temp(id, (new_tabs_w, new_actions_w)));
        ui.ctx().request_repaint();
    }
}

pub fn padded(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    Frame::new().inner_margin(Margin::same(PAD)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 8.0;
        add(ui);
    });
}

/// Auth tab, shared by REST and gRPC. `headers`: the REST request's
/// headers, where one of the same name replaces what Auth would send.
/// Returns true when edited.
pub fn auth_editor(
    ui: &mut Ui,
    auth: &mut Auth,
    headers: Option<&mut Vec<funnel_domain::KeyValue>>,
    scope: &VariableScope,
) -> bool {
    let mut changed = false;
    let row = |ui: &mut Ui, label: &str, add: &mut dyn FnMut(&mut Ui)| {
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(120.0, 30.0), Sense::hover());
            ui.painter().text(
                r.left_center(),
                Align2::LEFT_CENTER,
                label,
                font::sans(font::BODY),
                c::SOFT,
            );
            add(ui);
        });
    };
    let current = auth.label();
    row(ui, "Type", &mut |ui| {
        egui::ComboBox::from_id_salt("auth_type")
            .icon(crate::ui::kit::caret)
            .selected_text(RichText::new(current).font(font::mono(font::BODY)))
            .width(220.0)
            .show_ui(ui, |ui| {
                for option in [
                    Auth::None,
                    Auth::bearer(),
                    Auth::Basic {
                        username: String::new(),
                        password: String::new(),
                    },
                    Auth::ApiKey {
                        key: "X-API-Key".into(),
                        value: String::new(),
                        location: ApiKeyLocation::Header,
                    },
                ] {
                    let label = option.label();
                    if ui.selectable_label(current == label, label).clicked() && current != label {
                        *auth = option;
                        changed = true;
                    }
                }
            });
    });
    ui.horizontal(|ui| {
        ui.add_space(128.0);
        muted(ui, "None · Bearer token · Basic · API key");
    });
    ui.add_space(4.0);

    let field_w = (ui.available_width() - 128.0).max(120.0);
    match auth {
        Auth::None => {
            ui.add_space(6.0);
            muted(ui, "This request is sent without credentials.");
        }
        Auth::Bearer { token, prefix } => {
            row(ui, "Token", &mut |ui| {
                changed |= input_with_vars(ui, token, field_w, "{{token}}", font::BODY).changed()
            });
            ui.horizontal(|ui| {
                ui.add_space(128.0);
                muted(ui, "Comes from your variables — set it in Env.");
            });
            row(ui, "Prefix", &mut |ui| {
                changed |= input(ui, prefix, 120.0, true, "Bearer").changed()
            });
        }
        Auth::Basic { username, password } => {
            row(ui, "Username", &mut |ui| {
                changed |= input_with_vars(ui, username, field_w, "user", font::BODY).changed()
            });
            row(ui, "Password", &mut |ui| {
                // A `{{variable}}` is a name, not the secret: show it like
                // the other fields; a typed password stays hidden.
                changed |= if password.contains("{{") {
                    input_with_vars(ui, password, field_w, "", font::BODY).changed()
                } else {
                    // 👁 shows the typed password until clicked again.
                    let shown_id = ui.id().with("basic_password_shown");
                    let shown = ui.data(|d| d.get_temp::<bool>(shown_id).unwrap_or(false));
                    // Room on the right of the text for the 👁 inside the field.
                    let field = ui.add(
                        egui::TextEdit::singleline(password)
                            .password(!shown)
                            .font(font::mono(font::BODY))
                            // Same outer width as Username: the extra right margin comes out of the text.
                            .desired_width(field_w - 26.0)
                            .margin(Margin {
                                left: 10,
                                right: 36,
                                top: 6,
                                bottom: 6,
                            }),
                    );
                    // The response rect leaves out the margins: the 👁 sits in the right one.
                    let eye = Rect::from_center_size(field.rect.right_center() + vec2(22.0, 0.0), vec2(28.0, 24.0));
                    if eye_button(ui, eye, shown).clicked() {
                        ui.data_mut(|d| d.insert_temp(shown_id, !shown));
                    }
                    field.changed()
                }
            });
        }
        Auth::ApiKey { key, value, location } => {
            row(ui, "Key", &mut |ui| {
                changed |= input(ui, key, field_w, true, "X-API-Key").changed()
            });
            row(ui, "Value", &mut |ui| {
                changed |= input_with_vars(ui, value, field_w, "{{api_key}}", font::BODY).changed()
            });
            row(ui, "Add to", &mut |ui| {
                changed |= crate::ui::kit::segmented(
                    ui,
                    location,
                    &[(ApiKeyLocation::Header, "Header"), (ApiKeyLocation::Query, "Query")],
                );
            });
        }
    }

    let overridden = auth.header_name().and_then(|name| {
        let headers = headers?;
        headers
            .iter()
            .position(|h| h.enabled && h.key.trim().eq_ignore_ascii_case(name))
            .map(|i| (i, headers))
    });
    let missing = missing_vars(auth, scope);
    if !missing.is_empty() {
        ui.add_space(8.0);
        let names = missing
            .iter()
            .map(|m| format!("{{{{{m}}}}}"))
            .collect::<Vec<_>>()
            .join(", ");
        crate::ui::kit::banner(
            ui,
            crate::ui::kit::BannerKind::Error,
            "Not found",
            &format!(
                "{names} {} in the active environment. Add it in Env, or pick another environment.",
                if missing.len() == 1 {
                    "has no value"
                } else {
                    "have no values"
                }
            ),
            None,
            None,
            false,
        );
    }
    if let Some((i, headers)) = overridden {
        ui.add_space(8.0);
        let name = headers[i].key.trim().to_string();
        let o = crate::ui::kit::banner(
            ui,
            crate::ui::kit::BannerKind::Warning,
            "Not sent",
            &format!("Headers has its own {name}, and that one is sent instead."),
            None,
            Some("Turn off that header"),
            false,
        );
        if o.action {
            headers[i].enabled = false;
            changed = true;
        }
    } else if let Some(preview) = will_send(auth, scope) {
        ui.add_space(8.0);
        Frame::new()
            .fill(c::CHROME)
            .corner_radius(4)
            .inner_margin(Margin::symmetric(12, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new("Will send").font(font::sans(11.0)).color(c::DIM));
                mono(ui, preview, c::TEXT);
            });
    }
    ui.add_space(8.0);
    Frame::new()
        .stroke(stroke(1.0, c::LINE))
        .corner_radius(4)
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            muted(
                ui,
                format!(
                    "Secrets are masked on screen and in history, and stored in {}.",
                    crate::platform::secret_store()
                ),
            );
        });
    changed
}

/// Variables in the Auth fields that have no value right now.
pub fn missing_vars(auth: &Auth, scope: &VariableScope) -> Vec<String> {
    let fields: Vec<&str> = match auth {
        Auth::None => Vec::new(),
        Auth::Bearer { token, .. } => vec![token],
        Auth::Basic { username, password } => vec![username, password],
        Auth::ApiKey { key, value, .. } => vec![key, value],
    };
    let mut missing: Vec<String> = Vec::new();
    for f in fields {
        for m in scope.interpolate(f).1 {
            if !missing.contains(&m) {
                missing.push(m);
            }
        }
    }
    missing
}

fn will_send(auth: &Auth, scope: &VariableScope) -> Option<String> {
    let resolve = |s: &str| scope.interpolate(s).0;
    match auth {
        Auth::None => None,
        Auth::Bearer { token, prefix } => Some(format!("Authorization: {} {}", prefix, mask_value(&resolve(token)))),
        Auth::Basic { username, .. } => Some(format!("Authorization: Basic ({}:••••••)", resolve(username))),
        Auth::ApiKey { key, value, location } => Some(match location {
            ApiKeyLocation::Header => format!("{key}: {}", mask_value(&resolve(value))),
            ApiKeyLocation::Query => format!("?{key}={}", mask_value(&resolve(value))),
        }),
    }
}

/// Timeout field with a "changed" marker when it overrides Settings.
pub fn timeout_row(ui: &mut Ui, timeout: &mut Option<u32>, default: u32) -> bool {
    let mut changed = false;
    crate::ui::kit::setting_row(ui, "Timeout", "Give up if there's no response in time", |ui| {
        let mut text = timeout.map(|t| t.to_string()).unwrap_or_default();
        let resp = crate::ui::kit::unit_input(ui, &mut text, "s", &default.to_string());
        if resp.changed() {
            *timeout = text.trim().parse().ok().filter(|v| *v > 0);
            changed = true;
        }
        if timeout.is_some() {
            ui.label(RichText::new("changed").font(font::sans(10.5)).color(c::ACCENT));
        }
    });
    changed
}

pub fn toggle_row(ui: &mut Ui, title: &str, desc: &str, value: &mut bool) -> bool {
    let mut changed = false;
    crate::ui::kit::setting_row(ui, title, desc, |ui| {
        changed = toggle(ui, value).changed();
    });
    changed
}

/// Request bar: the Send/Cancel column is placed first from the right, then
/// `rest` lays out left-to-right in the remaining width.
/// An example's tab shows Save Example where Send is; returns true when it is clicked.
pub fn request_bar(
    ui: &mut Ui,
    sending: bool,
    on_send: &mut dyn FnMut(bool),
    example: Option<&funnel_save_response::ui::ExampleEditor>,
    rest: impl FnOnce(&mut Ui),
) -> bool {
    let mut save = false;
    Frame::new()
        .inner_margin(Margin {
            left: PAD,
            right: PAD,
            top: 10,
            bottom: 12,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if let Some(editor) = example {
                    ui.allocate_ui_with_layout(vec2(120.0, 52.0), egui::Layout::top_down(egui::Align::Max), |ui| {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        if editor.read_only {
                            field_label(ui, "Example");
                            ui.add_space(6.0);
                            ui.label(RichText::new("Read-only").font(font::sans(12.5)).color(c::MUTED));
                        } else {
                            field_label(ui, &crate::ui::theme::shortcut("S"));
                            save = editor.save_button(ui);
                        }
                    });
                } else {
                    ui.allocate_ui_with_layout(vec2(84.0, 52.0), egui::Layout::top_down(egui::Align::Max), |ui| {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        let hint = if sending {
                            "Esc".to_string()
                        } else {
                            crate::ui::theme::shortcut(" Enter")
                        };
                        field_label(ui, &hint);
                        let label = if sending { "  Cancel  " } else { "   Send   " };
                        if crate::ui::kit::primary_button(ui, label).clicked() {
                            on_send(sending);
                        }
                    });
                }
                let locked = example.is_some_and(|e| e.read_only);
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.add_enabled_ui(!locked, rest);
                });
            });
        });
    crate::ui::kit::hline(ui);
    save
}

/// Label above a control, top-aligned in a horizontal bar.
pub fn labeled(ui: &mut Ui, label: &str, right_label: Option<&str>, add: impl FnOnce(&mut Ui)) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        match right_label {
            Some(r) => {
                ui.horizontal(|ui| {
                    field_label(ui, label);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        field_label(ui, r)
                    });
                });
            }
            None => field_label(ui, label),
        }
        add(ui);
    });
}

/// `Table | JSON` for a key–value pane (headers, gRPC metadata), in the
/// pane header's action area.
pub fn kv_mode_switch(ui: &mut Ui, rows: &[KeyValue], json: &mut Option<KvJson>) {
    let mut as_json = json.is_some();
    if crate::ui::kit::segmented_sized(ui, &mut as_json, &[(false, "Table"), (true, "JSON")], 11.5) {
        *json = as_json.then(|| KvJson {
            text: kv_to_json(rows),
            error: None,
        });
    }
}

/// Use the JSON text if it's a valid object (true when the rows changed);
/// otherwise remember why not and leave the rows alone.
pub fn apply_kv_json(rows: &mut Vec<KeyValue>, json: &mut KvJson) -> bool {
    match kv_from_json(&json.text, rows) {
        Ok(next) => {
            json.error = None;
            let changed = next != *rows;
            *rows = next;
            changed
        }
        Err(e) => {
            json.error = Some(e);
            false
        }
    }
}

/// The rows as an editable JSON object. Every valid edit replaces the rows
/// (so sending and autosave follow at once); an invalid one leaves them and
/// says why. Returns true when the rows changed.
pub fn kv_json_editor(ui: &mut Ui, id_salt: impl std::hash::Hash, rows: &mut Vec<KeyValue>, json: &mut KvJson) -> bool {
    let mut changed = false;
    // Leave room under the editor for the hint or the error.
    let area = ui.available_rect_before_wrap();
    let editor = Rect::from_min_max(area.min, pos2(area.max.x, (area.max.y - 40.0).max(area.min.y + 160.0)));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(editor));
    if crate::ui::kit::code_editor(&mut child, id_salt, &mut json.text, crate::ui::kit::Lang::Json, 160.0) {
        changed = apply_kv_json(rows, json);
    }
    ui.allocate_rect(editor, Sense::hover());
    ui.add_space(8.0);
    match &json.error {
        Some(e) => {
            ui.label(RichText::new(e).font(font::sans(11.5)).color(c::ERR));
        }
        None => {
            muted(
                ui,
                "Paste a JSON object. {{variables}} work in values; an array sends the key once per item.",
            );
        }
    }
    changed
}

/// A 👁 button inside a password field that shows or hides it; struck
/// through while shown.
fn eye_button(ui: &mut Ui, rect: Rect, shown: bool) -> egui::Response {
    let label = if shown { "Hide password" } else { "Show password" };
    let resp = ui.interact(rect, ui.id().with("password_eye"), Sense::click());
    let color = if resp.hovered() || shown { c::TEXT } else { c::MUTED };
    if resp.hovered() {
        ui.painter().rect_filled(rect, 4, c::INPUT);
    }
    crate::ui::kit::icons::paint(ui.painter(), crate::ui::kit::icons::Icon::Eye, rect.center(), color);
    if shown {
        let d = egui::vec2(7.0, 7.0);
        ui.painter().line_segment(
            [rect.center() - d, rect.center() + d],
            crate::ui::theme::stroke(1.4, color),
        );
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    resp.on_hover_text(label)
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auth_variables_without_a_value_are_named() {
        let mut scope = VariableScope::new();
        scope.insert("user", "imam", false);
        scope.insert("empty", "", false);
        let basic = Auth::Basic {
            username: "{{user}}".into(),
            password: "{{ data}}".into(),
        };
        assert_eq!(missing_vars(&basic, &scope), ["data"]);
        let bearer = Auth::Bearer {
            token: "{{empty}}{{empty}}".into(),
            prefix: "Bearer".into(),
        };
        assert_eq!(missing_vars(&bearer, &scope), ["empty"]);
        scope.insert("data", "s3cret", true);
        assert!(missing_vars(&basic, &scope).is_empty());
        assert!(missing_vars(&Auth::None, &scope).is_empty());
    }
}
