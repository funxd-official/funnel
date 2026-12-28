//! REST workspace (screens 04–06).

use super::common::{self, auth_editor, labeled, padded, pane_header, split_resizable, timeout_row, toggle_row, Side};
use super::{response, Cx};
use crate::actions::Action;
use crate::state::{HttpPane, Tab};
use crate::ui::kit::{
    caption, checkbox, code_editor, dashed_rect, highlight_inline, input, input_with_vars, insert_button, kv_table,
    link, muted, pill, segmented, small_link, tab_strip, KvColumns, Lang, TabItem,
};
use crate::ui::theme::{badge_color, c, font, stroke};
use egui::{vec2, Align2, Frame, Id, Margin, RichText, Sense, Stroke, StrokeKind, Ui};
use funnel_application::import::curl;
use funnel_domain::env_save::EnvSave;
use funnel_domain::response::format_bytes;
use funnel_domain::{BodyKind, HttpMethod, HttpRequest, MultipartField, RawType, Request, RequestKind};

/// Rules that will run: on, with a variable and a path.
pub fn active_saves(saves: &[EnvSave]) -> usize {
    saves.iter().filter(|s| s.enabled && !s.is_blank()).count()
}

pub fn show(ui: &mut Ui, tab: &mut Tab, cx: &Cx, out: &mut Vec<Action>) {
    request_bar(ui, tab, out);
    let tab_id = tab.id;
    let moved = split_resizable(
        ui,
        if cx.settings.response_below { 0.45 } else { 0.54 },
        if cx.settings.response_below {
            cx.settings.pane_split_below
        } else {
            cx.settings.pane_split
        },
        cx.settings.response_below,
        |ui, side| match side {
            Side::Left => {
                let Tab {
                    draft, view, example, ..
                } = &mut *tab;
                let read_only = example.is_some();
                let Request {
                    kind,
                    captures,
                    scripts,
                    ..
                } = draft;
                if let RequestKind::Http(req) = kind {
                    left_pane(ui, req, captures, scripts, view, tab_id, read_only, cx, out);
                }
            }
            Side::Right if tab.example.is_some() => response::example(ui, tab, out),
            Side::Right => response::show(ui, tab, cx, out, tab_id),
        },
    );
    if let Some(share) = moved {
        out.push(Action::SetPaneSplit(share));
    }
}

fn request_bar(ui: &mut Ui, tab: &mut Tab, out: &mut Vec<Action>) {
    let sending = tab.is_sending();
    let tab_id = tab.id;
    let RequestKind::Http(req) = &mut tab.draft.kind else {
        return;
    };
    let mut from_curl = false;
    let mut show_command = false;
    let mut on_send = |cancel: bool| {
        out.push(if cancel {
            Action::Cancel(tab_id)
        } else {
            Action::Send(tab_id)
        })
    };
    let example = tab.example.as_deref().map(|e| &e.editor);
    let save = common::request_bar(ui, sending, &mut on_send, example, |ui| {
        labeled(ui, "Method", None, |ui| method_picker(ui, &mut req.method));
        let url_w = ui.available_width() - 20.0;
        labeled(ui, "URL", None, |ui| {
            let left = ui.cursor().min;
            let url = input_with_vars(ui, &mut req.url, url_w, "https://api.example.com/v1/…", 13.0);
            let field = egui::Rect::from_min_max(left, egui::pos2(url.rect.max.x + 10.0, url.rect.max.y));
            show_command = common::command_link(ui, field, "cURL");
            if url.changed() {
                // A pasted cURL command (as Postman does): the whole request,
                // read from the clipboard text with its line breaks.
                let pasted = ui.input(|i| {
                    i.events.iter().find_map(|e| match e {
                        egui::Event::Paste(t) if curl::looks_like_curl(t) => Some(t.clone()),
                        _ => None,
                    })
                });
                match pasted.map(|t| curl::parse(&t)) {
                    Some(Ok(parsed)) => {
                        *req = parsed;
                        from_curl = true;
                    }
                    _ => req.sync_params_from_url(),
                }
            }
        });
    });
    if save {
        out.push(Action::SaveExampleTab(tab_id));
    }
    if show_command {
        out.push(Action::ShowCommand(tab_id));
    }
    if from_curl {
        // The headers' JSON text was of the old request.
        tab.view.kv_json = None;
        out.push(Action::FilledFromCurl);
    }
}

