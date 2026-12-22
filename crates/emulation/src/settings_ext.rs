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
    path.split(['/', '\\']).filter(|part| !part.is_empty()).collect()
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

/// Drops learned locations that match the current noise rules (old `dxvk`
/// folders recorded before `dxvk` was classified as noise). Player-data
/// locations are never removed; only entries whose path is noise.
fn prune_noisy_learned(learned: &mut indexmap::IndexMap<String, Vec<LearnedSavePath>>) -> usize {
    let mut removed = 0usize;
    for list in learned.values_mut() {
        let before = list.len();
        list.retain(|entry| !crate::saves::scan::learned_path_is_noise(&entry.path));
        removed += before - list.len();
    }
    learned.retain(|_, list| !list.is_empty());
    removed
}

/// Removes learned locations that are noise under the current rules.
/// Returns how many entries were removed.
pub fn cleanup_learned_noise(paths: &DataPaths) -> Result<usize> {
    let mut next = current_saves(paths)?;
    let removed = prune_noisy_learned(&mut next.learned);
    if removed > 0 {
        json_store::update::<CollectionSettingsFile, _>(&paths.collection_settings(), |f| {
            f.saves = Some(next);
            Ok(())
        })?;
    }
    Ok(removed)
}

/// Records the locations changed during a session. A location seen again
/// increments its session count and keeps its last-seen time; a verified
/// location keeps `verified` set.
pub fn record_learned_saves(paths: &DataPaths, runner: &str, app_name: &str, observed: &[LearnedObservation]) -> Result<()> {
    if observed.is_empty() {
        return Ok(());
    }
    let mut next = current_saves(paths)?;
    prune_noisy_learned(&mut next.learned);
    let key = heronite_data::models::game_key(runner, app_name);
    let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let list = next.learned.entry(key).or_default();
    for obs in observed {
        let Some(root) = valid_learned_root(&obs.root) else { continue };
        let path = obs.path.trim().to_owned();
        if path.is_empty() || crate::saves::scan::learned_path_is_noise(&path) {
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
    prune_noisy_learned(&mut next.learned);
    let key = heronite_data::models::game_key(runner, app_name);
    let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let list = next.learned.entry(key).or_default();
    let mut added = 0usize;
    for obs in entries {
        let Some(root) = valid_learned_root(&obs.root) else { continue };
        let path = obs.path.trim().to_owned();
        if path.is_empty() || crate::saves::scan::learned_path_is_noise(&path) {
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
    use std::fs;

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

    #[test]
    fn learned_parent_then_child_scans_only_the_child_folder() {
        use std::fs;

        use crate::saves::backup::SavesGame;
        use crate::saves::roots::GameRoots;
        use crate::saves::scan::{scan_game, SaveSource};
        use crate::saves::SavesEnv;

        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        let install = dir.path().join("install");
        fs::create_dir_all(install.join("GameData/slotdata")).unwrap();
        fs::write(install.join("GameData/slotdata/slot1.sav"), b"save").unwrap();
        fs::create_dir_all(install.join("GameData/other")).unwrap();
        fs::write(install.join("GameData/other/other.bin"), b"data").unwrap();

        // Learn the whole game folder in two sessions, then its save subfolder.
        record_learned_saves(&paths, "sideload", "deadcell", &[observation("install", "GameData")]).unwrap();
        record_learned_saves(&paths, "sideload", "deadcell", &[observation("install", "GameData")]).unwrap();
        record_learned_saves(&paths, "sideload", "deadcell", &[observation("install", "GameData/slotdata")]).unwrap();
        assert_eq!(learned(&paths), vec![("install".into(), "GameData/slotdata".into())]);
        // A second session of the save folder makes the learned location active.
        record_learned_saves(&paths, "sideload", "deadcell", &[observation("install", "GameData/slotdata")]).unwrap();

        let cfg = current_saves(&paths).unwrap();
        let roots = GameRoots {
            prefix: None,
            install: Some(install.to_string_lossy().into_owned()),
            userdata: None,
            home: dir.path().join("home").to_string_lossy().into_owned(),
            steam_app_id: None,
            dedicated_prefix: false,
            windows_game: false,
        };
        let probe = heronite_launch::SystemProbe;
        let env = SavesEnv::new(&paths, &probe);
        let game = SavesGame { app_name: "deadcell".into(), title: "Dead Cells".into(), runner: "sideload".into(), steam_app_id: None };
        let files = scan_game(&env, &game, &roots, &cfg);
        let slot = files.iter().find(|f| f.rel == "GameData/slotdata/slot1.sav");
        assert!(slot.is_some(), "learned child folder should be scanned: {files:?}");
        assert_eq!(slot.unwrap().source, SaveSource::Learned);
        assert!(
            !files.iter().any(|f| f.rel.starts_with("GameData/other/")),
            "the superseded parent folder must no longer be scanned: {files:?}"
        );
    }

    #[test]
    fn set_saves_settings_trims_dedups_clamps_and_keeps_unspecified_fields() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        let patch = SavesSettingsPatch {
            mode: Some(" manual ".into()),
            backup_path: Some("  /tmp/backups  ".into()),
            interval_minutes: Some(Some(1)),
            restore_paths: Some(vec![" /a ".into(), "".into(), "/b".into(), " /a".into(), "   ".into()]),
            notify_only_on_failure: Some(true),
            realtime_learning: Some(false),
        };
        let eff = set_saves_settings(&paths, &patch).unwrap();
        assert_eq!(eff.saves.mode, "manual");
        assert_eq!(eff.saves.backup_path, "/tmp/backups");
        assert_eq!(eff.saves.interval_minutes, Some(5));
        assert_eq!(eff.saves.restore_paths, vec!["/a".to_string(), "/b".to_string()]);
        assert!(eff.saves.notify_only_on_failure);
        assert!(!eff.saves.realtime_learning);
        assert_eq!(settings::load(&paths).unwrap().saves, eff.saves);

        // A later patch changes only the fields it sets; 2000 is clamped to 24 hours.
        let eff = set_saves_settings(
            &paths,
            &SavesSettingsPatch { mode: Some("  ".into()), interval_minutes: Some(Some(2000)), ..Default::default() },
        )
        .unwrap();
        assert_eq!(eff.saves.interval_minutes, Some(1440));
        assert_eq!(eff.saves.mode, "auto");
        assert_eq!(eff.saves.backup_path, "/tmp/backups");
        assert_eq!(eff.saves.restore_paths, vec!["/a".to_string(), "/b".to_string()]);
        assert!(eff.saves.notify_only_on_failure);
        assert!(!eff.saves.realtime_learning);

        // 0 turns the interval off; a missing interval keeps the current one.
        let eff = set_saves_settings(&paths, &SavesSettingsPatch { interval_minutes: Some(Some(0)), ..Default::default() }).unwrap();
        assert_eq!(eff.saves.interval_minutes, None);
        let eff = set_saves_settings(&paths, &SavesSettingsPatch { interval_minutes: Some(Some(30)), ..Default::default() }).unwrap();
        assert_eq!(eff.saves.interval_minutes, Some(30));
        let eff = set_saves_settings(&paths, &SavesSettingsPatch { notify_only_on_failure: Some(false), ..Default::default() }).unwrap();
        assert_eq!(eff.saves.interval_minutes, Some(30));
        assert!(!eff.saves.notify_only_on_failure);

        // Trimming to empty clears the backup folder and restore paths.
        let eff = set_saves_settings(
            &paths,
            &SavesSettingsPatch { backup_path: Some("   ".into()), restore_paths: Some(vec![]), ..Default::default() },
        )
        .unwrap();
        assert_eq!(eff.saves.backup_path, "");
        assert!(eff.saves.restore_paths.is_empty());
    }

    #[test]
    fn auto_backup_override_moves_keys_and_auto_helpers_clear_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        let override_of = |paths: &DataPaths| settings::load(paths).unwrap().saves.auto_backup_override("sideload", "g");

        set_saves_auto_backup_override(&paths, "sideload", "g", Some(true)).unwrap();
        assert_eq!(override_of(&paths), Some(true));
        set_saves_auto_backup_override(&paths, "sideload", "g", Some(false)).unwrap();
        assert_eq!(override_of(&paths), Some(false));
        let s = settings::load(&paths).unwrap().saves;
        assert!(s.auto_backup_on.is_empty());
        assert_eq!(s.auto_backup_off, vec!["sideload:g".to_string()]);
        set_saves_auto_backup_override(&paths, "sideload", "g", None).unwrap();
        assert_eq!(override_of(&paths), None);
        let s = settings::load(&paths).unwrap().saves;
        assert!(s.auto_backup_on.is_empty() && s.auto_backup_off.is_empty());

        // Default auto mode: turning off stores an off override, turning on clears it.
        set_saves_auto_backup(&paths, "sideload", "g", false).unwrap();
        assert_eq!(override_of(&paths), Some(false));
        set_saves_auto_backup(&paths, "sideload", "g", true).unwrap();
        assert_eq!(override_of(&paths), None);

        // Manual mode: turning on stores an on override, turning off clears it.
        set_saves_settings(&paths, &SavesSettingsPatch { mode: Some("manual".into()), ..Default::default() }).unwrap();
        set_saves_auto_backup(&paths, "sideload", "g", true).unwrap();
        assert_eq!(override_of(&paths), Some(true));
        set_saves_auto_backup(&paths, "sideload", "g", false).unwrap();
        assert_eq!(override_of(&paths), None);

        // Keys are `runner:appName` and each game is independent.
        set_saves_auto_backup_override(&paths, "steam", "app1", Some(true)).unwrap();
        assert_eq!(settings::load(&paths).unwrap().saves.auto_backup_override("steam", "app1"), Some(true));
        assert_eq!(override_of(&paths), None);
    }

    #[test]
    fn save_game_paths_filter_roots_trim_and_clear_when_empty() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        let entry = |root: &str, path: &str| SavesPath { root: root.into(), path: path.into(), extra: Default::default() };

        set_saves_game_paths(
            &paths,
            "sideload",
            "g",
            &[entry(" HOME ", " saves "), entry("bogus", "x"), entry("", "x"), entry("install", "Saves")],
        )
        .unwrap();
        let s = settings::load(&paths).unwrap().saves;
        assert_eq!(s.game_paths_for("sideload", "g").unwrap().paths, vec![entry("home", "saves"), entry("install", "Saves")]);
        assert!(s.game_paths_for("sideload", "other").is_none());

        // An absolute location without a path is dropped when settings load.
        set_saves_game_paths(&paths, "sideload", "g", &[entry("absolute", "   ")]).unwrap();
        assert!(settings::load(&paths).unwrap().saves.game_paths_for("sideload", "g").is_none());

        // An empty subpath means the whole root and is kept for non-absolute roots.
        set_saves_game_paths(&paths, "sideload", "g", &[entry("home", "")]).unwrap();
        assert_eq!(settings::load(&paths).unwrap().saves.game_paths_for("sideload", "g").unwrap().paths, vec![entry("home", "")]);

        // Empty or all-invalid lists remove only that game's entry.
        set_saves_game_paths(&paths, "steam", "app1", &[entry("home", "a")]).unwrap();
        set_saves_game_paths(&paths, "sideload", "g", &[entry("nope", "x")]).unwrap();
        let s = settings::load(&paths).unwrap().saves;
        assert!(s.game_paths_for("sideload", "g").is_none());
        assert!(s.game_paths_for("steam", "app1").is_some());
        set_saves_game_paths(&paths, "steam", "app1", &[]).unwrap();
        assert!(settings::load(&paths).unwrap().saves.game_paths_for("steam", "app1").is_none());
    }

    #[test]
    fn record_learned_saves_ignores_invalid_inputs_and_does_not_write_on_empty() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        record_learned_saves(&paths, "sideload", "g", &[]).unwrap();
        assert!(!paths.collection_settings().exists(), "an empty observation list must not write settings");

        record_learned_saves(
            &paths,
            "sideload",
            "g",
            &[
                LearnedObservation { root: " BOGUS ".into(), path: "x".into(), verified: false, at: None },
                LearnedObservation { root: " home ".into(), path: "   ".into(), verified: false, at: None },
                LearnedObservation {
                    root: " HOME ".into(),
                    path: " saves ".into(),
                    verified: false,
                    at: Some("2026-01-01T00:00:00.000Z".into()),
                },
            ],
        )
        .unwrap();
        let list = current_saves(&paths).unwrap().learned_for("sideload", "g").to_vec();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].root, "home");
        assert_eq!(list[0].path, "saves");
        assert_eq!(list[0].sessions, 1);
        assert!(!list[0].verified);
        assert_eq!(list[0].last_seen.as_deref(), Some("2026-01-01T00:00:00.000Z"));
    }

    #[test]
    fn record_learned_saves_prunes_invalid_entries_caps_sessions_and_keeps_newest_time() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        let mut learned_map = indexmap::IndexMap::new();
        learned_map.insert(
            "sideload:g".to_string(),
            vec![
                LearnedSavePath { root: "bogus".into(), path: "x".into(), sessions: 9, ..Default::default() },
                LearnedSavePath { root: "home".into(), path: "   ".into(), sessions: 9, ..Default::default() },
                LearnedSavePath {
                    root: "home".into(),
                    path: "saves".into(),
                    sessions: u32::MAX - 1,
                    last_seen: Some("2026-01-02T00:00:00.000Z".into()),
                    verified: true,
                    extra: Default::default(),
                },
            ],
        );
        // Bypass normalization: the writer itself must clean the stored list.
        json_store::update::<CollectionSettingsFile, _>(&paths.collection_settings(), |f| {
            f.saves = Some(SavesSettings { learned: learned_map.clone(), ..Default::default() });
            Ok(())
        })
        .unwrap();

        record_learned_saves(
            &paths,
            "sideload",
            "g",
            &[
                LearnedObservation {
                    root: "home".into(),
                    path: "saves".into(),
                    verified: false,
                    at: Some("2026-01-01T00:00:00.000Z".into()),
                },
                LearnedObservation { root: "home".into(), path: "other".into(), verified: false, at: None },
            ],
        )
        .unwrap();
        let raw = json_store::read::<CollectionSettingsFile>(&paths.collection_settings()).unwrap();
        let list = raw.saves.unwrap().learned.get("sideload:g").cloned().unwrap_or_default();
        assert_eq!(list.len(), 2, "{list:?}");
        assert!(!list.iter().any(|e| e.root == "bogus" || e.path.trim().is_empty()));
        let saves = list.iter().find(|e| e.path == "saves").unwrap();
        assert_eq!(saves.sessions, u32::MAX - 1, "session count is capped below u32::MAX");
        assert!(saves.verified, "verified stays set once true");
        assert_eq!(saves.last_seen.as_deref(), Some("2026-01-02T00:00:00.000Z"), "an older time must not replace last_seen");
        let other = list.iter().find(|e| e.path == "other").unwrap();
        assert_eq!(other.sessions, 1);
        assert!(other.last_seen.is_some());
        assert!(!other.verified);
    }

    #[test]
    fn learned_parent_matching_handles_windows_separators() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        record_learned_saves(
            &paths,
            "sideload",
            "deadcell",
            &[observation("install", "game\\save"), observation("install", "game/save/slot1.sav")],
        )
        .unwrap();
        assert_eq!(learned(&paths), vec![("install".into(), "game/save/slot1.sav".into())]);
    }

    #[test]
    fn import_learned_saves_counts_changes_and_skips_writes_without_changes() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        assert_eq!(import_learned_saves(&paths, "sideload", "g", &[]).unwrap(), 0);
        assert!(!paths.collection_settings().exists());

        let obs = |root: &str, path: &str| LearnedObservation {
            root: root.into(),
            path: path.into(),
            verified: false,
            at: Some("2026-01-01T00:00:00.000Z".into()),
        };
        assert_eq!(
            import_learned_saves(&paths, "sideload", "g", &[obs("home", "saves"), obs("bogus", "x"), obs("home", "   ")]).unwrap(),
            1
        );
        let entries = current_saves(&paths).unwrap().learned_for("sideload", "g").to_vec();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].sessions, 0);
        assert!(entries[0].verified);
        assert_eq!(entries[0].last_seen.as_deref(), Some("2026-01-01T00:00:00.000Z"));

        // Re-importing the same verified location adds nothing and writes nothing.
        let before = std::fs::metadata(paths.collection_settings()).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert_eq!(import_learned_saves(&paths, "sideload", "g", &[obs("home", "saves")]).unwrap(), 0);
        let after = std::fs::metadata(paths.collection_settings()).unwrap().modified().unwrap();
        assert_eq!(before, after, "a no-change import must not move the settings file's mtime");

        // An existing unverified location is upgraded and counted once.
        record_learned_saves(&paths, "sideload", "g", &[observation("install", "game")]).unwrap();
        assert_eq!(import_learned_saves(&paths, "sideload", "g", &[obs("install", "game")]).unwrap(), 1);
        assert_eq!(import_learned_saves(&paths, "sideload", "g", &[obs("install", "game")]).unwrap(), 0);
        let entries = current_saves(&paths).unwrap().learned_for("sideload", "g").to_vec();
        assert!(entries.iter().any(|e| e.root == "install" && e.path == "game" && e.verified));
    }

    #[test]
    fn import_learned_saves_writes_when_it_drops_a_stale_parent_even_without_new_entries() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        let mut learned_map = indexmap::IndexMap::new();
        learned_map.insert(
            "sideload:deadcell".to_string(),
            vec![
                LearnedSavePath { root: "install".into(), path: "game".into(), sessions: 2, ..Default::default() },
                LearnedSavePath { root: "install".into(), path: "game/save".into(), sessions: 2, verified: true, ..Default::default() },
            ],
        );
        json_store::update::<CollectionSettingsFile, _>(&paths.collection_settings(), |f| {
            f.saves = Some(SavesSettings { learned: learned_map, ..Default::default() });
            Ok(())
        })
        .unwrap();
        let added = import_learned_saves(
            &paths,
            "sideload",
            "deadcell",
            &[LearnedObservation { root: "install".into(), path: "game/save".into(), verified: false, at: None }],
        )
        .unwrap();
        assert_eq!(added, 0);
        let raw = json_store::read::<CollectionSettingsFile>(&paths.collection_settings()).unwrap();
        let list = raw.saves.unwrap().learned.get("sideload:deadcell").cloned().unwrap_or_default();
        assert_eq!(list.len(), 1);
        assert_eq!((list[0].root.as_str(), list[0].path.as_str()), ("install", "game/save"));
        assert_eq!(learned(&paths), vec![("install".into(), "game/save".into())]);
    }

    #[test]
    fn remove_learned_save_only_removes_exact_locations_and_drops_the_empty_key() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        assert!(!remove_learned_save(&paths, "sideload", "g", "home", "saves").unwrap());
        assert!(!paths.collection_settings().exists(), "nothing to remove must not create settings");

        record_learned_saves(&paths, "sideload", "deadcell", &[observation("home", "saves"), observation("home", "other")]).unwrap();
        assert!(!remove_learned_save(&paths, "sideload", "deadcell", "home", "saves/").unwrap());
        assert!(!remove_learned_save(&paths, "sideload", "deadcell", "install", "saves").unwrap());
        assert_eq!(learned(&paths).len(), 2);

        assert!(remove_learned_save(&paths, "sideload", "deadcell", "home", "saves").unwrap());
        assert_eq!(learned(&paths), vec![("home".into(), "other".into())]);
        assert!(remove_learned_save(&paths, "sideload", "deadcell", "home", "other").unwrap());
        assert!(learned(&paths).is_empty());
        let raw = json_store::read::<CollectionSettingsFile>(&paths.collection_settings()).unwrap();
        assert!(!raw.saves.unwrap().learned.contains_key("sideload:deadcell"), "an emptied game key is dropped");
        assert!(!remove_learned_save(&paths, "sideload", "deadcell", "home", "other").unwrap());
    }

    #[test]
    fn record_saves_backup_keeps_success_on_error_and_clears_error_on_success() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        record_saves_backup(
            &paths,
            &SavesRecord {
                at: Some("2026-01-01T00:00:00.000Z".into()),
                game: Some("Dead Cells".into()),
                path: Some("/backups/1".into()),
                error: None,
            },
        )
        .unwrap();
        let s = current_saves(&paths).unwrap();
        assert_eq!(s.last_backup_at.as_deref(), Some("2026-01-01T00:00:00.000Z"));
        assert_eq!(s.last_backup_game.as_deref(), Some("Dead Cells"));
        assert_eq!(s.last_backup_path.as_deref(), Some("/backups/1"));
        assert_eq!(s.last_error, None);

        record_saves_backup(&paths, &SavesRecord { error: Some("disk full".into()), ..Default::default() }).unwrap();
        let s = current_saves(&paths).unwrap();
        assert_eq!(s.last_backup_at.as_deref(), Some("2026-01-01T00:00:00.000Z"));
        assert_eq!(s.last_backup_game.as_deref(), Some("Dead Cells"));
        assert_eq!(s.last_backup_path.as_deref(), Some("/backups/1"));
        assert_eq!(s.last_error.as_deref(), Some("disk full"));

        record_saves_backup(&paths, &SavesRecord { at: Some("2026-01-02T00:00:00.000Z".into()), ..Default::default() }).unwrap();
        let s = current_saves(&paths).unwrap();
        assert_eq!(s.last_backup_at.as_deref(), Some("2026-01-02T00:00:00.000Z"));
        assert_eq!(s.last_backup_game, None);
        assert_eq!(s.last_backup_path, None);
        assert_eq!(s.last_error, None);
    }

    #[test]
    fn cleanup_learned_noise_drops_old_cache_folders_but_keeps_player_directories() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        fs::create_dir_all(paths.collection_settings().parent().unwrap()).unwrap();
        fs::write(
            paths.collection_settings(),
            serde_json::json!({
                "saves": {
                    "learned": {
                        "sideload:g": [
                            { "root": "prefix", "path": "drive_c/users/steamuser/AppData/Local/dxvk", "sessions": 2 },
                            { "root": "prefix", "path": "drive_c/users/steamuser/Documents/MyGame", "sessions": 2 }
                        ]
                    }
                }
            })
            .to_string(),
        )
        .unwrap();

        assert_eq!(cleanup_learned_noise(&paths).unwrap(), 1);
        let kept: Vec<String> = current_saves(&paths).unwrap().learned_for("sideload", "g").iter().map(|e| e.path.clone()).collect();
        assert_eq!(kept, vec!["drive_c/users/steamuser/Documents/MyGame"]);
        assert_eq!(cleanup_learned_noise(&paths).unwrap(), 0, "a second cleanup changes nothing");

        record_learned_saves(&paths, "sideload", "g", &[observation("prefix", "drive_c/users/steamuser/AppData/Local/dxvk")]).unwrap();
        let kept: Vec<String> = current_saves(&paths).unwrap().learned_for("sideload", "g").iter().map(|e| e.path.clone()).collect();
        assert_eq!(kept, vec!["drive_c/users/steamuser/Documents/MyGame"], "a noisy observation is not recorded");
    }
}
