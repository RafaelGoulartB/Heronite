//! Settings writers for `saves`: the Saves screen, per-game automatic-backup
//! overrides, save folders and the "last backup" status fields.

use anyhow::Result;
use heronite_data::models::{CollectionSettingsFile, LearnedSavePath, SavesGamePaths, SavesMode, SavesPath, SavesSettings};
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
    /// Watch the game's folders in real time while it runs.
    #[serde(default)]
    pub realtime_learning: Option<bool>,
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
    if let Some(v) = patch.realtime_learning {
        next.realtime_learning = v;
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

/// One location observed by the session snapshot diff.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LearnedObservation {
    pub root: String,
    pub path: String,
    pub verified: bool,
    /// ISO time of the session; `None` = now.
    pub at: Option<String>,
}

fn valid_learned_root(root: &str) -> Option<String> {
    let root = root.trim().to_ascii_lowercase();
    matches!(root.as_str(), "prefix" | "install" | "userdata" | "home" | "absolute").then_some(root)
}

fn path_parts(path: &str) -> Vec<&str> {
    path.split(|c| c == '/' || c == '\\').filter(|part| !part.is_empty()).collect()
}

/// Whether `parent` names a folder that strictly contains `path`.
fn is_parent_path(parent: &str, path: &str) -> bool {
    let parent = path_parts(parent);
    let path = path_parts(path);
    parent.len() < path.len() && parent.iter().zip(path.iter()).all(|(a, b)| a == b)
}

/// Drops a learned location when a deeper one under the same root replaces it
/// (a whole install folder was learned before its save subfolder).
fn drop_superseded(list: &mut Vec<LearnedSavePath>) {
    let mut drop = vec![false; list.len()];
    for (i, entry) in list.iter().enumerate() {
        drop[i] = list.iter().enumerate().any(|(j, other)| i != j && other.root == entry.root && is_parent_path(&entry.path, &other.path));
    }
    let mut index = 0;
    list.retain(|_| {
        let keep = !drop[index];
        index += 1;
        keep
    });
}

/// Records the locations changed during a session. A location seen again
/// increments its session count and keeps its last-seen time; a verified
/// location keeps `verified` set.
pub fn record_learned_saves(paths: &DataPaths, runner: &str, app_name: &str, observed: &[LearnedObservation]) -> Result<()> {
    if observed.is_empty() {
        return Ok(());
    }
    let mut next = current_saves(paths)?;
    let key = heronite_data::models::game_key(runner, app_name);
    let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let list = next.learned.entry(key).or_default();
    for obs in observed {
        let Some(root) = valid_learned_root(&obs.root) else { continue };
        let path = obs.path.trim().to_owned();
        if path.is_empty() {
            continue;
        }
        let at = obs.at.clone().unwrap_or_else(|| now.clone());
        if let Some(entry) = list.iter_mut().find(|e| e.root == root && e.path == path) {
            entry.sessions = entry.sessions.saturating_add(1).min(u32::MAX - 1);
            if entry.last_seen.as_deref().is_none_or(|old| at.as_str() > old) {
                entry.last_seen = Some(at);
            }
            entry.verified |= obs.verified;
        } else {
            let entry = LearnedSavePath { root, path, sessions: 1, last_seen: Some(at), verified: obs.verified, extra: Default::default() };
            // Reuse normalization so the list never holds invalid roots or duplicates.
            list.push(entry);
        }
    }
    list.retain(|e| valid_learned_root(&e.root).is_some() && !e.path.trim().is_empty());
    drop_superseded(list);
    json_store::update::<CollectionSettingsFile, _>(&paths.collection_settings(), |f| {
        f.saves = Some(next);
        Ok(())
    })
}

