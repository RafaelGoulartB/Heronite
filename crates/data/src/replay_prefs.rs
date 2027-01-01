use std::collections::BTreeMap;

use anyhow::Result;
use serde_json::{json, Value};

use crate::audio_prefs::Track;
use crate::json_store;
use crate::paths::AppPaths;

/// Lengths offered in Settings, in seconds.
pub const SECONDS: [u32; 5] = [15, 30, 60, 120, 300];
/// Frame rates offered in Settings.
pub const FPS: [u32; 2] = [30, 60];
/// Margins for a save from the panel offered in Settings, in seconds.
pub const PANEL_MARGINS: [u32; 3] = [0, 5, 10];

macro_rules! named {
    ($(#[$m:meta])* $name:ident { $($(#[$vm:meta])* $v:ident = $s:literal),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum $name { $($(#[$vm])* $v),+ }

        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$v),+];

            pub fn as_str(self) -> &'static str {
                match self { $($name::$v => $s),+ }
            }

            pub fn parse(value: &str) -> Option<Self> {
                Self::ALL.iter().copied().find(|v| v.as_str() == value)
            }
        }
    };
}

named!(
    Quality { Low = "low", Balanced = "balanced", High = "high" }
);

named!(
    /// The largest video recorded: a bigger screen is scaled down to fit.
    Resolution { Native = "native", P1440 = "1440p", P1080 = "1080p", P720 = "720p" }
);

named!(
    /// H.264 plays everywhere; HEVC and AV1 give the same picture in fewer bytes.
    Codec { H264 = "h264", Hevc = "hevc", Av1 = "av1" }
);

named!(
    Encoder {
        Auto = "auto",
        Vulkan = "vulkan",
        /// NVENC on NVIDIA, VA-API on AMD and Intel.
        Native = "native",
    }
);

named!(
    Storage {
        Ram = "ram",
        Disk = "disk",
    }
);

named!(
    Audio {
        /// Only the game's streams: no chat, music or notifications.
        Game = "game",
        All = "all",
        Off = "none",
        Custom = "custom",
    }
);

impl Resolution {
    /// The box the video must fit in (`None` = the screen's own size).
    pub fn limit(self) -> Option<(u32, u32)> {
        match self {
            Resolution::Native => None,
            Resolution::P1440 => Some((2560, 1440)),
            Resolution::P1080 => Some((1920, 1080)),
            Resolution::P720 => Some((1280, 720)),
        }
    }
}

/// How a replay is recorded, for every game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    pub seconds: u32,
    pub quality: Quality,
    pub fps: u32,
    pub resolution: Resolution,
    pub codec: Codec,
    pub encoder: Encoder,
    pub storage: Storage,
    pub panel_margin: u32,
    pub audio: Audio,
    pub microphone: bool,
    /// Explicit devices only. Kept when switching back to simple audio.
    pub tracks: Vec<Track>,
    /// Connector name; empty = the monitor the game is on.
    pub monitor: String,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            seconds: 30,
            quality: Quality::Balanced,
            fps: 60,
            resolution: Resolution::P1440,
            codec: Codec::Hevc,
            encoder: Encoder::Auto,
            storage: Storage::Ram,
            panel_margin: 5,
            audio: Audio::Game,
            microphone: false,
            tracks: Vec::new(),
            monitor: String::new(),
        }
    }
}

impl Options {
    pub fn reset_audio(&mut self) {
        let defaults = Self::default();
        self.audio = defaults.audio;
        self.microphone = defaults.microphone;
        self.tracks = defaults.tracks;
    }

    fn from_value(value: &Value) -> Self {
        let d = Self::default();
        let text = |key: &str| value.get(key).and_then(Value::as_str);
        let number = |key: &str, allowed: &[u32], default: u32| {
            value.get(key).and_then(Value::as_u64).and_then(|n| allowed.iter().copied().find(|a| u64::from(*a) == n)).unwrap_or(default)
        };
        Self {
            seconds: number("seconds", &SECONDS, d.seconds),
            quality: text("quality").and_then(Quality::parse).unwrap_or(d.quality),
            fps: number("fps", &FPS, d.fps),
            resolution: text("resolution").and_then(Resolution::parse).unwrap_or(d.resolution),
            codec: text("codec").and_then(Codec::parse).unwrap_or(d.codec),
            encoder: text("encoder").and_then(Encoder::parse).unwrap_or(d.encoder),
            storage: text("storage").and_then(Storage::parse).unwrap_or(d.storage),
            panel_margin: number("panelMargin", &PANEL_MARGINS, d.panel_margin),
            audio: text("audio").and_then(Audio::parse).unwrap_or(d.audio),
            // An invalid custom mix stays custom and fails validation at launch.
            // Falling back to automatic could record unrelated audio.
            tracks: serde_json::from_value(value["tracks"].clone()).unwrap_or_default(),
            microphone: value.get("microphone").and_then(Value::as_bool).unwrap_or(d.microphone),
            monitor: text("monitor").map(str::trim).unwrap_or_default().to_string(),
        }
    }

