use crate::actions::Action;
use crate::state::{AppState, Section};
use crate::ui::kit::icons::{self, Icon};
use crate::ui::theme::{c, font};
use egui::{pos2, vec2, Align2, Frame, Rect, Sense, Ui};

const ITEMS: [(Section, Icon, &str); 6] = [
    (Section::Collections, Icon::Collections, "Collections"),
    (Section::Tests, Icon::Tests, "Tests"),
    (Section::History, Icon::History, "History"),
    (Section::Env, Icon::Env, "Env"),
    (Section::Git, Icon::Git, "Git"),
    (Section::Tools, Icon::Tools, "Tools"),
];

pub fn show(ctx: &egui::Context, state: &AppState, out: &mut Vec<Action>) {
    egui::SidePanel::left("rail")
        .exact_width(64.0)
        .resizable(false)
        .frame(Frame::new().fill(c::CHROME))
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.add_space(8.0);
            for (section, icon, label) in ITEMS {
                if item(ui, icon, label, state.section == section) {
                    out.push(Action::Section(section));
                }
            }
            let bottom = ui.max_rect().bottom();
            let avail = bottom - ui.cursor().min.y - 60.0 - 44.0 - 8.0;
            ui.add_space(avail.max(0.0));
            let settings = item(ui, Icon::Settings, "Settings", state.section == Section::Settings);
            // 37.5: an update is ready to install.
            if state.update.ready().is_some() {
                let r = ui.min_rect();
                let tile_top = ui.cursor().min.y - 60.0 + 8.0;
                let dot = pos2(r.center().x + 13.0, tile_top + 2.0);
                ui.painter().circle_filled(dot, 4.0, c::ACCENT);
                ui.painter()
                    .circle_stroke(dot, 4.0, crate::ui::theme::stroke(1.5, c::CHROME));
            }
            if settings {
                out.push(Action::Section(Section::Settings));
            }
            avatar(ui);
        });
}

fn item(ui: &mut Ui, icon: Icon, label: &str, active: bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(64.0, 60.0), Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let tile = Rect::from_center_size(pos2(rect.center().x, rect.min.y + 22.0), vec2(32.0, 28.0));
    let icon_color = if active {
        c::ACCENT
    } else if resp.hovered() {
        c::TEXT
    } else {
        c::MUTED
    };
    if active {
        ui.painter().rect_filled(tile, 6, c::INPUT);
        ui.painter().rect_filled(
            Rect::from_min_size(rect.min + vec2(0.0, 6.0), vec2(2.0, rect.height() - 12.0)),
            0,
            c::ACCENT,
        );
    }
    icons::paint(ui.painter(), icon, tile.center(), icon_color);
    let label_font = if active { font::strong(10.0) } else { font::sans(10.0) };
    ui.painter().text(
        pos2(rect.center().x, rect.min.y + 46.0),
        Align2::CENTER_CENTER,
        label,
        label_font,
        if active { c::TEXT } else { c::MUTED },
    );
    resp.clicked()
}

fn avatar(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(64.0, 44.0), Sense::hover());
    let initials = initials();
    ui.painter().circle_filled(rect.center(), 14.0, c::INPUT);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        initials,
        font::strong(10.5),
        c::SOFT,
    );
}

fn initials() -> String {
    let name = whoami::realname();
    let letters: String = name
        .split_whitespace()
        .filter_map(|w| w.chars().next())
        .take(2)
        .collect::<String>()
        .to_uppercase();
    if letters.is_empty() {
        "?".into()
    } else {
        letters
    }
}