fn method_picker(ui: &mut Ui, method: &mut HttpMethod) {
    let popup = ui.make_persistent_id("method_popup");
    let (rect, resp) = ui.allocate_exact_size(vec2(66.0, 30.0), Sense::click());
    ui.painter().rect(rect, 3, c::INPUT, Stroke::NONE, StrokeKind::Inside);
    ui.painter().text(
        rect.left_center() + vec2(10.0, 0.0),
        Align2::LEFT_CENTER,
        method.badge(),
        font::mono_strong(12.0),
        badge_color(method.badge()),
    );
    ui.painter().text(
        rect.right_center() - vec2(9.0, 0.0),
        Align2::CENTER_CENTER,
        "▾",
        font::sans(10.0),
        c::DIM,
    );
    if resp.clicked() {
        ui.memory_mut(|m| m.toggle_popup(popup));
    }
    egui::popup_below_widget(ui, popup, &resp, egui::PopupCloseBehavior::CloseOnClick, |ui| {
        ui.set_min_width(120.0);
        for m in HttpMethod::ALL {
            let text = RichText::new(m.as_str())
                .font(font::mono_strong(12.0))
                .color(badge_color(m.badge()));
            if ui.selectable_label(*method == m, text).clicked() {
                *method = m;
            }
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn left_pane(
    ui: &mut Ui,
    req: &mut HttpRequest,
    saves: &mut Vec<EnvSave>,
    scripts: &mut funnel_domain::Scripts,
    view: &mut crate::state::RequestView,
    tab_id: crate::state::TabId,
    // An example's request: its tabs can be looked at, nothing changed.
    read_only: bool,
    cx: &Cx,
    out: &mut Vec<Action>,
) {
    let crate::state::RequestView {
        http_pane: pane,
        kv_json,
        show_password,
        script_stage,
        ..
    } = view;
    let params = req.params.iter().filter(|p| p.enabled && !p.key.is_empty()).count();
    let headers = req.headers.iter().filter(|h| h.enabled && !h.key.is_empty()).count() + req.derived_headers().len();
    let auth_set = req.auth.is_set();
    let on_headers = *pane == HttpPane::Headers && !read_only;
    pane_header(
        ui,
        |ui| {
            tab_strip(
                ui,
                pane,
                &[
                    TabItem::new(HttpPane::Params, "Params").count(params),
                    TabItem::new(HttpPane::Headers, "Headers").count(headers),
                    TabItem::new(HttpPane::Body, "Body"),
                    TabItem::new(HttpPane::Auth, "Auth").check(auth_set),
                    TabItem::new(HttpPane::Scripts, "Scripts").count(scripts.count()),
                    TabItem::new(HttpPane::Options, "Options"),
                    TabItem::new(HttpPane::Capture, "Capture").count(active_saves(saves)),
                ],
            );
        },
        |ui| {
            if on_headers {
                common::kv_mode_switch(ui, &req.headers, kv_json);
            }
        },
    );
    egui::ScrollArea::vertical()
        .id_salt("http_left")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_enabled_ui(!read_only, |ui| {
                padded(ui, |ui| match pane {
                    HttpPane::Params => params_pane(ui, req),
                    HttpPane::Headers => match kv_json.as_mut() {
                        Some(json) => {
                            common::kv_json_editor(ui, "http_headers_json", &mut req.headers, json);
                        }
                        None => headers_pane(ui, req),
                    },
                    HttpPane::Body => body_pane(ui, req, cx.settings.format_json_on_paste),
                    HttpPane::Auth => {
                        let scope = cx.envs.scope().preview();
                        auth_editor(ui, &mut req.auth, Some(&mut req.headers), &scope, show_password);
                    }
                    HttpPane::Scripts => super::scripts::editor(ui, tab_id, scripts, script_stage, cx.go, out),
                    HttpPane::Options => {
                        timeout_row(ui, &mut req.options.timeout_secs, cx.settings.timeout_secs);
                        toggle_row(
                            ui,
                            "Follow redirects",
                            "Automatically follow 3xx responses (max 5)",
                            &mut req.options.follow_redirects,
                        );
                        toggle_row(
                            ui,
                            "Verify TLS certificate",
                            "Turn off only for local servers with self-signed certs",
                            &mut req.options.verify_tls,
                        );
                        ui.add_space(6.0);
                        muted(ui, "Defaults come from Settings › Requests.");
                        if small_link(ui, "Open Settings › Requests", c::ACCENT).clicked() {
                            out.push(Action::OpenSettings(crate::state::SettingsPage::Requests));
                        }
                    }
                    HttpPane::Capture => {
                        super::save_env::editor(ui, saves, cx.envs, out);
                    }
                });
            });
        });
}

fn params_pane(ui: &mut Ui, req: &mut HttpRequest) {
    ui.horizontal(|ui| {
        caption(ui, "Query parameters");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            muted(ui, "Synced with the URL — edit either one");
        });
    });
    if kv_table(
        ui,
        Id::new("params"),
        &mut req.params,
        KvColumns { description: true },
        &[],
        "+ Add parameter",
    ) {
        req.sync_url_from_params();
    }
    Frame::new()
        .fill(c::CHROME)
        .corner_radius(4)
        .inner_margin(Margin::symmetric(10, 9))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let job = highlight_inline(&req.url, font::mono(12.0), c::SOFT);
            ui.add(egui::Label::new(job).wrap());
        });
    ui.add_space(8.0);
    caption(ui, "Path variables");
    let vars = req.path_variables();
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::hover());
    dashed_rect(ui, rect, c::LINE_STRONG);
    let text = if vars.is_empty() {
        "None in this URL. Write a segment like /users/:id and replace it with a value or {{variable}}.".to_string()
    } else {
        format!(
            "Found {} — replace each with a value or a {{{{variable}}}} before sending.",
            vars.iter().map(|v| format!(":{v}")).collect::<Vec<_>>().join(", ")
        )
    };
    ui.painter().text(
        rect.left_center() + vec2(12.0, 0.0),
        Align2::LEFT_CENTER,
        text,
        font::sans(11.5),
        c::MUTED,
    );
}

