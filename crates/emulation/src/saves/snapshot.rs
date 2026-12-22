//! Before/after snapshots of the folders a running game can write saves
//! into, and turning the changed files into learned save locations.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use heronite_data::models::SavesSettings;

use super::backup::SavesGame;
use super::features::{self, EngineFeatures};
use super::manifest;
use super::precise;
use super::roots::{self, GameRoots};
use super::scan::{is_noise, is_noise_file, is_saved_engine_noise, is_windows_system_noise};
use super::wine;
use super::SavesEnv;
use crate::settings_ext::LearnedObservation;

/// File metadata of the watched folders: path -> `(size, mtime_ns)`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub files: BTreeMap<PathBuf, (u64, u64)>,
}

fn record_dir(snap: &mut Snapshot, dir: &Path, depth: usize) {
    const MAX_DEPTH: usize = 9;
    if depth > MAX_DEPTH {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else { return };
    let mut entries: Vec<fs::DirEntry> = entries.filter_map(Result::ok).collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        let name = e.file_name().to_string_lossy().into_owned();
        if name == "." || name == ".." {
            continue;
        }
        if ft.is_dir() {
            if !is_noise(&name) {
                record_dir(snap, &e.path(), depth + 1);
            }
        } else if ft.is_file() {
            let low = name.to_ascii_lowercase();
            if matches!(low.as_str(), "desktop.ini" | "thumbs.db" | ".ds_store") {
                continue;
            }
            if let Ok(meta) = e.metadata() {
                snap.files.insert(e.path(), (meta.len(), manifest::mtime_ns(&meta)));
            }
        }
    }
}

fn record_install(snap: &mut Snapshot, install: &Path, depth: usize) {
    // Install folders can be huge: cap the discovery walk and skip noisy
    // subtrees (caches, logs, crash dumps).
    const MAX_DEPTH: usize = 4;
    if depth > MAX_DEPTH {
        return;
    }
    let Ok(entries) = fs::read_dir(install) else { return };
    let mut entries: Vec<fs::DirEntry> = entries.filter_map(Result::ok).collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        let name = e.file_name().to_string_lossy().into_owned();
        if name == "." || name == ".." {
            continue;
        }
        if ft.is_dir() {
            if !is_noise(&name) {
                record_install(snap, &e.path(), depth + 1);
            }
        } else if ft.is_file() {
            let low = name.to_ascii_lowercase();
            if matches!(low.as_str(), "desktop.ini" | "thumbs.db" | ".ds_store") {
                continue;
            }
            if let Ok(meta) = e.metadata() {
                snap.files.insert(e.path(), (meta.len(), manifest::mtime_ns(&meta)));
            }
        }
    }
}

/// Metadata of every file a running game could touch as a save: the prefix's
/// user folders (and redirected Shell Folders), the install folder (up to a
/// depth) and Steam's `userdata/<account>/<appid>`.
pub fn capture(_env: &SavesEnv, _game: &SavesGame, roots: &GameRoots, _cfg: &SavesSettings) -> Snapshot {
    let mut snap = Snapshot::default();
    if let Some(prefix) = roots.prefix.as_deref().map(Path::new) {
        if let Some(user) = roots::wine_user(prefix, None) {
            let user_dir = prefix.join("drive_c").join("users").join(&user);
            for cand in super::scan::PREFIX_USER_DIRS {
                let dir = user_dir.join(cand);
                if dir.is_dir() {
                    record_dir(&mut snap, &dir, 0);
                }
            }
            // Redirected Wine folders (`Shell Folders` pointing elsewhere).
            let standard = user_dir.clone();
            for (_, dir) in wine::known_folders(prefix, &user) {
                if dir.is_dir() && !dir.starts_with(&standard) {
                    record_dir(&mut snap, &dir, 0);
                }
            }
        }
    }
    if let Some(install) = roots.install.as_deref().map(Path::new).filter(|p| p.is_dir()) {
        record_install(&mut snap, install, 0);
    }
    if let (Some(userdata), Some(id)) = (roots.userdata.as_deref(), steam_id(_game)) {
        if let Ok(accounts) = fs::read_dir(userdata) {
            for account in accounts.filter_map(Result::ok) {
                let dir = account.path().join(id);
                if dir.is_dir() {
                    record_dir(&mut snap, &dir, 0);
                }
            }
        }
    }
    snap
}

