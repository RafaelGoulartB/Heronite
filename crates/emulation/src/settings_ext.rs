//! Settings writers that `heronite-data` does not have yet: the Ludusavi
//! section of `local_library/settings.json` and its "last backup" status
//! fields (ports of `setLudusaviSettings`, `recordLudusaviBackup`).

use anyhow::Result;
use heronite_data::models::{CollectionSettingsFile, LudusaviSettings, SavesGamePaths, SavesMode, SavesPath, SavesSettings};
use heronite_data::{json_store, settings, DataPaths};

/// `Partial<LudusaviSettings>` of the settings dialog.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LudusaviSettingsPatch {
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub use_installed_config: Option<bool>,
    #[serde(default)]
    pub binary_path: Option<String>,
    #[serde(default)]
    pub backup_path: Option<String>,
    /// 'zip' | 'simple'
    #[serde(default)]
    pub format: Option<String>,
    /// 'none' | 'deflate' | 'bzip2' | 'zstd'
    #[serde(default)]
    pub compression: Option<String>,
    #[serde(default)]
    pub restore_paths: Option<Vec<String>>,
    /// `Some(None)` goes back to Ludusavi's own retention.
    #[serde(default)]
    pub full_limit: Option<Option<u8>>,
    #[serde(default)]
    pub differential_limit: Option<Option<u8>>,
    /// Minutes between backups while a game runs; `Some(None)` turns them off.
    #[serde(default)]
    pub interval_minutes: Option<Option<u32>>,
    #[serde(default)]
    pub notify_only_on_failure: Option<bool>,
}

fn current_ludusavi(paths: &DataPaths) -> Result<LudusaviSettings> {
    Ok(settings::load(paths)?.ludusavi)
}

/// `setLudusaviSettings`; returns the effective settings.
pub fn set_ludusavi_settings(paths: &DataPaths, patch: &LudusaviSettingsPatch) -> Result<settings::EffectiveSettings> {
    let mut next = current_ludusavi(paths)?;
    if let Some(v) = patch.enabled {
        next.enabled = v;
    }
    if let Some(v) = patch.use_installed_config {
        next.use_installed_config = v;
    }
    if let Some(v) = &patch.binary_path {
        next.binary_path = v.trim().to_owned();
    }
    if let Some(v) = &patch.backup_path {
        next.backup_path = v.trim().to_owned();
    }
    if let Some(v) = &patch.format {
        next.format = v.clone();
    }
    if let Some(v) = &patch.compression {
        next.compression = v.clone();
    }
    if let Some(v) = &patch.restore_paths {
        let mut paths: Vec<String> = Vec::new();
        for p in v.iter().map(|p| p.trim()).filter(|p| !p.is_empty()) {
            if !paths.iter().any(|q| q == p) {
                paths.push(p.to_owned());
            }
        }
        next.restore_paths = paths;
    }
    if let Some(v) = patch.full_limit {
        next.full_limit = v.filter(|n| *n >= 1);
    }
    if let Some(v) = patch.differential_limit {
        next.differential_limit = v;
    }
    if let Some(v) = patch.interval_minutes {
        next.interval_minutes = settings::as_ludusavi_interval(v);
    }
    if let Some(v) = patch.notify_only_on_failure {
        next.notify_only_on_failure = v;
    }
    json_store::update::<CollectionSettingsFile, _>(&paths.collection_settings(), |f| {
        f.ludusavi = Some(next);
        Ok(())
    })?;
    settings::load(paths)
}

/// Sets one game's automatic-backup override: `Some(true)` = always on even
/// when global backup is off, `Some(false)` = always off, `None` = follow the
/// global setting.
pub fn set_auto_backup_override(paths: &DataPaths, runner: &str, app_name: &str, choice: Option<bool>) -> Result<()> {
    let mut next = current_ludusavi(paths)?;
    let key = heronite_data::models::game_key(runner, app_name);
    next.auto_backup_off.retain(|k| *k != key);
    next.auto_backup_on.retain(|k| *k != key);
    match choice {
        Some(true) => next.auto_backup_on.push(key),
        Some(false) => next.auto_backup_off.push(key),
        None => {}
    }
    json_store::update::<CollectionSettingsFile, _>(&paths.collection_settings(), |f| {
        f.ludusavi = Some(next);
        Ok(())
    })
}

