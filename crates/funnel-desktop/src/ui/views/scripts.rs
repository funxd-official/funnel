//! Scripts tab (REST and gRPC): Before request, Save to env (the Capture
//! rules) and After response. A script shows once added; when the Before
//! request script threw, its line is marked with the reason under it (S1).

use super::Cx;
use crate::actions::Action;
use crate::state::ScriptFailure;
use crate::ui::kit::{caption, muted, small_link};
use crate::ui::theme::{c, font, stroke, tint};
use egui::{Rect, RichText, TextEdit, Ui};
use funnel_domain::env_save::EnvSave;
use funnel_domain::script::Scripts;

/// Shown in the tab: rules that save, plus each script there is.
pub fn count(saves: &[EnvSave], scripts: &Scripts) -> usize {
    super::http::active_saves(saves)
        + usize::from(!scripts.before.trim().is_empty())
        + usize::from(!scripts.after.trim().is_empty())
}

pub fn pane(
    ui: &mut Ui,
    saves: &mut Vec<EnvSave>,
    scripts: &mut Scripts,
    failed: Option<&ScriptFailure>,
    cx: &Cx,
    out: &mut Vec<Action>,
) {
    ui.spacing_mut().item_spacing.y = 8.0;
    section(
        ui,
        "Before request",
        "Runs before Send. It can change this send's url, body and headers; a throw stops it.",
        "before",
        &mut scripts.before,
        failed,
        "// Runs before the request is sent.\nconst ts = Date.now().toString();\nfunnel.env.set('timestamp', ts);\n// funnel.request.headers.upsert({ key: 'X-Signature', value: funnel.crypto.hmacSha256(funnel.env.get('secret'), ts) });\n",
    );
    divider(ui);
    super::save_env::editor(ui, saves, cx.envs, out);
    divider(ui);
    section(
        ui,
        "After response",
        "Runs after the response. Check it with funnel.test(); keep values with funnel.env.set().",
        "after",
        &mut scripts.after,
        None,
        "// Runs after the response arrives.\nfunnel.test('status is 200', () => {\n  funnel.response.to.have.status(200);\n});\n// funnel.env.set('token', funnel.response.json().data.access_token);\n",
    );
}

#[allow(clippy::too_many_arguments)]
fn section(
    ui: &mut Ui,
    title: &str,
    help: &str,
    id: &str,
    code: &mut String,
    failed: Option<&ScriptFailure>,
    template: &str,
) {
    // Title on the left, its one action on the right, then one line of help.
    ui.horizontal(|ui| {
        caption(ui, title);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if code.is_empty() {
                if small_link(ui, "+ Add script", c::ACCENT).clicked() {
                    *code = template.to_string();
                }
            } else if small_link(ui, "Remove script", c::MUTED).clicked() {
                code.clear();
            }
        });
    });
    muted(ui, help);
    if code.is_empty() {
        return;
    }
    let bad_line = failed.and_then(|f| f.line);
    // No wrapping, so a row is a line and the failing one can be marked.
    let mut layouter = |ui: &Ui, text: &str, _wrap: f32| {
        let mut job = crate::ui::kit::highlight(text, crate::ui::kit::Lang::Js, &font::mono(12.5));
        job.wrap.max_width = f32::INFINITY;
        ui.fonts(|f| f.layout_job(job))
    };
    // Long lines scroll sideways inside the editor instead of widening the pane.
    egui::ScrollArea::horizontal()
        .id_salt(("script_scroll", id))
        .auto_shrink([false, true])
        .show(ui, |ui| {
            let output = TextEdit::multiline(code)
                .id(ui.id().with(("script", id)))
                .code_editor()
                .font(font::mono(12.5))
                .desired_rows(6)
                .desired_width(f32::INFINITY)
                .layouter(&mut layouter)
                .show(ui);
            if let Some(n) = bad_line {
                if let Some(row) = output.galley.rows.get(n.saturating_sub(1) as usize) {
                    let r = row.rect.translate(output.galley_pos.to_vec2());
                    let line = Rect::from_min_max(
                        egui::pos2(output.response.rect.min.x + 1.0, r.min.y),
                        egui::pos2(output.response.rect.max.x - 1.0, r.max.y),
                    );
                    ui.painter().rect_filled(line, 0, tint(c::ERR, 34));
                    ui.painter()
                        .vline(line.min.x + 1.0, line.y_range(), stroke(2.0, c::ERR));
                }
            }
        });
    if let (Some(n), Some(f)) = (bad_line, failed) {
        ui.add(
            egui::Label::new(
                RichText::new(format!("Line {n}: {}", f.message))
                    .font(font::mono(12.0))
                    .color(c::ERR),
            )
            .wrap(),
        );
    }
    ui.add_space(2.0);
}

/// The line between the Before, Capture and After sections.
fn divider(ui: &mut Ui) {
    ui.add_space(8.0);
    crate::ui::kit::hline(ui);
    ui.add_space(8.0);
}
