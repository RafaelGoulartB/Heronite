//! Blocking system and per-app audio controls. Call from a worker, not the UI.

#[cfg(not(windows))]
mod linux;
#[cfg(not(windows))]
pub use linux::*;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;

/// A playback stream's identity, valid across snapshot enumeration changes.
#[cfg(windows)]
pub type StreamId = heronite_platform::audio::SessionId;
#[cfg(not(windows))]
pub type StreamId = u32;

/// An output device (or an input one: [`AudioState::inputs`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Output {
    /// PulseAudio sink/source name, or Windows endpoint ID.
    pub name: String,
    pub description: String,
}

/// An app playing sound now (not the game): its streams together.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppAudio {
    pub name: String,
    pub binary: String,
    pub volume: u16,
    pub muted: bool,
    pub streams: Vec<StreamId>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AudioState {
    /// Volume of the default output, in percent (above 100 when boosted on Linux).
    pub volume: u16,
    pub muted: bool,
    pub outputs: Vec<Output>,
    pub default_output: Option<usize>,
    pub mic_muted: Option<bool>,
    pub inputs: Vec<Output>,
    pub default_input: Option<usize>,
    pub game_volume: Option<u16>,
    pub game_muted: bool,
    pub apps: Vec<AppAudio>,
}
