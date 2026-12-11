//! gRPC workspace (screen 03): schema check before send.

use super::common::{self, auth_editor, labeled, padded, pane_header, split_resizable, timeout_row, Side};
use super::{response, Cx};
use crate::actions::Action;
use crate::state::{GrpcPane, Tab};
use crate::ui::kit::{
    banner, highlight_inline, kv_table, line_start, numbered_editor, small_link, tab_strip, BannerKind, KvColumns,
    Lang, Place, TabItem,
};
use crate::ui::theme::{c, font, stroke};
use egui::{pos2, vec2, Align2, Id, Sense, StrokeKind, Ui};
use funnel_domain::RequestKind;

pub fn show(ui: &mut Ui, tab: &mut Tab, cx: &Cx, out: &mut Vec<Action>) {
    request_bar(ui, tab, out);
    let tab_id = tab.id;
    let moved = split_resizable(
        ui,
        if cx.settings.response_below { 0.45 } else { 0.5 },
        if cx.settings.response_below {
            cx.settings.pane_split_below
        } else {
            cx.settings.pane_split
        },
        cx.settings.response_below,
        |ui, side| match side {
            Side::Left => left_pane(ui, tab, cx, out),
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
    let methods = tab.view.methods.clone();
    let RequestKind::Grpc(req) = &mut tab.draft.kind else {
        return;
    };
    let mut on_send = |cancel: bool| {
        out.push(if cancel {
            Action::Cancel(tab_id)
        } else {
            Action::Send(tab_id)
        })
    };
    let mut picked = None;
    let mut reload = false;
    let example = tab.example.is_some();
    common::request_bar(ui, sending, &mut on_send, example, |ui| {
        let total = (ui.available_width() - 76.0 - 20.0).max(0.0);
        labeled(ui, "Server & method", None, |ui| {
            // One field, as in the mock: `{{host}} / orders.v1.OrderService / CreateOrder`.
            let (field, _) = ui.allocate_exact_size(vec2(total, 30.0), Sense::hover());
            let bg = ui.painter().add(egui::Shape::Noop);
            // The address takes what it needs (within limits); service / method get the rest.
            let text_w = ui
                .painter()
                .layout_no_wrap(
                    if req.address.is_empty() {
                        "localhost:50051".into()
                    } else {
                        req.address.clone()
                    },
                    font::mono(13.0),
                    c::TEXT,
                )
                .size()
                .x;
            let addr_w = (text_w + 26.0).max(90.0).min(total * 0.4); // not clamp: a narrow window puts the max under 90
            let addr = egui::Rect::from_min_size(field.min, vec2(addr_w, field.height()));
            let mut layouter = |ui: &Ui, s: &str, _w: f32| {
                let job = highlight_inline(s, font::mono(13.0), c::TEXT);
                ui.fonts(|f| f.layout_job(job))
            };
            let resp = ui.put(
                addr,
                egui::TextEdit::singleline(&mut req.address)
                    .frame(false)
                    .font(font::mono(13.0))
                    .margin(egui::Margin::symmetric(10, 6))
                    .desired_width(addr_w - 20.0)
                    .hint_text(egui::RichText::new("localhost:50051").color(c::DIM))
                    .layouter(&mut layouter),
            );
            ui.painter().text(
                pos2(addr.max.x + 4.0, field.center().y),
                Align2::CENTER_CENTER,
                "/",
                font::mono(13.0),
                c::DIM,
            );
            let rest = egui::Rect::from_min_max(pos2(addr.max.x + 14.0, field.min.y), field.max);
            picked = method_picker(ui, rest, req, &methods, &mut reload);
            let border = if resp.has_focus() {
                stroke(1.0, c::ACCENT)
            } else {
                egui::Stroke::NONE
            };
            ui.painter().set(
                bg,
                egui::epaint::RectShape::new(field, 3, c::INPUT, border, StrokeKind::Inside),
            );
        });
        labeled(ui, "Connection", None, |ui| {
            let label = if req.tls { "TLS on" } else { "TLS off" };
            let color = if req.tls { c::OK } else { c::MUTED };
            let (rect, resp) = ui.allocate_exact_size(vec2(68.0, 30.0), Sense::click());
            ui.painter().rect(
                rect,
                3,
                egui::Color32::TRANSPARENT,
                stroke(1.0, c::LINE_STRONG),
                StrokeKind::Inside,
            );
            ui.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                label,
                font::sans(font::BODY),
                color,
            );
            if resp.on_hover_text("Toggle TLS for this server").clicked() {
                req.tls = !req.tls;
            }
        });
    });
    if reload {
        out.push(Action::ReloadSchema(crate::controller::ReloadFrom::Tab(tab_id)));
    }
    if let Some((service, method)) = picked {
        out.push(Action::SelectGrpcMethod {
            tab: tab_id,
            service,
            method,
        });
    }
}

/// `orders.v1.OrderService / CreateOrder` with a picker of every method.
/// Returns the `(service, method)` the user picked; the footer's ↻ sets `reload`.
fn method_picker(
    ui: &mut Ui,
    rect: egui::Rect,
    req: &funnel_domain::GrpcRequest,
    methods: &[(String, String)],
    reload: &mut bool,
) -> Option<(String, String)> {
    let (service, method) = (req.service.as_str(), req.method.as_str());
    let mut picked = None;
    let popup = ui.make_persistent_id("grpc_method");
    let resp = ui.interact(rect, popup.with("field"), Sense::click());
    #[cfg(feature = "screenshot")]
    crate::debug::mark(ui.ctx(), "grpc-method", rect);
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect.shrink(2.0), 2, c::LINE.gamma_multiply(0.6));
    }
    // The method must stay readable: when space runs out the package is
    // dropped (it's in the tooltip and the picker), then the service.
    let f = font::mono(13.0);
    let short = service.rsplit('.').next().unwrap_or(service);
    let fits = |svc: &str| {
        let mut job = egui::text::LayoutJob::default();
        job.append(svc, 0.0, egui::TextFormat::simple(f.clone(), c::TEXT));
        job.append("  /  ", 0.0, egui::TextFormat::simple(f.clone(), c::DIM));
        job.append(method, 0.0, egui::TextFormat::simple(f.clone(), c::TEXT));
        ui.fonts(|fo| fo.layout_job(job))
    };
    let room = rect.width() - 36.0;
    let mut galley = fits(service);
    if galley.size().x > room {
        galley = fits(short);
    }
    if galley.size().x > room {
        galley = fits("…");
    }
    ui.painter().with_clip_rect(rect.shrink(2.0)).galley(
        rect.left_center() + vec2(4.0, -galley.size().y / 2.0),
        galley,
        c::TEXT,
    );
    ui.painter().text(
        rect.right_center() - vec2(10.0, 0.0),
        Align2::CENTER_CENTER,
        "▾",
        font::sans(10.0),
        c::DIM,
    );
    let resp = resp
        .on_hover_text(format!("{service} / {method} — click to pick another method"))
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let search_id = popup.with("search");
    if resp.clicked() {
        ui.memory_mut(|m| m.toggle_popup(popup));
        ui.data_mut(|d| d.remove::<String>(search_id));
    }
    // Clicking in the search box must not close it; a pick closes it below.
    egui::popup_below_widget(ui, popup, &resp, egui::PopupCloseBehavior::CloseOnClickOutside, |ui| {
        ui.set_min_width(rect.width());
        if methods.is_empty() {
            ui.label("No methods found. Import the .proto file again, or load them from the server.");
        }
        // Type-ahead, no search box: typing while it's open narrows the list
        // and marks the first match; Enter picks it, Backspace takes a letter back.
        let mut search: String = ui.data(|d| d.get_temp(search_id)).unwrap_or_default();
        let enter = ui.input(|i| {
            for e in &i.events {
                match e {
                    egui::Event::Text(t) => search.push_str(t),
                    egui::Event::Key {
                        key: egui::Key::Backspace,
                        pressed: true,
                        ..
                    } => {
                        search.pop();
                    }
                    _ => {}
                }
            }
            i.key_pressed(egui::Key::Enter)
        });
        ui.data_mut(|d| d.insert_temp(search_id, search.clone()));
        let query = search.trim().to_lowercase();
        let found: Vec<&(String, String)> = methods
            .iter()
            .filter(|(svc, m)| query.is_empty() || format!("{svc} {m}").to_lowercase().contains(&query))
            .collect();
        let top = (!query.is_empty()).then(|| found.first().copied()).flatten().cloned();
        if enter {
            picked = top.clone();
        }
        let mut row = |ui: &mut Ui, svc: &String, m: &String, label: String| {
            let selected = match &top {
                Some((ts, tm)) => ts == svc && tm == m,
                None => svc == service && m == method,
            };
            if ui
                .selectable_label(selected, egui::RichText::new(label).font(font::mono(12.5)))
                .clicked()
            {
                picked = Some((svc.clone(), m.clone()));
            }
        };
        egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
            if !query.is_empty() {
                ui.label(
                    egui::RichText::new(format!("Typed: {}", search.trim()))
                        .font(font::mono(11.0))
                        .color(c::DIM),
                );
            }
            if found.is_empty() && !methods.is_empty() {
                ui.label(egui::RichText::new("No method matches.").color(c::DIM));
            }
            let mut last = "";
            for (svc, m) in found {
                if svc != last {
                    ui.label(egui::RichText::new(svc).font(font::mono(11.0)).color(c::DIM));
                    last = svc;
                }
                row(ui, svc, m, format!("   {m}"));
            }
        });
        if picked.is_some() {
            ui.memory_mut(|m| m.close_popup());
        }
        // Where the methods come from, and reading them again (as in Postman).
        let name = |p: &std::path::PathBuf| {
            p.file_name()
                .map_or(String::new(), |n| n.to_string_lossy().into_owned())
        };
        let (using, tip) = match req.proto_files.as_slice() {
            [] => return,
            [one] if req.server_schema().is_some() => {
                (name(one), format!("Load the services from {} again", req.address))
            }
            [one] => (name(one), "Read the .proto file again".to_string()),
            many => (
                format!("{} .proto files", many.len()),
                "Read the .proto files again".to_string(),
            ),
        };
        ui.separator();
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(format!("Using {using}")).color(c::DIM));
            if ui
                .add(egui::Button::new(egui::RichText::new("↻").color(c::MUTED)).frame(false))
                .on_hover_text(tip)
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                *reload = true;
            }
        });
    });
    picked
}

