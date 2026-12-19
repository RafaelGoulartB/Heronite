//! Settings writers for `saves`: the Saves screen, per-game automatic-backup
//! overrides, save folders and the "last backup" status fields.

use anyhow::Result;
use heronite_data::models::{CollectionSettingsFile, SavesGamePaths, SavesMode, SavesPath, SavesSettings};
use heronite_data::{json_store, settings, DataPaths};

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
        next.interval_minutes = settings::as_saves_interval(v);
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
