//! Screenshot mode for checking the UI against the mockups (feature
//! `screenshot`, never in release builds):
//!
//! `FUNNEL_SCREENSHOT=out.png FUNNEL_SCRIPT=sample,send cargo run --features screenshot`
//!
//! Script steps run one per second (`FUNNEL_WAIT` = extra ms before the shot): `sample`, `send`, `history`,
//! `env`, `settings`, `tests`, `git`, `palette`, `import`, `server:HOST:PORT`, `apply`, `delete`, `confirm`,
//! `tab:N`, `new`, `hover:X:Y`, `click:X:Y`, `rclick:X:Y` (points, not pixels), `addtest:N`, `failcheck`, `runtest`.

use crate::actions::Action;
use crate::state::{AppState, DeleteTarget, Section, SettingsPage};
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub struct Screenshot {
    path: Option<PathBuf>,
    steps: Vec<String>,
    started: Instant,
    next_step: usize,
    requested: bool,
    /// Pointer events queued by `hover:`/`rclick:` steps, fed in by `inject`.
    pending: Vec<egui::Event>,
}

impl Screenshot {
    pub fn from_env() -> Self {
        Self {
            path: std::env::var_os("FUNNEL_SCREENSHOT").map(PathBuf::from),
            steps: std::env::var("FUNNEL_SCRIPT")
                .unwrap_or_default()
                .split(',')
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect(),
            started: Instant::now(),
            next_step: 0,
            requested: false,
            pending: Vec::new(),
        }
    }

    pub fn script(&mut self, ctx: &egui::Context, state: &mut AppState, out: &mut Vec<Action>) {
        if self.path.is_none() {
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(50));
        let due = (self.started.elapsed().as_millis() / 1000) as usize;
        if self.next_step > due {
            return;
        }
        let Some(step) = self.steps.get(self.next_step) else {
            return;
        };
        self.next_step += 1;
        let tab = state.active_tab().map(|t| t.id);
        match step.as_str() {
            "sample" => out.push(Action::CreateSample),
            "send" => out.extend(tab.map(Action::Send)),
            "history" => out.push(Action::Section(Section::History)),
            "env" => out.push(Action::Section(Section::Env)),
            "settings" => out.push(Action::OpenSettings(SettingsPage::Requests)),
            "tests" => out.push(Action::Section(Section::Tests)),
            "git" => out.push(Action::Section(Section::Git)),
            "palette" => out.push(Action::OpenPalette),
            "import" => out.push(Action::OpenImport(Vec::new())),
            "new" => out.push(Action::NewHttp),
            "delete" => {
                if let Some(t) = state.active_tab() {
                    out.push(Action::AskDelete(DeleteTarget::Request {
                        collection: t.collection,
                        id: t.request_id,
                    }));
                }
            }
            "confirm" => out.push(Action::ConfirmDelete),
            "apply" => out.push(Action::ApplyImport),
            "servertls" => {
                if let Some(crate::state::Dialog::Import(d)) = &mut state.dialog {
                    d.server.tls = true;
                }
            }
            "undo" => out.push(Action::Undo),
            "resend" => out.extend(state.history.entries.first().map(|e| Action::Resend(e.id))),
            "dump" => dump(state),
            s if s.starts_with("importfile:") => out.push(Action::OpenImport(vec![PathBuf::from(&s[11..])])),
            s if s.starts_with("pastefile:") => {
                out.extend(std::fs::read_to_string(&s[10..]).ok().map(Action::ImportPasted));
            }
            s if s.starts_with("envname:") => {
                let id = state.envs.environments.iter().find(|e| e.name == s[8..]).map(|e| e.id);
                out.push(Action::SetActiveEnv(id));
            }
            s if s.starts_with("newin:") => {
                let target = state.collections.first().map(|c| {
                    let folder = c.nodes.iter().find_map(|n| match n {
                        funnel_domain::Node::Folder(f) => Some(f.id),
                        _ => None,
                    });
                    (c.id, folder)
                });
                let kind = match &s[6..] {
                    "ws" => crate::actions::NewKind::WebSocket,
                    "folder" => crate::actions::NewKind::Folder,
                    _ => crate::actions::NewKind::Http,
                };
                if let Some((collection, folder)) = target {
                    out.push(Action::NewIn {
                        collection,
                        folder,
                        kind,
                    });
                }
            }
            s if s.starts_with("key:") => {
                let spec = &s[4..];
                let (mods, name) = match spec.strip_prefix("cmd+") {
                    Some(rest) => (egui::Modifiers::COMMAND, rest),
                    None => (egui::Modifiers::NONE, spec),
                };
                if let Some(key) = egui::Key::from_name(name) {
                    for pressed in [true, false] {
                        self.pending.push(egui::Event::Key {
                            key,
                            physical_key: None,
                            pressed,
                            repeat: false,
                            modifiers: mods,
                        });
                    }
                }
            }
            "runtest" => out.extend(state.tests.selected.map(Action::RunSuite)),
            // A check that can't pass, to see a failure in the report.
            "failcheck" => {
                let id = state.tests.selected;
                if let Some(step) = id
                    .and_then(|id| state.tests.suite_mut(id))
                    .and_then(|s| s.steps.last_mut())
                {
                    step.assertions.push(funnel_domain::testing::Assertion {
                        target: funnel_domain::testing::Target::Body("json.user".into()),
                        op: funnel_domain::testing::Op::Equals,
                        expected: "imam".into(),
                        enabled: true,
                    });
                }
            }
            s if s.starts_with("addtest:") => {
                let target = s[8..].parse::<usize>().ok().and_then(|i| {
                    let c = state.collections.first()?;
                    c.requests().get(i).map(|r| (c.id, r.id))
                });
                if let Some((collection, request)) = target {
                    out.push(Action::AddToSuite {
                        collection,
                        request,
                        suite: state.tests.selected,
                    });
                }
            }
            s if s.starts_with("hover:") || s.starts_with("rclick:") || s.starts_with("click:") => {
                let mut parts = s.split(':').skip(1).filter_map(|v| v.parse::<f32>().ok());
                if let (Some(x), Some(y)) = (parts.next(), parts.next()) {
                    let pos = egui::pos2(x, y);
                    self.pending.push(egui::Event::PointerMoved(pos));
                    let button = if s.starts_with("rclick:") {
                        Some(egui::PointerButton::Secondary)
                    } else if s.starts_with("click:") {
                        Some(egui::PointerButton::Primary)
                    } else {
                        None
                    };
                    if let Some(button) = button {
                        for pressed in [true, false] {
                            self.pending.push(egui::Event::PointerButton {
                                pos,
                                button,
                                pressed,
                                modifiers: Default::default(),
                            });
                        }
                    }
                }
            }
            s if s.starts_with("server:") => {
                if let Some(crate::state::Dialog::Import(d)) = &mut state.dialog {
                    d.server.address = s[7..].to_string();
                }
                out.push(Action::ImportFromServer);
            }
            s if s.starts_with("tab:") => {
                if let Ok(i) = s[4..].parse::<usize>() {
                    let target = state
                        .collections
                        .first()
                        .and_then(|c| c.requests().get(i).map(|r| (c.id, r.id)));
                    if let Some((collection, request)) = target {
                        out.push(Action::OpenRequest {
                            collection,
                            request,
                            preview: false,
                        });
                    }
                }
            }
            _ => {}
        }
    }

