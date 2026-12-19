use anyhow::Result;
use serde_json::{json, Value};

use crate::json_store;
use crate::paths::AppPaths;

/// Volume steps offered in Settings.
pub const VOLUME_STEPS: [u8; 3] = [2, 5, 10];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Side {
    #[default]
    Left,
    Right,
}

impl Side {
    pub fn as_str(self) -> &'static str {
        match self {
            Side::Left => "left",
            Side::Right => "right",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "left" => Some(Side::Left),
            "right" => Some(Side::Right),
            _ => None,
        }
    }
}

/// The button held with Guide for a screenshot. Not ↑ / ↓ (the volume) nor
/// the triggers (many controllers report them as axes).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ChordButton {
    #[default]
    RB,
    LB,
    A,
    B,
    X,
    Y,
    Left,
    Right,
    Start,
    Select,
}

impl ChordButton {
    pub const ALL: [ChordButton; 10] = [
        ChordButton::RB,
        ChordButton::LB,
        ChordButton::A,
        ChordButton::B,
        ChordButton::X,
        ChordButton::Y,
        ChordButton::Left,
        ChordButton::Right,
        ChordButton::Start,
        ChordButton::Select,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ChordButton::RB => "RB",
            ChordButton::LB => "LB",
            ChordButton::A => "A",
            ChordButton::B => "B",
            ChordButton::X => "X",
            ChordButton::Y => "Y",
            ChordButton::Left => "Left",
            ChordButton::Right => "Right",
            ChordButton::Start => "Start",
            ChordButton::Select => "Select",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|b| b.as_str() == value)
    }
}

/// What on the controller opens the overlay (and is held for its shortcuts).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PadOpen {
    /// Guide (the Xbox / PS / Home button).
    Guide,
    /// Guide pressed twice in a row; held, it still makes the shortcuts.
    GuideTwice,
    /// Back + Start pressed together.
    BackStart,
    /// Both sticks pressed in together (L3 + R3).
    Sticks,
}

impl PadOpen {
    pub const ALL: [PadOpen; 4] = [PadOpen::Sticks, PadOpen::BackStart, PadOpen::Guide, PadOpen::GuideTwice];

    /// The ones this system reads, in the order Settings lists them. Linux
    /// reads Guide itself and keeps the game from seeing it; on Windows,
    /// Game Bar and Steam may want Guide, and Back + Start clashes with
    /// emulator hotkeys, hence the choice (and L3 + R3 first).
    pub fn offered() -> &'static [PadOpen] {
        if cfg!(windows) {
            &Self::ALL
        } else {
            &[PadOpen::Guide]
        }
    }

    /// The one used when none is saved.
    pub fn default_here() -> Self {
        Self::offered()[0]
    }

    /// This one if the system reads it, else [`Self::default_here`] (a
    /// choice copied from another system).
    pub fn resolved(self) -> Self {
        if Self::offered().contains(&self) {
            self
        } else {
            Self::default_here()
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            PadOpen::Guide => "guide",
            PadOpen::GuideTwice => "guideTwice",
            PadOpen::BackStart => "backStart",
            PadOpen::Sticks => "sticks",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|b| b.as_str() == value)
    }
}

/// The keyboard shortcut that opens the overlay unless changed.
pub const DEFAULT_KEYBOARD_ACCELERATOR: &str = if cfg!(windows) { "CommandOrControl+Shift+G" } else { "Super+G" };

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverlayPrefs {
    pub enabled: bool,
    /// As saved: use [`PadOpen::resolved`].
    pub pad_open: PadOpen,
    pub screenshot_shortcut: bool,
    pub screenshot_button: ChordButton,
    pub volume_shortcut: bool,
    pub moment_shortcut: bool,
    pub replay_shortcut: bool,
    pub volume_step: u8,
    pub side: Side,
    pub keyboard_shortcut: bool,
    pub keyboard_accelerator: String,
    pub without_game: bool,
}

impl Default for OverlayPrefs {
    fn default() -> Self {
        Self {
            enabled: false,
            pad_open: PadOpen::default_here(),
            screenshot_shortcut: true,
            screenshot_button: ChordButton::RB,
            volume_shortcut: true,
            moment_shortcut: true,
            replay_shortcut: true,
            volume_step: 5,
            side: Side::Left,
            keyboard_shortcut: true,
            keyboard_accelerator: DEFAULT_KEYBOARD_ACCELERATOR.into(),
            without_game: false,
        }
    }
}