/// Turns after-play backup on or off for one game, clearing its override when
/// it matches the global setting.
pub fn set_auto_backup(paths: &DataPaths, runner: &str, app_name: &str, on: bool) -> Result<()> {
    let next = current_ludusavi(paths)?;
    let choice = (on != next.enabled).then_some(on);
    set_auto_backup_override(paths, runner, app_name, choice)
}

/// Outcome of a Ludusavi save backup to record.
#[derive(Debug, Clone, Default)]
pub struct LudusaviRecord {
    pub at: Option<String>,
    pub game: Option<String>,
    pub path: Option<String>,
    pub error: Option<String>,
}

/// `recordLudusaviBackup`: an error keeps the previous success fields and sets
/// `lastError`; a success replaces them and clears `lastError`.
pub fn record_ludusavi_backup(paths: &DataPaths, rec: &LudusaviRecord) -> Result<()> {
    let mut next = current_ludusavi(paths)?;
    if rec.error.is_none() {
        next.last_backup_at = rec.at.clone();
        next.last_backup_game = rec.game.clone();
        next.last_backup_path = rec.path.clone();
    }
    next.last_error = rec.error.clone();
    json_store::update::<CollectionSettingsFile, _>(&paths.collection_settings(), |f| {
        f.ludusavi = Some(next);
        Ok(())
    })
}

/// `Partial<SavesSettings>` of the settings dialog.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavesSettingsPatch {
    /// 'auto' | 'manual' | 'off'
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub backup_path: Option<String>,
    /// Minutes between backups while a game runs; `Some(None)` turns them off.
    #[serde(default)]
    pub interval_minutes: Option<Option<u32>>,
    #[serde(default)]
    pub restore_paths: Option<Vec<String>>,
    #[serde(default)]
    pub notify_only_on_failure: Option<bool>,
}

fn current_saves(paths: &DataPaths) -> Result<SavesSettings> {
    Ok(settings::load(paths)?.saves)
}

/// `setSavesSettings`; returns the effective settings.
pub fn set_saves_settings(paths: &DataPaths, patch: &SavesSettingsPatch) -> Result<settings::EffectiveSettings> {
    let mut next = current_saves(paths)?;
    if let Some(v) = &patch.mode {
        next.mode = SavesMode::parse(v.trim()).as_str().to_owned();
    }
    if let Some(v) = &patch.backup_path {
        next.backup_path = v.trim().to_owned();
    }
    if let Some(v) = &patch.restore_paths {
        let mut list: Vec<String> = Vec::new();
        for p in v.iter().map(|p| p.trim()).filter(|p| !p.is_empty()) {
            if !list.iter().any(|q| q == p) {
                list.push(p.to_owned());
            }
        }
        next.restore_paths = list;
    }
    if let Some(v) = patch.interval_minutes {
        next.interval_minutes = settings::as_ludusavi_interval(v);
    }
    if let Some(v) = patch.notify_only_on_failure {
        next.notify_only_on_failure = v;
    }
    json_store::update::<CollectionSettingsFile, _>(&paths.collection_settings(), |f| {
        f.saves = Some(next);
        Ok(())
    })?;
    settings::load(paths)
}

/// Sets one game's automatic-backup override (`Some(true)` always on,
/// `Some(false)` always off, `None` follows `mode`).
pub fn set_saves_auto_backup_override(paths: &DataPaths, runner: &str, app_name: &str, choice: Option<bool>) -> Result<()> {
    let mut next = current_saves(paths)?;
    let key = heronite_data::models::game_key(runner, app_name);
    next.auto_backup_off.retain(|k| *k != key);
    next.auto_backup_on.retain(|k| *k != key);
    match choice {
        Some(true) => next.auto_backup_on.push(key),
        Some(false) => next.auto_backup_off.push(key),
        None => {}
    }
    json_store::update::<CollectionSettingsFile, _>(&paths.collection_settings(), |f| {
        f.saves = Some(next);
        Ok(())
    })
}

