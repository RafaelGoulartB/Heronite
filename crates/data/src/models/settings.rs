//! `local_library/settings.json`.

use std::collections::BTreeSet;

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
    /// Store and client ids whose libraries Heronite must leave alone.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub disabled_store_libraries: BTreeSet<String>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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

impl LudusaviSettings {
    /// This game's own automatic-backup override: `Some(true)` = always on,
    /// `Some(false)` = always off, `None` = follow `enabled`.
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
        self.auto_backup_override(runner, app_name).unwrap_or(self.enabled)
    }

    /// Whether automatic backups can run for at least one game.
    pub fn any_auto_backup(&self) -> bool {
        self.enabled || !self.auto_backup_on.is_empty()
    }

    /// Time between backups while this game runs, when it gets any.
    pub fn periodic_interval_for(&self, runner: &str, app_name: &str) -> Option<std::time::Duration> {
        let minutes = self.interval_minutes.filter(|m| *m > 0)?;
        self.auto_backup_for(runner, app_name).then(|| std::time::Duration::from_secs(u64::from(minutes) * 60))
    }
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

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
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
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub use_rom_titles: bool,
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