impl OverlayPrefs {
    /// Loads the options; a missing or invalid file (or key) gives the defaults.
    pub fn load(paths: &AppPaths) -> Self {
        let value = json_store::read_value(&paths.overlay_prefs()).unwrap_or(Value::Null);
        let d = Self::default();
        let flag = |key: &str, default: bool| value.get(key).and_then(Value::as_bool).unwrap_or(default);
        let step = value
            .get("volumeStep")
            .and_then(Value::as_u64)
            .and_then(|n| VOLUME_STEPS.iter().copied().find(|s| u64::from(*s) == n))
            .unwrap_or(d.volume_step);
        Self {
            enabled: flag("enabled", d.enabled),
            pad_open: value.get("padOpen").and_then(Value::as_str).and_then(PadOpen::parse).unwrap_or(d.pad_open),
            screenshot_shortcut: flag("screenshotShortcut", d.screenshot_shortcut),
            screenshot_button: value
                .get("screenshotButton")
                .and_then(Value::as_str)
                .and_then(ChordButton::parse)
                .unwrap_or(d.screenshot_button),
            volume_shortcut: flag("volumeShortcut", d.volume_shortcut),
            moment_shortcut: flag("momentShortcut", d.moment_shortcut),
            replay_shortcut: flag("replayShortcut", d.replay_shortcut),
            volume_step: step,
            side: value.get("side").and_then(Value::as_str).and_then(Side::parse).unwrap_or(d.side),
            keyboard_shortcut: flag("keyboardShortcut", d.keyboard_shortcut),
            keyboard_accelerator: value
                .get("keyboardAccelerator")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|a| !a.is_empty())
                .map_or(d.keyboard_accelerator, str::to_string),
            without_game: flag("withoutGame", d.without_game),
        }
    }

    /// Writes the options atomically, keeping keys this struct does not model.
    pub fn save(&self, paths: &AppPaths) -> Result<()> {
        json_store::update_value(&paths.overlay_prefs(), |doc| {
            if !doc.is_object() {
                *doc = json!({});
            }
            doc["enabled"] = json!(self.enabled);
            doc["padOpen"] = json!(self.pad_open.as_str());
            doc["screenshotShortcut"] = json!(self.screenshot_shortcut);
            doc["screenshotButton"] = json!(self.screenshot_button.as_str());
            doc["volumeShortcut"] = json!(self.volume_shortcut);
            doc["momentShortcut"] = json!(self.moment_shortcut);
            doc["replayShortcut"] = json!(self.replay_shortcut);
            doc["volumeStep"] = json!(self.volume_step);
            doc["side"] = json!(self.side.as_str());
            doc["keyboardShortcut"] = json!(self.keyboard_shortcut);
            doc["keyboardAccelerator"] = json!(self.keyboard_accelerator);
            doc["withoutGame"] = json!(self.without_game);
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_shortcuts_are_not_replaced_by_the_platform_default() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::for_data(&crate::DataPaths::at(dir.path().join("heroic")));
        for accelerator in ["Super+G", "Ctrl+Shift+O", "CommandOrControl+Alt+G"] {
            let prefs = OverlayPrefs { keyboard_accelerator: accelerator.into(), ..OverlayPrefs::default() };
            prefs.save(&paths).unwrap();
            assert_eq!(OverlayPrefs::load(&paths).keyboard_accelerator, accelerator);
        }
    }

    #[test]
    fn the_controller_button_is_saved_and_a_foreign_one_falls_back() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::for_data(&crate::DataPaths::at(dir.path().join("heroic")));
        assert_eq!(OverlayPrefs::load(&paths).pad_open, PadOpen::default_here(), "nothing saved");
        for pad in PadOpen::ALL {
            OverlayPrefs { pad_open: pad, ..OverlayPrefs::default() }.save(&paths).unwrap();
            let loaded = OverlayPrefs::load(&paths).pad_open;
            assert_eq!(loaded, pad, "kept as saved, even when this system does not read it");
            assert!(PadOpen::offered().contains(&loaded.resolved()));
        }
        assert_eq!(PadOpen::Guide.resolved(), PadOpen::Guide, "every system reads Guide");
        if cfg!(windows) {
            assert_eq!(PadOpen::default_here(), PadOpen::Sticks, "not Back + Start: emulators use it");
        } else {
            assert_eq!(PadOpen::Sticks.resolved(), PadOpen::Guide);
        }
    }
}
