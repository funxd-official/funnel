use crate::actions::Action;
use crate::state::{AppState, Section, StatusKind};
use crate::ui::kit::small_link;
use crate::ui::theme::{c, font, shortcut, stroke};
use egui::{Frame, Margin, RichText, Ui};

pub fn show(ctx: &egui::Context, state: &AppState, out: &mut Vec<Action>) {
    egui::TopBottomPanel::bottom("status_bar")
        .exact_height(26.0)
        .frame(Frame::new().fill(c::CHROME).inner_margin(Margin::symmetric(12, 0)))
        .show(ctx, |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                let running = state.running_count();
                if running > 0 {
                    let resp = small_link(ui, &format!("● {running} running"), c::OK);
                    resp.on_hover_text("Requests in flight and open WebSocket connections");
                }
                match state.status.kind {
                    StatusKind::Busy => {
                        ui.add(egui::Spinner::new().size(12.0).color(c::ACCENT));
                        ui.label(
                            RichText::new(&state.status.text)
                                .font(font::sans(11.0))
                                .color(c::ACCENT),
                        );
                    }
                    StatusKind::Error => {
                        ui.label(RichText::new(&state.status.text).font(font::sans(11.0)).color(c::ERR));
                    }
                    StatusKind::Normal => {
                        ui.label(RichText::new(&state.status.text).font(font::sans(11.0)).color(c::DIM));
                    }
                }
                if state.section == Section::Env {
                    ui.label(
                        RichText::new("Secrets are stored in the OS keychain")
                            .font(font::sans(11.0))
                            .color(c::DIM),
                    );
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 14.0;
                    for (keys, label) in [
                        ("?".to_string(), "shortcuts"),
                        (shortcut("E"), "switch env"),
                        (shortcut("K"), "commands"),
                        (shortcut("↵"), "send"),
                    ] {
                        ui.label(
                            RichText::new(format!("{keys} {label}"))
                                .font(font::sans(11.0))
                                .color(c::DIM),
                        );
                    }
                    divider(ui);
                    ui.label(
                        RichText::new(format!("○ {}", short(&state.user_host, 22)))
                            .font(font::mono(11.0))
                            .color(c::SOFT),
                    )
                    .on_hover_text(&state.user_host);
                    divider(ui);
                    if small_link(ui, "⎇ Connect Git…", c::SOFT).clicked() {
                        out.push(Action::Section(Section::Git));
                    }
                });
            });
        });
}

/// Thin vertical separator that takes its own slot, so it never overlaps text.
fn divider(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(1.0, 12.0), egui::Sense::hover());
    ui.painter()
        .vline(rect.center().x, rect.y_range(), stroke(1.0, c::LINE_STRONG));
}

/// `imamhdyx@imams-macbook-pro-4` → `imamhdyx@imams-macbook…`
fn short(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_owned()
    } else {
        let head: String = text.chars().take(max - 1).collect();
        format!("{head}…")
    }
}
