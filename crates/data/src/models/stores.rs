//! Heroic core files that Collection reads.

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::Extra;
use crate::num::JsNum;

// store/timestamp.json  (Heroic core: playtime, keyed by appName)
pub type TimestampFile = IndexMap<String, TimestampEntry>;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimestampEntry {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_played: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_played: Option<String>,
    #[serde(default)]
    pub total_played: JsNum,
    #[serde(flatten)]
    pub extra: Extra,
}

/// In a `store/timestamp.json` entry: the seconds the game ran in the
/// background during sessions tracked here, left out of `totalPlayed` (play
/// time counted only with the game's window focused). A store counts those
/// seconds as play, so its total is compared without them.
pub const AWAY_SECONDS_KEY: &str = "awaySeconds";

impl TimestampEntry {
    /// The minutes behind [`AWAY_SECONDS_KEY`].
    pub fn away_minutes(&self) -> f64 {
        away_minutes(self.extra.get(AWAY_SECONDS_KEY))
    }
}

/// The minutes of an [`AWAY_SECONDS_KEY`] value; 0 for anything else.
pub fn away_minutes(seconds: Option<&Value>) -> f64 {
    seconds.and_then(Value::as_f64).filter(|s| s.is_finite() && *s > 0.0).unwrap_or(0.0) / 60.0
}

/// A store's count of a game's play time (minutes), without the time the
/// game ran in the background during sessions tracked here.
pub fn store_minutes_played(store_minutes: u64, away_minutes: f64) -> u64 {
    (store_minutes as f64 - away_minutes).floor().max(0.0) as u64
}

// store/config.json  (Heroic core; only the parts Collection uses)
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreConfigFile {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub all_tiles_in_color: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub games: Option<ConfigGames>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settings: Option<Map<String, Value>>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigGames {
    #[serde(default)]
    pub recent: Vec<GameRef>,
    #[serde(default)]
    pub hidden: Vec<GameRef>,
    #[serde(default)]
    pub favourites: Vec<GameRef>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GameRef {
    pub app_name: String,
    #[serde(default)]
    pub title: String,
    #[serde(flatten)]
    pub extra: Extra,
}

// Heroic GameInfo (sideload_apps/library.json, store_cache/*_library.json)
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SideloadLibraryFile {
    #[serde(default)]
    pub games: Vec<GameInfo>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// `store_cache/legendary_library.json` / `nile_library.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StoreLibraryFile {
    #[serde(default)]
    pub library: Vec<GameInfo>,
    #[serde(default)]
    pub games: Vec<GameInfo>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// Heroic's GameInfo. Snake_case keys are Heroic's own naming.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GameInfo {
    pub runner: String,
    pub app_name: String,
    #[serde(default)]
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub art_cover: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub art_square: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub art_background: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub art_logo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub developer: Option<String>,
    #[serde(default)]
    pub is_installed: bool,
    #[serde(default)]
    pub install: InstallInfo,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_linux_native: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra: Option<Value>,
    /// When the account got the game (bought or claimed), as an RFC 3339
    /// instant, from the stores that tell it (Epic, GOG, itch.io, Steam). A
    /// Steam entry's comes from `steam_owned` at load.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acquired: Option<String>,
    #[serde(flatten)]
    pub rest: Extra,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct InstallInfo {
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "super::lenient::opt_string")]
    pub executable: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "super::lenient::opt_string")]
    pub platform: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "super::lenient::opt_bool")]
    pub is_dlc: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "super::lenient::opt_string")]
    pub install_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "super::lenient::opt_string")]
    pub install_size: Option<String>,
    #[serde(flatten)]
    pub rest: Extra,
}

/// `GameInfo::rest`: the folders of an itch.io game's other installed files (its `install` is the one Play starts).
pub const OTHER_INSTALLS: &str = "heroniteOtherInstalls";

/// `InstallInfo::rest`: the copy is the itch app's, which is chosen to start it (`heronite_launch::itch_launcher::Mark`).
pub const ITCH_APP: &str = "itchApp";

impl GameInfo {
    /// The folders of the game's other installs, see [`OTHER_INSTALLS`].
    pub fn other_installs(&self) -> Vec<&str> {
        self.rest.get(OTHER_INSTALLS).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect()
    }
}

/// Collection's key for a game across overlay stores: `"runner:appName"`.
pub fn game_key(runner: &str, app_name: &str) -> String {
    format!("{runner}:{app_name}")
}

// store/game-overrides.json  (Heroic core: custom title/art per appName)
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GameOverridesFile {
    #[serde(default)]
    pub overrides: IndexMap<String, GameOverride>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// Heroic's `GameInfo.overrides`, attached in memory by the frontend.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct GameOverride {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub art_cover: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub art_square: Option<String>,
    #[serde(flatten)]
    pub extra: Extra,
}

// gog_store/installed.json, zoom_store/installed.json
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct InstalledGamesFile {
    #[serde(default)]
    pub installed: Vec<InstalledGame>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// Heroic's `InstalledInfo`; becomes `GameInfo.install` for GOG/Zoom games.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledGame {
    #[serde(default, deserialize_with = "super::lenient::string")]
    pub app_name: String,
    #[serde(flatten)]
    pub info: InstallInfo,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stores_count_leaves_out_the_time_in_the_background() {
        let entry: TimestampEntry = serde_json::from_str(r#"{"totalPlayed": 100, "awaySeconds": 1830}"#).unwrap();
        assert_eq!(entry.away_minutes(), 30.5);
        assert_eq!(store_minutes_played(130, entry.away_minutes()), 99);
        assert_eq!(store_minutes_played(20, entry.away_minutes()), 0, "never below zero");
        assert_eq!(TimestampEntry::default().away_minutes(), 0.0);
        assert_eq!(away_minutes(Some(&serde_json::json!("soon"))), 0.0);
        assert_eq!(away_minutes(Some(&serde_json::json!(-5))), 0.0);
        assert_eq!(store_minutes_played(130, 0.0), 130);
        assert_eq!(serde_json::to_value(&entry).unwrap()["awaySeconds"], 1830);
    }
}
