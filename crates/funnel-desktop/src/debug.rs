//! Scripted mode (feature `screenshot`, never in release builds): drives
//! the app for `scripts/e2e.py` (`make e2e`) and takes screenshots for
//! checking the UI against the mockups. The step list is in the README.
//!
//! `FUNNEL_SCREENSHOT=out.png FUNNEL_SCRIPT=sample,send cargo run --features screenshot`
//!
//! `drag:` and `click:` inject real pointer events (a drag spans several frames).
//! Steps run one per second; `FUNNEL_WAIT` adds milliseconds before the shot.
//! Coordinates in `click:`/`hover:` steps are points, not pixels.

use crate::actions::Action;
use crate::state::{AppState, DeleteTarget, Section, SettingsPage, ToolAction};
use funnel_application::services::git::SwitchMode;
use funnel_domain::accounts::Provider;
use funnel_domain::merge::Choice;
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub struct Screenshot {
    path: Option<PathBuf>,
    steps: Vec<String>,
    /// Set on the first frame, not at process start: a slow first launch
    /// (e.g. macOS scanning a freshly built binary) must not eat steps.
    started: Option<Instant>,
    /// When the last step ran; the screenshot waits for it plus `FUNNEL_WAIT`.
    last_step: Option<Instant>,
    next_step: usize,
    requested: bool,
    /// Pointer events queued by `hover:`/`rclick:` steps, fed in by `inject`.
    pending: Vec<egui::Event>,
    /// Multi-frame gestures (drag): one batch of events per frame.
    frames: std::collections::VecDeque<Vec<egui::Event>>,
    /// Files dropped on the window (`drop:`).
    drops: Vec<PathBuf>,
    /// Every row of text the frame before this one drew (`texts`,
    /// `clicktext:`, `hovertext:`); only read when the script has such a step.
    texts: Vec<(String, egui::Rect)>,
    reads_texts: bool,
}

fn mark_id(name: &str) -> egui::Id {
    egui::Id::new(("e2e-mark", name))
}

/// Where a control was drawn, for the `clickon:` script step.
pub fn mark(ctx: &egui::Context, name: &str, rect: egui::Rect) {
    ctx.data_mut(|d| d.insert_temp(mark_id(name), rect));
}

impl Screenshot {
    pub fn from_env() -> Self {
        let steps: Vec<String> = std::env::var("FUNNEL_SCRIPT")
            .unwrap_or_default()
            .split(',')
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();
        let reads_texts = steps
            .iter()
            .any(|s| s == "texts" || ["texts:", "clicktext:", "hovertext:"].iter().any(|p| s.starts_with(p)));
        Self {
            path: std::env::var_os("FUNNEL_SCREENSHOT").map(PathBuf::from),
            steps,
            texts: Vec::new(),
            reads_texts,
            started: None,
            last_step: None,
            next_step: 0,
            requested: false,
            pending: Vec::new(),
            frames: Default::default(),
            drops: Vec::new(),
        }
    }