    /// Feed queued pointer events into egui's input (from `raw_input_hook`).
    pub fn inject(&mut self, raw: &mut egui::RawInput) {
        raw.events.append(&mut self.pending);
    }

    pub fn capture(&mut self, ctx: &egui::Context) {
        let Some(path) = &self.path else { return };
        let wait: u64 = std::env::var("FUNNEL_WAIT")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(1000);
        let shot_at = Duration::from_millis(1000 * self.steps.len() as u64 + wait);
        if !self.requested && self.started.elapsed() > shot_at {
            self.requested = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
        }
        let image = ctx.input(|i| {
            i.raw.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(image) = image {
            let bytes: Vec<u8> = image.pixels.iter().flat_map(|p| p.to_array()).collect();
            if let Some(img) = image::RgbaImage::from_raw(image.width() as u32, image.height() as u32, bytes) {
                let _ = img.save(path);
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

/// Plain-text summary of the state for scripted checks (`dump` step),
/// written to `$FUNNEL_HOME/state.txt`.
fn dump(state: &AppState) {
    use crate::state::Dialog;
    let dialog = match &state.dialog {
        None => "none".to_string(),
        Some(Dialog::Import(d)) => format!(
            "import sources={} server={}",
            d.sources.len() + d.pasted.iter().count(),
            d.server.sources.len()
        ),
        Some(Dialog::Delete(d)) => format!("delete \"{}\" impact={:?}", d.title, d.impact),
        Some(Dialog::ConfirmProduction { method, env, .. }) => format!("confirm-production {method} {env}"),
        Some(Dialog::Palette(_)) => "palette".into(),
        Some(Dialog::Rename(r)) => format!("rename \"{}\"", r.name),
        Some(Dialog::Shortcuts) => "shortcuts".into(),
    };
    let mut lines = vec![
        format!("section={:?}", state.section),
        format!("dialog={dialog}"),
        format!("status={}", state.status.text),
        format!(
            "tabs={:?}",
            state.tabs.iter().map(|t| t.draft.name.clone()).collect::<Vec<_>>()
        ),
        format!("active={:?}", state.active_tab().map(|t| t.draft.name.clone())),
        format!(
            "selected={:?}",
            state
                .tree
                .selected
                .and_then(|id| state.collections.iter().find_map(|c| c.find_request(id)))
                .map(|r| r.name.clone())
        ),
        format!("env={:?}", state.envs.active_env().map(|e| e.name.clone())),
        format!(
            "toasts={:?}",
            state.toasts.iter().map(|t| t.title.clone()).collect::<Vec<_>>()
        ),
        format!("history={}", state.history.entries.len()),
        format!(
            "suites={:?}",
            state
                .tests
                .suites
                .iter()
                .map(|s| (s.name.clone(), s.steps.len()))
                .collect::<Vec<_>>()
        ),
        format!(
            "runs={:?}",
            state.tests.runs.iter().map(|r| r.headline()).collect::<Vec<_>>()
        ),
    ];
    for c in &state.collections {
        lines.push(format!(
            "collection {} = {:?}",
            c.name,
            c.requests().iter().map(|r| r.name.clone()).collect::<Vec<_>>()
        ));
    }
    if let Some(t) = state.active_tab() {
        lines.push(format!("run_state={:?}", std::mem::discriminant(&t.view.run)));
        if let crate::state::RunState::Done(r) = &t.view.run {
            lines.push(format!(
                "response={} {}",
                r.status.label(),
                r.body.chars().take(120).collect::<String>().replace('\n', " ")
            ));
        }
        if let crate::state::RunState::Failed(e) = &t.view.run {
            lines.push(format!("error={}", e.sentence()));
        }
        lines.push(format!(
            "ws_log={:?}",
            t.view
                .ws
                .log
                .iter()
                .map(|e| e.text.chars().take(60).collect::<String>())
                .collect::<Vec<_>>()
        ));
    }
    if let Some(home) = std::env::var_os("FUNNEL_HOME") {
        let _ = std::fs::write(PathBuf::from(home).join("state.txt"), lines.join("\n"));
    }
}