fn steam_id(game: &SavesGame) -> Option<&str> {
    game.steam_app_id.as_deref().filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
}

/// Files created or changed between two snapshots.
pub fn changed_paths(before: &Snapshot, after: &Snapshot) -> Vec<PathBuf> {
    after.files.iter().filter(|(path, meta)| before.files.get(*path).is_none_or(|old| old != *meta)).map(|(path, _)| path.clone()).collect()
}

const SAVE_EXTENSIONS: &[&str] = &[
    "sav", "sav2", "save", "savebkp", "gs", "gba", "srm", "state", "sol", "slot", "srm", "dsv", "dat", "bin", "wld", "plr", "world",
    "profile", "rpgsave", "rmmzsave", "lsd", "rvdata2", "rxdata", "anl",
];

/// A path component that names a save folder. Unreal's generic `Saved`
/// root is not enough: it also holds Config, Logs, Crashes and Screenshots.
fn names_save_dir(component: &str) -> bool {
    let lower = component.to_ascii_lowercase();
    lower != "saved" && (super::scan::SAVE_DIR_NAMES.contains(&lower.as_str()) || lower.contains("save") || lower.contains("profile"))
}

fn save_like(rel: &str) -> bool {
    let lower = rel.replace('\\', "/").to_ascii_lowercase();
    if lower.split('/').any(is_noise) || is_saved_engine_noise(&lower) || is_windows_system_noise(&lower) {
        return false;
    }
    let name = lower.rsplit('/').next().unwrap_or("");
    if is_noise_file(name) {
        return false;
    }
    if matches!(name, "desktop.ini" | "thumbs.db" | ".ds_store" | "settings.ini" | "options.ini" | "input.ini" | "engine.ini" | "game.ini")
    {
        return false;
    }
    if name.contains("settings") || name.contains("option") || name.contains("config") || name.contains("cache") || name.contains("log") {
        return false;
    }
    if lower.split('/').any(|c| {
        c == "saves"
            || c == "save"
            || c == "savedata"
            || c == "save_data"
            || c == "savegames"
            || c == "save_games"
            || c == "profiles"
            || c == "profile"
            || c == "userdata"
    }) {
        return true;
    }
    if lower.split('/').any(|c| c != "saved" && (c.contains("save") || c.contains("profile"))) {
        return true;
    }
    match name.rsplit('.').next() {
        Some(ext) => SAVE_EXTENSIONS.contains(&ext),
        None => false,
    }
}

const CATEGORIES: &[&[&str]] =
    &[&["AppData", "Local"], &["AppData", "LocalLow"], &["AppData", "Roaming"], &["Documents"], &["Saved Games"]];

/// The stable location to learn from one changed file: the game's folder
/// under the user category (not each slot file), or the save-named folder
/// inside the install, or the file itself when it sits directly in a shared
/// category.
fn bucket_for(root: &str, rel: &str) -> Option<String> {
    let rel = rel.replace('\\', "/");
    let comps: Vec<&str> = rel.split('/').filter(|c| !c.is_empty()).collect();
    if comps.is_empty() {
        return None;
    }
    match root {
        "prefix" => {
            // drive_c/users/<user>/<category>/...
            if comps.len() >= 5 && comps[0].eq_ignore_ascii_case("drive_c") && comps[1].eq_ignore_ascii_case("users") {
                let after_user = &comps[3..];
                for cat in CATEGORIES {
                    if after_user.len() > cat.len() && cat.iter().zip(after_user.iter()).all(|(a, b)| a.eq_ignore_ascii_case(b)) {
                        let rest = &after_user[cat.len()..];
                        let dirs_below = rest.len().saturating_sub(1);
                        let mut parts = vec!["drive_c", "users", comps[2]];
                        parts.extend_from_slice(cat);
                        if dirs_below == 0 {
                            // Directly in the category: learn the file itself.
                            parts.extend_from_slice(rest);
                        } else {
                            // One or two folder levels (developer/game), or
                            // through the deepest save-named folder (Unreal's
                            // `Saved/SaveGames`, not the whole `Saved` tree).
                            let mut take = dirs_below.min(2);
                            if let Some(idx) = rest[..dirs_below].iter().rposition(|c| names_save_dir(c)) {
                                take = take.max(idx + 1);
                            }
                            // Do not learn Unreal's broad `Saved` root when
                            // the changed file sits in a folder below it.
                            if let Some(idx) = rest[..dirs_below].iter().position(|c| c.eq_ignore_ascii_case("saved")) {
                                take = take.max((idx + 2).min(dirs_below));
                            }
                            parts.extend_from_slice(&rest[..take]);
                            // Only learn a directory if the changed file is
                            // not directly its sole child (take >= 1).
                        }
                        return Some(parts.join("/"));
                    }
                }
            }
            Some(rel)
        }
        "install" => {
            if comps.len() == 1 {
                return Some(rel);
            }
            let dirs = &comps[..comps.len() - 1];
            if let Some(idx) = dirs.iter().rposition(|c| names_save_dir(c)) {
                return Some(comps[..=idx].join("/"));
            }
            Some(dirs.join("/"))
        }
        _ => None,
    }
}

