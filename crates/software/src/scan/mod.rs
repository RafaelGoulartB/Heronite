//! Reading the system's menu.

#[cfg(windows)]
mod start_menu;
#[cfg(windows)]
mod uninstall;
#[cfg(windows)]
pub(crate) use start_menu::candidates;

#[cfg(any(not(windows), test))]
mod desktop_entries;
#[cfg(not(windows))]
pub(crate) use desktop_entries::candidates;
