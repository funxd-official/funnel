use crate::actions::Action;
use crate::controller::Controller;
use crate::state::{AppState, DeleteTarget, RenameTarget, Section, SettingsPage, Tool, ToolAction, ToolsState};
use crate::ui::{dialogs, shell, views};
use egui::{Key, KeyboardShortcut, Modifiers};

pub struct FunnelApp {
    state: AppState,
    controller: Controller,
    zoom: f32,
    /// The window had focus last frame (coming back re-reads Git).
    focused: bool,
    /// A Control-click is being held (macOS).
    control_click: bool,
    #[cfg(feature = "screenshot")]
    shot: crate::debug::Screenshot,
}

impl FunnelApp {
    pub fn new(state: AppState, controller: Controller) -> Self {
        Self {
            state,
            controller,
            zoom: 0.0,
            focused: true,
            control_click: false,
            #[cfg(feature = "screenshot")]
            shot: crate::debug::Screenshot::from_env(),
        }
    }
}

impl eframe::App for FunnelApp {
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        #[cfg(feature = "screenshot")]
        self.shot.inject(raw_input);
        if crate::platform::is_mac() {
            crate::platform::control_click(raw_input, &mut self.control_click);
        }
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.controller.tick(&mut self.state);
        // Closing the window (red button, Alt+F4 by the system) while a merge
        // holds unsaved edits: say so once; a second close leaves.
        // (Scripted screenshot runs close themselves when done.)
        let scripted = cfg!(feature = "screenshot");
        if !scripted && ctx.input(|i| i.viewport().close_requested()) && !self.controller.may_quit(&mut self.state) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        // `zoom()`, not `ui_scale` as it is saved: a size out of range stops the app.
        let zoom = self.state.settings.zoom();
        if self.zoom != zoom {
            self.zoom = zoom;
            ctx.set_zoom_factor(self.zoom);
        }

        let mut out = Vec::new();
        // Back from the terminal or an editor: files may have changed.
        let focused = ctx.input(|i| i.focused);
        if focused && !self.focused {
            out.push(Action::GitRefresh);
        }
        self.focused = focused;
        #[cfg(feature = "screenshot")]
        self.shot.script(ctx, &mut self.state, &mut out);
        shortcuts(ctx, &self.state, &mut out);
        dropped_files(ctx, &self.state, &mut out);

        // Minimized on Windows the window is 0 × 0: the views can't be laid
        // out in that (egui panics on a negative width). The work above and
        // below goes on, only the drawing waits.
        if ctx.screen_rect().size().min_elem() > 64.0 {
            shell::title_bar::show(ctx, &self.state, &mut out);
            shell::status_bar::show(ctx, &self.state, &mut out);
            shell::rail::show(ctx, &self.state, &mut out);
            shell::sidebar::show(ctx, &mut self.state, &mut out);
            views::central(ctx, &mut self.state, &mut out);
            shell::quick_look::show(ctx, &mut self.state, &mut out);
            dialogs::show(ctx, &mut self.state, &mut self.controller, &mut out);
            dialogs::toasts::show(ctx, &self.state, &mut out);
            if crate::platform::draws_window_controls() {
                shell::window_frame::frame(ctx);
            }
        }

        for action in out {
            self.controller.dispatch(&mut self.state, action, ctx);
        }
        #[cfg(feature = "screenshot")]
        {
            let place = format!(
                "{:?}{}",
                self.state.section,
                if self.state.dialog.is_some() { " + dialog" } else { "" }
            );
            crate::overlap::check(ctx, &place);
            self.shot.capture(ctx);
        }
    }

    /// Nothing outside the panels should ever show; match the work area.
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        egui::Rgba::from(crate::ui::theme::c::MAIN).to_array()
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // Exiting waits for Git work still running; don't wait on a stuck one.
        funnel_infrastructure::stop_quiet_git_on_exit();
        self.controller.before_exit(&mut self.state);
    }
}