    fn write(&self, doc: &mut Value) {
        doc["seconds"] = json!(self.seconds);
        doc["quality"] = json!(self.quality.as_str());
        doc["fps"] = json!(self.fps);
        doc["resolution"] = json!(self.resolution.as_str());
        doc["codec"] = json!(self.codec.as_str());
        doc["encoder"] = json!(self.encoder.as_str());
        doc["storage"] = json!(self.storage.as_str());
        doc["panelMargin"] = json!(self.panel_margin);
        doc["audio"] = json!(self.audio.as_str());
        doc["microphone"] = json!(self.microphone);
        doc["tracks"] = json!(self.tracks);
        doc["monitor"] = json!(self.monitor);
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReplayPrefs {
    pub enabled: bool,
    pub options: Options,
    pub games: BTreeMap<String, bool>,
    pub keyboard_accelerator: String,
}

impl ReplayPrefs {
    /// Loads the options; a missing or invalid file (or key) gives the defaults.
    pub fn load(paths: &AppPaths) -> Self {
        let value = json_store::read_value(&paths.replay_prefs()).unwrap_or(Value::Null);
        let games = value
            .get("games")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .filter_map(|(key, on)| Some((key.clone(), on.as_bool()?)))
            .collect();
        let keyboard_accelerator = value.get("keyboardShortcut").and_then(Value::as_str).map(str::trim).unwrap_or_default().to_string();
        Self {
            enabled: value.get("enabled").and_then(Value::as_bool).unwrap_or(false),
            options: Options::from_value(&value),
            games,
            keyboard_accelerator,
        }
    }

    /// Writes the options atomically, keeping keys this struct does not model.
    pub fn save(&self, paths: &AppPaths) -> Result<()> {
        json_store::update_value(&paths.replay_prefs(), |doc| {
            if !doc.is_object() {
                *doc = json!({});
            }
            doc["enabled"] = json!(self.enabled);
            self.options.write(doc);
            doc["games"] = json!(self.games);
            doc["keyboardShortcut"] = json!(self.keyboard_accelerator);
            Ok(())
        })
    }

    /// The game's own switch: `None` follows `enabled`.
    pub fn game(&self, key: &str) -> Option<bool> {
        self.games.get(key).copied()
    }

    pub fn set_game(&mut self, key: &str, on: Option<bool>) {
        match on {
            Some(on) => self.games.insert(key.to_string(), on),
            None => self.games.remove(key),
        };
    }

    /// Whether the replay runs for the game `key` (`None`: no game known).
    pub fn enabled_for(&self, key: Option<&str>) -> bool {
        key.and_then(|k| self.game(k)).unwrap_or(self.enabled)
    }

    /// Whether some game could record: the switch is on, or a game has it on.
    pub fn any_enabled(&self) -> bool {
        self.enabled || self.games.values().any(|on| *on)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths() -> (tempfile::TempDir, AppPaths) {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::for_data(&crate::DataPaths::at(dir.path().join("heroic")));
        std::fs::create_dir_all(paths.replay_prefs().parent().unwrap()).unwrap();
        (dir, paths)
    }

    #[test]
    fn reset_audio_restores_game_sound_even_after_removing_the_last_track() {
        let mut options = Options { seconds: 120, quality: Quality::High, audio: Audio::Custom, microphone: true, ..Options::default() };
        let expected = Options { seconds: 120, quality: Quality::High, ..Options::default() };
        options.reset_audio();
        assert_eq!(options, expected);

        options.audio = Audio::Custom;
        options.tracks.push(Track { name: "Voice".into(), sources: vec![crate::audio_prefs::Device::Input("mic".into())] });
        options.reset_audio();
        assert_eq!(options, expected);
    }

    #[test]
    fn malformed_custom_tracks_cannot_enable_automatic_audio() {
        let (_dir, paths) = paths();
        std::fs::write(paths.replay_prefs(), r#"{"audio":"custom","tracks":[{"sources":[{"bad":"device"}]}]}"#).unwrap();
        let prefs = ReplayPrefs::load(&paths);
        assert_eq!(prefs.options.audio, Audio::Custom);
        assert!(prefs.options.tracks.is_empty());
    }

    #[test]
    fn defaults_round_trip_and_lenient_load() {
        let (_dir, paths) = paths();
        let d = ReplayPrefs::load(&paths);
        assert_eq!(d, ReplayPrefs::default());
        assert!(!d.enabled, "the replay is off until the user turns it on");
        assert_eq!(d.options.seconds, 30);
        assert_eq!(d.options.resolution, Resolution::P1440, "4K and ultrawide screens are scaled down");
        assert_eq!(d.options.codec, Codec::Hevc);
        assert_eq!(d.options.panel_margin, 5);
        assert_eq!(d.keyboard_accelerator, "", "no keyboard shortcut until the user sets one");

        std::fs::write(
            paths.replay_prefs(),
            r#"{"enabled": "yes", "seconds": 45, "fps": 144, "quality": "max", "codec": "vp9", "encoder": "cpu",
                "storage": "tape", "panelMargin": 7, "audio": "mic", "other": 1, "games": {"a": {}, "b": 3}}"#,
        )
        .unwrap();
        assert_eq!(ReplayPrefs::load(&paths), ReplayPrefs::default());

        let mut p = ReplayPrefs {
            enabled: true,
            options: Options {
                seconds: 120,
                quality: Quality::High,
                fps: 30,
                resolution: Resolution::P1080,
                codec: Codec::Av1,
                encoder: Encoder::Vulkan,
                storage: Storage::Disk,
                panel_margin: 0,
                audio: Audio::All,
                microphone: true,
                tracks: vec![Track { name: "Game".into(), sources: vec![crate::audio_prefs::Device::Output("game".into())] }],
                monitor: "DP-1".into(),
            },
            games: BTreeMap::new(),
            keyboard_accelerator: "CommandOrControl+Shift+R".into(),
        };
        p.set_game("legendary_a", Some(false));
        p.set_game("gog_b", Some(true));
        p.save(&paths).unwrap();
        assert_eq!(ReplayPrefs::load(&paths), p);
        assert_eq!(json_store::read_value(&paths.replay_prefs()).unwrap()["other"], 1);
    }
}
