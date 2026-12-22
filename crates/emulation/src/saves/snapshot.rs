//! Before/after snapshots of the folders a running game can write saves
//! into, and turning the changed files into learned save locations.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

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

/// How long the watcher and a final snapshot keep observing after a game
/// exits: exit handlers, launchers and cloud clients often flush saves a
/// few seconds after the game process is gone.
pub const AFTER_SESSION_GRACE: Duration = Duration::from_secs(120);

/// Files larger than this are not hashed; the size/mtime pair still tracks
/// them. Hashes catch in-place rewrites that keep both (or touch without a
/// content change).
const HASH_MAX_BYTES: u64 = 4 * 1024 * 1024;
/// Total bytes hashed by one snapshot capture.
const HASH_TOTAL_BUDGET: u64 = 64 * 1024 * 1024;
/// Upper bound on files recorded per snapshot, so a huge shared prefix
/// cannot stall the launch thread.
const MAX_FILES: usize = 100_000;
/// Upper bound on entries visited in one folder of a snapshot walk.
const MAX_ENTRIES_PER_DIR: usize = 8192;
/// Wine/Windows system trees inside `drive_c` that never hold a game's own
/// saves; a shared prefix's whole-`drive_c` walk skips them.
const DRIVE_C_SYSTEM_DIRS: &[&str] =
    &["windows", "program files", "program files (x86)", "$recycle.bin", "system volume information", "recovery", "perflogs"];

/// One file in a snapshot: size, mtime and (for small files) content hash.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileMeta {
    pub len: u64,
    pub mtime: u64,
    /// FNV-1a of the file content when it fit the hash budget.
    pub hash: Option<u64>,
}

/// File metadata of the watched folders: path -> metadata.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub files: BTreeMap<PathBuf, FileMeta>,
}

/// Hashes a small file's content, reading at most `HASH_MAX_BYTES`.
fn file_hash(path: &Path) -> Option<u64> {
    let mut file = fs::File::open(path).ok()?;
    let mut buf = [0u8; 64 * 1024];
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    loop {
        let n = file.read(&mut buf).ok()?;
        if n == 0 {
            return Some(hash);
        }
        for &byte in &buf[..n] {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
}

fn meta_of(path: &Path, meta: &fs::Metadata, budget: &mut u64) -> FileMeta {
    let len = meta.len();
    let hash = if len <= HASH_MAX_BYTES && *budget >= len {
        *budget -= len;
        file_hash(path)
    } else {
        None
    };
    FileMeta { len, mtime: manifest::mtime_ns(meta), hash }
}

fn sorted_entries(dir: &Path) -> Vec<fs::DirEntry> {
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    let mut entries: Vec<fs::DirEntry> = entries.filter_map(Result::ok).collect();
    entries.sort_by_key(|e| e.file_name());
    entries.truncate(MAX_ENTRIES_PER_DIR);
    entries
}

fn record_dir(snap: &mut Snapshot, dir: &Path, depth: usize, budget: &mut u64) {
    const MAX_DEPTH: usize = 12;
    if depth > MAX_DEPTH || snap.files.len() >= MAX_FILES {
        return;
    }
    let entries = sorted_entries(dir);
    for e in entries {
        if snap.files.len() >= MAX_FILES {
            return;
        }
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
                record_dir(snap, &e.path(), depth + 1, budget);
            }
        } else if ft.is_file() {
            let low = name.to_ascii_lowercase();
            if matches!(low.as_str(), "desktop.ini" | "thumbs.db" | ".ds_store") {
                continue;
            }
            if let Ok(meta) = e.metadata() {
                let path = e.path();
                let info = meta_of(&path, &meta, budget);
                snap.files.insert(path, info);
            }
        }
    }
}

