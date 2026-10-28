//! Git: planned for v2 (see the release plan). It shows the empty-state
//! pattern and says honestly what works today.

use crate::actions::Action;
use crate::state::AppState;
use crate::ui::kit::{empty_state, icons::Icon};
use egui::Ui;

pub fn git(ui: &mut Ui, state: &AppState, out: &mut Vec<Action>) {
    let _ = state;
    ui.add_space(ui.available_height() * 0.3);
    let (primary, _) = empty_state(
        ui,
        Icon::Git,
        "Connect a Git repository",
        "Collections are saved as YAML in your workspace folder, and secrets are never written there. Use git from a terminal today; the Git panel arrives in v2.",
        Some("Open workspace folder"),
        None,
    );
    if primary {
        out.push(Action::OpenDataFolder);
    }
}
