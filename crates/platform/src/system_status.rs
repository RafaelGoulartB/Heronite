//! The computer's battery, network and Bluetooth as they are now, for the
//! status icons of console mode.

#[cfg(any(target_os = "linux", test))]
mod linux;
#[cfg(windows)]
mod windows;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SystemStatus {
    /// `None` on a computer without one.
    pub battery: Option<Battery>,
    /// `None` when the system does not say.
    pub network: Option<Network>,
    /// `None` without an adapter, or with it turned off.
    pub bluetooth: Option<Bluetooth>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Battery {
    pub percent: u8,
    /// Plugged in, a full battery too.
    pub charging: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Network {
    Offline,
    Wired,
    /// With its signal in percent, when the system says it.
    Wifi(Option<u8>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bluetooth {
    /// Turned on, with nothing connected.
    On,
    Connected,
}

/// Reads all of it. Blocking for some milliseconds: off the UI thread.
pub fn read() -> SystemStatus {
    #[cfg(windows)]
    return windows::read();
    #[cfg(target_os = "linux")]
    return linux::read(std::path::Path::new("/"));
    #[cfg(not(any(windows, target_os = "linux")))]
    SystemStatus::default()
}