fn record_install(snap: &mut Snapshot, install: &Path, depth: usize, budget: &mut u64) {
    // Install folders can be huge: cap the discovery walk and skip noisy
    // subtrees (caches, logs, crash dumps).
    const MAX_DEPTH: usize = 4;
    if depth > MAX_DEPTH || snap.files.len() >= MAX_FILES {
        return;
    }
    let entries = sorted_entries(install);
    for e in entries {
        if snap.files.len() >= MAX_FILES {
            return;
        }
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
                record_install(snap, &e.path(), depth + 1, budget);
            }
        } else if ft.is_file() {
            let low = name.to_ascii_lowercase();
            if matches!(low.as_str(), "desktop.ini" | "thumbs.db" | ".ds_store") {
                continue;
            }
            if let Ok(meta) = e.metadata() {
                let path = e.path();
                let info = meta_of(&path, &meta, budget);
                snap.files.insert(path, info);
            }
        }
    }
}

/// Walks a shared prefix's `drive_c`: `users` (all profiles, including the
/// shared `Public` one) and `ProgramData` first so the hash budget is not
/// spent on unrelated folders, then the other top-level folders minus the
/// Windows system trees.
fn record_shared_drive_c(snap: &mut Snapshot, drive_c: &Path, budget: &mut u64) {
    for name in ["users", "ProgramData"] {
        let dir = drive_c.join(name);
        if dir.is_dir() {
            record_dir(snap, &dir, 0, budget);
        }
    }
    for e in sorted_entries(drive_c) {
        if snap.files.len() >= MAX_FILES {
            return;
        }
        let Ok(ft) = e.file_type() else { continue };
        if !ft.is_dir() {
            continue;
        }
        let name = e.file_name().to_string_lossy().into_owned();
        let lower = name.to_ascii_lowercase();
        if lower == "users" || lower == "programdata" || DRIVE_C_SYSTEM_DIRS.contains(&lower.as_str()) || is_noise(&name) {
            continue;
        }
        record_dir(snap, &e.path(), 0, budget);
    }
}

/// Metadata of every file a running game could touch as a save.
///
/// A dedicated prefix is observed in its user folders (and redirected Shell
/// Folders) plus the shared `Public` / `ProgramData` folders. A shared
/// prefix has many games' saves mixed together, so the whole `drive_c` is
/// observed and only files that changed during this game's session are
/// attributed to it. The install folder (up to a depth) and Steam's
/// `userdata/<account>/<appid>` are observed too.
pub fn capture(_env: &SavesEnv, _game: &SavesGame, roots: &GameRoots, _cfg: &SavesSettings) -> Snapshot {
    let mut snap = Snapshot::default();
    let mut budget = HASH_TOTAL_BUDGET;
    if let Some(prefix) = roots.prefix.as_deref().map(Path::new) {
        let drive_c = prefix.join("drive_c");
        if roots.dedicated_prefix {
            if let Some(user) = roots::wine_user(prefix, None) {
                let user_dir = drive_c.join("users").join(&user);
                for cand in super::scan::PREFIX_USER_DIRS {
                    let dir = user_dir.join(cand);
                    if dir.is_dir() {
                        record_dir(&mut snap, &dir, 0, &mut budget);
                    }
                }
                // Redirected Wine folders (`Shell Folders` pointing elsewhere).
                let standard = user_dir;
                for (_, dir) in wine::known_folders(prefix, &user) {
                    if dir.is_dir() && !dir.starts_with(&standard) {
                        record_dir(&mut snap, &dir, 0, &mut budget);
                    }
                }
            }
            for (_, dir) in roots::prefix_shared_dirs(prefix) {
                record_dir(&mut snap, &dir, 0, &mut budget);
            }
        } else {
            // Shared prefix: every game writes somewhere under drive_c; the
            // before/after diff keeps only what this session changed.
            if drive_c.is_dir() {
                record_shared_drive_c(&mut snap, &drive_c, &mut budget);
            }
            if let Some(user) = roots::wine_user(prefix, None) {
                for (_, dir) in wine::known_folders(prefix, &user) {
                    if dir.is_dir() && !dir.starts_with(&drive_c) {
                        record_dir(&mut snap, &dir, 0, &mut budget);
                    }
                }
            }
        }
    }
    if let Some(install) = roots.install.as_deref().map(Path::new).filter(|p| p.is_dir()) {
        record_install(&mut snap, install, 0, &mut budget);
    }
    if let (Some(userdata), Some(id)) = (roots.userdata.as_deref(), steam_id(_game)) {
        if let Ok(accounts) = fs::read_dir(userdata) {
            for account in accounts.filter_map(Result::ok) {
                let dir = account.path().join(id);
                if dir.is_dir() {
                    record_dir(&mut snap, &dir, 0, &mut budget);
                }
            }
        }
    }
    snap
}

