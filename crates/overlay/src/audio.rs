//! Blocking system and per-app audio controls. Call from a worker, not the UI.

use heronite_data::audio_prefs::{Channel, Device, Role};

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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Level {
    /// Percent, possibly boosted above 100 on Linux.
    pub volume: u16,
    pub muted: bool,
}

/// A playback or recording device. An endpoint can be listed even when
/// its volume control is unavailable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Output {
    /// PulseAudio sink/source name, or Windows endpoint ID.
    pub name: String,
    pub description: String,
    pub level: Option<Level>,
    /// The source a recorder reads for this output on Linux.
    pub monitor: Option<String>,
}

/// An app's playing streams together.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppAudio {
    pub name: String,
    pub binary: String,
    pub level: Level,
    pub streams: Vec<StreamId>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AudioState {
    pub outputs: Vec<Output>,
    pub default_output: Option<usize>,
    pub inputs: Vec<Output>,
    pub default_input: Option<usize>,
    pub game: Option<Level>,
    pub apps: Vec<AppAudio>,
}

impl AudioState {
    pub fn device(&self, id: &Device) -> Option<&Output> {
        let list = if id.is_input() { &self.inputs } else { &self.outputs };
        list.iter().find(|d| d.name == id.name())
    }

    /// An explicit choice never falls through to a different device.
    pub fn assigned(&self, channel: &Channel) -> Option<Device> {
        channel.assigned().or_else(|| match channel.role {
            Role::System => Some(Device::Output(self.outputs.get(self.default_output?)?.name.clone())),
            Role::Microphone => Some(Device::Input(self.inputs.get(self.default_input?)?.name.clone())),
            _ => None,
        })
    }

    pub fn microphone(&self) -> Option<&Output> {
        self.inputs.get(self.default_input?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pinned_output_never_follows_the_default_or_a_reused_index() {
        let output = |id: &str| Output { name: id.into(), description: "Headset".into(), level: Some(Level::default()), monitor: None };
        let mut a = AudioState { outputs: vec![output("media"), output("game")], default_output: Some(0), ..Default::default() };
        let mut channel = Channel::new(Role::System);
        assert_eq!(a.assigned(&channel), Some(Device::Output("media".into())));
        channel.device = Some("game".into());
        a.outputs.reverse();
        a.default_output = Some(1);
        let pinned = a.assigned(&channel).unwrap();
        assert_eq!(a.device(&pinned), Some(&a.outputs[0]));
        a.outputs.remove(0);
        a.default_output = Some(0);
        assert!(a.device(&a.assigned(&channel).unwrap()).is_none());
        a.outputs.push(output("game"));
        assert_eq!(a.device(&a.assigned(&channel).unwrap()), Some(&a.outputs[1]));
        assert!(a.device(&Device::Input("game".into())).is_none());
    }
}
