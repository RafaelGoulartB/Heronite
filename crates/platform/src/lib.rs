//! What differs between operating systems.

pub mod desktop_entry;
pub mod dirs;
pub mod disks;
pub mod features;
pub mod flatpak;
pub mod flatpak_app;
pub mod fs;
pub mod locale;
pub mod net;
pub mod packages;
pub mod process;
pub mod sandbox;
pub mod scoop;
pub mod secret;
pub mod shell;
pub mod system_status;
pub mod winpath;

#[cfg(target_os = "linux")]
pub mod gamemode;

#[cfg(windows)]
pub mod apps_folder;
#[cfg(windows)]
pub mod audio;
#[cfg(windows)]
mod com;
#[cfg(windows)]
pub mod controllers;
#[cfg(windows)]
pub mod gamepad;
#[cfg(windows)]
pub mod gpu_adapters;
#[cfg(windows)]
pub mod hid;
#[cfg(windows)]
pub mod known_folders;
#[cfg(windows)]
pub mod media;
#[cfg(windows)]
pub mod overlay_window;
#[cfg(windows)]
pub mod pad_battery;
#[cfg(windows)]
pub mod power;
#[cfg(windows)]
pub mod registry;
#[cfg(windows)]
pub mod shortcut;
#[cfg(windows)]
pub mod system;
#[cfg(windows)]
pub mod tray;
#[cfg(windows)]
pub mod window_focus;

pub use features::{supported, Feature};
