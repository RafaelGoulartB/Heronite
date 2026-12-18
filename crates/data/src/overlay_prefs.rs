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

/// The keyboard shortcut that opens the overlay unless changed.
pub const DEFAULT_KEYBOARD_ACCELERATOR: &str = if cfg!(windows) { "CommandOrControl+Shift+G" } else { "Super+G" };

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverlayPrefs {
    pub enabled: bool,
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
}
