//! First run (screen 01): three ways to start, or paste a command.

use crate::actions::Action;
use crate::state::AppState;
use crate::ui::kit::{secondary_button, small_link};
use crate::ui::theme::{c, font, stroke, tint, CONTROL_H};
use egui::{pos2, vec2, Align2, Color32, Margin, Rect, RichText, Sense, StrokeKind, Ui};

pub fn show(ui: &mut Ui, state: &mut AppState, out: &mut Vec<Action>) {
    let area = ui.available_rect_before_wrap();
    let width = 688.0_f32.min(area.width() - 48.0).max(0.0);
    let top = area.min.y + (area.height() - 400.0).max(0.0) * 0.42;
    let rect = Rect::from_min_size(pos2(area.center().x - width / 2.0, top), vec2(width, 400.0));
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    let ui = &mut ui;
    ui.spacing_mut().item_spacing.y = 0.0;

    ui.vertical_centered(|ui| {
        let title = if state.collections.is_empty() {
            "Where do you want to start?"
        } else {
            "Open a request, or start something new"
        };
        ui.label(RichText::new(title).font(font::strong(20.0)).color(c::TEXT));
        ui.add_space(6.0);
        ui.label(
            RichText::new("Pick one — you can change everything later.")
                .font(font::sans(12.5))
                .color(c::MUTED),
        );
    });
    ui.add_space(26.0);

    let gap = 14.0;
    let card_w = ((width - gap * 2.0) / 3.0).max(0.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        if card(
            ui,
            card_w,
            "gRPC",
            c::RPC,
            "Import .proto files",
            "All services and methods are read instantly. Every method becomes a request.",
            "Choose files →",
            true,
        ) {
            out.push(Action::BrowseImportFiles);
        }
        if card(
            ui,
            card_w,
            "REST",
            c::OK,
            "New HTTP request",
            "GET, POST and more. Headers, body and auth on one screen.",
            "Create request →",
            false,
        ) {
            out.push(Action::NewHttp);
        }
        if card(
            ui,
            card_w,
            "WS",
            c::INFO,
            "Connect a WebSocket",
            "Send and watch messages live, with filters and an inspector.",
            "Connect →",
            false,
        ) {
            out.push(Action::NewWebSocket);
        }
    });
    ui.add_space(30.0);

    // "or paste a command"
    let (r, _) = ui.allocate_exact_size(vec2(width, 14.0), Sense::hover());
    let label = ui
        .painter()
        .layout_no_wrap("or paste a command".into(), font::sans(11.0), c::DIM);
    let lw = label.size().x;
    ui.painter().galley(r.center() - label.size() / 2.0, label, c::DIM);
    let s = stroke(1.0, c::LINE);
    ui.painter()
        .hline(r.min.x..=r.center().x - lw / 2.0 - 10.0, r.center().y, s);
    ui.painter()
        .hline(r.center().x + lw / 2.0 + 10.0..=r.max.x, r.center().y, s);
    ui.add_space(10.0);
    // Button placed first from the right so the input ends exactly where the cards do.
    ui.allocate_ui_with_layout(
        vec2(width, CONTROL_H),
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let import = secondary_button(ui, "Import").clicked();
            let resp = ui.add(
                egui::TextEdit::singleline(&mut state.welcome_paste)
                    .font(font::mono(font::BODY))
                    .desired_width(ui.available_width())
                    .margin(Margin::symmetric(12, 6))
                    .hint_text(RichText::new("curl -X POST https://api.example.com/v2/sessions …").color(c::DIM)),
            );
            let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (import || enter) && !state.welcome_paste.trim().is_empty() {
                out.push(Action::ImportPasted(state.welcome_paste.clone()));
            }
        },
    );
    ui.add_space(26.0);
    const LINKS: [&str; 3] = ["Try a sample collection", "Import a collection", "View shortcuts ?"];
    let gap = 24.0;
    let links_w: f32 = LINKS
        .iter()
        .map(|l| {
            ui.painter()
                .layout_no_wrap((*l).into(), font::sans(font::SMALL + 0.5), c::SOFT)
                .size()
                .x
        })
        .sum::<f32>()
        + gap * (LINKS.len() - 1) as f32;
    ui.horizontal(|ui| {
        ui.add_space(((width - links_w) / 2.0).max(0.0));
        ui.spacing_mut().item_spacing.x = gap;
        if small_link(ui, LINKS[0], c::SOFT).clicked() {
            out.push(Action::CreateSample);
        }
        if small_link(ui, LINKS[1], c::SOFT).clicked() {
            out.push(Action::BrowseImportFiles);
        }
        if small_link(ui, LINKS[2], c::SOFT).clicked() {
            out.push(Action::OpenShortcuts);
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn card(
    ui: &mut Ui,
    w: f32,
    badge: &str,
    color: Color32,
    title: &str,
    body: &str,
    cta: &str,
    highlighted: bool,
) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 168.0), Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let border = if highlighted || resp.hovered() {
        tint(color, 150)
    } else {
        c::LINE
    };
    ui.painter()
        .rect(rect, 6, c::PANEL, stroke(1.0, border), StrokeKind::Inside);
    let inner = rect.shrink(18.0);
    // Compact chip sized to its label, like the protocol pills elsewhere.
    let label = ui
        .painter()
        .layout_no_wrap(badge.to_owned(), font::mono_strong(font::CAPTION), color);
    let chip = Rect::from_min_size(inner.min, vec2(label.size().x + 12.0, 18.0));
    ui.painter().rect_filled(chip, 3, tint(color, 34));
    ui.painter()
        .galley((chip.center() - label.size() / 2.0).round(), label, color);
    ui.painter().text(
        pos2(inner.min.x, inner.min.y + 34.0),
        Align2::LEFT_CENTER,
        title,
        font::strong(13.5),
        c::TEXT,
    );
    let body_galley = ui
        .painter()
        .layout(body.to_string(), font::sans(12.5), c::MUTED, inner.width());
    ui.painter()
        .galley(pos2(inner.min.x, inner.min.y + 48.0), body_galley, c::MUTED);
    ui.painter().text(
        pos2(inner.min.x, inner.max.y - 6.0),
        Align2::LEFT_CENTER,
        cta,
        font::sans(12.5),
        if resp.hovered() { color } else { tint(color, 230) },
    );
    resp.clicked()
}
