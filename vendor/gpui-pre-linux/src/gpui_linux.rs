#![cfg(any(target_os = "linux", target_os = "freebsd"))]
mod linux;

#[cfg(feature = "wayland")]
pub use linux::set_layer_keyboard_interactivity;
pub use linux::{current_platform, hide_cursor_until_mouse_moves, linux_platform, pressed_chord, replace_activation_token, show_cursor};
