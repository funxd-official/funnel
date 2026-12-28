//! `ui::kit`: the reusable widgets every screen is built from (handoff §04).

mod banner;
mod buttons;
mod code;
mod controls;
mod empty;
pub mod icons;
mod insert;
mod layout;
mod table;
mod text;
mod variable_tip;

pub use banner::{banner, BannerKind, BannerOutcome};
pub use buttons::{
    danger_button, danger_outline_button, link, primary_button, primary_button_enabled, secondary_button, sized_button,
    small_link,
};
pub use code::{code_editor, code_view, code_view_menu, highlight_inline, message_editor, Lang};
pub use controls::{caret, checkbox, segmented, segmented_sized, tab_strip, toggle, TabItem};
pub use empty::empty_state;
pub use insert::{insert_button, insert_in_editor};
pub use layout::{
    dashed_rect, field_label, focus_search, hline, input, input_with_vars, password_input, search_input, setting_row,
    unit_input,
};
pub use table::{cell as table_cell, kv_table, KvColumns};
pub use text::{ago, badge, caption, elided, elided_job, mono, muted, pill, plural};
pub use variable_tip::{track_variables, variables_frame};
