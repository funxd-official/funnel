//! The request's Scripts tab (Go code before and after a send) and what the
//! scripts did, next to the response.

use crate::actions::Action;
use crate::state::{GoStatus, TabId};
use crate::ui::kit::{banner, caption, code_editor, insert_in_editor, muted, segmented, small_link, BannerKind, Lang};
use crate::ui::shell::menu;
use crate::ui::theme::{c, font, stroke};
use egui::{vec2, Frame, Margin, RichText, Sense, Ui};
use funnel_domain::response::format_ms;
use funnel_domain::{ScriptReport, ScriptStage, Scripts};

/// `(name, code)`.
const GET_VARIABLE: (&str, &str) = (
    "Get an environment variable",
    "example := pm.Environment.Get(\"example\")\nfmt.Println(example)",
);
const PRE_SNIPPETS: [(&str, &str); 7] = [
    GET_VARIABLE,
    ("Set an environment variable", "pm.Environment.Set(\"name\", \"value\")"),
    ("Save a new UUID", "pm.Environment.Set(\"request_id\", pm.UUID())"),
    ("Add a header", "pm.Request.Headers.Upsert(\"X-Request-Id\", pm.UUID())"),
    (
        "Sign the body (HMAC SHA-256)",
        "body := pm.Variables.ReplaceIn(pm.Request.Body)\npm.Request.Body = body\nmac := hmac.New(sha256.New, []byte(pm.Environment.Get(\"secret\")))\nmac.Write([]byte(body))\npm.Request.Headers.Upsert(\"X-Signature\", hex.EncodeToString(mac.Sum(nil)))",
    ),
    (
        "Timestamp header",
        "pm.Request.Headers.Upsert(\"X-Timestamp\", time.Now().Format(time.RFC3339))",
    ),
    ("Print to the console", "fmt.Println(pm.Request.Method, pm.Request.URL)"),
];

const POST_SNIPPETS: [(&str, &str); 8] = [
    GET_VARIABLE,
    (
        "Get a value from the response",
        "id := pm.Response.Get(\"data.id\")\nfmt.Println(id)",
    ),
    (
        "Status is 200",
        "pm.Test(\"status is 200\", func(t *pm.T) {\n\tt.Equal(200, pm.Response.Code)\n})",
    ),
    (
        "JSON value check",
        "pm.Test(\"has the right name\", func(t *pm.T) {\n\tt.Equal(\"value\", pm.Response.Get(\"data.name\"))\n})",
    ),
    (
        "Body contains text",
        "pm.Test(\"body contains text\", func(t *pm.T) {\n\tt.Contains(pm.Response.Text(), \"text\")\n})",
    ),
    (
        "Faster than 500 ms",
        "pm.Test(\"is fast\", func(t *pm.T) {\n\tt.True(pm.Response.Time < 500*time.Millisecond, \"took \"+pm.Response.Time.String())\n})",
    ),
    (
        "Save a token to the environment",
        "pm.Environment.Set(\"token\", pm.Response.Get(\"data.access_token\"))",
    ),
    ("Print to the console", "fmt.Println(pm.Response.Status, pm.Response.Text())"),
];