/// Turns changed files into the locations to learn (with engine verification).
pub fn learn_observations(changed: &[PathBuf], roots: &GameRoots, features: &EngineFeatures) -> Vec<LearnedObservation> {
    let mut out: Vec<LearnedObservation> = Vec::new();
    for path in changed {
        let Some((root, rel)) = precise::map_host_path(path, roots) else { continue };
        if root != "prefix" && root != "install" {
            continue;
        }
        if !save_like(&rel) {
            continue;
        }
        let Some(bucket) = bucket_for(&root, &rel) else { continue };
        // Do not learn a category folder itself (too broad) — files directly
        // under it are learned as files by `bucket_for`.
        if root == "prefix"
            && CATEGORIES.iter().any(|cat| {
                let mut expected = vec!["drive_c".to_string(), "users".to_string()];
                if let Some(user) = rel.split('/').nth(2) {
                    expected.push(user.to_string());
                }
                expected.extend(cat.iter().map(|s| s.to_string()));
                bucket == expected.join("/")
            })
        {
            continue;
        }
        let verified = features.verifies_location(&root, &bucket);
        if let Some(existing) = out.iter_mut().find(|o| o.root == root && o.path == bucket) {
            existing.verified |= verified;
        } else {
            out.push(LearnedObservation { root, path: bucket, verified, at: None });
        }
    }
    out
}

