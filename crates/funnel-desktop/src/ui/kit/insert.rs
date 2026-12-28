//! Generated values (`{{$guid}}`, a fixed UUID, the time) put into a text
//! field at its cursor: from a right-click, or the "UUID ▾" button.

use super::small_link;
use crate::ui::shell::menu;
use crate::ui::theme::c;
use egui::text::{CCursor, CCursorRange};
use egui::{Context, Id, Response, TextEdit, Ui};
use funnel_domain::variables::{new_uuid, DYNAMIC};

/// Where a [`code_editor`](super::code_editor) keeps the id of its text box.
pub(super) fn editor_key(salt: impl std::hash::Hash) -> Id {
    Id::new(("code-editor-id", salt))
}

/// Put `piece` at the cursor of the text box `id` (over its selection), or
/// at the end when it has none yet.
pub fn insert_at_cursor(ctx: &Context, id: Id, text: &mut String, piece: &str) {
    let mut state = TextEdit::load_state(ctx, id).unwrap_or_default();
    let len = text.chars().count();
    let (from, to) = state.cursor.char_range().map_or((len, len), |r| {
        let (a, b) = (r.primary.index.min(len), r.secondary.index.min(len));
        (a.min(b), a.max(b))
    });
    let byte = |n: usize| text.char_indices().nth(n).map_or(text.len(), |(i, _)| i);
    text.replace_range(byte(from)..byte(to), piece);
    let after = CCursor::new(from + piece.chars().count());
    state.cursor.set_char_range(Some(CCursorRange::one(after)));
    state.store(ctx, id);
}

/// [`insert_at_cursor`] for the code editor with this salt.
pub fn insert_in_editor(ctx: &Context, salt: impl std::hash::Hash, text: &mut String, piece: &str) {
    let id = ctx.data(|d| d.get_temp::<Id>(editor_key(salt)));
    insert_at_cursor(ctx, id.unwrap_or(Id::NULL), text, piece);
}

/// The rows of the menu; what was picked, ready to insert.
fn rows(ui: &mut Ui) -> Option<String> {
    ui.spacing_mut().item_spacing.y = 0.0;
    let mut picked = None;
    menu::heading(ui, "New value on every send");
    for (name, what) in DYNAMIC {
        // The same as $guid; it works, one of them is enough here.
        if name == "$randomUUID" {
            continue;
        }
        if menu::item(ui, &format!("{{{{{name}}}}}"), what, true) {
            picked = Some(format!("{{{{{name}}}}}"));
        }
    }
    menu::sep(ui);
    if menu::item(ui, "Generate UUID", "Fixed value", true) {
        picked = Some(new_uuid());
    }
    if picked.is_some() {
        ui.close_menu();
    }
    picked
}

/// Right-click on a text field: insert a generated value.
pub fn insert_menu(resp: &mut Response, text: &mut String) {
    let mut picked = None;
    resp.context_menu(|ui| picked = rows(ui));
    if let Some(piece) = picked {
        insert_at_cursor(&resp.ctx, resp.id, text, &piece);
        resp.mark_changed();
    }
}

/// "UUID ▾" for the code editor with this salt. True when text went in.
pub fn insert_button(ui: &mut Ui, salt: impl std::hash::Hash, text: &mut String) -> bool {
    let resp =
        small_link(ui, "UUID ▾", c::SOFT).on_hover_text("Insert a UUID, a time or a random number at the cursor");
    #[cfg(feature = "screenshot")]
    crate::debug::mark(ui.ctx(), "uuid", resp.rect);
    let popup = ui.make_persistent_id("insert_value");
    if resp.clicked() {
        ui.memory_mut(|m| m.toggle_popup(popup));
    }
    let mut picked = None;
    egui::popup_below_widget(ui, popup, &resp, egui::PopupCloseBehavior::CloseOnClick, |ui| {
        picked = rows(ui);
    });
    if let Some(piece) = &picked {
        insert_in_editor(ui.ctx(), salt, text, piece);
    }
    picked.is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_goes_in_at_the_cursor_or_over_the_selection() {
        let ctx = Context::default();
        let id = Id::new("field");
        let mut text = "né: ".to_string();
        insert_at_cursor(&ctx, id, &mut text, "A");
        assert_eq!(text, "né: A");
        let mut state = TextEdit::load_state(&ctx, id).unwrap();
        state
            .cursor
            .set_char_range(Some(CCursorRange::two(CCursor::new(4), CCursor::new(1))));
        state.store(&ctx, id);
        insert_at_cursor(&ctx, id, &mut text, "-");
        assert_eq!(text, "n-A");
        // A cursor left over from a longer text.
        let mut short = "x".to_string();
        insert_at_cursor(&ctx, id, &mut short, "y");
        assert_eq!(short, "xy");
    }
}