fn headers_pane(ui: &mut Ui, req: &mut HttpRequest) {
    let fixed: Vec<(String, String, String)> = req
        .derived_headers()
        .into_iter()
        .map(|d| (d.name, d.value, format!("auto · from {}", d.source)))
        .collect();
    kv_table(
        ui,
        Id::new("headers"),
        &mut req.headers,
        KvColumns::default(),
        &fixed,
        "+ Add header",
    );
    muted(
        ui,
        "Headers marked auto come from Body and Auth — change them there, or add the same name here to override.",
    );
}

fn body_pane(ui: &mut Ui, req: &mut HttpRequest, format_on_paste: bool) {
    let options: Vec<(BodyKind, &str)> = BodyKind::ALL.iter().map(|k| (*k, k.label())).collect();
    ui.horizontal(|ui| {
        segmented(ui, &mut req.body.kind, &options);
        if req.body.kind == BodyKind::Raw {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                egui::ComboBox::from_id_salt("raw_type")
                    .icon(crate::ui::kit::caret)
                    .selected_text(req.body.raw_type.label())
                    .width(110.0)
                    .show_ui(ui, |ui| {
                        for t in RawType::ALL {
                            ui.selectable_value(&mut req.body.raw_type, t, t.label());
                        }
                    });
                insert_button(ui, "body_raw", &mut req.body.raw);
            });
        }
        if req.body.kind == BodyKind::Json {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 16.0;
                if small_link(ui, "Format", c::SOFT).clicked() {
                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&req.body.json) {
                        req.body.json = serde_json::to_string_pretty(&v).unwrap_or_default();
                    }
                }
                insert_button(ui, "body_json", &mut req.body.json);
            });
        }
    });
    ui.add_space(4.0);
    match req.body.kind {
        BodyKind::None => {
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 220.0), Sense::hover());
            dashed_rect(ui, rect, c::LINE_STRONG);
            ui.painter().text(
                rect.center() - vec2(0.0, 10.0),
                Align2::CENTER_CENTER,
                "This request has no body",
                font::strong(12.5),
                c::TEXT,
            );
            ui.painter().text(
                rect.center() + vec2(0.0, 12.0),
                Align2::CENTER_CENTER,
                "Normal for GET and DELETE. Pick a type above when you need to send data.",
                font::sans(11.5),
                c::MUTED,
            );
            muted(ui, "No Content-Type header is sent.");
        }
        BodyKind::Json => {
            let before = req.body.json.len();
            editor_box(ui, |ui| {
                code_editor(ui, "body_json", &mut req.body.json, Lang::Json, 220.0);
            });
            // A big jump in length means a paste: pretty-print it.
            if format_on_paste && req.body.json.len() > before + 20 {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&req.body.json) {
                    if !req.body.json.contains('\n') {
                        req.body.json = serde_json::to_string_pretty(&v).unwrap_or_default();
                    }
                }
            }
            json_status(ui, &req.body.json);
            content_type_footer(ui, "application/json");
        }
        BodyKind::Form => {
            kv_table(
                ui,
                Id::new("form"),
                &mut req.body.form,
                KvColumns::default(),
                &[],
                "+ Add field",
            );
            let preview = req
                .body
                .form
                .iter()
                .filter(|f| f.enabled && !f.key.is_empty())
                .map(|f| format!("{}={}", f.key, f.value))
                .collect::<Vec<_>>()
                .join("&");
            ui.label(RichText::new("Will send").font(font::sans(11.0)).color(c::DIM));
            Frame::new()
                .fill(c::CHROME)
                .corner_radius(4)
                .inner_margin(Margin::symmetric(10, 9))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(egui::Label::new(highlight_inline(&preview, font::mono(12.0), c::SOFT)).wrap());
                });
            content_type_footer(ui, "application/x-www-form-urlencoded");
        }
        BodyKind::Multipart => {
            multipart_table(ui, &mut req.body.multipart);
            content_type_footer(ui, "multipart/form-data; boundary=…");
        }
        BodyKind::Raw => {
            let lang = if matches!(req.body.raw_type, RawType::Xml | RawType::Html) {
                Lang::Xml
            } else {
                Lang::Plain
            };
            editor_box(ui, |ui| {
                code_editor(ui, "body_raw", &mut req.body.raw, lang, 220.0);
            });
            muted(
                ui,
                "Formats: Text · XML · HTML · JavaScript · YAML. The type only sets the Content-Type and highlighting.",
            );
            content_type_footer(ui, req.body.raw_type.content_type());
        }
    }
}