fn steam_id(game: &SavesGame) -> Option<&str> {
    game.steam_app_id.as_deref().filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
}

fn meta_changed(old: &FileMeta, new: &FileMeta) -> bool {
    old.len != new.len || old.mtime != new.mtime || matches!((old.hash, new.hash), (Some(a), Some(b)) if a != b)
}

/// Files created or changed between two snapshots.
pub fn changed_paths(before: &Snapshot, after: &Snapshot) -> Vec<PathBuf> {
    after
        .files
        .iter()
        .filter(|(path, meta)| before.files.get(*path).is_none_or(|old| meta_changed(old, meta)))
        .map(|(path, _)| path.clone())
        .collect()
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

/// The folder to learn under a base (`drive_c/users/<user>/<category>` or
/// `drive_c/ProgramData`) from the path components below it. Keeps the game
/// folder instead of each slot file, and stops at the deepest save-named
/// folder (Unreal's `Saved/SaveGames`, not the whole `Saved` tree).
fn bucket_below(base: &[&str], rest: &[&str]) -> String {
    let dirs_below = rest.len().saturating_sub(1);
    let mut parts: Vec<&str> = base.to_vec();
    if dirs_below == 0 {
        // Directly in the base: learn the file itself.
        parts.extend_from_slice(rest);
        return parts.join("/");
    }
    // One or two folder levels (developer/game), or through the deepest
    // save-named folder.
    let mut take = dirs_below.min(2);
    if let Some(idx) = rest[..dirs_below].iter().rposition(|c| names_save_dir(c)) {
        take = take.max(idx + 1);
    }
    // Do not learn Unreal's broad `Saved` root when the changed file sits
    // in a folder below it.
    if let Some(idx) = rest[..dirs_below].iter().position(|c| c.eq_ignore_ascii_case("saved")) {
        take = take.max((idx + 2).min(dirs_below));
    }
    parts.extend_from_slice(&rest[..take]);
    parts.join("/")
}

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
            // drive_c/users/<user>/<category>/... (`Public` included: the
            // caller only observes it when the writer is known).
            if comps.len() >= 5 && comps[0].eq_ignore_ascii_case("drive_c") && comps[1].eq_ignore_ascii_case("users") {
                let after_user = &comps[3..];
                for cat in CATEGORIES {
                    if after_user.len() > cat.len() && cat.iter().zip(after_user.iter()).all(|(a, b)| a.eq_ignore_ascii_case(b)) {
                        let mut base = vec!["drive_c", "users", comps[2]];
                        base.extend_from_slice(cat);
                        return Some(bucket_below(&base, &after_user[cat.len()..]));
                    }
                }
            }
            // drive_c/ProgramData/...
            if comps.len() >= 3 && comps[0].eq_ignore_ascii_case("drive_c") && comps[1].eq_ignore_ascii_case("programdata") {
                return Some(bucket_below(&[comps[0], comps[1]], &comps[2..]));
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
    if let Err(e) = crate::settings_ext::cleanup_learned_noise(env.paths) {
        log::debug!("cleaning learned save noise: {e:#}");
    }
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

/// Keeps observing for `grace` after the game exits (the watcher stays alive
/// while waiting), then stops it and learns from the final diff. Games and
/// launchers often flush their saves shortly after the process ends.
pub fn finish_session_after(
    env: &SavesEnv,
    game: &SavesGame,
    before: Option<Snapshot>,
    watcher: Option<super::watch::SessionWatcher>,
    grace: Duration,
) -> usize {
    if !grace.is_zero() {
        std::thread::sleep(grace);
    }
    let watched = watcher.map(|w| w.stop()).unwrap_or_default();
    finish_session(env, game, before.as_ref(), &watched)
}

#[cfg(test)]
mod tests {
    use super::super::watch::SessionWatcher;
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

    #[test]
    fn learns_a_public_codex_save_folder_in_a_dedicated_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let r = roots(dir.path());
        let save = dir.path().join("prefix/drive_c/users/Public/Documents/Steam/CODEX/883710/remote/win64_save");
        fs::create_dir_all(&save).unwrap();
        let file = save.join("data00-1.bin");
        fs::write(&file, b"old").unwrap();
        let paths = heronite_data::DataPaths::at(dir.path().join("data"));
        let probe = heronite_launch::SystemProbe;
        let env = SavesEnv::new(&paths, &probe);
        let game = SavesGame { app_name: "re2".into(), title: "Resident Evil 2".into(), runner: "sideload".into(), steam_app_id: None };
        let cfg = SavesSettings::default();
        let before = capture(&env, &game, &r, &cfg);
        assert!(before.files.keys().any(|p| p.ends_with("win64_save/data00-1.bin")), "Public is observed in a dedicated prefix");
        assert!(before.files[&file].hash.is_some(), "small files are hashed");
        fs::write(&file, b"new save data").unwrap();
        let after = capture(&env, &game, &r, &cfg);
        let changed = changed_paths(&before, &after);
        assert_eq!(changed, vec![file]);
        let obs = learn_observations(&changed, &r, &EngineFeatures::default());
        assert_eq!(obs.len(), 1);
        assert_eq!(obs[0].root, "prefix");
        assert_eq!(obs[0].path, "drive_c/users/Public/Documents/Steam/CODEX/883710/remote/win64_save");
    }

    #[test]
    fn learns_the_game_folder_under_programdata() {
        let dir = tempfile::tempdir().unwrap();
        let r = roots(dir.path());
        let changed = vec![dir.path().join("prefix/drive_c/ProgramData/MyGame/saves/slot1.sav")];
        let obs = learn_observations(&changed, &r, &EngineFeatures::default());
        assert_eq!(obs.len(), 1);
        assert_eq!(obs[0].root, "prefix");
        assert_eq!(obs[0].path, "drive_c/ProgramData/MyGame/saves");
    }

    #[test]
    fn shared_prefix_observes_the_whole_drive_c_while_a_dedicated_prefix_only_observes_its_roots() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("prefix/drive_c/Games/Other/save.dat");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, b"one").unwrap();
        let paths = heronite_data::DataPaths::at(dir.path().join("data"));
        let probe = heronite_launch::SystemProbe;
        let env = SavesEnv::new(&paths, &probe);
        let game = SavesGame { app_name: "g".into(), title: "Game".into(), runner: "sideload".into(), steam_app_id: None };
        let cfg = SavesSettings::default();

        let shared = GameRoots { dedicated_prefix: false, ..roots(dir.path()) };
        let before = capture(&env, &game, &shared, &cfg);
        assert!(before.files.contains_key(&file));
        fs::write(&file, b"two").unwrap();
        let after = capture(&env, &game, &shared, &cfg);
        assert_eq!(changed_paths(&before, &after), vec![file.clone()]);

        let dedicated = GameRoots { dedicated_prefix: true, ..roots(dir.path()) };
        assert!(!capture(&env, &game, &dedicated, &cfg).files.contains_key(&file));
    }

    #[test]
    fn shared_prefix_observes_public_and_programdata_but_skips_windows_system_trees() {
        let dir = tempfile::tempdir().unwrap();
        let prefix = dir.path().join("prefix");
        let public = prefix.join("drive_c/users/Public/Documents/Steam/CODEX/883710/remote/win64_save");
        let program_data = prefix.join("drive_c/ProgramData/MyGame");
        let windows = prefix.join("drive_c/windows/System32");
        let program_files = prefix.join("drive_c/Program Files/Game");
        for save_dir in [&public, &program_data, &windows, &program_files] {
            fs::create_dir_all(save_dir).unwrap();
        }
        fs::write(public.join("data00-1.bin"), b"save").unwrap();
        fs::write(program_data.join("slot.sav"), b"save").unwrap();
        fs::write(windows.join("kernel32.dll"), b"system").unwrap();
        fs::write(program_files.join("engine.dll"), b"install").unwrap();
        let paths = heronite_data::DataPaths::at(dir.path().join("data"));
        let probe = heronite_launch::SystemProbe;
        let env = SavesEnv::new(&paths, &probe);
        let game = SavesGame { app_name: "re2".into(), title: "Resident Evil 2".into(), runner: "sideload".into(), steam_app_id: None };
        let cfg = SavesSettings::default();
        let shared = GameRoots { dedicated_prefix: false, ..roots(dir.path()) };
        let snap = capture(&env, &game, &shared, &cfg);
        assert!(snap.files.contains_key(&public.join("data00-1.bin")));
        assert!(snap.files.contains_key(&program_data.join("slot.sav")));
        assert!(!snap.files.contains_key(&windows.join("kernel32.dll")), "Windows system trees are skipped");
        assert!(!snap.files.contains_key(&program_files.join("engine.dll")), "Program Files is covered by the install root");
    }

    #[test]
    fn changed_paths_use_the_content_hash_when_size_and_mtime_match() {
        let path = PathBuf::from("/tmp/x.sav");
        let meta = |hash| FileMeta { len: 4, mtime: 10, hash: Some(hash) };
        let mut before = Snapshot::default();
        before.files.insert(path.clone(), meta(1));
        let mut same = Snapshot::default();
        same.files.insert(path.clone(), meta(1));
        assert!(changed_paths(&before, &same).is_empty());
        let mut changed = Snapshot::default();
        changed.files.insert(path.clone(), meta(2));
        assert_eq!(changed_paths(&before, &changed), vec![path]);
    }

    #[test]
    fn post_session_grace_learns_a_write_that_lands_after_the_game_exits() {
        let dir = tempfile::tempdir().unwrap();
        let prefix = dir.path().join("prefix");
        let save_dir = prefix.join("drive_c/users/steamuser/Documents/MyGame");
        fs::create_dir_all(&save_dir).unwrap();
        let paths = heronite_data::DataPaths::at(dir.path().join("data"));
        heronite_data::json_store::write(&paths.game_config("g"), &serde_json::json!({ "g": { "winePrefix": prefix.to_string_lossy() } }))
            .unwrap();
        let probe = heronite_launch::SystemProbe;
        let env = SavesEnv::new(&paths, &probe);
        let game = SavesGame { app_name: "g".into(), title: "My Game".into(), runner: "sideload".into(), steam_app_id: None };
        let game_roots = roots::game_roots(&env, &game);
        let cfg = SavesSettings::default();
        let before = capture(&env, &game, &game_roots, &cfg);
        let watcher = SessionWatcher::start_for_roots(&game_roots);
        let writer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            fs::write(save_dir.join("slot.sav"), b"late save").unwrap();
        });
        let learned = finish_session_after(&env, &game, Some(before), watcher, Duration::from_millis(200));
        writer.join().unwrap();
        assert_eq!(learned, 1);
        let settings = heronite_data::settings::load(&paths).unwrap().saves;
        let paths_learned: Vec<&str> = settings.learned_for("sideload", "g").iter().map(|e| e.path.as_str()).collect();
        assert_eq!(paths_learned, vec!["drive_c/users/steamuser/Documents/MyGame"]);
    }
}
