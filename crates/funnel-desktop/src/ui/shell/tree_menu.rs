//! Right-click menu for the collections tree. The same menu opens from the
//! `⋯` button on a hovered row, so it can be found without right-clicking.
//!
//! Layout rule: create actions first, then edit actions, then the
//! destructive one alone at the bottom in the danger colour.

use super::menu;
use crate::actions::{Action, NewKind};
use crate::state::{DeleteTarget, RenameTarget};
use crate::ui::theme::{c, font, shortcut};
use egui::{vec2, Align2, Rect, RichText, Sense, Ui};
use funnel_domain::testing::SuiteId;
use funnel_domain::{CollectionId, FolderId, RequestId};

#[derive(Clone, Copy)]
pub enum Target {
    /// Empty space under the tree.
    Background,
    Collection(CollectionId),
    Folder(CollectionId, FolderId),
    Request(CollectionId, RequestId),
}

/// Test suites a request can be added to, as `(id, name)`.
pub type Suites<'a> = &'a [(SuiteId, String)];

pub fn show(ui: &mut Ui, target: Target, suites: Suites, out: &mut Vec<Action>) {
    ui.spacing_mut().item_spacing.y = 0.0;
    ui.set_min_width(236.0);
    match target {
        Target::Background => {
            menu::heading(ui, "Create");
            if menu::item(ui, "New HTTP request", &shortcut("N"), true) {
                out.push(Action::NewHttp);
            }
            if menu::item(ui, "New WebSocket", "", true) {
                out.push(Action::NewWebSocket);
            }
            if menu::item(ui, "New collection", "", true) {
                out.push(Action::NewCollection);
            }
            menu::sep(ui);
            if menu::item(ui, "Import…", &shortcut("I"), true) {
                out.push(Action::OpenImport(Vec::new()));
            }
        }
        Target::Collection(collection) => {
            create(ui, collection, None, out);
            menu::sep(ui);
            if menu::item(ui, "Import into this collection…", "", true) {
                out.push(Action::ImportInto(collection));
            }
            if menu::item(ui, "Rename…", "", true) {
                out.push(Action::AskRename(RenameTarget::Collection(collection)));
            }
            menu::sep(ui);
            if menu::danger_item(ui, "Delete collection…", "") {
                out.push(Action::AskDelete(DeleteTarget::Collection(collection)));
            }
        }
        Target::Folder(collection, id) => {
            create(ui, collection, Some(id), out);
            menu::sep(ui);
            if menu::item(ui, "Rename…", "", true) {
                out.push(Action::AskRename(RenameTarget::Folder { collection, id }));
            }
            menu::sep(ui);
            if menu::danger_item(ui, "Delete folder…", "") {
                out.push(Action::AskDelete(DeleteTarget::Folder { collection, id }));
            }
        }
        Target::Request(collection, id) => {
            if menu::item(ui, "Open in new tab", "", true) {
                out.push(Action::OpenRequest {
                    collection,
                    request: id,
                    preview: false,
                });
            }
            if menu::item(ui, "Duplicate", &shortcut("D"), true) {
                out.push(Action::Duplicate { collection, id });
            }
            if menu::item(ui, "Rename…", "F2", true) {
                out.push(Action::AskRename(RenameTarget::Request { collection, id }));
            }
            menu::sep(ui);
            ui.menu_button(
                RichText::new("Add to test").font(font::sans(font::BODY)).color(c::TEXT),
                |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for (suite, name) in suites {
                        if menu::item(ui, name, "", true) {
                            out.push(Action::AddToSuite {
                                collection,
                                request: id,
                                suite: Some(*suite),
                            });
                        }
                    }
                    if !suites.is_empty() {
                        menu::sep(ui);
                    }
                    if menu::item(ui, "New test with this request", "", true) {
                        out.push(Action::AddToSuite {
                            collection,
                            request: id,
                            suite: None,
                        });
                    }
                },
            );
            menu::sep(ui);
            if menu::danger_item(ui, "Delete…", crate::ui::theme::delete_key()) {
                out.push(Action::AskDelete(DeleteTarget::Request { collection, id }));
            }
        }
    }
}

/// "New … here" rows for a collection or folder.
fn create(ui: &mut Ui, collection: CollectionId, folder: Option<FolderId>, out: &mut Vec<Action>) {
    menu::heading(
        ui,
        if folder.is_some() {
            "Add to this folder"
        } else {
            "Add to this collection"
        },
    );
    for (label, kind) in [
        ("New HTTP request", NewKind::Http),
        ("New WebSocket", NewKind::WebSocket),
        ("New folder", NewKind::Folder),
    ] {
        if menu::item(ui, label, "", true) {
            out.push(Action::NewIn {
                collection,
                folder,
                kind,
            });
        }
    }
    if menu::item(ui, "gRPC from a server or .proto…", "", true) {
        out.push(Action::ImportInto(collection));
    }
}

/// `⋯` at the right end of a row, shown while the row is hovered or its
/// menu is open. Clicking it opens the same menu as a right-click.
pub fn more_button(ui: &mut Ui, row: Rect, target: Target, suites: Suites, out: &mut Vec<Action>) {
    let popup = ui.id().with(("row_menu", row.min.y as i32, row.min.x as i32));
    let open = ui.memory(|m| m.is_popup_open(popup));
    if !open && !ui.rect_contains_pointer(row) {
        return;
    }
    let rect = Rect::from_center_size(row.right_center() - vec2(16.0, 0.0), vec2(22.0, 20.0));
    let resp = ui
        .interact(rect, popup.with("btn"), Sense::click())
        .on_hover_text("More actions (or right-click)")
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.hovered() || open {
        ui.painter().rect_filled(rect, 3, c::LINE);
    }
    ui.painter()
        .text(rect.center(), Align2::CENTER_CENTER, "⋯", font::sans(13.0), c::SOFT);
    if resp.clicked() {
        ui.memory_mut(|m| m.toggle_popup(popup));
    }
    egui::popup_below_widget(ui, popup, &resp, egui::PopupCloseBehavior::CloseOnClick, |ui| {
        show(ui, target, suites, out);
    });
}
