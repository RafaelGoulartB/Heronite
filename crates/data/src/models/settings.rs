//! `local_library/settings.json`.

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

use super::Extra;
use crate::num::JsNum;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CollectionSettingsFile {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup: Option<BackupSettings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ludusavi: Option<LudusaviSettings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saves: Option<SavesSettings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grey_uninstalled_games: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background: Option<BackgroundSettings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub screenshots: Option<ScreenshotsSettings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<MetadataSettings>,
    /// Size cap of the downloaded art and its resized copies, in MB (0 = no cap).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_cache_limit_mb: Option<u32>,
    /// Size of the store videos kept so they start at once, in MB (0 = none).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video_cache_limit_mb: Option<u32>,
    /// The focused game's first trailer plays by itself, without sound.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video_autoplay: Option<bool>,
    /// What "Store media" shows: `"both"`, `"videos"` or `"screenshots"`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub store_media_kinds: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub read_steam_library: Option<bool>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupSettings {
    #[serde(default)]
    pub folder: String,
    /// 'daily' | 'weekly' | 'monthly' | 'never' (only "Back up now").
    #[serde(default)]
    pub interval: String,
    /// How many backups the folder keeps, newest first (0 = all; `None` = 10).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keep: Option<u32>,
    /// Optional parts left out of new backups (`settings`, `art`, `logins`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_backup_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_backup_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// The old `ludusavi` section of `settings.json` (read once to carry its
/// settings over into `saves`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LudusaviSettings {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub use_installed_config: bool,
    #[serde(default)]
    pub binary_path: String,
    #[serde(default)]
    pub backup_path: String,
    #[serde(default)]
    pub format: String,
    #[serde(default)]
    pub compression: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub restore_paths: Vec<String>,
    /// Full backups kept per game (1..=255); `None` = Ludusavi's own setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full_limit: Option<u8>,
    /// Differential backups kept per full one (0..=255); `None` = Ludusavi's own setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub differential_limit: Option<u8>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub auto_backup_off: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub auto_backup_on: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub notify_only_on_failure: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interval_minutes: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_backup_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_backup_game: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_backup_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// The three states of the in-app save backup engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SavesMode {
    /// Back up automatically after play (and while playing when an interval is set).
    #[default]
    Auto,
    /// Only backups the user asks for.
    Manual,
    /// No new backups; old ones stay listed and restorable.
    Off,
}

impl SavesMode {
    pub fn parse(value: &str) -> Self {
        match value {
            "manual" => Self::Manual,
            "off" => Self::Off,
            _ => Self::Auto,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Manual => "manual",
            Self::Off => "off",
        }
    }
}

/// A place a game keeps saves, inside a root resolved for the game.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavesPath {
    /// `prefix`, `install`, `userdata`, `home` or `absolute`.
    #[serde(default)]
    pub root: String,
    /// Subpath inside the root (empty = the whole root), or the full path for `absolute`.
    #[serde(default)]
    pub path: String,
    #[serde(flatten)]
    pub extra: Extra,
}

/// The configured save locations of one game.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavesGamePaths {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<SavesPath>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// A save location learned from the files a game changed while it ran.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LearnedSavePath {
    /// `prefix`, `install`, `userdata`, `home` or `absolute`.
    #[serde(default)]
    pub root: String,
    /// Subpath inside the root (a folder or a file), or the full path for `absolute`.
    #[serde(default)]
    pub path: String,
    /// Sessions whose snapshot diff changed files under this location.
    #[serde(default)]
    pub sessions: u32,
    /// ISO time of the last session that changed files here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen: Option<String>,
    /// An engine feature (Unity, Unreal, ...) proved this location.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub verified: bool,
    #[serde(flatten)]
    pub extra: Extra,
}

