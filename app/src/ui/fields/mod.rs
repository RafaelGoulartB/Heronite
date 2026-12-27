mod formatted;
mod hotkey;
mod input;
mod select;
mod tags;
mod text;

pub use formatted::formatted_field;
pub use hotkey::{hotkey_box, hotkey_press, needs_modifier_text, HotkeyPress};
pub use input::{
    choose_path, duration_field, input_box, input_box_with, new_input, new_textarea, on_commit, path_field, search_box, search_box_with,
    text_field, textarea_box,
};
pub use select::{select_field, select_menu_field, SelectOption};
pub use tags::{TagEvent, TagField};
pub use text::{field_label, labeled, meta_text, panel, paragraph};