    pub fn script(&mut self, ctx: &egui::Context, state: &mut AppState, out: &mut Vec<Action>) {
        if self.path.is_none() {
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(50));
        let started = *self.started.get_or_insert_with(Instant::now);
        let due = (started.elapsed().as_millis() / 1000) as usize;
        if self.next_step > due {
            return;
        }
        let Some(step) = self.steps.get(self.next_step) else {
            return;
        };
        // `waitserver` holds the script while a reflection request is still loading
        // (public servers can be slow), up to 20 s.
        if step == "waitserver" {
            let loading = matches!(&state.dialog, Some(crate::state::Dialog::Import(d)) if d.server.loading);
            if loading && started.elapsed() < Duration::from_secs(20 + self.next_step as u64) {
                return;
            }
        }
        // `loadwait` holds it while a load test runs, up to 60 s.
        if step == "loadwait"
            && state.tests.load.running.is_some()
            && started.elapsed() < Duration::from_secs(60 + self.next_step as u64)
        {
            return;
        }
        // `testwait` holds it while a functional test runs, up to 60 s.
        if step == "testwait"
            && state.tests.running.is_some()
            && started.elapsed() < Duration::from_secs(60 + self.next_step as u64)
        {
            return;
        }
        // `branchwait` holds it while Open from Git lists branches, up to 20 s.
        if step == "branchwait"
            && matches!(&state.dialog, Some(crate::state::Dialog::GitConnect(d))
                if matches!(d.clone_branches, crate::state::BranchList::Loading { .. }) || d.clone_url_edited.is_some_and(|t| t.elapsed() < Duration::from_millis(700)))
            && started.elapsed() < Duration::from_secs(20 + self.next_step as u64)
        {
            return;
        }
        // `updatewait` holds it while an update check or download runs, up to 30 s.
        if step == "updatewait"
            && (state.update.checking() || state.update.downloading())
            && started.elapsed() < Duration::from_secs(30 + self.next_step as u64)
        {
            return;
        }
        // `gitwait` holds it while Git works (commit, push, pull…) or re-reads the repo.
        if step == "gitwait" {
            let working = state
                .git
                .busy
                .as_ref()
                .is_some_and(|op| !matches!(op, crate::state::GitOp::Fetch { quiet: true }))
                || state.git.after_check.is_some()
                || state.git.refreshing.is_some();
            if working && started.elapsed() < Duration::from_secs(30 + self.next_step as u64) {
                return;
            }
        }
        // `toolwait` holds it while a tool compares, decodes or reads, up to 30 s.
        if step == "toolwait"
            && state.tools.is_busy()
            && started.elapsed() < Duration::from_secs(30 + self.next_step as u64)
        {
            return;
        }
        // `gitidle` also waits for the quiet check the Git page starts by
        // itself, for steps that would be refused while it runs.
        if step == "gitidle"
            && state.git.busy.is_some()
            && started.elapsed() < Duration::from_secs(70 + self.next_step as u64)
        {
            return;
        }
        self.next_step += 1;
        self.last_step = Some(Instant::now());
        let tab = state.active_tab().map(|t| t.id);
        match step.as_str() {
            "sample" => out.push(Action::CreateSample),
            "send" => out.extend(tab.map(Action::Send)),
            "wsclose" => out.extend(tab.map(Action::WsDisconnect)),
            "history" => out.push(Action::Section(Section::History)),
            "env" => out.push(Action::Section(Section::Env)),
            "settings" => out.push(Action::OpenSettings(SettingsPage::Requests)),
            "general" => out.push(Action::OpenSettings(SettingsPage::General)),
            "about" => out.push(Action::OpenSettings(SettingsPage::About)),
            "donate" => out.push(Action::OpenDonate),
            // icons:DIR — the app icon as PNGs, for `make icons`.
            s if s.starts_with("icons:") => write_icons(std::path::Path::new(&s[6..])),
            "tests" => out.push(Action::Section(Section::Tests)),
            "git" => out.push(Action::Section(Section::Git)),
            "tools" => out.push(Action::Section(Section::Tools)),
            // tool:SLOT — the tool that holds it, as from the sidebar.
            s if s.starts_with("tool:") => {
                out.extend(tool_slot(&s[5..]).map(|slot| Action::Tool(ToolAction::Show(tool_of(slot)))))
            }
            // toolfile:SLOT:PATH — Open file… without the dialog.
            s if s.starts_with("toolfile:") => {
                if let Some((slot, path)) = s[9..].split_once(':') {
                    out.extend(
                        tool_slot(slot).map(|slot| Action::Tool(ToolAction::OpenFile(slot, PathBuf::from(path)))),
                    );
                }
            }
            // toolpaste:SLOT:PATH — the Paste link, with the file's text as the clipboard.
            s if s.starts_with("toolpaste:") => {
                if let Some((slot, path)) = s[10..].split_once(':') {
                    state.tools.pasting = tool_slot(slot).map(|slot| (slot, Instant::now()));
                    let text = std::fs::read_to_string(path).unwrap_or_default();
                    self.pending.push(egui::Event::Paste(text));
                }
            }
            // toolclear:SLOT — the Clear link.
            s if s.starts_with("toolclear:") => {
                out.extend(tool_slot(&s[10..]).map(|slot| Action::Tool(ToolAction::Clear(slot))))
            }
            // toolfocus:SLOT — put the cursor in that editor.
            s if s.starts_with("toolfocus:") => state.tools.focus = tool_slot(&s[10..]).map(|slot| (slot, 0)),
            // tooltype:EXT|auto — pick a type in Base64 to file.
            s if s.starts_with("tooltype:") => {
                let kind = funnel_domain::tools::FileType::ALL
                    .into_iter()
                    .find(|k| k.extension() == &s[9..]);
                out.push(Action::Tool(ToolAction::SetKind(kind)));
            }
            // toolname:NAME — type the file name.
            s if s.starts_with("toolname:") => state.tools.decode.name = s[9..].to_string(),
            // toolbanner:SLOT — the link in that slot's banner.
            s if s.starts_with("toolbanner:") => {
                let note = tool_slot(&s[11..]).and_then(|slot| match slot {
                    crate::state::Slot::Encode => state.tools.encode.note.clone(),
                    crate::state::Slot::Codec if state.tools.codec.note.is_some() => state.tools.codec.note.clone(),
                    slot => state.tools.input_mut(slot).and_then(|i| i.note.clone()),
                });
                out.extend(note.and_then(|n| n.action).map(|(_, a)| Action::Tool(a)));
            }
            // toolastext — Compare as text under "No differences".
            "toolastext" => out.push(Action::Tool(ToolAction::AsText)),
            // drop:A;B — files dropped on the window.
            s if s.starts_with("drop:") => self.drops = s[5..].split(';').map(PathBuf::from).collect(),
            // toastaction — the button on the newest toast (Undo after Clear).
            "toastaction" => out.extend(state.toasts.last().and_then(|t| t.action.clone()).map(|(_, a)| a)),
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
            // drag:X1:Y1:X2:Y2 — press, move in steps over several frames, release.
            // draghold: the same without releasing, to screenshot a drag in progress.
            s if s.starts_with("drag:") || s.starts_with("draghold:") => {
                let hold = s.starts_with("draghold:");
                let v: Vec<f32> = s.split(':').skip(1).filter_map(|n| n.parse().ok()).collect();
                if let [x1, y1, x2, y2] = v[..] {
                    let (a, b) = (egui::pos2(x1, y1), egui::pos2(x2, y2));
                    let button = |pos, pressed| egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    };
                    self.frames.push_back(vec![egui::Event::PointerMoved(a)]);
                    self.frames.push_back(vec![button(a, true)]);
                    for k in 1..=8 {
                        let p = a + (b - a) * (k as f32 / 8.0);
                        self.frames.push_back(vec![egui::Event::PointerMoved(p)]);
                    }
                    self.frames.push_back(vec![egui::Event::PointerMoved(b)]);
                    if !hold {
                        self.frames.push_back(vec![button(b, false)]);
                    }
                }
            }
            // Export / import environments.
            "askexport" => out.extend(state.envs.active.map(Action::AskExportEnv)),
            s if s.starts_with("exportformat:") => {
                if let Some(crate::state::Dialog::ExportEnv(d)) = &mut state.dialog {
                    d.format = if &s[13..] == "json" {
                        funnel_domain::environment::ExportFormat::Json
                    } else {
                        funnel_domain::environment::ExportFormat::DotEnv
                    };
                }
            }
            s if s.starts_with("exportsecrets:") => {
                if let Some(crate::state::Dialog::ExportEnv(d)) = &mut state.dialog {
                    d.with_secrets = &s[14..] == "on";
                }
            }
            // exportpassword:PW (and repeated), exportrepeat:PW to make them differ.
            s if s.starts_with("exportpassword:") => {
                if let Some(crate::state::Dialog::ExportEnv(d)) = &mut state.dialog {
                    d.protect = true;
                    d.password = s[15..].to_string();
                    d.repeat = s[15..].to_string();
                }
            }
            s if s.starts_with("exportrepeat:") => {
                if let Some(crate::state::Dialog::ExportEnv(d)) = &mut state.dialog {
                    d.repeat = s[13..].to_string();
                }
            }
            s if s.starts_with("exportto:") => {
                if let Some(crate::state::Dialog::ExportEnv(d)) = &mut state.dialog {
                    d.path = Some(PathBuf::from(&s[9..]));
                }
                out.push(Action::ConfirmExportEnv);
            }
            s if s.starts_with("importdotenv:") => {
                out.extend(
                    state
                        .envs
                        .active
                        .map(|e| Action::ImportDotEnvFrom(e, PathBuf::from(&s[13..]))),
                );
            }
            s if s.starts_with("unlockpw:") => {
                if let Some(crate::state::Dialog::Unlock(d)) = &mut state.dialog {
                    d.password = s[9..].to_string();
                }
                out.push(Action::UnlockFile);
            }
            // App updates (37.x).
            "checkupdate" => out.push(Action::CheckForUpdates),
            "pauseupdate" => out.push(Action::PauseUpdate),
            "resumeupdate" => out.push(Action::ResumeUpdate),
            "skipupdate" => out.push(Action::SkipUpdate),
            "restartupdate" => out.push(Action::RestartToUpdate),
            "restartidle" => out.push(Action::RestartWhenIdle),
            "copyversion" => out.push(Action::CopyVersionInfo),
            s if s.starts_with("updatechannel:") => out.push(Action::SetUpdateChannel(if &s[14..] == "beta" {
                funnel_domain::update::Channel::Beta
            } else {
                funnel_domain::update::Channel::Stable
            })),
            s if s.starts_with("autodownload:") => out.push(Action::SetUpdateAutoDownload(&s[13..] == "on")),
            s if s.starts_with("autocheck:") => out.push(Action::SetUpdateAutoCheck(&s[10..] == "on")),
            s if s.starts_with("terminal:") => out.push(Action::ShowTerminal(&s[9..] == "open")),
            // exportreport:pdf|html|json|csv|summary|terminal — the open report.
            s if s.starts_with("exportreport:") => {
                use crate::actions::ReportFormat;
                // A format the menu doesn't offer exports nothing.
                let format = match &s[13..] {
                    "pdf" => Some(ReportFormat::Pdf),
                    "html" => Some(ReportFormat::Html),
                    "json" => Some(ReportFormat::Json),
                    "csv" => Some(ReportFormat::Csv),
                    "summary" => Some(ReportFormat::Summary),
                    "terminal" => Some(ReportFormat::Terminal),
                    _ => None,
                };
                if let Some(format) = format {
                    out.extend(state.open_report().map(|r| Action::ExportReport(r, format)));
                }
            }
            // scroll:X:Y:DY — the wheel over a point (negative DY scrolls down).
            s if s.starts_with("scroll:") => {
                let v: Vec<f32> = s.split(':').skip(1).filter_map(|n| n.parse().ok()).collect();
                if let [x, y, dy] = v[..] {
                    let pos = egui::pos2(x, y);
                    self.frames.push_back(vec![egui::Event::PointerMoved(pos)]);
                    for _ in 0..4 {
                        self.frames.push_back(vec![egui::Event::MouseWheel {
                            unit: egui::MouseWheelUnit::Point,
                            delta: egui::vec2(0.0, dy / 4.0),
                            modifiers: Default::default(),
                        }]);
                    }
                }
            }
            // dblclick:X:Y — two quick clicks, one frame apart.
            s if s.starts_with("dblclick:") => {
                let v: Vec<f32> = s.split(':').skip(1).filter_map(|n| n.parse().ok()).collect();
                if let [x, y] = v[..] {
                    let pos = egui::pos2(x, y);
                    let button = |pressed| egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    };
                    self.frames.push_back(vec![egui::Event::PointerMoved(pos)]);
                    for _ in 0..2 {
                        self.frames.push_back(vec![button(true)]);
                        self.frames.push_back(vec![button(false)]);
                    }
                }
            }
            // moveto:REQUEST:COLLECTION — the "Move to" menu's action, by names.
            s if s.starts_with("moveto:") => {
                let mut parts = s[7..].splitn(2, ':');
                let (req, col) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
                let from = state
                    .collections
                    .iter()
                    .find_map(|c| c.requests().iter().find(|r| r.name == req).map(|r| (c.id, r.id)));
                let to = state.collections.iter().find(|c| c.name == col).map(|c| c.id);
                if let (Some((from, id)), Some(to)) = (from, to) {
                    out.push(Action::MoveNode {
                        from,
                        key: funnel_domain::NodeKey::Request(id),
                        to,
                        place: crate::actions::DropPlace::Into(None),
                    });
                }
            }
            "confirmws" => out.push(Action::ConfirmSwitchWorkspace),
            "nocopy" => {
                if let Some(crate::state::Dialog::SwitchWorkspace(d)) = &mut state.dialog {
                    d.copy = false;
                }
            }
            "reload" => out.push(Action::ReloadWorkspace),
            s if s.starts_with("workspace:") => out.push(Action::SwitchWorkspaceTo(PathBuf::from(&s[10..]))),
            "servertls" => {
                if let Some(crate::state::Dialog::Import(d)) = &mut state.dialog {
                    d.server.tls = true;
                }
            }
            "undo" => out.push(Action::Undo),
            // multipart:PATH — the active HTTP request uploads this file.
            s if s.starts_with("multipart:") => {
                if let Some(tab) = state.active_tab_mut() {
                    if let funnel_domain::RequestKind::Http(h) = &mut tab.draft.kind {
                        h.body.kind = funnel_domain::BodyKind::Multipart;
                        h.body.multipart.push(funnel_domain::MultipartField {
                            enabled: true,
                            key: "file".into(),
                            value: s[10..].to_string(),
                            is_file: true,
                        });
                    }
                }
            }
            // systemlight — what the OS switching to Light Mode does to egui.
            "systemlight" => ctx.set_theme(egui::Theme::Light),
            // Edge-case helpers: edit the active request like the user would.
            "notls" => {
                if let Some(tab) = state.active_tab_mut() {
                    if let funnel_domain::RequestKind::Grpc(g) = &mut tab.draft.kind {
                        g.tls = false;
                    }
                }
            }
            s if s.starts_with("setaddr:") => {
                if let Some(tab) = state.active_tab_mut() {
                    if let funnel_domain::RequestKind::Grpc(g) = &mut tab.draft.kind {
                        g.address = s[8..].to_string();
                    }
                }
            }
            s if s.starts_with("setmsgfile:") => {
                let text = std::fs::read_to_string(&s[11..]).unwrap_or_default();
                if let Some(tab) = state.active_tab_mut() {
                    match &mut tab.draft.kind {
                        funnel_domain::RequestKind::Grpc(g) => g.message = text,
                        funnel_domain::RequestKind::Http(h) => {
                            h.body.kind = funnel_domain::BodyKind::Json;
                            h.body.json = text;
                        }
                        funnel_domain::RequestKind::WebSocket(w) => w.compose = text,
                    }
                }
            }
            s if s.starts_with("timeout:") => {
                let secs = s[8..].parse().ok();
                if let Some(tab) = state.active_tab_mut() {
                    match &mut tab.draft.kind {
                        funnel_domain::RequestKind::Http(h) => h.options.timeout_secs = secs,
                        funnel_domain::RequestKind::Grpc(g) => g.timeout_secs = secs,
                        funnel_domain::RequestKind::WebSocket(_) => {}
                    }
                }
            }
            "noredirect" => {
                if let Some(tab) = state.active_tab_mut() {
                    if let funnel_domain::RequestKind::Http(h) = &mut tab.draft.kind {
                        h.options.follow_redirects = false;
                    }
                }
            }
            s if s.starts_with("renameenv:") => {
                let id = state.envs.environments.iter().find(|e| e.name == s[10..]).map(|e| e.id);
                out.extend(id.map(|id| Action::AskRename(crate::state::RenameTarget::Environment(id))));
            }
            // askrenamecol:NAME — the Rename dialog of a collection, as its menu opens it.
            s if s.starts_with("askrenamecol:") => {
                let id = state.collections.iter().find(|c| c.name == s[13..]).map(|c| c.id);
                out.extend(id.map(|id| Action::AskRename(crate::state::RenameTarget::Collection(id))));
            }
            s if s.starts_with("renameto:") => {
                if let Some(crate::state::Dialog::Rename(r)) = &mut state.dialog {
                    r.name = s[9..].to_string();
                }
                out.push(Action::ConfirmRename);
            }
            s if s.starts_with("protofolder:") => out.push(Action::AddProtoFolder(PathBuf::from(&s[12..]))),
            // capture:STEP:VAR:PATH — save a body field of step STEP (0-based) into {{VAR}}.
            s if s.starts_with("capture:") => {
                let parts: Vec<&str> = s[8..].splitn(3, ':').collect();
                if let [step, var, path] = parts[..] {
                    let id = state.tests.selected;
                    if let Some(st) = id
                        .and_then(|id| state.tests.suite_mut(id))
                        .and_then(|s| s.steps.get_mut(step.parse::<usize>().unwrap_or(0)))
                    {
                        st.captures.push(funnel_domain::testing::Capture {
                            variable: var.into(),
                            path: path.into(),
                        });
                    }
                    out.extend(id.map(|_| Action::SaveNow));
                }
            }
            // asserttime:MS — every step must answer faster than MS.
            s if s.starts_with("asserttime:") => {
                if let Some(suite) = state.tests.selected.and_then(|id| state.tests.suite_mut(id)) {
                    for st in &mut suite.steps {
                        st.assertions.push(funnel_domain::testing::Assertion {
                            target: funnel_domain::testing::Target::ResponseTime,
                            op: funnel_domain::testing::Op::LessThan,
                            expected: s[11..].into(),
                            enabled: true,
                        });
                    }
                }
            }
            s if s.starts_with("iterations:") => {
                if let Some(suite) = state.tests.selected.and_then(|id| state.tests.suite_mut(id)) {
                    suite.iterations = s[11..].parse().unwrap_or(1);
                }
            }
            s if s.starts_with("renamecol:") => {
                let (old, new) = s[10..].split_once(':').unwrap_or(("", ""));
                if let Some(c) = state.collections.iter_mut().find(|c| c.name == old) {
                    c.name = new.to_string();
                    let id = c.id;
                    state.mark_collection_dirty(id);
                }
            }
            s if s.starts_with("renamereq:") => {
                if let Some(tab) = state.active_tab_mut() {
                    tab.draft.name = s[10..].to_string();
                }
            }
            "deletefolder" => {
                let target = state.collections.first().and_then(|c| {
                    c.nodes.iter().find_map(|n| match n {
                        funnel_domain::Node::Folder(f) => Some((c.id, f.id)),
                        _ => None,
                    })
                });
                out.extend(target.map(|(collection, id)| Action::AskDelete(DeleteTarget::Folder { collection, id })));
            }
            "deleteallenvs" => {
                state.envs.environments.clear();
                state.envs.active = None;
                state.mark_envs_dirty();
            }
            s if s.starts_with("dotenvfile:") => {
                let text = std::fs::read_to_string(&s[11..]).unwrap_or_default();
                if let Some(id) = state.envs.active {
                    state.envs.import_dotenv(id, &text);
                    state.mark_envs_dirty();
                }
            }
            // scriptfile:before|after:PATH — the request's script, read from a file.
            s if s.starts_with("scriptfile:") => {
                if let Some((phase, path)) = s[11..].split_once(':') {
                    let code = std::fs::read_to_string(path).unwrap_or_default();
                    if let Some(tab) = state.active_tab_mut() {
                        match phase {
                            "before" => tab.draft.scripts.before = code,
                            _ => tab.draft.scripts.after = code,
                        }
                        tab.view.http_pane = crate::state::HttpPane::Capture;
                        tab.view.grpc_pane = crate::state::GrpcPane::Capture;
                    }
                }
            }
            "sendraw" => out.extend(state.active_tab().map(|t| Action::SendWithoutScripts(t.id))),
            // "Run anyway" on a protected environment.
            "runanyway" => {
                if let Some(crate::state::Dialog::ConfirmRun { run, .. }) = &state.dialog {
                    out.push(run.clone());
                }
            }
            // The Production dialog's "Send anyway".
            "sendanyway" => {
                if let Some(crate::state::Dialog::ConfirmProduction { tab, scripts, .. }) = &state.dialog {
                    out.push(Action::ConfirmedSend {
                        tab: *tab,
                        scripts: *scripts,
                    });
                }
            }
            // fillscriptvar — the S1 banner's "Fill …" button.
            "fillscriptvar" => out.extend(
                state
                    .active_tab()
                    .and_then(|t| t.view.script_failed.as_ref()?.fill.clone())
                    .map(Action::FillVariable),
            ),
            "newenv" => out.push(Action::NewEnvironment),
            "createenv" => out.push(Action::CreateEnvironment),
            // envform:FIELD:VALUE — the New environment dialog (name, host, color, protected, usenow).
            s if s.starts_with("envform:") => {
                if let Some(crate::state::Dialog::NewEnvironment(d)) = &mut state.dialog {
                    let (field, value) = s[8..].split_once(':').unwrap_or((&s[8..], ""));
                    match field {
                        "name" => d.name = value.into(),
                        "color" => d.color = value.into(),
                        "protected" => d.protected = value == "on",
                        "usenow" => d.use_now = value == "on",
                        _ => {}
                    }
                }
            }
            "newvar" => out.push(Action::NewVariable),
            "addvar" => out.push(Action::SaveNewVariable),
            "cancelvar" => out.push(Action::CancelNewVariable),
            // varform:FIELD:VALUE — the + Variable row (name, value, secret).
            s if s.starts_with("varform:") => {
                if let Some(d) = &mut state.env_view.new_var {
                    let (field, value) = s[8..].split_once(':').unwrap_or((&s[8..], ""));
                    match field {
                        "name" => d.name = value.into(),
                        "value" => d.value = value.into(),
                        "secret" => d.secret = value == "on",
                        _ => {}
                    }
                }
            }
            // viewenv:NAME (or viewenv:Globals) — click it in the sidebar.
            s if s.starts_with("viewenv:") => {
                let view = match &s[8..] {
                    "Globals" => Some(crate::state::EnvView::Globals),
                    name => state
                        .envs
                        .environments
                        .iter()
                        .find(|e| e.name == name)
                        .map(|e| crate::state::EnvView::Env(e.id)),
                };
                out.extend(view.map(Action::ViewEnv));
            }
            // useenv:NAME — the title-bar dropdown (with the switch toast).
            s if s.starts_with("useenv:") => {
                let id = state.envs.environments.iter().find(|e| e.name == s[7..]).map(|e| e.id);
                out.push(Action::UseEnv(id));
            }
            // toastlink:LABEL — a button on the newest toast that has it (Fill in, Undo…).
            s if s.starts_with("toastlink:") => {
                let action = state
                    .toasts
                    .iter()
                    .rev()
                    .find_map(|t| t.links.iter().find(|(l, _)| l == &s[10..]).map(|(_, a)| a.clone()));
                out.extend(action);
            }
            // setvalue:NAME=VALUE — type a value in the viewed environment (or Globals).
            s if s.starts_with("setvalue:") => {
                if let Some((name, value)) = s[9..].split_once('=') {
                    let env = match crate::controller::viewed_env(state) {
                        crate::state::EnvView::Env(id) => Some(id),
                        crate::state::EnvView::Globals => None,
                    };
                    state.envs.type_value(env, name, value);
                    state.mark_envs_dirty();
                }
            }
            s if s.starts_with("selectvar:") => state.env_view.selected = Some(s[10..].to_string()),
            s if s.starts_with("envsearch:") => state.env_view.search = s[10..].to_string(),
            "bannerclose" => {
                let view = crate::controller::viewed_env(state);
                let n = match view {
                    crate::state::EnvView::Env(id) => state.envs.to_fill(id).len(),
                    crate::state::EnvView::Globals => state.envs.globals_to_fill().len(),
                };
                state.env_view.banner_closed = Some((view, n));
            }
            "quicklook" => out.push(Action::ToggleQuickLook),
            // movetab:FROM:TO — Move left / right; dragtab:FROM:TO — a real drag with the mouse.
            s if s.starts_with("movetab:") => {
                let v: Vec<usize> = s[8..].split(':').filter_map(|n| n.parse().ok()).collect();
                if let [from, to] = v[..] {
                    out.push(Action::MoveTab { from, to });
                }
            }
            // dbltab — a real double-click on the active tab.
            "dbltab" => {
                let rects = ctx.data(|d| d.get_temp::<Vec<egui::Rect>>(egui::Id::new("tab_rects")));
                if let Some(r) = rects.zip(state.active).and_then(|(r, i)| r.get(i).copied()) {
                    let pos = r.center() - egui::vec2(20.0, 0.0);
                    let button = |pressed| egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    };
                    self.frames.push_back(vec![egui::Event::PointerMoved(pos)]);
                    for _ in 0..2 {
                        self.frames.push_back(vec![button(true)]);
                        self.frames.push_back(vec![button(false)]);
                    }
                }
            }
            // seltab:N — the ⋯ list's pick of the Nth open tab.
            s if s.starts_with("seltab:") => {
                if let Ok(i) = s[7..].parse::<usize>() {
                    out.push(Action::ActivateTab(i));
                }
            }
            s if s.starts_with("dragtab:") => {
                let v: Vec<usize> = s[8..].split(':').filter_map(|n| n.parse().ok()).collect();
                let rects = ctx.data(|d| d.get_temp::<Vec<egui::Rect>>(egui::Id::new("tab_rects")));
                if let (Some(rects), &[from, to]) = (rects, &v[..]) {
                    if let (Some(a), Some(b)) = (rects.get(from), rects.get(to)) {
                        let (a, b) = (
                            a.center(),
                            b.center() + egui::vec2(if to > from { 30.0 } else { -30.0 }, 0.0),
                        );
                        let button = |pos, pressed| egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: Default::default(),
                        };
                        self.frames.push_back(vec![egui::Event::PointerMoved(a)]);
                        self.frames.push_back(vec![button(a, true)]);
                        for k in 1..=8 {
                            self.frames
                                .push_back(vec![egui::Event::PointerMoved(a + (b - a) * (k as f32 / 8.0))]);
                        }
                        self.frames.push_back(vec![button(b, false)]);
                    }
                }
            }
            "newtest" => out.push(Action::NewTestSuite),
            "clearhistory" => out.push(Action::ClearHistory),
            "fullbody" => {
                if let Some(tab) = state.active_tab_mut() {
                    tab.view.show_full_body = true;
                }
            }
            s if s.starts_with("deletecol:") => {
                let id = state.collections.iter().find(|c| c.name == s[10..]).map(|c| c.id);
                out.extend(id.map(|id| Action::AskDelete(DeleteTarget::Collection(id))));
            }
            s if s.starts_with("loaddata:") => {
                if let Some(t) = state.tests.load.selected.and_then(|id| state.tests.load.test_mut(id)) {
                    t.data_file = Some(s[9..].to_string());
                }
            }
            "deleteload" => {
                out.extend(
                    state
                        .tests
                        .load
                        .selected
                        .map(|id| Action::AskDelete(DeleteTarget::LoadTest(id))),
                );
            }
            s if s.starts_with("renametest:") => {
                out.extend(
                    state
                        .tests
                        .selected
                        .map(|id| Action::AskRename(crate::state::RenameTarget::TestSuite(id))),
                );
                let _ = &s[11..];
            }
            "minimize" => ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true)),
            "unminimize" => ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false)),
            // winsize:W:H — resize the window (layout checks at the minimum size).
            s if s.starts_with("winsize:") => {
                let mut it = s[8..].split(':').filter_map(|n| n.parse::<f32>().ok());
                if let (Some(w), Some(h)) = (it.next(), it.next()) {
                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(w, h)));
                }
            }
            "newcol" => out.push(Action::NewCollection),
            // pastetext:PATH — paste the file's text into the focused field.
            s if s.starts_with("pastetext:") => {
                let text = std::fs::read_to_string(&s[10..]).unwrap_or_default();
                self.pending.push(egui::Event::Paste(text));
            }
            // Headers / metadata as JSON: `kvjson:on|off`, `kvjsonfile:PATH` (types the file in).
            // authpass:TEXT — Basic in Auth with this password.
            s if s.starts_with("authpass:") => {
                if let Some(tab) = state.active_tab_mut() {
                    if let funnel_domain::RequestKind::Http(h) = &mut tab.draft.kind {
                        h.auth = funnel_domain::Auth::Basic {
                            username: "nds".into(),
                            password: s[9..].to_string(),
                        };
                    }
                    tab.view.http_pane = crate::state::HttpPane::Auth;
                }
            }
            // authclash — Basic in Auth and a saved Authorization header (Postman).
            "authclash" => {
                if let Some(tab) = state.active_tab_mut() {
                    if let funnel_domain::RequestKind::Http(h) = &mut tab.draft.kind {
                        h.auth = funnel_domain::Auth::Basic {
                            username: "nds".into(),
                            password: "pw".into(),
                        };
                        h.headers
                            .push(funnel_domain::KeyValue::new("Authorization", "Basic b2xkOm9sZA=="));
                    }
                    tab.view.http_pane = crate::state::HttpPane::Auth;
                }
            }
            s if s.starts_with("kvjson:") => {
                if let Some(tab) = state.active_tab_mut() {
                    tab.view.http_pane = crate::state::HttpPane::Headers;
                    tab.view.grpc_pane = crate::state::GrpcPane::Metadata;
                    tab.view.kv_json = (&s[7..] == "on").then(|| crate::state::KvJson {
                        text: funnel_domain::kv_to_json(kv_rows(&mut tab.draft.kind)),
                        error: None,
                    });
                }
            }
            s if s.starts_with("kvjsonfile:") => {
                let text = std::fs::read_to_string(&s[11..]).unwrap_or_default();
                if let Some(tab) = state.active_tab_mut() {
                    let crate::state::Tab { draft, view, .. } = tab;
                    if let Some(json) = view.kv_json.as_mut() {
                        json.text = text;
                        crate::ui::views::common::apply_kv_json(kv_rows(&mut draft.kind), json);
                    }
                }
            }
            // Load tests (screens 19–20).
            s if s.starts_with("newload:") => {
                let target = s[8..].parse::<usize>().ok().and_then(|i| {
                    let c = state.collections.first()?;
                    c.requests().get(i).map(|r| (c.id, r.id))
                });
                out.push(Action::NewLoadTest(target));
            }
            // loadcmd:COMMAND — paste a ghz / oha command and fill the form.
            s if s.starts_with("loadcmd:") => {
                state.tests.load.paste = s[8..].to_string();
                out.extend(state.tests.load.selected.map(Action::ApplyLoadCommand));
            }
            // loadlimits:AVG:P95:P99:ERR — the pass limits ("-" is off).
            s if s.starts_with("loadlimits:") => {
                let v: Vec<&str> = s[11..].split(':').collect();
                let ms = |i: usize| v.get(i).and_then(|n| n.parse().ok());
                if let Some(id) = state.tests.load.selected {
                    if let Some(t) = state.tests.load.test_mut(id) {
                        t.limits = funnel_domain::loadtest::Limits {
                            avg_ms: ms(0),
                            p95_ms: ms(1),
                            p99_ms: ms(2),
                            error_pct: v.get(3).and_then(|n| n.parse().ok()),
                        };
                    }
                    state.mark_load_dirty(id);
                }
            }
            // openrun:N — the Nth load run in Recent runs (0 = newest).
            s if s.starts_with("openrun:") => {
                let n: usize = s[8..].parse().unwrap_or(0);
                out.extend(state.tests.load.runs.get(n).map(|r| Action::OpenLoadRun(r.id)));
            }
            "runload" => out.extend(state.tests.load.selected.map(Action::RunLoadTest)),
            "stopload" => out.push(Action::StopLoadTest),
            "loadconfig" => out.extend(state.tests.load.selected.map(Action::SelectLoadTest)),
            // Git (screens 21–24).
            "gitconnect" => out.push(Action::OpenGitConnect),
            s if s.starts_with("giturl:") => {
                if let Some(crate::state::Dialog::GitConnect(d)) = &mut state.dialog {
                    d.url = s[7..].to_string();
                }
            }
            "gitconfirm" => out.push(Action::ConfirmGitConnect),
            "gitwho" => {
                state.git.identity_name = "E2E Tester".into();
                state.git.identity_email = "e2e@example.com".into();
                out.push(Action::GitSaveIdentity);
            }
            s if s.starts_with("gitmsg:") => state.git.message = s[7..].to_string(),
            "gitcommit" => out.push(Action::GitCommit { push: false }),
            "gitcommitpush" => out.push(Action::GitCommit { push: true }),
            "gitpush" => out.push(Action::GitPush),
            "gitpull" => out.push(Action::GitPull),
            "gitfetch" => out.push(Action::GitFetch),
            "gitrefresh" => out.push(Action::GitRefresh),
            "gitraw" => out.push(Action::GitRawView(true)),
            "gitcommits" => out.push(Action::GitTab(crate::state::GitTab::Commits)),
            "gitchanges" => out.push(Action::GitTab(crate::state::GitTab::Changes)),
            s if s.starts_with("gitsel:") => {
                let key = s[7..]
                    .parse::<usize>()
                    .ok()
                    .and_then(|i| state.git.changes().get(i))
                    .map(|c| c.item.key.clone());
                out.extend(key.map(Action::GitSelect));
            }
            "gitopencommit" => {
                if let Some(key) = state.git.commit_changes.first().map(|c| c.item.key.clone()) {
                    out.push(Action::GitToggleCommitItem(key));
                }
            }
            "gitdiscard" => out.extend(state.git.selected.clone().map(Action::GitDiscard)),
            s if s.starts_with("gitbranch:") => out.push(Action::GitCreateBranch(s[10..].to_string())),
            s if s.starts_with("gitswitch:") => out.push(Action::GitSwitch {
                branch: s[10..].to_string(),
                remote: None,
            }),
            s if s.starts_with("gitcheckout:") => out.push(Action::GitSwitch {
                branch: s[12..].to_string(),
                remote: Some("origin".into()),
            }),
            "gitbranches" => {
                out.push(Action::GitLoadBranches);
            }
            // Git flow (screens 21–28).
            "gitaskdiscard" => out.extend(state.git.selected.clone().map(Action::GitAskDiscard)),
            "gitpullpush" => out.push(Action::GitPullPush),
            "gitdiscardok" => out.extend(state.git.selected.clone().map(Action::GitDiscard)),
            // gitselcommit:N — the Nth commit of the list (past the end: the oldest).
            s if s.starts_with("gitselcommit:") => {
                let n = s[13..].parse::<usize>().unwrap_or(0);
                let hash = state
                    .git
                    .commits
                    .get(n)
                    .or(state.git.commits.last())
                    .map(|c| c.hash.clone());
                out.extend(hash.map(Action::GitSelectCommit));
            }
            "gitswitchok" => out.push(Action::ConfirmGitSwitch),
            s if s.starts_with("gitswitchmode:") => {
                if let Some(crate::state::Dialog::GitSwitch(d)) = &mut state.dialog {
                    d.mode = match &s[14..] {
                        "stash" => SwitchMode::Stash,
                        "discard" => SwitchMode::Discard,
                        _ => SwitchMode::Bring,
                    };
                }
            }
            "gitnewbranch" => out.push(Action::OpenNewBranch),
            // gitbranchset:NAME[+leave][+publish][+start=N]
            s if s.starts_with("gitbranchset:") => {
                if let Some(crate::state::Dialog::GitNewBranch(d)) = &mut state.dialog {
                    let mut parts = s[13..].split('+');
                    d.name = parts.next().unwrap_or_default().to_string();
                    d.leave = false;
                    d.publish = false;
                    for p in parts {
                        match p {
                            "leave" => d.leave = true,
                            "publish" => d.publish = true,
                            p if p.starts_with("start=") => d.start = p[6..].parse().unwrap_or(0),
                            _ => {}
                        }
                    }
                }
            }
            "gitbranchok" => out.push(Action::ConfirmNewBranch),
            // gitchoose:FILE:BLOCK:ours|theirs|both|custom=TEXT
            s if s.starts_with("gitchoose:") => {
                let parts: Vec<&str> = s[10..].splitn(3, ':').collect();
                if let [file, block, how] = parts[..] {
                    let choice = match how {
                        "ours" => Some(Choice::Ours),
                        "theirs" => Some(Choice::Theirs),
                        "both" => Some(Choice::Both),
                        h if h.starts_with("custom=") => Some(Choice::Custom(h[7..].replace("\\n", "\n"))),
                        _ => None,
                    };
                    if let (Ok(file), Ok(block), Some(choice)) = (file.parse(), block.parse(), choice) {
                        out.push(Action::GitMergeChoose { file, block, choice });
                    }
                }
            }
            "giteditor" => out.push(Action::GitMergeEditor(true)),
            "gitreadable" => out.push(Action::GitMergeEditor(false)),
            "gitfinish" => out.push(Action::GitFinishMerge),
            "gitabort" => out.push(Action::GitAbortMerge),
            "gitrestore" => out.extend(state.git.commit.clone().map(Action::GitRestoreVersion)),
            "gitcompare" => out.push(Action::GitCompare(state.git.commit.clone())),
            "gitpushlater" => out.push(Action::GitPushLater),
            "gitsigninpush" => out.push(Action::GitSignInToPush(false)),
            "accounts" => out.push(Action::OpenSettings(SettingsPage::Accounts)),
            // signin:PROVIDER[:SERVER] — github / gitlab / bitbucket
            s if s.starts_with("signin:") => {
                let mut parts = s[7..].splitn(2, ':');
                let provider = match parts.next() {
                    Some("gitlab") => Provider::GitLab,
                    Some("bitbucket") => Provider::Bitbucket,
                    _ => Provider::GitHub,
                };
                out.push(Action::OpenSignIn {
                    provider: Some(provider),
                    server: parts.next().map(str::to_string),
                });
            }
            s if s.starts_with("signintoken:") => {
                if let Some(crate::state::Dialog::SignIn(d)) = &mut state.dialog {
                    d.method = funnel_domain::accounts::SignInMethod::Token;
                    d.token = s[12..].to_string();
                }
            }
            "signinstart" => out.push(Action::StartSignIn),
            "signindone" => out.push(Action::SignInDone),
            "signinagain" => out.push(Action::SignInAgain { token: true }),
            s if s.starts_with("signout:") => {
                let key = s[8..]
                    .parse::<usize>()
                    .ok()
                    .and_then(|i| state.git.accounts.get(i))
                    .map(|a| a.key());
                out.extend(key.map(Action::AskSignOut));
            }
            s if s.starts_with("removeacct:") => {
                let key = s[11..]
                    .parse::<usize>()
                    .ok()
                    .and_then(|i| state.git.accounts.get(i))
                    .map(|a| a.key());
                out.extend(key.map(Action::AskRemoveAccount));
            }
            "acctok" => out.push(Action::ConfirmAccount),
            "gitclonetab" => {
                if let Some(crate::state::Dialog::GitConnect(d)) = &mut state.dialog {
                    d.mode = crate::state::ConnectMode::Clone;
                    d.clone_from = None;
                }
            }
            s if s.starts_with("gitclonefrom:") => {
                if let Some(crate::state::Dialog::GitConnect(d)) = &mut state.dialog {
                    d.mode = crate::state::ConnectMode::Clone;
                    d.clone_from = match &s[13..] {
                        "github" => Some(Provider::GitHub),
                        "gitlab" => Some(Provider::GitLab),
                        "bitbucket" => Some(Provider::Bitbucket),
                        _ => None,
                    };
                    d.clone_pick = None;
                    d.repos = Default::default();
                }
                out.push(Action::LoadRepos);
            }
            s if s.starts_with("gitcloneurl:") => {
                if let Some(crate::state::Dialog::GitConnect(d)) = &mut state.dialog {
                    d.clone_from = None;
                    d.clone_url = s[12..].to_string();
                }
            }
            s if s.starts_with("gitclonefolder:") => {
                if let Some(crate::state::Dialog::GitConnect(d)) = &mut state.dialog {
                    d.clone_folder = std::path::PathBuf::from(&s[15..]);
                }
            }
            "gitclone" => out.push(Action::ConfirmClone),
            // gitclonebranch:NAME — pick a branch in the dropdown (or type it).
            s if s.starts_with("gitclonebranch:") => {
                if let Some(crate::state::Dialog::GitConnect(d)) = &mut state.dialog {
                    d.clone_branch = s[15..].to_string();
                }
            }
            // gitremote:PROVIDER:owner/repo — the Connect dialog's provider card.
            s if s.starts_with("gitremote:") => {
                if let Some(crate::state::Dialog::GitConnect(d)) = &mut state.dialog {
                    let mut parts = s[10..].splitn(2, ':');
                    d.remote = match parts.next() {
                        Some("gitlab") => crate::state::RemoteChoice::Provider(Provider::GitLab),
                        Some("github") => crate::state::RemoteChoice::Provider(Provider::GitHub),
                        Some("bitbucket") => crate::state::RemoteChoice::Provider(Provider::Bitbucket),
                        _ => crate::state::RemoteChoice::Url,
                    };
                    d.repo = parts.next().unwrap_or_default().to_string();
                }
            }
            // fillenv:VAR=VALUE for the environment shown in 21.11.
            s if s.starts_with("fillenv:") => {
                if let (Some(crate::state::Dialog::FillEnv(d)), Some((k, v))) =
                    (&mut state.dialog, s[8..].split_once('='))
                {
                    if let Some(env) = d.env {
                        d.values.insert((env, k.to_string()), v.to_string());
                    }
                }
            }
            "fillenvsave" => out.push(Action::SaveEnvValues),
            // Capture: `saverule:VAR:PATH` (body), `saveheader:VAR:NAME`,
            // `bearer:TEXT` (Auth › Bearer), `saveline:N` (right-click › Save
            // to variable… on line N), `saveevery:N` (› Capture on every send),
            // `savevarname:NAME`, `saveeverycheck`, `savevar` (dialog › Save).
            s if s.starts_with("saverule:") || s.starts_with("saveheader:") => {
                let header = s.starts_with("saveheader:");
                let rest = &s[if header { 11 } else { 9 }..];
                if let (Some(tab), Some((var, path))) = (state.active_tab_mut(), rest.split_once(':')) {
                    let mut rule = funnel_domain::env_save::EnvSave::new(var, path);
                    if header {
                        rule.from = funnel_domain::env_save::SaveFrom::Header;
                    }
                    tab.draft.captures.push(rule);
                    tab.view.http_pane = crate::state::HttpPane::Capture;
                    tab.view.grpc_pane = crate::state::GrpcPane::Capture;
                }
            }
            s if s.starts_with("bearer:") => {
                if let Some(tab) = state.active_tab_mut() {
                    if let funnel_domain::RequestKind::Http(h) = &mut tab.draft.kind {
                        h.auth = funnel_domain::Auth::Bearer {
                            token: s[7..].to_string(),
                            prefix: "Bearer".into(),
                        };
                    }
                }
            }
            s if s.starts_with("saveline:") || s.starts_with("saveevery:") => {
                let every = s.starts_with("saveevery:");
                let line = s[if every { 10 } else { 9 }..].parse::<usize>().unwrap_or(0);
                let found = state.active_tab().and_then(|t| match &t.view.run {
                    crate::state::RunState::Done(r) => {
                        funnel_domain::env_save::path_at_line(&r.body, line).map(|p| (t.id, p))
                    }
                    _ => None,
                });
                if let Some((tab, path)) = found {
                    out.push(if every {
                        Action::AddSaveRule(tab, path)
                    } else {
                        Action::AskSaveVariable(tab, path)
                    });
                }
            }
            s if s.starts_with("savevarname:") => {
                if let Some(crate::state::Dialog::SaveVariable(d)) = &mut state.dialog {
                    d.name = s[12..].to_string();
                }
            }
            "saveeverycheck" => {
                if let Some(crate::state::Dialog::SaveVariable(d)) = &mut state.dialog {
                    d.every_send = true;
                }
            }
            "savevar" => out.push(Action::ConfirmSaveVariable),
            // responsebelow:on|off — View › Response below / on the right.
            s if s.starts_with("responsebelow:") => out.push(Action::SetResponseBelow(&s[14..] == "on")),
            // copyevent — what ⌘C sends.
            "copyevent" => self.pending.push(egui::Event::Copy),
            // seturl:URL — edit the active HTTP request like typing would.
            s if s.starts_with("seturl:") => {
                if let Some(tab) = state.active_tab_mut() {
                    match &mut tab.draft.kind {
                        funnel_domain::RequestKind::Http(h) => h.url = s[7..].to_string(),
                        funnel_domain::RequestKind::WebSocket(w) => w.url = s[7..].to_string(),
                        funnel_domain::RequestKind::Grpc(_) => {}
                    }
                }
            }
            "reopentab" => out.push(Action::ReopenClosedTab),
            // protofile:PATH — the active gRPC request's schema comes from this one file.
            s if s.starts_with("protofile:") => {
                if let Some(tab) = state.active_tab_mut() {
                    if let funnel_domain::RequestKind::Grpc(g) = &mut tab.draft.kind {
                        g.proto_files = vec![PathBuf::from(&s[10..])];
                    }
                }
            }
            // Reload from server: the method picker's ↻ for the active tab, or a
            // folder's right-click menu (`reloadfolder:NAME`).
            "reloadschema" => out.extend(tab.map(|t| Action::ReloadSchema(crate::controller::ReloadFrom::Tab(t)))),
            s if s.starts_with("reloadfolder:") => {
                fn named(nodes: &[funnel_domain::Node], name: &str) -> Option<funnel_domain::FolderId> {
                    nodes.iter().find_map(|n| match n {
                        funnel_domain::Node::Folder(f) if f.name == name => Some(f.id),
                        funnel_domain::Node::Folder(f) => named(&f.children, name),
                        funnel_domain::Node::Request(_) => None,
                    })
                }
                let found = state
                    .collections
                    .iter()
                    .find_map(|c| named(&c.nodes, &s[13..]).map(|f| (c.id, f)));
                out.extend(found.map(|(c, f)| Action::ReloadSchema(crate::controller::ReloadFrom::Folder(c, f))));
            }
            // foldcol:NAME — click a collection's header (fold or open it);
            // foldall / unfoldall — its menu's Collapse / Expand all collections.
            s if s.starts_with("foldcol:") => {
                if let Some(id) = state
                    .collections
                    .iter()
                    .find(|c| c.name == s[8..])
                    .map(|c| c.id.to_string())
                {
                    let folded = state.tree.collapsed.contains(&id);
                    state.set_folder_collapsed(id, !folded);
                }
            }
            "foldall" => out.push(Action::CollapseCollections(true)),
            "unfoldall" => out.push(Action::CollapseCollections(false)),
            // search:TEXT — type in the sidebar's search field.
            s if s.starts_with("search:") => state.tree.search = s[7..].to_string(),
            // Save Response › Save as example, for the active tab.
            "saveexample" => out.extend(tab.map(Action::SaveResponseAsExample)),
            "closeall" => out.push(Action::CloseAllTabs),
            // reopentabs:on|off — Settings › General › Reopen tabs from last time.
            s if s.starts_with("reopentabs:") => {
                state.settings.reopen_tabs = &s[11..] == "on";
                state.mark_settings_dirty();
            }
            "close" => out.push(Action::CloseDialog),
            "resend" => out.extend(state.history.entries.first().map(|e| Action::Resend(e.id))),
            // dump:NAME — also keep a copy as state-NAME.txt (several checks in one session).
            s if s.starts_with("dump:") => {
                dump(state, ctx);
                if let Some(home) = std::env::var_os("FUNNEL_HOME") {
                    let home = PathBuf::from(home);
                    let _ = std::fs::copy(home.join("state.txt"), home.join(format!("state-{}.txt", &s[5..])));
                }
            }
            // switchrepo:N — the Nth workspace of Switch repository (not the current one).
            s if s.starts_with("switchrepo:") => {
                let n = s[11..].parse::<usize>().unwrap_or(0);
                let path = state
                    .git
                    .recent
                    .iter()
                    .filter(|r| r.path != state.workspace.path)
                    .nth(n)
                    .map(|r| r.path.clone());
                out.extend(path.map(Action::SwitchRepository));
            }
            "switchcommit" => out.push(Action::SwitchRepoCommit),
            "switchstash" => out.push(Action::SwitchRepoStash),
            "openfromgit" => out.push(Action::OpenFromGit),
            "changeremote" => out.push(Action::ChangeRemoteUrl),
            "reconnect" => out.push(Action::GitReconnect),
            "disconnect" => out.push(Action::AskDisconnect),
            "disconnectok" => out.push(Action::ConfirmDisconnect),
            s if s.starts_with("openrecent:") => {
                let n = s[11..].parse::<usize>().unwrap_or(0);
                let path = state
                    .settings
                    .recent_workspaces
                    .iter()
                    .filter(|p| **p != state.workspace.path)
                    .nth(n)
                    .cloned();
                out.extend(path.map(Action::SwitchWorkspaceTo));
            }
            "dump" => {
                dump(state, ctx);
                // The colour text fields get now (white would mean the OS theme leaked in).
                if let Some(home) = std::env::var_os("FUNNEL_HOME") {
                    let path = PathBuf::from(home).join("state.txt");
                    let field = ctx.style().visuals.extreme_bg_color;
                    let line = format!("\ntext_field_bg={:?}", field.to_array());
                    let _ = std::fs::OpenOptions::new()
                        .append(true)
                        .open(&path)
                        .and_then(|mut f| std::io::Write::write_all(&mut f, line.as_bytes()));
                }
            }
            s if s.starts_with("importfile:") => out.push(Action::OpenImport(vec![PathBuf::from(&s[11..])])),
            // importfiles:A;B;C — several files at once (one Import dialog).
            s if s.starts_with("importfiles:") => {
                out.push(Action::OpenImport(s[12..].split(';').map(PathBuf::from).collect()))
            }
            // removesource:N — the Nth source's Remove in the Import dialog.
            s if s.starts_with("removesource:") => {
                out.extend(s[13..].parse().ok().map(Action::RemoveImportSource));
            }
            s if s.starts_with("pastefile:") => {
                out.extend(std::fs::read_to_string(&s[10..]).ok().map(Action::ImportPasted));
            }
            s if s.starts_with("envname:") => {
                // Without the "Now using" toast, which would be in every case's way.
                state.envs.active = state.envs.environments.iter().find(|e| e.name == s[8..]).map(|e| e.id);
                state.mark_envs_dirty();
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
            // typetext:TEXT — type into the focused field.
            s if s.starts_with("typetext:") => self.pending.push(egui::Event::Text(s[9..].to_string())),
            s if s.starts_with("key:") => {
                let spec = &s[4..];
                let (mut mods, mut name) = (egui::Modifiers::NONE, spec);
                while let Some((prefix, rest)) = name.split_once('+').filter(|(_, rest)| !rest.is_empty()) {
                    mods |= match prefix {
                        "cmd" => egui::Modifiers::COMMAND,
                        "alt" => egui::Modifiers::ALT,
                        "shift" => egui::Modifiers::SHIFT,
                        _ => break,
                    };
                    name = rest;
                }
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
            // clickon:NAME — a real pointer click on a control the UI marked,
            s if s.starts_with("clickon:") || s.starts_with("hoveron:") => {
                let rect = ctx.data(|d| d.get_temp::<egui::Rect>(mark_id(&s[8..])));
                if let Some(pos) = rect.map(|r| r.center()) {
                    self.point_at(pos, s.starts_with("clickon:"));
                }
            }
            // texts[:NAME] — every row of text on screen, one per line (x, y,
            // width, height, text) in $FUNNEL_HOME/texts.txt (texts-NAME.txt):
            // for a sentence that is only put together where it is drawn.
            s if s == "texts" || s.starts_with("texts:") => {
                if let Some(home) = std::env::var_os("FUNNEL_HOME") {
                    let name = match s.strip_prefix("texts:") {
                        Some(name) => format!("texts-{name}.txt"),
                        None => "texts.txt".to_string(),
                    };
                    let lines: String = self
                        .texts
                        .iter()
                        .map(|(text, r)| {
                            format!(
                                "{:.0}\t{:.0}\t{:.0}\t{:.0}\t{}\n",
                                r.left(),
                                r.top(),
                                r.width(),
                                r.height(),
                                text.replace(['\n', '\t'], " ")
                            )
                        })
                        .collect();
                    let _ = std::fs::write(PathBuf::from(home).join(name), lines);
                }
            }
            // clicktext:WORDS[@N] / hovertext:WORDS[@N] — a real pointer click on
            // (or move to) a row of text on screen: the row that reads WORDS,
            // else the rows with WORDS in them. Of several, @N takes the Nth
            // from the top; without it, the one drawn last (the one on top).
            s if s.starts_with("clicktext:") || s.starts_with("hovertext:") => {
                let (words, nth) = match s[10..].rsplit_once('@') {
                    Some((words, n)) if n.parse::<usize>().is_ok() => (words, n.parse::<usize>().ok()),
                    _ => (&s[10..], None),
                };
                let rects = |exact: bool| -> Vec<egui::Rect> {
                    let fits = |text: &str| if exact { text == words } else { text.contains(words) };
                    self.texts
                        .iter()
                        .filter(|(text, _)| fits(text))
                        .map(|(_, r)| *r)
                        .collect()
                };
                let mut found = rects(true);
                if found.is_empty() {
                    found = rects(false);
                }
                let rect = match nth {
                    Some(n) => {
                        found.sort_by(|a, b| {
                            (a.top(), a.left())
                                .partial_cmp(&(b.top(), b.left()))
                                .unwrap_or(std::cmp::Ordering::Equal)
                        });
                        found.get(n.saturating_sub(1)).copied()
                    }
                    None => found.last().copied(),
                };
                if let Some(pos) = rect.map(|r| r.center()) {
                    self.point_at(pos, s.starts_with("clicktext:"));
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
        // The script plays a user working in this window, so the window has
        // the focus, as for anyone typing into it. Otherwise egui (0.31) sees
        // no focused field while another app is in front (a terminal, an
        // editor), and a run would depend on which window happens to be on top.
        raw.focused = true;
        raw.events.append(&mut self.pending);
        raw.dropped_files
            .extend(self.drops.drain(..).map(|path| egui::DroppedFile {
                path: Some(path),
                ..Default::default()
            }));
        if let Some(batch) = self.frames.pop_front() {
            raw.events.extend(batch);
        }
    }

    /// Move the pointer to `pos` and, for a click, press and let go: one
    /// event per frame, as a hand does it.
    fn point_at(&mut self, pos: egui::Pos2, click: bool) {
        self.frames.push_back(vec![egui::Event::PointerMoved(pos)]);
        let presses: &[bool] = if click { &[true, false] } else { &[] };
        for &pressed in presses {
            self.frames.push_back(vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            }]);
        }
    }

    pub fn capture(&mut self, ctx: &egui::Context) {
        if self.path.is_some() && self.reads_texts {
            self.texts = crate::overlap::texts(ctx);
        }
        let Some(path) = &self.path else { return };
        let wait: u64 = std::env::var("FUNNEL_WAIT")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(1000);
        // Only after every step has run, then `wait` more for its effects.
        let all_done = self.next_step >= self.steps.len();
        let since = self.last_step.or(self.started).map_or(Duration::ZERO, |t| t.elapsed());
        if !self.requested && self.started.is_some() && all_done && since > Duration::from_millis(1000 + wait) {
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
            // A window made huge on purpose (layout checks): encoding gigabytes
            // of PNG in a debug build takes minutes. The state is dumped already.
            if image.width() * image.height() > 8192 * 8192 {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                return;
            }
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
fn dump(state: &AppState, ctx: &egui::Context) {
    let toast_area = ctx.memory(|m| m.area_rect(egui::Id::new("toasts")));
    let toast_bottom = ctx.data(|d| d.get_temp::<f32>(crate::ui::dialogs::toasts::bottom_id()));
    use crate::state::Dialog;
    let dialog = match &state.dialog {
        None => "none".to_string(),
        Some(Dialog::Import(d)) => format!(
            "import sources={} server={} files={} paste={:?} address={:?} titles={:?} errors={:?}",
            d.sources.len() + d.pasted.iter().count(),
            d.server.sources.len(),
            d.files.len(),
            d.paste,
            d.server.address,
            d.sources
                .iter()
                .chain(d.pasted.iter())
                .chain(d.server.sources.iter())
                .map(|s| s.title.clone())
                .collect::<Vec<_>>(),
            d.sources
                .iter()
                .chain(d.server.sources.iter())
                .filter_map(|s| s.error.clone())
                .collect::<Vec<_>>()
        ),
        Some(Dialog::Delete(d)) => format!("delete \"{}\" impact={:?}", d.title, d.impact),
        Some(Dialog::ConfirmRun { name, env, .. }) => format!("confirm-run {name} {env}"),
        Some(Dialog::ConfirmProduction { method, env, .. }) => format!("confirm-production {method} {env}"),
        Some(Dialog::Palette(_)) => "palette".into(),
        Some(Dialog::Rename(r)) => format!("rename \"{}\"", r.name),
        Some(Dialog::Shortcuts) => "shortcuts".into(),
        Some(Dialog::Donate) => "donate".into(),
        Some(Dialog::ExportEnv(d)) => format!(
            "export-env format={:?} secrets={} protect={} problem={:?}",
            d.format,
            d.with_secrets,
            d.locks(),
            d.problem()
        ),
        Some(Dialog::Unlock(d)) => format!("unlock file={} error={:?}", d.file, d.error),
        Some(Dialog::NewEnvironment(d)) => format!(
            "new-env name={:?} color={} protected={} use_now={} error={:?}",
            d.name, d.color, d.protected, d.use_now, d.error
        ),
        Some(Dialog::SaveVariable(d)) => format!(
            "save-variable path={} name={} every={}",
            d.path, d.name, d.every_send
        ),
        Some(Dialog::SwitchWorkspace(d)) => format!(
            "switch-workspace existing={:?} current={:?} copy={} git={:?}",
            d.existing, d.current, d.copy, d.git_branch
        ),
        Some(Dialog::GitConnect(d)) => format!(
            "git-connect mode={:?} reconnect={:?} repos={:?} clone_pick={:?} folder={} repo={:?} empty={} url={:?} remote={:?} pick={:?} branches={:?} branch={:?}",
            d.mode,
            d.reconnect,
            d.repos.items.iter().map(|r| format!("{} {:?}", r.path, r.funnel)).collect::<Vec<_>>(),
            d.clone_pick.as_ref().map(|p| p.0.clone()),
            d.folder.display(),
            d.repo_branch,
            d.folder_is_empty,
            d.url,
            d.remote,
            d.repo,
            d.clone_branches,
            d.clone_branch
        ),
        Some(Dialog::SignIn(d)) => {
            let stage = match &d.stage {
                crate::state::SignInStage::Choose => "choose".to_string(),
                crate::state::SignInStage::Waiting { code, .. } => format!("waiting {}", code.user_code),
                crate::state::SignInStage::Checking => "checking".to_string(),
                crate::state::SignInStage::Done(a) => format!("done @{}", a.user),
                crate::state::SignInStage::Failed(l, s) => format!("failed {l}: {s}"),
            };
            format!(
                "sign-in {} server={} check={:?} method={:?} browser={} stage={stage}",
                d.provider.name(),
                d.server_url(),
                d.server_status,
                d.method,
                d.browser_ok()
            )
        }
        Some(Dialog::AccountConfirm { key, remove }) => format!("account-confirm {key} remove={remove}"),
        Some(Dialog::GitDiscard(key)) => format!("git-discard {key:?}"),
        Some(Dialog::PushSignIn) => "push-sign-in".into(),
        Some(Dialog::GitNewBranch(d)) => format!(
            "new-branch name={:?} starts={:?} leave={} publish={}",
            d.name,
            d.starts.iter().map(|(l, _)| l.clone()).collect::<Vec<_>>(),
            d.leave,
            d.publish
        ),
        Some(Dialog::GitSwitch(d)) => format!(
            "git-switch {} mode={:?} conflicts={:?}",
            d.branch, d.mode, d.conflicts
        ),
        Some(Dialog::SwitchRepo(p)) => format!("switch-repo {}", p.display()),
        Some(Dialog::Disconnect) => "disconnect".into(),
        Some(Dialog::FillEnv(d)) => format!(
            "fill-env repo={} missing={}",
            d.repo,
            d.env.map_or(0, |e| state.envs.empty_in(e))
        ),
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
            "grpc_method={:?}",
            state.active_tab().and_then(|t| match &t.draft.kind {
                funnel_domain::RequestKind::Grpc(g) => Some(format!("{}/{}", g.service, g.method)),
                _ => None,
            })
        ),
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
            "envs={:?}",
            state
                .envs
                .environments
                .iter()
                .map(|e| e.name.clone())
                .collect::<Vec<_>>()
        ),
        format!("unfilled={:?}", state.envs.unfilled()),
        format!(
            "variables={:?}",
            state.envs.variables.iter().map(|v| v.name.clone()).collect::<Vec<_>>()
        ),
        format!(
            "workspace={} git={:?}",
            state.workspace.path.display(),
            state.workspace.git
        ),
        format!(
            "toasts={:?}",
            state
                .toasts
                .iter()
                .map(|t| {
                    let mut s = t.title.clone();
                    if let Some(d) = &t.detail {
                        s = format!("{s} — {d}");
                    }
                    if t.undo.is_some() {
                        s.push_str(" [Undo]");
                    }
                    s
                })
                .collect::<Vec<_>>()
        ),
        format!(
            "toast_links={:?}",
            state
                .toasts
                .iter()
                .map(|t| t.links.iter().map(|l| l.0.clone()).collect::<Vec<_>>())
                .collect::<Vec<_>>()
        ),
        env_page_lines(state, ctx),
        tool_lines(state, ctx),
        format!(
            "panes={:?}",
            state.active_tab().map(|t| (t.view.http_pane, t.view.response_pane))
        ),
        format!(
            "console={:?} script_failed={:?}",
            state
                .active_tab()
                .map(|t| t
                    .view
                    .console
                    .iter()
                    .map(|l| format!("{} {:?} {} | {}", l.phase, l.kind, l.text, l.detail))
                    .collect::<Vec<_>>())
                .unwrap_or_default(),
            state
                .active_tab()
                .and_then(|t| t.view.script_failed.clone())
                .map(|f| (f.message, f.line, f.fill)),
        ),
        format!("history={}", state.history.entries.len()),
        format!("focus={:?}", state.env_view.focus_variable),
        format!(
            "labels={} {} {:?} {}",
            crate::platform::shortcut("K"),
            crate::platform::delete_key(),
            crate::platform::quit_item(),
            crate::platform::secret_store()
        ),
        format!("search={:?} tests_search={:?}", state.tree.search, state.tests.search),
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
    fn tree(nodes: &[funnel_domain::Node]) -> String {
        nodes
            .iter()
            .map(|n| match n {
                funnel_domain::Node::Request(r) => r.name.clone(),
                funnel_domain::Node::Folder(f) => format!("{}{{{}}}", f.name, tree(&f.children)),
            })
            .collect::<Vec<_>>()
            .join(", ")
    }
    fn closed(nodes: &[funnel_domain::Node], set: &std::collections::HashSet<String>, out: &mut Vec<String>) {
        for n in nodes {
            if let funnel_domain::Node::Folder(f) = n {
                if set.contains(&f.id.to_string()) {
                    out.push(f.name.clone());
                }
                closed(&f.children, set, out);
            }
        }
    }
    let mut collapsed = Vec::new();
    for c in &state.collections {
        // A folded collection shows as `[Name]`.
        if state.tree.collapsed.contains(&c.id.to_string()) {
            collapsed.push(format!("[{}]", c.name));
        }
        closed(&c.nodes, &state.tree.collapsed, &mut collapsed);
    }
    lines.push(format!("collapsed={collapsed:?}"));
    lines.push(format!("pane_split={:?}", state.settings.pane_split));
    lines.push(format!("update_state={:?}", state.update.state));
    lines.push(format!("update_blocked={}", state.update.blocked.is_some()));
    lines.push(format!(
        "update_latest=stable:{:?} beta:{:?}",
        state.update.latest.stable, state.update.latest.beta
    ));
    lines.push(format!(
        "update_release={:?}",
        state.update.release.as_ref().map(|r| r.version.clone())
    ));
    lines.push(format!(
        "update_settings=channel:{:?} auto_check:{} auto_download:{} skipped:{:?} installing:{:?} checked:{}",
        state.settings.update_channel,
        state.settings.update_auto_check,
        state.settings.update_auto_download,
        state.settings.update_skipped,
        state.settings.update_installing,
        state.settings.update_last_checked.is_some()
    ));
    lines.push(format!("update_waiting={}", state.update.restart_when_idle));
    lines.push(format!("app_version={}", crate::build_info::version()));
    let auth_missing = state.active_tab().map(|t| match &t.draft.kind {
        funnel_domain::RequestKind::Http(h) => crate::ui::views::common::missing_vars(&h.auth, &state.envs.scope()),
        _ => Vec::new(),
    });
    lines.push(format!("auth_missing={:?}", auth_missing.unwrap_or_default()));
    lines.push(format!(
        "status_shown={}",
        state.status.kind != crate::state::StatusKind::Busy || !state.progress_in_dialog()
    ));
    let divider = ctx.data(|d| d.get_temp::<f32>(egui::Id::new("pane_split").with("x")));
    lines.push(format!("divider_x={divider:?}"));
    let divider_y = ctx.data(|d| d.get_temp::<f32>(egui::Id::new("pane_split_below").with("y")));
    lines.push(format!("divider_y={divider_y:?}"));
    lines.push(format!(
        "examples={:?} selected_example={:?} example_tab={:?}",
        state
            .examples
            .values()
            .flatten()
            .map(|e| e.name.clone())
            .collect::<Vec<_>>(),
        state.tree.selected_example,
        state
            .active_tab()
            .and_then(|t| t.example.as_ref())
            .map(|e| e.view.example.name.clone())
    ));
    lines.push(format!(
        "tree_guide={:?}",
        ctx.data(|d| d.get_temp::<String>(egui::Id::new("tree_guide")))
    ));
    lines.push(format!(
        "banner_folded={:?}",
        state.active_tab().map(|t| t.view.banner_closed)
    ));
    lines.push(format!(
        "reopen_tabs={} closed_tabs={}",
        state.settings.reopen_tabs,
        state.closed_tabs.len()
    ));
    let sidebar = ctx.data_mut(|d| {
        d.get_persisted::<egui::containers::panel::PanelState>(egui::Id::new("sidebar"))
            .map(|p| p.rect)
    });
    lines.push(format!(
        "sidebar_width={:?} saved={:?} sidebar_right={:?}",
        sidebar.map(|r| r.width().round()),
        state.settings.sidebar_width,
        sidebar.map(|r| r.right().round())
    ));
    let button = |below: bool| {
        ctx.data(|d| d.get_temp::<egui::Pos2>(egui::Id::new(("layout_button", below))))
            .map(|p| format!("{:.0}:{:.0}", p.x, p.y))
    };
    lines.push(format!(
        "layout_buttons=right:{:?} below:{:?}",
        button(false),
        button(true)
    ));
    lines.push(format!(
        "response_below={} pane_split_below={:?}",
        state.settings.response_below, state.settings.pane_split_below
    ));
    lines.push(format!("popup_open={}", ctx.memory(|m| m.any_popup_open())));
    lines.push(format!(
        "terminal_open={} terminal_height={:?}\nterminal_last={:?}",
        state.tests.load.terminal_open,
        state.settings.terminal_height,
        ctx.data(|d| d.get_temp::<String>(egui::Id::new("terminal_last")))
    ));
    lines.push(format!(
        "load_command={}",
        state
            .tests
            .load
            .preview
            .as_ref()
            .map(|p| p.command.replace('\n', " ⏎ "))
            .unwrap_or_default()
    ));
    for c in &state.collections {
        lines.push(format!("tree {} = {}", c.name, tree(&c.nodes)));
    }
    lines.push(format!(
        "steps={:?}",
        state
            .tests
            .suites
            .iter()
            .flat_map(|s| s.steps.iter().map(|st| st.collection.to_string()[..8].to_string()))
            .collect::<Vec<_>>()
    ));
    lines.push(format!(
        "collection_ids={:?}",
        state
            .collections
            .iter()
            .map(|c| (c.name.clone(), c.id.to_string()[..8].to_string()))
            .collect::<Vec<_>>()
    ));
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
        lines.push(format!("req={}", request_summary(&t.draft)));
        let mut kind = t.draft.kind.clone();
        lines.push(format!(
            "kv_rows={:?}",
            kv_rows(&mut kind)
                .iter()
                .map(|r| format!("{}{}={}", if r.enabled { "" } else { "off:" }, r.key, r.value))
                .collect::<Vec<_>>()
        ));
        lines.push(format!(
            "kv_json={:?}",
            t.view.kv_json.as_ref().map(|j| j.error.clone())
        ));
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
    lines.push(format!("toast_area={:?}", toast_area));
    lines.push(format!(
        "tooltips={}",
        ctx.memory(|m| {
            let layers = m.areas().visible_layer_ids();
            layers.iter().filter(|l| l.order == egui::Order::Tooltip).count()
        })
    ));
    lines.push(format!(
        "toast_bottom={:?} screen_bottom={}",
        toast_bottom,
        ctx.screen_rect().bottom()
    ));
    lines.push(format!(
        "view_selected={:?}",
        ctx.data(|d| d.get_temp::<String>(egui::Id::new("view_selected")))
            .unwrap_or_default()
    ));
    lines.push(format!(
        "header_gap={:?}",
        ctx.data(|d| d.get_temp::<f32>(egui::Id::new("header_gap")))
    ));
    lines.push(format!(
        "history_sent={:?}",
        state.history.entries.first().map(|e| e.sent.headers.clone())
    ));
    lines.push(format!(
        "run_cases={:?}",
        state.tests.runs.first().map(|r| r
            .cases
            .iter()
            .map(|c| format!("{}#{} {:?} {}", c.step, c.iteration, c.outcome, c.status))
            .collect::<Vec<_>>())
    ));
    lines.push(format!("active_tab_visible={}", {
        let rects = ctx.data(|d| d.get_temp::<Vec<egui::Rect>>(egui::Id::new("tab_rects")));
        let strip = ctx.data(|d| d.get_temp::<egui::Rect>(egui::Id::new("tab_strip")));
        match (rects.zip(state.active).and_then(|(r, i)| r.get(i).copied()), strip) {
            (Some(r), Some(s)) => r.left() >= s.left() - 1.0 && r.right() <= s.right() + 1.0,
            _ => false,
        }
    }));
    lines.push(format!(
        "run_checks={:?}",
        state.tests.runs.first().map(|r| r
            .cases
            .iter()
            .flat_map(|c| c
                .assertions
                .iter()
                .map(move |a| format!("{}: {} {} {}", c.step, a.description, a.passed, a.actual)))
            .collect::<Vec<_>>())
    ));
    lines.push(format!(
        "run_errors={:?}",
        state
            .tests
            .runs
            .first()
            .map(|r| r.cases.iter().filter_map(|c| c.error.clone()).collect::<Vec<_>>())
    ));
    lines.push(format!(
        "save_rules={:?}",
        state.active_tab().map(|t| t
            .draft
            .captures
            .iter()
            .map(|r| format!("{}{}<-{}", if r.enabled { "" } else { "off:" }, r.variable, r.source()))
            .collect::<Vec<_>>())
    ));
    lines.push(format!(
        "variables_values={:?}",
        state.envs.active.map(|id| state
            .envs
            .variables
            .iter()
            .map(|v| format!("{}={}", v.name, v.value_in(id)))
            .collect::<Vec<_>>())
    ));
    let git = &state.git;
    lines.push(format!("git_installed={}", git.version.is_some()));
    lines.push(format!(
        "git_repo={} not_a_repo={} branch={:?} busy={:?}",
        git.snapshot.is_some(),
        git.not_a_repo,
        git.branch_label(),
        git.busy
    ));
    if let Some(r) = git.repo() {
        lines.push(format!(
            "git_remote={:?} upstream={:?} ahead={} behind={} head={:?}",
            r.remote.as_ref().map(|r| r.name.clone()),
            r.upstream,
            r.ahead,
            r.behind,
            r.head.as_ref().map(|h| (h.subject.clone(), h.pushed))
        ));
    }
    lines.push(format!(
        "git_identity={:?}",
        git.snapshot.as_ref().map(|s| s.identity.is_some())
    ));
    lines.push(format!(
        "git_changes={:?}",
        git.changes()
            .iter()
            .map(|c| format!(
                "{} {} {} | {}",
                c.item.kind.letter(),
                c.item.badge,
                c.item.name,
                c.item.summary
            ))
            .collect::<Vec<_>>()
    ));
    lines.push(format!(
        "git_selected={:?}",
        git.selected_change().map(|c| c.item.name.clone())
    ));
    lines.push(format!(
        "git_commits={:?}",
        git.commits
            .iter()
            .map(|c| (c.subject.clone(), c.pushed))
            .collect::<Vec<_>>()
    ));
    lines.push(format!(
        "git_commit_items={:?}",
        git.commit_changes
            .iter()
            .map(|c| format!("{} {} | {}", c.item.kind.letter(), c.item.name, c.item.summary))
            .collect::<Vec<_>>()
    ));
    lines.push(format!(
        "git_branches={:?}",
        git.branches
            .iter()
            .map(|b| format!(
                "{}{}{}",
                b.remote.as_deref().map(|r| format!("{r}/")).unwrap_or_default(),
                b.name,
                if b.current { "*" } else { "" }
            ))
            .collect::<Vec<_>>()
    ));
    lines.push(format!(
        "git_raw={}",
        git.raw_diff.as_ref().map_or(0, |(_, _, t)| t.lines().count())
    ));
    lines.push(format!("git_fetch_error={:?}", git.fetch_error));
    if let Some(r) = git.repo() {
        lines.push(format!(
            "git_flow published={} unpublished={} rejected={} queued={} incoming_by={:?} provider={:?} last_push={:?}",
            r.published,
            git.unpublished(),
            git.push_rejected,
            git.push_queued,
            r.incoming_by,
            git.provider().map(|p| p.name()),
            git.last_push.as_ref().map(|l| l.commit.subject.clone())
        ));
        lines.push(format!(
            "git_merge={:?}",
            git.merge.as_ref().map(|m| (
                m.files.iter().map(|f| f.path.clone()).collect::<Vec<_>>(),
                m.labels.iter().map(|(_, n)| n.clone()).collect::<Vec<_>>(),
                m.unresolved(),
                m.total(),
                m.files
                    .iter()
                    .flat_map(|f| f.conflicts().map(|c| c.context.clone()))
                    .collect::<Vec<_>>()
            ))
        ));
    }
    lines.push(format!(
        "git_card={:?} account={:?} blocked_remote={:?}",
        git.remote_repo()
            .map(|r| git.provider().map_or(r.path.clone(), |p| r.display_path(p))),
        git.remote_account().map(|a| format!("@{} {:?}", a.user, a.status)),
        git.repo().and_then(|r| r.remote.as_ref()).map(|r| r.url.clone())
    ));
    lines.push(format!(
        "git_message={:?} suggested={:?} auth={:?} can_sync={} disconnected={:?}",
        git.message,
        git.suggested,
        git.auth(),
        git.can_sync(),
        state
            .settings
            .git_disconnected
            .iter()
            .map(|d| d.last_remote.clone())
            .collect::<Vec<_>>()
    ));
    lines.push(format!(
        "recent={:?}",
        state
            .settings
            .recent_workspaces
            .iter()
            .map(|p| p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default())
            .collect::<Vec<_>>()
    ));
    lines.push(format!(
        "accounts={:?}",
        git.accounts
            .iter()
            .map(|a| format!("{} {:?} {}", a.key(), a.status, a.name))
            .collect::<Vec<_>>()
    ));
    let load = &state.tests.load;
    lines.push(format!(
        "load_tests={:?}",
        load.tests
            .iter()
            .map(|t| format!("{} stop={:?} c={} rate={:?}", t.name, t.stop, t.concurrency, t.rate))
            .collect::<Vec<_>>()
    ));
    // The latency the open report (or the live run) charts per second, and its limit.
    let report = load.report.and_then(|id| load.run(id)).map(|r| ("load_chart", r));
    let live = load
        .running
        .as_ref()
        .and_then(|r| r.live.as_ref())
        .map(|r| ("load_live_chart", r));
    for (name, run) in report.into_iter().chain(live) {
        let l = &run.config.limits;
        let charts: Vec<String> = run
            .summary
            .latency_timelines(l.p95_ms.map(f64::from), l.p99_ms.map(f64::from))
            .into_iter()
            .map(|(p, limit, _)| format!("p{p} limit={limit:?}"))
            .collect();
        lines.push(format!("{name}={}", charts.join(" + ")));
    }
    if let Some(t) = load.selected.and_then(|id| load.test(id)) {
        lines.push(format!(
            "load_config=pass_if={:?} data_file={:?}",
            t.limits.pass_if(),
            t.data_file
        ));
    }
    lines.push(format!(
        "load_selected={:?} report={} running={}",
        load.selected.and_then(|id| load.test(id)).map(|t| t.name.clone()),
        load.report.is_some(),
        load.running.is_some()
    ));
    lines.push(format!(
        "load_runs={:?}",
        load.runs
            .iter()
            .map(|r| format!(
                "{} #{} {} count={} failed={} statuses={:?}",
                r.name,
                r.number,
                r.headline(),
                r.summary.count,
                r.summary.failed,
                r.summary
                    .statuses
                    .iter()
                    .map(|s| (s.label.clone(), s.count))
                    .collect::<Vec<_>>()
            ))
            .collect::<Vec<_>>()
    ));
    lines.push(format!(
        "load_preview={:?}",
        load.preview.as_ref().map(|p| (
            p.target.clone(),
            p.host.clone(),
            p.problem.clone(),
            p.command.lines().next().map(str::to_string)
        ))
    ));
    if let Some(home) = std::env::var_os("FUNNEL_HOME") {
        let _ = std::fs::write(PathBuf::from(home).join("state.txt"), lines.join("\n"));
    }
}

/// `POST https://x | H: a=b; c=d | body: Json {...} | auth: Basic`.
fn request_summary(r: &funnel_domain::Request) -> String {
    match &r.kind {
        funnel_domain::RequestKind::Http(h) => format!(
            "{} {} | H: {} | body: {:?} {} | form: {} | auth: {:?}",
            h.method.as_str(),
            h.url,
            h.headers
                .iter()
                .map(|k| format!("{}={}", k.key, k.value))
                .collect::<Vec<_>>()
                .join("; "),
            h.body.kind,
            h.body
                .json
                .replace('\n', " ")
                .chars()
                .chain(h.body.raw.replace('\n', " ").chars())
                .collect::<String>(),
            h.body
                .multipart
                .iter()
                .map(|m| format!("{}={}{}", m.key, if m.is_file { "@" } else { "" }, m.value))
                .chain(h.body.form.iter().map(|f| format!("{}={}", f.key, f.value)))
                .collect::<Vec<_>>()
                .join("; "),
            h.auth
        ),
        other => format!("{other:?}").chars().take(200).collect(),
    }
}

/// The headers (REST) or metadata (gRPC) of a request.
fn kv_rows(kind: &mut funnel_domain::RequestKind) -> &mut Vec<funnel_domain::KeyValue> {
    match kind {
        funnel_domain::RequestKind::Http(h) => &mut h.headers,
        funnel_domain::RequestKind::Grpc(g) => &mut g.metadata,
        funnel_domain::RequestKind::WebSocket(w) => &mut w.headers,
    }
}

/// `mac-<size>.png` (artwork inset like macOS icons) and `win-<size>.png`
/// (full tile), all from `ui::brand`.
fn write_icons(dir: &std::path::Path) {
    let _ = std::fs::create_dir_all(dir);
    for (prefix, inset, sizes) in [
        ("mac", 0.1, &[16u32, 32, 64, 128, 256, 512, 1024][..]),
        ("win", 0.0, &[16, 24, 32, 48, 64, 128, 256][..]),
    ] {
        for &size in sizes {
            let rgba = crate::ui::brand::rasterize(size, inset);
            if let Some(img) = image::RgbaImage::from_raw(size, size, rgba) {
                let _ = img.save(dir.join(format!("{prefix}-{size}.png")));
            }
        }
    }
}

/// The Env page as the scripts check it: what's viewed and active, the To
/// fill counts, the rows (secrets as ••••), Used in, Quick look and Globals.
fn env_page_lines(state: &AppState, ctx: &egui::Context) -> String {
    use crate::state::EnvView;
    let view = crate::controller::viewed_env(state);
    let env = match view {
        EnvView::Env(id) => Some(id),
        EnvView::Globals => None,
    };
    let name = |id| state.envs.get(id).map(|e| e.name.clone()).unwrap_or_default();
    let rows: Vec<String> = match view {
        EnvView::Env(id) => state
            .envs
            .env_variables()
            .map(|v| (v, v.value_in(id).to_string()))
            .collect::<Vec<_>>(),
        EnvView::Globals => state.envs.global_variables().map(|v| (v, v.global.clone())).collect(),
    }
    .into_iter()
    .map(|(v, value)| {
        let shown = if v.secret && !value.is_empty() {
            "••••".to_string()
        } else {
            value
        };
        let mut s = format!("{}={}", v.name, shown);
        if v.secret {
            s.push_str(" (secret)");
        }
        if let Some(a) = env.and_then(|e| v.auto.get(&e)) {
            s.push_str(&format!(" (auto from {})", a.from));
        }
        s
    })
    .collect();
    let sidebar: Vec<String> = std::iter::once(format!("Globals:{}", state.envs.globals_to_fill().len()))
        .chain(
            state
                .envs
                .environments
                .iter()
                .map(|e| format!("{}:{}", e.name, state.envs.to_fill(e.id).len())),
        )
        .collect();
    let selected = state.env_view.selected.clone().unwrap_or_default();
    let used = crate::controller::variable_users(state, &selected);
    let empty = match view {
        EnvView::Env(id) => state.envs.to_fill(id).len(),
        EnvView::Globals => state.envs.globals_to_fill().len(),
    };
    let banner_closed = state.env_view.banner_closed.is_some();
    let banner_shown = empty > 0 && state.env_view.banner_closed != Some((view, empty));
    let q = state.env_view.search.trim().to_lowercase();
    let matches = rows.iter().filter(|r| r.to_lowercase().contains(&q)).count();
    let colors: Vec<String> = state
        .envs
        .environments
        .iter()
        .map(|e| format!("{}:{}", e.name, e.color))
        .collect();
    let quick = ctx.memory(|m| m.area_rect(egui::Id::new("quick_look"))).is_some() && state.env_view.quick_look;
    format!(
        "env_view={} active={:?} rows={:?} sidebar_to_fill={:?} selected={selected} used_in={:?} banner_closed={banner_closed} banner_shown={banner_shown} matches={matches} new_var={:?} colors={:?}\nquick_look={quick} protected={:?}",
        env.map_or("Globals".to_string(), name),
        state.envs.active_env().map(|e| e.name.clone()),
        rows,
        sidebar,
        used,
        state.env_view.new_var.as_ref().map(|d| (d.name.clone(), d.error.clone())),
        colors,
        state.envs.environments.iter().filter(|e| e.protected).map(|e| e.name.clone()).collect::<Vec<_>>(),
    )
}

fn tool_slot(name: &str) -> Option<crate::state::Slot> {
    use crate::state::Slot;
    Some(match name {
        "left" => Slot::Left,
        "right" => Slot::Right,
        "codec" => Slot::Codec,
        "decode" => Slot::Decode,
        "encode" => Slot::Encode,
        _ => return None,
    })
}

fn tool_of(slot: crate::state::Slot) -> crate::state::Tool {
    use crate::state::{Slot, Tool};
    match slot {
        Slot::Left | Slot::Right => Tool::TextDiff,
        Slot::Codec => Tool::Codec,
        Slot::Decode => Tool::Decode,
        Slot::Encode => Tool::Encode,
    }
}

/// Tools: each text (its start, when long), its name and banner, and what came of it.
fn tool_lines(state: &AppState, ctx: &egui::Context) -> String {
    use crate::state::{DiffItem, Input, Note};
    let t = &state.tools;
    let start = |s: &str| s.chars().take(400).collect::<String>();
    let note = |n: &Option<Note>| {
        n.as_ref().map(|n| {
            let link = n.action.as_ref().map_or("", |(l, _)| l.as_str());
            format!("{}: {} [{link}]", n.label, n.sentence)
        })
    };
    let input = |name: &str, i: &Input| {
        format!(
            "tool_{name}={:?}\ntool_{name}_len={}\ntool_{name}_name={:?}\ntool_{name}_note={:?}",
            start(&i.text),
            i.text.len(),
            i.name,
            note(&i.note)
        )
    };
    let result = t.diff.result.as_ref().map(|r| {
        format!(
            "changed={} added={} removed={} at={}/{} aligned={} folds={} rows={} same={:?}",
            r.comparison.changed,
            r.comparison.added,
            r.comparison.removed,
            r.at + 1,
            r.stops.len(),
            r.comparison.is_aligned(),
            r.items.iter().filter(|i| matches!(i, DiffItem::Fold(..))).count(),
            r.comparison.rows.len(),
            r.same
        )
    });
    let found = t.diff.result.as_ref().map(|r| start(&r.comparison.to_text()));
    let loaded = |l: &Option<crate::state::Loaded>| {
        l.as_ref().map(|l| {
            format!(
                "{:?} bytes={} size={:?} preview={}",
                l.kind,
                l.bytes.len(),
                l.size,
                l.preview.is_some()
            )
        })
    };
    let copied: Option<String> = ctx.data(|d| d.get_temp(egui::Id::new("tool_copied")));
    [
        format!("tool={:?} busy={} split={:?}", t.tool, t.is_busy(), t.split),
        format!(
            "tool_mode={:?} auto={} ignore_order={}",
            t.diff.mode, t.diff.auto_format, t.diff.ignore_order
        ),
        input("left", &t.diff.left),
        input("right", &t.diff.right),
        format!("tool_result={result:?}"),
        format!("tool_found={found:?}"),
        format!(
            "tool_marked={:?}",
            t.diff.result.as_ref().and_then(|r| r.marked_text()).map(|m| start(&m))
        ),
        input("codec", &t.codec.input),
        format!(
            "tool_codec_output={:?}\ntool_codec_decode={}\ntool_codec_result={:?}",
            start(&t.codec.output),
            t.codec.decode,
            note(&t.codec.note)
        ),
        input("decode", &t.decode.input),
        format!("tool_decoded={:?}", loaded(&t.decode.loaded)),
        format!("tool_decoded_as={:?} name={:?}", t.decode.kind(), t.decode.name),
        format!(
            "tool_encoded={:?} name={:?} note={:?}",
            loaded(&t.encode.loaded),
            t.encode.name,
            note(&t.encode.note)
        ),
        format!(
            "tool_output={:?} len={} lines={}",
            start(&t.encode.output),
            t.encode.output.len(),
            t.encode.output.lines().count()
        ),
        format!("tool_copied={copied:?}"),
    ]
    .join("\n")
}