/// Turns automatic backups on or off for one game, clearing the override
/// when it matches what `mode` already does.
pub fn set_saves_auto_backup(paths: &DataPaths, runner: &str, app_name: &str, on: bool) -> Result<()> {
    let next = current_saves(paths)?;
    let default = match next.mode() {
        SavesMode::Auto => true,
        SavesMode::Manual | SavesMode::Off => false,
    };
    let choice = (on != default).then_some(on);
    set_saves_auto_backup_override(paths, runner, app_name, choice)
}

/// Replaces one game's configured save locations; an empty list clears them
/// (back to the automatic detection).
pub fn set_saves_game_paths(paths: &DataPaths, runner: &str, app_name: &str, list: &[SavesPath]) -> Result<()> {
    let mut next = current_saves(paths)?;
    let key = heronite_data::models::game_key(runner, app_name);
    let kept: Vec<SavesPath> = list
        .iter()
        .filter_map(|p| {
            let root = p.root.trim().to_ascii_lowercase();
            if !matches!(root.as_str(), "prefix" | "install" | "userdata" | "home" | "absolute") {
                return None;
            }
            Some(SavesPath { root, path: p.path.trim().to_owned(), extra: Default::default() })
        })
        .collect();
    if kept.is_empty() {
        next.game_paths.shift_remove(&key);
    } else {
        next.game_paths.insert(key, SavesGamePaths { paths: kept, extra: Default::default() });
    }
    json_store::update::<CollectionSettingsFile, _>(&paths.collection_settings(), |f| {
        f.saves = Some(next);
        Ok(())
    })
}

/// Outcome of a save backup to record.
#[derive(Debug, Clone, Default)]
pub struct SavesRecord {
    pub at: Option<String>,
    pub game: Option<String>,
    pub path: Option<String>,
    pub error: Option<String>,
}

/// `recordSavesBackup`: an error keeps the previous success fields and sets
/// `lastError`; a success replaces them and clears `lastError`.
pub fn record_saves_backup(paths: &DataPaths, rec: &SavesRecord) -> Result<()> {
    let mut next = current_saves(paths)?;
    if rec.error.is_none() {
        next.last_backup_at = rec.at.clone();
        next.last_backup_game = rec.game.clone();
        next.last_backup_path = rec.path.clone();
    }
    next.last_error = rec.error.clone();
    json_store::update::<CollectionSettingsFile, _>(&paths.collection_settings(), |f| {
        f.saves = Some(next);
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_backup_can_be_on_for_one_game_when_global_is_off() {
        let d = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(d.path());
        std::fs::create_dir_all(paths.local_library()).unwrap();
        std::fs::write(paths.collection_settings(), r#"{"ludusavi":{"enabled":false,"backupPath":"/b"}}"#).unwrap();
        set_auto_backup(&paths, "gog", "123", true).unwrap();
        let l = settings::load(&paths).unwrap().ludusavi;
        assert_eq!(l.auto_backup_on, ["gog:123"]);
        assert!(l.auto_backup_off.is_empty());
        assert!(l.any_auto_backup());
        assert!(l.auto_backup_for("gog", "123"));
        assert!(!l.auto_backup_for("legendary", "123"));
        set_auto_backup(&paths, "gog", "123", false).unwrap();
        let raw = json_store::read_value(&paths.collection_settings()).unwrap();
        assert!(raw["ludusavi"].get("autoBackupOn").is_none());
        assert!(raw["ludusavi"].get("autoBackupOff").is_none());
        set_auto_backup_override(&paths, "gog", "123", Some(false)).unwrap();
        assert_eq!(settings::load(&paths).unwrap().ludusavi.auto_backup_override("gog", "123"), Some(false));
        set_auto_backup_override(&paths, "gog", "123", None).unwrap();
        assert_eq!(settings::load(&paths).unwrap().ludusavi.auto_backup_override("gog", "123"), None);
        let eff =
            set_ludusavi_settings(&paths, &LudusaviSettingsPatch { notify_only_on_failure: Some(true), ..Default::default() }).unwrap();
        assert!(eff.ludusavi.notify_only_on_failure);
        let eff =
            set_ludusavi_settings(&paths, &LudusaviSettingsPatch { notify_only_on_failure: Some(false), ..Default::default() }).unwrap();
        assert!(!eff.ludusavi.notify_only_on_failure);
        let raw = json_store::read_value(&paths.collection_settings()).unwrap();
        assert!(raw["ludusavi"].get("notifyOnlyOnFailure").is_none());
    }
}
