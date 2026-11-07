//! Save Response for Funnel (screens 06.8–06.12).
//!
//! - **Save as example**: request + response snapshot, stored next to the
//!   request, shown as "e.g." rows in the sidebar, opened in its own tab.
//! - **Save response to file**: body as received (REST) or the decoded
//!   message as JSON (gRPC).
//!
//! Wiring, once per response panel:
//!
//! ```ignore
//! if let Some(action) = ui::save_response_menu(ui, tab.live.as_ref()) {
//!     let live = tab.live.as_ref().unwrap();
//!     match action {
//!         ui::SaveAction::SaveAsExample => {
//!             let ex = store::save_as_example(&tab.request_file, tab.request_snapshot(), live.snapshot.clone())?;
//!             sidebar.select_example(&tab.request_file, &ex.id);
//!             dock.open_tab(Tab::Example(ui::ExampleEditor::new(ex)));
//!         }
//!         ui::SaveAction::SaveToFile => {
//!             if let Some(path) = ui::pick_save_path(live) {
//!                 export::save_to(&path, live)?;
//!                 toast.info(format!("Saved to {}", path.display()));
//!             }
//!         }
//!     }
//! }
//! ```

pub mod export;
pub mod model;
pub mod naming;
pub mod script;
pub mod store;
#[cfg(feature = "ui")]
pub mod ui;