/// Adds locations imported from an external manifest (Ludusavi); they count
/// as verified immediately and keep any existing session counts.
pub fn import_learned_saves(paths: &DataPaths, runner: &str, app_name: &str, entries: &[LearnedObservation]) -> Result<usize> {
    if entries.is_empty() {
        return Ok(0);
    }
    let mut next = current_saves(paths)?;
    let key = heronite_data::models::game_key(runner, app_name);
    let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let list = next.learned.entry(key).or_default();
    let mut added = 0usize;
    for obs in entries {
        let Some(root) = valid_learned_root(&obs.root) else { continue };
        let path = obs.path.trim().to_owned();
        if path.is_empty() {
            continue;
        }
        if let Some(entry) = list.iter_mut().find(|e| e.root == root && e.path == path) {
            if !entry.verified {
                entry.verified = true;
                added += 1;
            }
        } else {
            list.push(LearnedSavePath {
                root,
                path,
                sessions: 0,
                last_seen: Some(obs.at.clone().unwrap_or_else(|| now.clone())),
                verified: true,
                extra: Default::default(),
            });
            added += 1;
        }
    }
    let before = list.len();
    drop_superseded(list);
    if added > 0 || list.len() != before {
        json_store::update::<CollectionSettingsFile, _>(&paths.collection_settings(), |f| {
            f.saves = Some(next);
            Ok(())
        })?;
    }
    Ok(added)
}

/// Removes one learned location (user correction: "this is not a save").
pub fn remove_learned_save(paths: &DataPaths, runner: &str, app_name: &str, root: &str, path: &str) -> Result<bool> {
    let mut next = current_saves(paths)?;
    let key = heronite_data::models::game_key(runner, app_name);
    let mut removed = false;
    if let Some(list) = next.learned.get_mut(&key) {
        let before = list.len();
        list.retain(|e| !(e.root == root && e.path == path));
        removed = list.len() != before;
        if list.is_empty() {
            next.learned.shift_remove(&key);
        }
    }
    if removed {
        json_store::update::<CollectionSettingsFile, _>(&paths.collection_settings(), |f| {
            f.saves = Some(next);
            Ok(())
        })?;
    }
    Ok(removed)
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

    fn observation(root: &str, path: &str) -> LearnedObservation {
        LearnedObservation { root: root.into(), path: path.into(), verified: false, at: Some("2026-12-21T05:45:15.880Z".into()) }
    }

    fn learned(paths: &DataPaths) -> Vec<(String, String)> {
        current_saves(paths).unwrap().learned_for("sideload", "deadcell").iter().map(|e| (e.root.clone(), e.path.clone())).collect()
    }

    #[test]
    fn learning_a_subfolder_drops_the_broader_learned_folder() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        record_learned_saves(&paths, "sideload", "deadcell", &[observation("install", "game")]).unwrap();
        record_learned_saves(&paths, "sideload", "deadcell", &[observation("install", "game")]).unwrap();
        record_learned_saves(&paths, "sideload", "deadcell", &[observation("install", "game/save")]).unwrap();
        assert_eq!(learned(&paths), vec![("install".into(), "game/save".into())]);
    }

    #[test]
    fn only_a_strict_same_root_parent_is_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        record_learned_saves(
            &paths,
            "sideload",
            "deadcell",
            &[
                observation("install", "game"),
                observation("install", "game/save"),
                observation("install", "game/save/deep"),
                observation("install", "gameplay"),
                observation("prefix", "game/save"),
            ],
        )
        .unwrap();
        assert_eq!(
            learned(&paths),
            vec![("install".into(), "game/save/deep".into()), ("install".into(), "gameplay".into()), ("prefix".into(), "game/save".into()),]
        );
    }

    #[test]
    fn importing_a_subfolder_drops_an_existing_broader_learned_folder() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        record_learned_saves(&paths, "sideload", "deadcell", &[observation("install", "game")]).unwrap();
        import_learned_saves(&paths, "sideload", "deadcell", &[observation("install", "game/save")]).unwrap();
        assert_eq!(learned(&paths), vec![("install".into(), "game/save".into())]);
    }
}
