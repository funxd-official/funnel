//! Work-area views, one per screen family.

pub mod about;
pub mod accounts;
pub mod common;
pub mod environments;
pub mod git;
pub mod grpc;
pub mod history;
pub mod http;
pub mod load;
pub mod merge;
pub mod report_export;
pub mod response;
pub mod save_env;
pub mod settings;
pub mod tests;
pub mod welcome;
pub mod ws;

use crate::actions::Action;
use crate::state::{AppState, Section};
use crate::ui::shell::tab_bar;
use crate::ui::theme::c;
use egui::Frame;
use funnel_domain::{EnvironmentSet, RequestKind, Settings};

/// Read-only context every request view needs.
pub struct Cx<'a> {
    pub envs: &'a EnvironmentSet,
    pub settings: &'a Settings,
    /// Newest first; the gRPC method picker lists recently sent methods.
    pub history: &'a [funnel_domain::HistoryEntry],
}

pub fn central(ctx: &egui::Context, state: &mut AppState, out: &mut Vec<Action>) {
    egui::CentralPanel::default()
        .frame(Frame::new().fill(c::MAIN))
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            match state.section {
                Section::Collections => {
                    if state.tabs.is_empty() {
                        welcome::show(ui, state, out);
                        return;
                    }
                    tab_bar::show(ui, state, out);
                    let AppState {
                        tabs,
                        active,
                        envs,
                        settings,
                        history,
                        ..
                    } = state;
                    let cx = Cx {
                        envs,
                        settings,
                        history: &history.entries,
                    };
                    if let Some(tab) = active.and_then(|i| tabs.get_mut(i)) {
                        match tab.draft.kind {
                            RequestKind::Http(_) => http::show(ui, tab, &cx, out),
                            RequestKind::Grpc(_) => grpc::show(ui, tab, &cx, out),
                            RequestKind::WebSocket(_) => ws::show(ui, tab, &cx, out),
                        }
                    }
                }
                Section::History => history::show(ui, state, out),
                Section::Env => environments::show(ui, state, out),
                Section::Settings => settings::show(ui, state, out),
                Section::Tests => tests::show(ui, state, out),
                Section::Git => git::show(ui, state, out),
            }
        });
}
