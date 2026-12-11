//! The report header's split button (screen 20.1): "Export PDF" saves a
//! PDF in one click; ▾ opens the other formats.

use crate::actions::{Action, ReportFormat, ReportRun};
use crate::ui::theme::{c, font, stroke};
use egui::{pos2, vec2, Align2, Rect, Sense, StrokeKind, Ui};

const MENU_W: f32 = 330.0;

/// Laid out right to left: the ▾ part first, then "Export PDF".
pub fn export_button(ui: &mut Ui, run: ReportRun, out: &mut Vec<Action>) {
    let label = ui
        .painter()
        .layout_no_wrap("Export PDF".into(), font::sans(12.5), c::TEXT);
    let h = 30.0;
    let main_w = label.size().x + 24.0;
    let caret_w = 26.0;
    let (rect, _) = ui.allocate_exact_size(vec2(main_w + caret_w, h), Sense::hover());
    let main = Rect::from_min_size(rect.min, vec2(main_w, h));
    let caret = Rect::from_min_size(pos2(main.max.x, rect.min.y), vec2(caret_w, h));
    let main_resp = ui
        .interact(main, ui.id().with(("export_main", run_key(run))), Sense::click())
        .on_hover_text(format!("Save a PDF report ({})", shift_shortcut()));
    let popup = ui.id().with(("export_menu", run_key(run)));
    let caret_resp = ui
        .interact(caret, popup.with("btn"), Sense::click())
        .on_hover_text("Other formats");
    let open = ui.memory(|m| m.is_popup_open(popup));
    for (r, resp, hot) in [(main, &main_resp, false), (caret, &caret_resp, open)] {
        let fill = if resp.hovered() || hot { c::INPUT } else { c::PANEL };
        ui.painter().rect_filled(r, 0, fill);
    }
    ui.painter()
        .rect_stroke(rect, 4, stroke(1.0, c::LINE_STRONG), StrokeKind::Inside);
    ui.painter()
        .vline(main.max.x, rect.y_range().shrink(1.0), stroke(1.0, c::LINE_STRONG));
    ui.painter().galley(main.center() - label.size() / 2.0, label, c::TEXT);
    let cc = caret.center();
    ui.painter().add(egui::Shape::convex_polygon(
        vec![
            pos2(cc.x - 3.5, cc.y - 1.5),
            pos2(cc.x + 3.5, cc.y - 1.5),
            pos2(cc.x, cc.y + 2.5),
        ],
        c::SOFT,
        egui::Stroke::NONE,
    ));
    if main_resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
        out.push(Action::ExportReport(run, ReportFormat::Pdf));
    }
    if caret_resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
        ui.memory_mut(|m| m.toggle_popup(popup));
    }
    let anchor = ui.interact(rect, popup.with("anchor"), Sense::hover());
    egui::popup::popup_above_or_below_widget(
        ui,
        popup,
        &anchor,
        egui::AboveOrBelow::Below,
        egui::PopupCloseBehavior::CloseOnClick,
        |ui| {
            ui.set_width(MENU_W);
            ui.spacing_mut().item_spacing.y = 0.0;
            let items: [(&str, egui::Color32, &str, &str, ReportFormat); 4] = [
                (
                    "PDF",
                    c::ERR,
                    "PDF report",
                    "For people: summary, charts, errors, config",
                    ReportFormat::Pdf,
                ),
                (
                    "HTML",
                    c::ACCENT,
                    "HTML report",
                    "One file for any browser: hover charts, light and dark",
                    ReportFormat::Html,
                ),
                (
                    "JSON",
                    c::INFO,
                    "JSON data",
                    "For CI and scripts, to compare runs",
                    ReportFormat::Json,
                ),
                (
                    "CSV",
                    c::OK,
                    "CSV per request",
                    "Time, latency and status of every request",
                    ReportFormat::Csv,
                ),
            ];
            for (i, (badge, color, title, desc, format)) in items.into_iter().enumerate() {
                let keys = if i == 0 { shift_shortcut() } else { String::new() };
                if item(ui, Some((badge, color)), title, desc, &keys) {
                    out.push(Action::ExportReport(run, format));
                }
            }
            crate::ui::shell::menu::sep(ui);
            if item(
                ui,
                None,
                "Copy summary",
                "One block for Slack, WhatsApp or a ticket",
                "",
            ) {
                out.push(Action::ExportReport(run, ReportFormat::Summary));
            }
            if matches!(run, ReportRun::Load(_))
                && item(
                    ui,
                    None,
                    "Copy terminal output",
                    "Command and numbers, as ghz / oha print them",
                    "",
                )
            {
                out.push(Action::ExportReport(run, ReportFormat::Terminal));
            }
            crate::ui::shell::menu::sep(ui);
            let (r, _) = ui.allocate_exact_size(vec2(MENU_W, 24.0), Sense::hover());
            ui.painter().text(
                r.left_center() + vec2(12.0, 0.0),
                Align2::LEFT_CENTER,
                "Saves to Downloads, or the folder you used last.",
                font::sans(11.0),
                c::DIM,
            );
        },
    );
}

/// A menu row: format badge (or a copy mark), title, description, shortcut.
fn item(ui: &mut Ui, badge: Option<(&str, egui::Color32)>, title: &str, desc: &str, keys: &str) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(MENU_W, 46.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, 3, c::INPUT);
    }
    let x = rect.min.x + 12.0;
    match badge {
        Some((text, color)) => {
            ui.painter().text(
                pos2(x, rect.center().y),
                Align2::LEFT_CENTER,
                text,
                font::mono_strong(10.0),
                color,
            );
        }
        None => {
            // Two overlapping pages: copy.
            let a = Rect::from_min_size(pos2(x + 2.0, rect.center().y - 6.0), vec2(8.0, 9.0));
            let b = a.translate(vec2(3.0, 3.0));
            ui.painter()
                .rect_stroke(a, 1, stroke(1.0, c::MUTED), StrokeKind::Inside);
            ui.painter().rect_filled(b, 1, c::PANEL);
            ui.painter()
                .rect_stroke(b, 1, stroke(1.0, c::MUTED), StrokeKind::Inside);
        }
    }
    let tx = rect.min.x + 52.0;
    ui.painter().text(
        pos2(tx, rect.center().y - 8.0),
        Align2::LEFT_CENTER,
        title,
        font::sans(12.5),
        c::TEXT,
    );
    ui.painter().text(
        pos2(tx, rect.center().y + 9.0),
        Align2::LEFT_CENTER,
        desc,
        font::sans(11.0),
        c::DIM,
    );
    if !keys.is_empty() {
        ui.painter().text(
            pos2(rect.max.x - 12.0, rect.center().y - 8.0),
            Align2::RIGHT_CENTER,
            keys,
            font::sans(11.0),
            c::DIM,
        );
    }
    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
        ui.close_menu();
        return true;
    }
    false
}

/// `⇧⌘E` on a Mac, `Ctrl+Shift+E` elsewhere.
pub fn shift_shortcut() -> String {
    crate::platform::shift_shortcut("E")
}

fn run_key(run: ReportRun) -> String {
    match run {
        ReportRun::Load(id) => format!("l{id}"),
        ReportRun::Test(id) => format!("t{id}"),
    }
}
