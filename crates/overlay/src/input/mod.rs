//! Controller input for the overlay.

// Unsupported systems use only the public input types.
#[cfg_attr(not(any(target_os = "linux", windows)), allow(dead_code))]
mod core;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(not(any(target_os = "linux", windows)))]
mod unsupported;
#[cfg(windows)]
mod windows;
#[cfg(any(windows, test))]
mod xinput;

pub use self::core::{Button, Event, Options, PadCombo, PadKey, PadOpen, CONSOLE_HOLD, DOUBLE_TAP};
#[cfg(target_os = "linux")]
pub use self::linux::{list_controllers, Watcher};
#[cfg(not(any(target_os = "linux", windows)))]
pub use self::unsupported::{list_controllers, Watcher};
#[cfg(windows)]
pub use self::windows::{list_controllers, SdlFeed, Watcher};

use std::path::PathBuf;

/// A connected controller.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Controller {
    pub name: String,
    pub id: ControllerId,
    pub bluetooth: Option<String>,
}

/// How the system names a controller.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ControllerId {
    /// Its evdev node (`/dev/input/event7`), on Linux.
    Evdev(PathBuf),
    /// Its XInput slot (below `heronite_platform::gamepad::CONTROLLER_COUNT`),
    /// on Windows.
    XInput(u32),
    /// On Windows, a controller XInput does not list (PlayStation, Switch,
    /// 8BitDo in D-input mode…), by its USB ids: SDL reads it for the
    /// overlay, and `heronite_platform::pad_battery` its battery.
    Hid { vendor: u16, product: u16 },
}
