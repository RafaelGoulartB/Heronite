//! Mixer assignments are local to the machine. Store endpoint names (Core
//! Audio IDs on Windows), never the position a device had in a snapshot.
use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Device {
    Output(String),
    Input(String),
}

impl Device {
    pub fn name(&self) -> &str {
        match self {
            Self::Output(name) | Self::Input(name) => name,
        }
    }

    pub fn is_input(&self) -> bool {
        matches!(self, Self::Input(_))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Role {
    System,
    Game,
    Chat,
    Media,
    Microphone,
    Other,
}

impl Role {
    pub const ALL: [Self; 6] = [Self::System, Self::Game, Self::Chat, Self::Media, Self::Microphone, Self::Other];

    /// Only these roles can follow the OS or the running game.
    pub fn automatic(self) -> bool {
        matches!(self, Self::System | Self::Game | Self::Microphone)
    }

    pub fn device(self, name: String) -> Device {
        if self == Self::Microphone {
            Device::Input(name)
        } else {
            Device::Output(name)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Channel {
    pub role: Role,
    /// Empty uses the localized role, including after a language change.
    #[serde(default)]
    pub name: String,
    /// None follows the role when possible, otherwise stays unassigned.
    pub device: Option<String>,
}

impl Channel {
    pub fn new(role: Role) -> Self {
        Self { role, name: String::new(), device: None }
    }

    pub fn assigned(&self) -> Option<Device> {
        self.device.clone().map(|name| self.role.device(name))
    }
}

/// The overlay's Audio tab has room for eight volume rows. Pinned channels
/// take priority over the transient list of playing applications.
pub const MAX_CHANNELS: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MixerPrefs {
    pub channels: Vec<Channel>,
    pub show_apps: bool,
    pub hidden_apps: BTreeSet<String>,
}

impl Default for MixerPrefs {
    fn default() -> Self {
        Self { channels: vec![Channel::new(Role::System), Channel::new(Role::Game)], show_apps: true, hidden_apps: BTreeSet::new() }
    }
}

impl MixerPrefs {
    pub(crate) fn read(value: &serde_json::Value) -> Self {
        let mut mixer: Self = serde_json::from_value(value.clone()).unwrap_or_default();
        mixer.channels.truncate(MAX_CHANNELS);
        mixer
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct Track {
    #[serde(default)]
    pub name: String,
    pub sources: Vec<Device>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{overlay_prefs::OverlayPrefs, AppPaths, DataPaths};

    #[test]
    fn a_mixer_remembers_its_named_devices_and_hidden_apps() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::for_data(&DataPaths::at(dir.path().join("games")));
        let mut prefs = OverlayPrefs::load(&paths);
        assert_eq!(prefs.mixer, MixerPrefs::default());
        let mixer = &mut prefs.mixer;
        mixer.channels[1].device = Some("Arctis_Game".into());
        mixer.channels.push(Channel { role: Role::Microphone, name: "Desk".into(), device: Some("mic1".into()) });
        mixer.channels.swap(0, 2);
        mixer.hidden_apps.insert("Player".into());
        prefs.save(&paths).unwrap();
        let loaded = OverlayPrefs::load(&paths);
        assert_eq!(loaded, prefs);
        assert_eq!(loaded.mixer.channels[0].assigned(), Some(Device::Input("mic1".into())));
        assert_eq!(loaded.mixer.channels[1].assigned(), Some(Device::Output("Arctis_Game".into())));
    }
}
