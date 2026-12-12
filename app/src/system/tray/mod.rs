//! System tray icon, the counterpart of Heroic's `tray_icon.ts`: recent
//! games, the favourites (a submenu, as in Playnite's), Show / Hide the
//! window, Quit. Runs on its own thread; every action
//! is sent to the UI as a [`TrayCmd`]. Linux has a StatusNotifierItem
//! (`sni.rs`), whose menu the bar draws; Windows an icon in the notification
//! area (`windows.rs`) whose menu Heronite draws itself (`menu_window.rs`).
//! Other systems have no icon, and the app behaves as if the tray were
//! missing.

#[cfg(any(target_os = "linux", windows))]
mod common;

#[cfg(target_os = "linux")]
mod sni;
#[cfg(target_os = "linux")]
pub use sni::{spawn, TrayHandle};

#[cfg(windows)]
mod game_icons;
#[cfg(windows)]
mod menu_window;
#[cfg(any(windows, test))]
mod placement;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use self::windows::{spawn, TrayHandle};
#[cfg(windows)]
pub use menu_window::{open as open_menu, TrayMenu};

#[cfg(not(any(target_os = "linux", windows)))]
mod unsupported;
#[cfg(not(any(target_os = "linux", windows)))]
pub use unsupported::{spawn, TrayHandle};

/// What the user asked for in the tray.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayCmd {
    /// Bring the window up (create it when it was closed to the tray).
    Show,
    /// Left click: hide when `exitToTray` and visible, else show.
    Toggle,
    Quit,
    /// Launch a recent or favourite game (`appName`; the runner is searched).
    Launch(String),
    /// Right click on Windows: show the menu, drawn by Heronite.
    #[cfg(windows)]
    Menu(std::sync::Arc<TrayMenu>),
}