fn shortcuts(ctx: &egui::Context, state: &AppState, out: &mut Vec<Action>) {
    let cmd = |key| KeyboardShortcut::new(Modifiers::COMMAND, key);
    let tab = state.active_tab().map(|t| t.id);
    let esc_is_free =
        !state.env_view.quick_look && !ctx.memory(|m| m.any_popup_open()) && !egui::DragAndDrop::has_any_payload(ctx);
    ctx.input_mut(|i| {
        if state.dialog.is_some() {
            return; // dialogs handle their own keys
        }
        if state.section == Section::Tools {
            tool_shortcuts(i, &state.tools, out);
        }
        if state.section == Section::Git && i.consume_shortcut(&cmd(Key::Enter)) {
            out.push(Action::GitCommit { push: false });
        }
        if state.section == Section::Tests && i.consume_shortcut(&cmd(Key::Enter)) {
            if let Some(id) = state.tests.load.selected {
                if state.tests.load.running.is_none() {
                    out.push(Action::RunLoadTest(id));
                }
            } else if let Some(id) = state.tests.selected.filter(|_| state.tests.running.is_none()) {
                out.push(Action::RunSuite(id));
            }
        }
        if i.consume_shortcut(&cmd(Key::Enter)) && state.section == Section::Collections {
            if let Some(t) = tab {
                let live_ws = state.active_tab().is_some_and(|t| t.view.ws.conn.is_some());
                out.push(if live_ws { Action::WsSend(t) } else { Action::Send(t) });
            }
        }
        if i.consume_shortcut(&cmd(Key::K)) {
            out.push(Action::OpenPalette);
        }
        if i.consume_shortcut(&cmd(Key::P)) {
            out.push(Action::FocusSearch);
        }
        // ⇧⌘E before ⌘E, which would also take it.
        if let Some(run) = state.open_report() {
            if i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND | Modifiers::SHIFT, Key::E)) {
                out.push(Action::ExportReport(run, crate::actions::ReportFormat::Pdf));
            }
        }
        if i.consume_shortcut(&cmd(Key::E)) {
            out.push(Action::CycleEnv);
        }
        if i.consume_shortcut(&cmd(Key::N)) {
            out.push(Action::NewHttp);
        }
        if i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND | Modifiers::SHIFT, Key::T)) {
            out.push(Action::ReopenClosedTab);
        }
        if i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND | Modifiers::SHIFT, Key::O)) {
            out.push(Action::OpenFromGit);
        }
        if i.consume_shortcut(&cmd(Key::I)) {
            out.push(Action::OpenImport(Vec::new()));
        }
        if i.consume_shortcut(&cmd(Key::S)) {
            out.push(Action::SaveNow);
        }
        if i.consume_shortcut(&cmd(Key::Comma)) {
            out.push(Action::OpenSettings(SettingsPage::Requests));
        }
        if i.consume_shortcut(&cmd(Key::Q)) {
            out.push(Action::Quit);
        }
        // Funnel draws its own title bar on Windows, so Alt+F4 is ours to handle.
        if crate::platform::is_windows() && i.consume_shortcut(&KeyboardShortcut::new(Modifiers::ALT, Key::F4)) {
            out.push(Action::Quit);
        }
        if i.consume_shortcut(&cmd(Key::W)) {
            if let Some(idx) = state.active.filter(|_| state.section == Section::Collections) {
                out.push(Action::CloseTab(idx));
            }
        }
        if let Some((collection, id)) = selected_request(state).filter(|_| state.section == Section::Collections) {
            if i.consume_shortcut(&cmd(Key::D)) {
                out.push(Action::Duplicate { collection, id });
            }
        }
        if state.toasts.iter().any(|t| t.undo.is_some()) && i.consume_shortcut(&cmd(Key::Z)) {
            out.push(Action::Undo);
        }
        // Esc cancels the request only where it is in sight and nothing else
        // is open for Esc to close (Quick look, a menu, a row being dragged).
        if i.key_pressed(Key::Escape) && state.section == Section::Collections && esc_is_free {
            if let Some(t) = state.active_tab().filter(|t| t.is_sending()) {
                out.push(Action::Cancel(t.id));
            }
        }
    });

    // Plain keys only when no text field has focus.
    if ctx.memory(|m| m.focused().is_none()) {
        let (question, delete, rename) = ctx.input(|i| {
            let q = i.events.iter().any(|e| matches!(e, egui::Event::Text(t) if t == "?"));
            let d = i.key_pressed(Key::Backspace) || i.key_pressed(Key::Delete);
            (q, d, i.key_pressed(Key::F2))
        });
        if question && state.dialog.is_none() {
            out.push(Action::OpenShortcuts);
        }
        if state.dialog.is_none() && state.section == Section::Collections {
            if let Some((request, id)) = state.tree.selected_example.clone() {
                if delete {
                    out.push(Action::DeleteExample {
                        request,
                        id: id.clone(),
                    });
                }
                if rename {
                    out.push(Action::AskRename(RenameTarget::Example { request, id }));
                }
            } else if let Some((collection, id)) = selected_request(state) {
                if delete {
                    out.push(Action::AskDelete(DeleteTarget::Request { collection, id }));
                }
                if rename {
                    out.push(Action::AskRename(RenameTarget::Request { collection, id }));
                }
            }
        }
    }
}