/// Captures the area after a session, diffs against `before`, adds any
/// real-time watched paths and records the learned locations.
pub fn finish_session(env: &SavesEnv, game: &SavesGame, before: Option<&Snapshot>, watched: &[PathBuf]) -> usize {
    let Some(before) = before else { return 0 };
    let roots = roots::game_roots(env, game);
    let cfg = heronite_data::settings::load(env.paths).map(|s| s.saves).unwrap_or_default();
    let after = capture(env, game, &roots, &cfg);
    let mut changed = changed_paths(before, &after);
    for path in watched {
        if path.is_file() && !changed.iter().any(|p| p == path) {
            changed.push(path.clone());
        }
    }
    let features = features::detect(game, &roots);
    let observations = learn_observations(&changed, &roots, &features);
    if observations.is_empty() {
        return 0;
    }
    let count = observations.len();
    if let Err(e) = crate::settings_ext::record_learned_saves(env.paths, &game.runner, &game.app_name, &observations) {
        log::warn!("recording learned save locations of {}: {e:#}", game.title);
        return 0;
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roots(dir: &Path) -> GameRoots {
        GameRoots {
            prefix: Some(dir.join("prefix").to_string_lossy().into_owned()),
            install: Some(dir.join("install").to_string_lossy().into_owned()),
            userdata: Some(dir.join("userdata").to_string_lossy().into_owned()),
            home: dir.join("home").to_string_lossy().into_owned(),
            steam_app_id: Some("123".into()),
            dedicated_prefix: true,
            windows_game: true,
        }
    }

    #[test]
    fn snapshot_diff_finds_new_and_changed_files() {
        let dir = tempfile::tempdir().unwrap();
        let r = roots(dir.path());
        let save = dir.path().join("prefix/drive_c/users/steamuser/Documents/MyGame");
        fs::create_dir_all(&save).unwrap();
        fs::write(save.join("slot1.sav"), b"one").unwrap();
        let paths = heronite_data::DataPaths::at(dir.path().join("data"));
        let probe = heronite_launch::SystemProbe;
        let env = SavesEnv::new(&paths, &probe);
        let game =
            SavesGame { app_name: "mygame".into(), title: "My Game".into(), runner: "steam".into(), steam_app_id: Some("123".into()) };
        let cfg = SavesSettings::default();
        let before = capture(&env, &game, &r, &cfg);
        fs::write(save.join("slot2.sav"), b"two").unwrap();
        let after = capture(&env, &game, &r, &cfg);
        let changed = changed_paths(&before, &after);
        assert_eq!(changed.len(), 1);
        assert!(changed[0].ends_with("slot2.sav"));
    }

    #[test]
    fn learns_the_game_folder_not_each_slot_file() {
        let dir = tempfile::tempdir().unwrap();
        let r = roots(dir.path());
        let src = dir.path().join("prefix/drive_c/users/steamuser/AppData/LocalLow/Team17/Overcooked2");
        let changed = vec![src.join("slot1/save.dat"), src.join("slot2/save.dat")];
        let features = EngineFeatures::default();
        let obs = learn_observations(&changed, &r, &features);
        assert_eq!(obs.len(), 1);
        assert_eq!(obs[0].root, "prefix");
        assert_eq!(obs[0].path, "drive_c/users/steamuser/AppData/LocalLow/Team17/Overcooked2");
        assert!(!obs[0].verified);
    }

    #[test]
    fn learns_save_folder_inside_install() {
        let dir = tempfile::tempdir().unwrap();
        let r = roots(dir.path());
        let changed = vec![dir.path().join("install/Game_Data/Saves/0/prefs.bin")];
        let obs = learn_observations(&changed, &r, &EngineFeatures::default());
        assert!(obs.iter().any(|o| o.root == "install" && o.path == "Game_Data/Saves"));
    }

    #[test]
    fn learns_the_unreal_savegames_folder_not_the_saved_root() {
        let dir = tempfile::tempdir().unwrap();
        let r = roots(dir.path());
        let changed = vec![dir.path().join("prefix/drive_c/users/steamuser/AppData/Local/ZingangGame/Saved/SaveGames/EGSSaveData 0.sav")];
        let obs = learn_observations(&changed, &r, &EngineFeatures::default());
        assert_eq!(obs.len(), 1);
        assert_eq!(obs[0].root, "prefix");
        assert_eq!(obs[0].path, "drive_c/users/steamuser/AppData/Local/ZingangGame/Saved/SaveGames");
    }

    #[test]
    fn learns_a_folder_below_unreal_saved_not_the_saved_root() {
        let dir = tempfile::tempdir().unwrap();
        let r = roots(dir.path());
        let changed = vec![dir.path().join("prefix/drive_c/users/steamuser/AppData/Local/SB/Saved/Other/slot.sav")];
        let obs = learn_observations(&changed, &r, &EngineFeatures::default());
        assert_eq!(obs.len(), 1);
        assert_eq!(obs[0].path, "drive_c/users/steamuser/AppData/Local/SB/Saved/Other");
    }

    #[test]
    fn config_files_are_not_learned() {
        let dir = tempfile::tempdir().unwrap();
        let r = roots(dir.path());
        let changed = vec![
            dir.path().join("prefix/drive_c/users/steamuser/AppData/Local/Game/settings.ini"),
            dir.path().join("prefix/drive_c/users/steamuser/AppData/Local/SB/Saved/Config/WindowsNoEditor/Engine.ini"),
            dir.path().join("prefix/drive_c/users/steamuser/AppData/Roaming/GSE Saves/3489700/playtime.txt"),
        ];
        let obs = learn_observations(&changed, &r, &EngineFeatures::default());
        assert!(obs.is_empty());
    }
}