pub fn editor_box(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(c::MAIN)
        .stroke(stroke(1.0, c::LINE))
        .corner_radius(4)
        .inner_margin(Margin::symmetric(4, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_max_height(260.0);
            add(ui);
        });
}

fn json_status(ui: &mut Ui, json: &str) {
    ui.horizontal(|ui| {
        if json.trim().is_empty() {
            muted(ui, "Empty body");
        } else {
            match serde_json::from_str::<serde_json::Value>(json) {
                Ok(v) => {
                    let (slot, _) = ui.allocate_exact_size(vec2(12.0, 14.0), egui::Sense::hover());
                    crate::ui::kit::icons::mark(ui.painter(), slot.center(), true, c::OK);
                    ui.label(RichText::new("Valid JSON").font(font::sans(11.5)).color(c::OK));
                    let fields = v.as_object().map_or(0, |o| o.len());
                    muted(ui, format!("{fields} fields · {}", format_bytes(json.len())));
                }
                Err(e) => {
                    ui.label(
                        RichText::new(format!("Line {}", e.line()))
                            .font(font::mono_strong(11.5))
                            .color(c::ERR),
                    );
                    muted(
                        ui,
                        e.to_string().split(" at line").next().unwrap_or_default().to_string(),
                    );
                }
            }
        }
    });
}

fn content_type_footer(ui: &mut Ui, value: &str) {
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new("Content-Type").font(font::sans(11.5)).color(c::DIM));
        ui.label(RichText::new(value).font(font::mono(11.5)).color(c::SOFT));
        pill(ui, "auto", c::MUTED, false);
    });
}

fn multipart_table(ui: &mut Ui, fields: &mut Vec<MultipartField>) {
    let mut remove = None;
    for (i, f) in fields.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            checkbox(ui, &mut f.enabled);
            input(ui, &mut f.key, 140.0, true, "key");
            let mut is_file = f.is_file;
            crate::ui::kit::segmented(ui, &mut is_file, &[(false, "Text"), (true, "File")]);
            if is_file != f.is_file {
                f.is_file = is_file;
                f.value.clear();
            }
            let w = ui.available_width() - 90.0;
            if f.is_file {
                // Just the file name: the full path is this computer's business.
                let (name, color) = if f.value.is_empty() {
                    ("No file chosen — paths stay on each computer".to_string(), c::DIM)
                } else {
                    let file = std::path::Path::new(&f.value)
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| f.value.clone());
                    (file, c::SOFT)
                };
                let label = ui.add_sized(
                    vec2(w.max(60.0), 28.0),
                    egui::Label::new(RichText::new(name).font(font::mono(11.5)).color(color)).truncate(),
                );
                if !f.value.is_empty() {
                    label.on_hover_text(&f.value);
                }
                if link(ui, "Choose…", c::ACCENT).clicked() {
                    if let Some(p) = rfd::FileDialog::new().pick_file() {
                        f.value = p.display().to_string();
                    }
                }
            } else {
                input_with_vars(ui, &mut f.value, w.max(60.0), "value", font::BODY);
            }
            if link(ui, "×", c::DIM).clicked() {
                remove = Some(i);
            }
        });
    }
    if let Some(i) = remove {
        fields.remove(i);
    }
    if fields.iter().any(|f| f.is_file) {
        muted(
            ui,
            "Files outside the workspace are remembered on this computer only; teammates pick their own.",
        );
    }
    if small_link(ui, "+ Add field", c::SOFT).clicked() {
        fields.push(MultipartField {
            enabled: true,
            ..Default::default()
        });
    }
    ui.add_space(4.0);
    muted(
        ui,
        "Each File field is uploaded from disk when you send. Max 100 MB per request.",
    );
}
