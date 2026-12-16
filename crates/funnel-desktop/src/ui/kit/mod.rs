//! `ui::kit`: the reusable widgets every screen is built from (handoff §04).

mod banner;
mod buttons;
mod code;
mod controls;
mod empty;
pub mod icons;
mod layout;
mod table;
mod text;

pub use banner::{banner, BannerKind, BannerOutcome};
pub use buttons::{
    danger_button, danger_outline_button, link, link_within, primary_button, primary_button_enabled, secondary_button,
    sized_button, small_link,
};
pub use code::{
    code_editor, code_view, code_view_menu, highlight, highlight_inline, line_start, message_editor, numbered_editor,
    wrapped_editor, Lang, Place, LINE_HEIGHT,
};
pub use controls::{caret, checkbox, segmented, segmented_sized, tab_strip, toggle, TabItem};
pub use empty::empty_state;
pub use layout::{
    dashed_rect, field_label, focus_search, hline, input, input_with_vars, input_with_vars_keeping_breaks,
    search_input, setting_row, unit_input,
};
pub use table::{cell as table_cell, kv_table, KvColumns};
pub use text::{ago, badge, caption, elided, elided_job, mono, muted, pill, plural};