/// The request selected in the tree, with its collection.
fn selected_request(state: &AppState) -> Option<(funnel_domain::CollectionId, funnel_domain::RequestId)> {
    let rid = state.tree.selected?;
    let c = state.collections.iter().find(|c| c.find_request(rid).is_some())?;
    Some((c.id, rid))
}

fn tool_shortcuts(i: &mut egui::InputState, tools: &ToolsState, out: &mut Vec<Action>) {
    let mut push = |action| out.push(Action::Tool(action));
    let cmd = |key| KeyboardShortcut::new(Modifiers::COMMAND, key);
    let shift = |key| KeyboardShortcut::new(Modifiers::COMMAND | Modifiers::SHIFT, key);
    let plain = |key| KeyboardShortcut::new(Modifiers::NONE, key);
    let diff = tools.tool == Tool::TextDiff;
    // Taken in every tool: ⌘↵ must not send the request behind this page.
    if i.consume_shortcut(&cmd(Key::Enter)) && diff {
        push(match tools.diff.result {
            Some(_) => ToolAction::Edit,
            None => ToolAction::Compare,
        });
    }
    if i.consume_shortcut(&shift(Key::R)) {
        push(ToolAction::CopyResult);
    }
    if diff {
        // ⇧F7 before F7, which would also take it.
        if i.consume_shortcut(&KeyboardShortcut::new(Modifiers::SHIFT, Key::F7)) {
            push(ToolAction::Step(-1));
        }
        if i.consume_shortcut(&plain(Key::F7)) {
            push(ToolAction::Step(1));
        }
        if i.consume_shortcut(&shift(Key::F)) && tools.diff.result.is_none() {
            push(ToolAction::Format);
        }
    }
    if (diff || tools.tool == Tool::Codec) && i.consume_shortcut(&plain(Key::F6)) {
        push(ToolAction::Swap);
    }
    if tools.tool == Tool::Decode && tools.decode.loaded.is_some() && i.consume_shortcut(&cmd(Key::S)) {
        push(ToolAction::Save);
    }
    if tools.is_busy() && i.key_pressed(Key::Escape) {
        push(ToolAction::Cancel);
    }
}

fn dropped_files(ctx: &egui::Context, state: &AppState, out: &mut Vec<Action>) {
    let files: Vec<_> = ctx.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect());
    if files.is_empty() {
        return;
    }
    if state.section == Section::Tools && state.dialog.is_none() {
        out.push(Action::Tool(ToolAction::Drop(files)));
    } else {
        out.push(Action::OpenImport(files));
    }
}