/// The in-app save backup engine's settings (`local_library/settings.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SavesSettings {
    /// `auto` | `manual` | `off`.
    pub mode: String,
    /// Backup folder; empty = the old Ludusavi config's, then `<data>/saves`.
    pub backup_path: String,
    /// Games whose automatic backups are turned off (`runner:appName`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub auto_backup_off: Vec<String>,
    /// Games backed up automatically even in `manual` mode.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub auto_backup_on: Vec<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub notify_only_on_failure: bool,
    /// Minutes between backups while a game runs; `None` = off.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interval_minutes: Option<u32>,
    /// Extra folders searched read-only for backups (old formats included).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub restore_paths: Vec<String>,
    /// Watch the game's folders in real time while it runs to learn save
    /// locations (inotify); off = only the before/after snapshot is compared.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub realtime_learning: bool,
    /// Per-game save locations (`runner:appName` -> paths).
    #[serde(skip_serializing_if = "IndexMap::is_empty")]
    pub game_paths: IndexMap<String, SavesGamePaths>,
    /// Per-game save locations learned from snapshot diffs (`runner:appName` -> paths).
    #[serde(skip_serializing_if = "IndexMap::is_empty")]
    pub learned: IndexMap<String, Vec<LearnedSavePath>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_backup_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_backup_game: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_backup_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(flatten)]
    pub extra: Extra,
}

impl Default for SavesSettings {
    fn default() -> Self {
        Self {
            mode: "auto".into(),
            backup_path: String::new(),
            auto_backup_off: Vec::new(),
            auto_backup_on: Vec::new(),
            notify_only_on_failure: false,
            interval_minutes: None,
            restore_paths: Vec::new(),
            realtime_learning: true,
            game_paths: IndexMap::new(),
            learned: IndexMap::new(),
            last_backup_at: None,
            last_backup_game: None,
            last_backup_path: None,
            last_error: None,
            extra: Extra::new(),
        }
    }
}

impl SavesSettings {
    pub fn mode(&self) -> SavesMode {
        SavesMode::parse(&self.mode)
    }

    /// This game's own automatic-backup override: `Some(true)` = always on,
    /// `Some(false)` = always off, `None` = follow `mode`.
    pub fn auto_backup_override(&self, runner: &str, app_name: &str) -> Option<bool> {
        let key = super::game_key(runner, app_name);
        if self.auto_backup_off.contains(&key) {
            Some(false)
        } else if self.auto_backup_on.contains(&key) {
            Some(true)
        } else {
            None
        }
    }

    /// Whether a session of this game ends with a backup.
    pub fn auto_backup_for(&self, runner: &str, app_name: &str) -> bool {
        match self.mode() {
            SavesMode::Off => false,
            SavesMode::Auto => self.auto_backup_override(runner, app_name).unwrap_or(true),
            SavesMode::Manual => self.auto_backup_override(runner, app_name) == Some(true),
        }
    }

    /// Whether automatic backups can run for at least one game.
    pub fn any_auto_backup(&self) -> bool {
        match self.mode() {
            SavesMode::Off => false,
            SavesMode::Auto => true,
            SavesMode::Manual => !self.auto_backup_on.is_empty(),
        }
    }

    /// Whether manual backups are allowed at all.
    pub fn manual_backup_allowed(&self) -> bool {
        self.mode() != SavesMode::Off
    }

    /// Time between backups while this game runs, when it gets any.
    pub fn periodic_interval_for(&self, runner: &str, app_name: &str) -> Option<std::time::Duration> {
        let minutes = self.interval_minutes.filter(|m| *m > 0)?;
        self.auto_backup_for(runner, app_name).then(|| std::time::Duration::from_secs(u64::from(minutes) * 60))
    }

    /// The save locations configured for a game, if any.
    pub fn game_paths_for(&self, runner: &str, app_name: &str) -> Option<&SavesGamePaths> {
        self.game_paths.get(&super::game_key(runner, app_name))
    }

    /// The save locations learned for a game.
    pub fn learned_for(&self, runner: &str, app_name: &str) -> &[LearnedSavePath] {
        self.learned.get(&super::game_key(runner, app_name)).map(Vec::as_slice).unwrap_or(&[])
    }