fn left_pane(ui: &mut Ui, tab: &mut Tab, cx: &Cx, out: &mut Vec<Action>) {
    let tab_id = tab.id;
    let Tab {
        draft, view, example, ..
    } = tab;
    // An example's request: its tabs can be looked at, nothing changed.
    let read_only = example.is_some();
    let funnel_domain::Request {
        kind,
        captures,
        scripts,
        ..
    } = draft;
    let failed = view.script_failed.as_ref();
    let RequestKind::Grpc(req) = kind else {
        return;
    };
    let metadata = req.metadata.iter().filter(|m| m.enabled && !m.key.is_empty()).count();
    let on_message = view.grpc_pane == GrpcPane::Message && !read_only;
    let on_metadata = view.grpc_pane == GrpcPane::Metadata && !read_only;
    let mut format_clicked = false;
    let mut fill_example = false;
    pane_header(
        ui,
        |ui| {
            tab_strip(
                ui,
                &mut view.grpc_pane,
                &[
                    TabItem::new(GrpcPane::Message, "Message"),
                    TabItem::new(GrpcPane::Metadata, "Metadata").count(metadata),
                    TabItem::new(GrpcPane::Auth, "Auth").check(req.auth.is_set()),
                    TabItem::new(GrpcPane::Options, "Options"),
                    TabItem::new(GrpcPane::Capture, "Scripts")
                        .count(if failed.is_some() {
                            0
                        } else {
                            super::scripts::count(captures, scripts)
                        })
                        .alert(failed.is_some()),
                ],
            );
        },
        |ui| {
            if on_message {
                format_clicked = small_link(ui, "Format", c::SOFT).clicked();
                fill_example = small_link(ui, "Fill example", c::SOFT).clicked();
            }
            if on_metadata {
                super::common::kv_mode_switch(ui, &req.metadata, &mut view.kv_json);
            }
        },
    );
    if fill_example {
        out.push(Action::FillExample(tab_id));
    }
    if format_clicked {
        if let Some(pretty) = funnel_domain::json::pretty(&req.message) {
            req.message = pretty;
        }
    }

    ui.add_enabled_ui(!read_only, |ui| match view.grpc_pane {
        GrpcPane::Message => {
            let rect = ui.available_rect_before_wrap();
            let banner_h = if view.schema.is_some() && !view.schema_closed {
                64.0
            } else {
                0.0
            };
            let editor = egui::Rect::from_min_max(rect.min + vec2(0.0, 6.0), rect.max - vec2(0.0, banner_h));
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(editor));
            let issue = view.schema.clone().filter(|_| !view.schema_closed);
            // Scrolled to once per problem; marked for as long as it lasts.
            let shown_id = Id::new(("schema_shown", tab_id.0));
            let problem = issue.as_ref().map(|i| (i.line, i.message.clone()));
            let new = problem.is_some()
                && ui.data(|d| d.get_temp::<Option<(usize, String)>>(shown_id)) != Some(problem.clone());
            let place = Place {
                go_to: None,
                wrong: issue.as_ref().map(|i| line_start(&req.message, i.line)),
                reveal: new,
            };
            let out = numbered_editor(
                &mut child,
                ("grpc_msg", tab_id.0),
                &mut req.message,
                Lang::Json,
                editor.height() - 10.0,
                place,
            );
            if new && !out.response.has_focus() {
                ui.data_mut(|d| d.insert_temp(shown_id, problem));
            }
            if let Some(issue) = issue {
                let b = egui::Rect::from_min_max(
                    egui::pos2(rect.min.x + 14.0, rect.max.y - banner_h + 6.0),
                    rect.max - vec2(14.0, 12.0),
                );
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(b));
                let action = issue.fix.as_ref().map(|_| "Auto-fix");
                let outcome = banner(
                    &mut child,
                    BannerKind::Error,
                    &format!("Line {}", issue.line),
                    &issue.message,
                    None,
                    action,
                    true,
                );
                if outcome.action {
                    if let Some(fix) = issue.fix {
                        req.message = fix;
                    }
                }
                if outcome.closed {
                    view.schema_closed = true;
                }
            }
        }
        GrpcPane::Metadata if view.kv_json.is_some() => {
            padded(ui, |ui| {
                if let Some(json) = view.kv_json.as_mut() {
                    super::common::kv_json_editor(ui, ("grpc_meta_json", tab_id.0), &mut req.metadata, json);
                }
            });
        }
        GrpcPane::Metadata => {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                padded(ui, |ui| {
                    kv_table(
                        ui,
                        Id::new("metadata"),
                        &mut req.metadata,
                        KvColumns::default(),
                        &[],
                        "+ Add metadata",
                    );
                    crate::ui::kit::muted(ui, "Keys are sent in lowercase, as gRPC requires.");
                });
            });
        }
        GrpcPane::Auth => {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                padded(ui, |ui| {
                    auth_editor(ui, &mut req.auth, None, &cx.envs.scope());
                });
            });
        }
        GrpcPane::Options => {
            padded(ui, |ui| {
                timeout_row(ui, &mut req.timeout_secs, cx.settings.timeout_secs);
                transport_row(ui, req, cx);
                ui.add_space(6.0);
                crate::ui::kit::muted(ui, "Proto files:");
                for f in &req.proto_files {
                    crate::ui::kit::mono(ui, f.display().to_string(), c::SOFT);
                }
                ui.add_space(6.0);
                crate::ui::kit::muted(ui, "Funnel reloads a .proto automatically when the file changes.");
            });
        }
        GrpcPane::Capture => {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                padded(ui, |ui| super::scripts::pane(ui, captures, scripts, failed, cx, out));
            });
        }
    });
}

/// Options › Transport: the default from Settings, or this request's own.
fn transport_row(ui: &mut Ui, req: &mut funnel_domain::GrpcRequest, cx: &Cx) {
    use funnel_domain::request::GrpcTransportKind::{Grpc, GrpcWeb};
    let default = format!("Use default · {}", cx.settings.grpc_transport.label());
    crate::ui::kit::setting_row(
        ui,
        "Transport",
        "gRPC-Web is for servers behind a proxy that doesn't pass normal gRPC through",
        |ui| {
            let options = [
                (None, default.as_str()),
                (Some(Grpc), "gRPC"),
                (Some(GrpcWeb), "gRPC-Web"),
            ];
            crate::ui::kit::segmented(ui, &mut req.transport, &options);
        },
    );
    let host = cx.envs.scope().interpolate(req.address.trim()).0;
    if req.transport.is_none() && cx.settings.grpc_web_hosts.contains(&host) {
        crate::ui::kit::muted(
            ui,
            format!("Currently using gRPC-Web for {host}: it didn't accept normal gRPC, so Funnel switched and remembers it. Forget it in Settings › Requests."),
        );
    }
}