pub fn editor(
    ui: &mut Ui,
    tab: TabId,
    scripts: &mut Scripts,
    stage: &mut ScriptStage,
    go: &GoStatus,
    out: &mut Vec<Action>,
) {
    let salt = ("script", tab.0, *stage);
    let before = scripts.get(*stage).to_string();
    let mut changed = false;
    ui.horizontal(|ui| {
        let names = ScriptStage::ALL.map(|s| {
            let dot = if scripts.active(s).is_some() { " •" } else { "" };
            (s, format!("{}{dot}", s.label()))
        });
        let options: Vec<(ScriptStage, &str)> = names.iter().map(|(s, n)| (*s, n.as_str())).collect();
        let shown = *stage;
        segmented(ui, stage, &options);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let resp = small_link(ui, "Snippets ▾", c::ACCENT);
            let popup = ui.make_persistent_id("script_snippets");
            if resp.clicked() {
                ui.memory_mut(|m| m.toggle_popup(popup));
            }
            egui::popup_below_widget(ui, popup, &resp, egui::PopupCloseBehavior::CloseOnClick, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let list = match shown {
                    ScriptStage::PreRequest => PRE_SNIPPETS.as_slice(),
                    ScriptStage::PostResponse => POST_SNIPPETS.as_slice(),
                };
                for &(name, code) in list {
                    if menu::item(ui, name, "", true) {
                        let text = scripts.get_mut(shown);
                        let gap = if text.is_empty() || text.ends_with('\n') {
                            ""
                        } else {
                            "\n"
                        };
                        insert_in_editor(ui.ctx(), salt, text, &format!("{gap}{code}\n"));
                        changed = true;
                    }
                }
            });
        });
    });
    // Switching stage takes effect on the next frame, with its own editor.
    let stage = salt.2;
    ui.add_space(4.0);
    super::http::editor_box(ui, |ui| {
        changed |= code_editor(ui, salt, scripts.get_mut(stage), Lang::Go, 180.0);
    });
    if changed {
        out.push(Action::ScriptTyped { tab, stage, before });
    }
    match go {
        GoStatus::Unknown => out.push(Action::CheckGo),
        GoStatus::Checking | GoStatus::Found(_) => {}
        GoStatus::Missing => {
            let o = banner(
                ui,
                BannerKind::Warning,
                "Go needed",
                "Scripts run with Go, which isn't installed on this computer. Get it from https://go.dev/dl.",
                None,
                Some("Check again"),
                false,
            );
            if o.action {
                out.push(Action::CheckGo);
            }
        }
    }
}

/// The response's Tests tab.
pub fn results(ui: &mut Ui, report: &ScriptReport) {
    egui::ScrollArea::vertical()
        .id_salt("script_results")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for (stage, run) in report.runs() {
                ui.horizontal(|ui| {
                    caption(ui, &format!("{} script", stage.label()));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        muted(ui, format_ms(run.duration_ms));
                    });
                });
                if let Some(error) = &run.error {
                    banner(ui, BannerKind::Error, "Error", error, None, None, false);
                }
                for test in &run.tests {
                    ui.horizontal_top(|ui| {
                        let ok = test.error.is_none();
                        let color = if ok { c::OK } else { c::ERR };
                        let (slot, _) = ui.allocate_exact_size(vec2(14.0, 18.0), Sense::hover());
                        crate::ui::kit::icons::mark(ui.painter(), slot.center(), ok, color);
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.label(RichText::new(&test.name).font(font::sans(font::BODY)).color(c::TEXT));
                            if let Some(e) = &test.error {
                                ui.add(egui::Label::new(RichText::new(e).font(font::mono(11.5)).color(c::ERR)).wrap());
                            }
                        });
                    });
                }
                if !run.console.is_empty() {
                    muted(ui, "Console");
                    Frame::new()
                        .fill(c::CHROME)
                        .stroke(stroke(1.0, c::LINE))
                        .corner_radius(4)
                        .inner_margin(Margin::symmetric(10, 8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            let text = RichText::new(run.console.trim_end())
                                .font(font::mono(12.0))
                                .color(c::SOFT);
                            ui.add(egui::Label::new(text).wrap().selectable(true));
                        });
                }
                if run.error.is_none() && run.tests.is_empty() && run.console.is_empty() {
                    muted(ui, "Finished. It had no tests and printed nothing.");
                }
                ui.add_space(10.0);
            }
            let mut names: Vec<&str> = Vec::new();
            for (name, _) in &report.environment {
                if !names.contains(&name.as_str()) {
                    names.push(name);
                }
            }
            if !names.is_empty() {
                muted(ui, format!("Set in the environment: {}", names.join(", ")));
            }
        });
}