    /// A learned location is used automatically after two sessions or when an
    /// engine feature proved it.
    pub fn learned_active(entry: &LearnedSavePath) -> bool {
        entry.sessions >= 2 || entry.verified
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BackgroundSettings {
    pub enabled: bool,
    pub blur: JsNum,
    pub dimming: JsNum,
    pub saturation: JsNum,
    pub scrim: JsNum,
    #[serde(flatten)]
    pub extra: Extra,
}

impl Default for BackgroundSettings {
    fn default() -> Self {
        Self { enabled: true, blur: JsNum(10.0), dimming: JsNum(16.0), saturation: JsNum(90.0), scrim: JsNum(95.0), extra: Extra::new() }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenshotsSettings {
    #[serde(default)]
    pub folder: String,
    #[serde(default = "default_cache_limit")]
    pub cache_limit_mb: JsNum,
    #[serde(default)]
    pub capture_enabled: bool,
    #[serde(default)]
    pub capture_accelerator: String,
    #[serde(flatten)]
    pub extra: Extra,
}

fn is_true(v: &bool) -> bool {
    *v
}

fn default_true() -> bool {
    true
}

fn default_cache_limit() -> JsNum {
    JsNum(500.0)
}

impl Default for ScreenshotsSettings {
    fn default() -> Self {
        Self {
            folder: String::new(),
            cache_limit_mb: default_cache_limit(),
            capture_enabled: false,
            capture_accelerator: String::new(),
            extra: Extra::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetadataSettings {
    #[serde(default)]
    pub igdb_client_id: String,
    #[serde(default)]
    pub igdb_client_secret: String,
    /// 'steam' | 'igdb' | 'gog' | 'square' | 'dvd' | 'banner'
    #[serde(default)]
    pub cover_aspect: String,
    #[serde(default)]
    pub download_images: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub allow_adult_covers: bool,
    #[serde(default = "default_true")]
    pub auto_fill_missing: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub age_rating_system: String,
    #[serde(default = "default_true")]
    pub show_age_ratings: bool,
    /// Steam store tags for games with a Steam app id (the Tag facet).
    #[serde(default = "default_true")]
    pub steam_tags: bool,
    #[serde(default)]
    pub steam_tag_limit: u32,
    /// Ask HowLongToBeat for the times of the selected game.
    #[serde(default = "default_true")]
    pub how_long_to_beat: bool,
    #[serde(default)]
    pub field_priority: IndexMap<String, Vec<String>>,
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub sources: IndexMap<String, SourcePrefs>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub source_order: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keep_cover_families: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fill_cover_families: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extension_lists: Vec<String>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// One source's entry in `settings.metadata.sources`. Every key is optional;
/// an entry with nothing set is not written.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourcePrefs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// The source's own options by key (a string or a bool each).
    #[serde(default, skip_serializing_if = "Extra::is_empty")]
    pub options: Extra,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields_off: Vec<String>,
    #[serde(flatten)]
    pub extra: Extra,
}

impl SourcePrefs {
    pub fn is_empty(&self) -> bool {
        self.enabled.is_none() && self.options.is_empty() && self.fields_off.is_empty() && self.extra.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn learned(sessions: u32, verified: bool) -> LearnedSavePath {
        LearnedSavePath { sessions, verified, ..Default::default() }
    }

    #[test]
    fn learned_locations_need_two_sessions_or_verification() {
        assert!(!SavesSettings::learned_active(&learned(0, false)));
        assert!(!SavesSettings::learned_active(&learned(1, false)));
        assert!(SavesSettings::learned_active(&learned(2, false)));
        assert!(SavesSettings::learned_active(&learned(10, false)));
        assert!(SavesSettings::learned_active(&learned(0, true)));
        assert!(SavesSettings::learned_active(&learned(1, true)));
    }

    #[test]
    fn auto_backup_for_respects_mode_and_per_game_overrides() {
        let mut s = SavesSettings::default();
        assert_eq!(s.mode(), SavesMode::Auto);
        assert!(s.auto_backup_for("sideload", "g"));
        assert!(s.manual_backup_allowed());
        assert!(s.any_auto_backup());

        // Auto mode with a per-game off override: automatic backups are off,
        // manual ones stay allowed.
        s.auto_backup_off.push("sideload:g".into());
        assert!(!s.auto_backup_for("sideload", "g"));
        assert!(s.auto_backup_for("sideload", "other"));
        assert!(s.manual_backup_allowed());
        assert!(s.any_auto_backup());
        assert_eq!(s.auto_backup_override("sideload", "g"), Some(false));
        assert_eq!(s.auto_backup_override("sideload", "other"), None);

        // Off mode wins over an on override and refuses manual backups too.
        let off = SavesSettings { mode: "off".into(), auto_backup_on: vec!["sideload:g".into()], ..Default::default() };
        assert!(!off.auto_backup_for("sideload", "g"));
        assert!(!off.manual_backup_allowed());
        assert!(!off.any_auto_backup());
        assert_eq!(off.auto_backup_override("sideload", "g"), Some(true));

        // Manual mode: only games explicitly turned on are backed up automatically.
        let mut manual = SavesSettings { mode: "manual".into(), ..Default::default() };
        assert!(!manual.auto_backup_for("sideload", "g"));
        assert!(manual.manual_backup_allowed());
        assert!(!manual.any_auto_backup());
        manual.auto_backup_on.push("sideload:g".into());
        assert!(manual.auto_backup_for("sideload", "g"));
        assert!(!manual.auto_backup_for("sideload", "other"));
        assert!(manual.any_auto_backup());

        // A key in both lists counts as off.
        let both =
            SavesSettings { auto_backup_on: vec!["sideload:g".into()], auto_backup_off: vec!["sideload:g".into()], ..Default::default() };
        assert_eq!(both.auto_backup_override("sideload", "g"), Some(false));
        assert!(!both.auto_backup_for("sideload", "g"));
    }

    #[test]
    fn periodic_interval_is_in_whole_minutes_and_follows_auto_backup() {
        let mut s = SavesSettings::default();
        assert_eq!(s.periodic_interval_for("sideload", "g"), None);
        s.interval_minutes = Some(0);
        assert_eq!(s.periodic_interval_for("sideload", "g"), None);
        s.interval_minutes = Some(5);
        assert_eq!(s.periodic_interval_for("sideload", "g"), Some(Duration::from_secs(300)));
        s.interval_minutes = Some(24 * 60);
        assert_eq!(s.periodic_interval_for("sideload", "g"), Some(Duration::from_secs(86_400)));
        // No automatic backups for this game means no periodic backups either.
        s.auto_backup_off.push("sideload:g".into());
        assert_eq!(s.periodic_interval_for("sideload", "g"), None);
        s.mode = "off".into();
        assert_eq!(s.periodic_interval_for("sideload", "other"), None);
    }

    #[test]
    fn game_lookups_and_serde_defaults() {
        let mut s = SavesSettings::default();
        assert_eq!(s.mode(), SavesMode::Auto);
        assert!(s.realtime_learning);
        assert!(s.game_paths_for("sideload", "g").is_none());
        assert!(s.learned_for("sideload", "g").is_empty());

        let parsed: SavesSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(parsed, SavesSettings::default());
        assert!(parsed.realtime_learning);
        assert_eq!(parsed.mode, "auto");

        let mut custom = SavesSettings::default();
        custom.realtime_learning = false;
        custom.mode = "manual".into();
        custom.interval_minutes = Some(10);
        let value = serde_json::to_value(&custom).unwrap();
        assert_eq!(value["realtimeLearning"], serde_json::json!(false));
        assert_eq!(value["mode"], "manual");
        assert_eq!(value["intervalMinutes"], 10);
        let back: SavesSettings = serde_json::from_value(value).unwrap();
        assert_eq!(back, custom);

        // Default-true / unset fields stay out of the file.
        let value = serde_json::to_value(SavesSettings::default()).unwrap();
        assert!(value.get("realtimeLearning").is_none());
        assert!(value.get("intervalMinutes").is_none());
        assert_eq!(value["mode"], "auto");

        let learned: LearnedSavePath = serde_json::from_str("{}").unwrap();
        assert_eq!(learned, LearnedSavePath::default());
        assert_eq!(learned.sessions, 0);
        assert!(!learned.verified);
        assert!(learned.last_seen.is_none());

        assert_eq!(SavesMode::parse("manual"), SavesMode::Manual);
        assert_eq!(SavesMode::parse("off"), SavesMode::Off);
        assert_eq!(SavesMode::parse("auto"), SavesMode::Auto);
        assert_eq!(SavesMode::parse("bogus"), SavesMode::Auto);
        assert_eq!(SavesMode::Manual.as_str(), "manual");
    }
}
