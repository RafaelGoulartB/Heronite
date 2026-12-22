//! Backing up one game: scan its saves, copy them into a dated backup
//! folder with a `manifest.json`, record the last backup.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::Result;
use heronite_data::models::{LocalMetaFile, SavesMode};
use heronite_data::{json_store, settings, DataPaths};
use heronite_i18n::tr;
use serde::{Deserialize, Serialize};

use super::manifest::{self, Manifest, ManifestFile};
use super::roots::{self, GameRoots};
use super::scan;
use super::SavesEnv;
use crate::settings_ext::{record_saves_backup, SavesRecord};

pub const SKIP_SESSION_SECONDS: u64 = 5;

/// How long the after-play backup waits for one already running.
pub const AFTER_PLAY_WAIT: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackupReason {
    /// After a play session: waits up to [`AFTER_PLAY_WAIT`] for a backup
    /// already running.
    Auto,
    /// While the game runs (`intervalMinutes`): skipped when another backup
    /// is running; the next one comes an interval later.
    Periodic,
    Manual,
}

impl BackupReason {
    fn automatic(self) -> bool {
        self != BackupReason::Manual
    }

    fn mode_str(self) -> &'static str {
        match self {
            BackupReason::Auto => "auto",
            BackupReason::Periodic => "periodic",
            BackupReason::Manual => "manual",
        }
    }
}

/// The game to back up / restore.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavesGame {
    pub app_name: String,
    pub title: String,
    pub runner: String,
    #[serde(default)]
    pub steam_app_id: Option<String>,
}

impl SavesGame {
    /// A launched game, with the Steam id kept in its overlay meta.
    pub fn of_session(paths: &DataPaths, app_name: &str, title: &str, runner: &str) -> Self {
        let metas: LocalMetaFile = json_store::read(&paths.local_meta()).unwrap_or_default();
        let meta = metas.games.get(app_name);
        SavesGame {
            app_name: app_name.to_owned(),
            title: title.to_owned(),
            runner: runner.to_owned(),
            steam_app_id: meta.and_then(|m| m.steam_app_id.clone()),
        }
    }
}

/// `SavesBackupResult`: what one backup attempt did.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SavesBackupResult {
    pub ran: bool,
    /// 'disabled' | 'off-for-game' | 'already-running' | 'no-saves' | 'unchanged'
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skipped_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub files: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

static IN_FLIGHT: AtomicBool = AtomicBool::new(false);

pub(super) struct InFlight;

impl InFlight {
    pub(super) fn acquire() -> Option<Self> {
        IN_FLIGHT.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst).ok().map(|_| InFlight)
    }

    pub(super) fn acquire_within(wait: Duration) -> Option<Self> {
        let deadline = Instant::now() + wait;
        loop {
            if let Some(g) = Self::acquire() {
                return Some(g);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            std::thread::sleep(left.min(Duration::from_millis(100)));
        }
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        IN_FLIGHT.store(false, Ordering::SeqCst);
    }
}

fn record_error(paths: &DataPaths, error: &str) {
    if let Err(e) = record_saves_backup(paths, &SavesRecord { error: Some(error.to_string()), ..Default::default() }) {
        log::error!("could not record saves backup error: {e:#}");
    }
}

fn used_roots(roots: &GameRoots) -> indexmap::IndexMap<String, String> {
    let mut map = indexmap::IndexMap::new();
    if let Some(p) = &roots.prefix {
        map.insert("prefix".into(), p.clone());
    }
    if let Some(p) = &roots.install {
        map.insert("install".into(), p.clone());
    }
    if let Some(p) = &roots.userdata {
        map.insert("userdata".into(), p.clone());
    }
    if !roots.home.is_empty() {
        map.insert("home".into(), roots.home.clone());
    }
    map
}

/// `backupForGame`.
pub fn backup_for_game(env: &SavesEnv, game: &SavesGame, reason: BackupReason) -> SavesBackupResult {
    backup_for_game_within(env, game, reason, AFTER_PLAY_WAIT)
}

fn backup_for_game_within(env: &SavesEnv, game: &SavesGame, reason: BackupReason, wait: Duration) -> SavesBackupResult {
    log::info!("Saves {reason:?} backup requested for {}", game.title);
    let guard = match reason {
        BackupReason::Auto => InFlight::acquire_within(wait),
        BackupReason::Periodic | BackupReason::Manual => InFlight::acquire(),
    };
    let Some(_guard) = guard else {
        log::info!("Saves {reason:?} backup of {} skipped: another backup is running", game.title);
        return SavesBackupResult { skipped_reason: Some("already-running".into()), ..Default::default() };
    };
    match backup_inner(env, game, reason) {
        Ok(r) => r,
        Err(e) => {
            let message = format!("{e:#}");
            record_error(env.paths, &message);
            log::error!("Saves backup failed: {message}");
            SavesBackupResult { error: Some(message), ..Default::default() }
        }
    }
}

fn backup_inner(env: &SavesEnv, game: &SavesGame, reason: BackupReason) -> Result<SavesBackupResult> {
    let cfg = settings::load(env.paths)?.saves;
    if !reason.automatic() && !cfg.manual_backup_allowed() {
        return Ok(SavesBackupResult { skipped_reason: Some("disabled".into()), ..Default::default() });
    }
    if reason.automatic() && !cfg.auto_backup_for(&game.runner, &game.app_name) {
        let skipped = if cfg.mode() == SavesMode::Off { "disabled" } else { "off-for-game" };
        log::info!("Saves auto backup is off for {} ({skipped})", game.title);
        return Ok(SavesBackupResult { skipped_reason: Some(skipped.into()), ..Default::default() });
    }

    let home = env.probe.home();
    let roots = roots::game_roots(env, game);
    let files = scan::scan_game(env, game, &roots, &cfg);
    if files.is_empty() {
        log::info!("Saves backup of {} skipped: no save files found", game.title);
        return Ok(SavesBackupResult { skipped_reason: Some("no-saves".into()), ..Default::default() });
    }

    let backup_root = roots::backup_root(env.paths, &cfg, &home);
    let game_dir = backup_root.join(manifest::game_folder(&game.title, &game.app_name));
    let mode = reason.mode_str();
    // A file with the same path, size and mtime as in the newest earlier
    // backup is taken as unchanged: its sha256 is reused instead of hashing it.
    let previous = newest_own_backup(&game_dir, None);
    if reason.automatic() && unchanged_from_previous(previous.as_ref(), &files) {
        log::info!("Saves backup of {} skipped: no save files changed since the newest backup", game.title);
        return Ok(SavesBackupResult { skipped_reason: Some("unchanged".into()), ..Default::default() });
    }
    let stamp = manifest::backup_stamp();
    let dir = manifest::unique_backup_dir(&game_dir, mode, &stamp);
    fs::create_dir_all(&dir)?;

    let written = write_backup(&dir, game, &roots, &files, mode, previous.as_ref());
    let manifest = match written {
        Ok(m) => m,
        Err(e) => {
            let _ = manifest::remove_dir_all_if_exists(&dir);
            return Err(e);
        }
    };
    if manifest.files.is_empty() {
        let _ = manifest::remove_dir_all_if_exists(&dir);
        return Ok(SavesBackupResult { skipped_reason: Some("no-saves".into()), ..Default::default() });
    }

    let path_string = dir.to_string_lossy().into_owned();
    record_saves_backup(
        env.paths,
        &SavesRecord { at: Some(manifest.created.clone()), game: Some(game.title.clone()), path: Some(path_string.clone()), error: None },
    )?;
    log::info!("Saved {} files of {} to {path_string}", manifest.files.len(), game.title);
    Ok(SavesBackupResult {
        ran: true,
        backup_path: Some(path_string),
        files: Some(manifest.files.len() as u64),
        bytes: Some(manifest.total_bytes()),
        ..Default::default()
    })
}

type Fingerprint = (u64, u64);

fn newest_own_backup(game_dir: &Path, exclude: Option<&Path>) -> Option<(PathBuf, Manifest)> {
    let entries = fs::read_dir(game_dir).ok()?;
    let mut best: Option<(PathBuf, Manifest)> = None;
    for entry in entries.filter_map(Result::ok) {
        let dir = entry.path();
        if exclude == Some(dir.as_path()) || !dir.is_dir() {
            continue;
        }
        let Some(m) = manifest::read_manifest(&dir) else { continue };
        if !m.is_own() {
            continue;
        }
        if best.as_ref().is_none_or(|(_, b)| m.created > b.created) {
            best = Some((dir, m));
        }
    }
    best
}

/// Whether the current scan has exactly the files of `previous`, so an
/// automatic backup would only duplicate it. Same path/size/mtime counts as
/// unchanged; a touched file with a new mtime is hashed and counts as
/// unchanged when its bytes still match. Entries the current noise rules no
/// longer keep (for example Unreal's `Saved/Config`) are ignored in `previous`.
fn unchanged_from_previous(previous: Option<&(PathBuf, Manifest)>, files: &[scan::ScannedFile]) -> bool {
    let Some((prev_dir, manifest)) = previous else { return false };
    let mut old: BTreeMap<(String, String), (u64, u64, &str)> = BTreeMap::new();
    for f in &manifest.files {
        if scan::is_ignored_manifest_rel(&f.rel) {
            continue;
        }
        let Some(rel) = manifest::stored_rel(&f.root, &f.rel) else { continue };
        if !prev_dir.join(rel).is_file() {
            return false;
        }
        old.insert((f.root.clone(), f.rel.clone()), (f.size, f.mtime_ns, f.sha256.as_str()));
    }
    let mut seen = 0usize;
    for f in files {
        if manifest::stored_rel(&f.root, &f.rel).is_none() {
            continue;
        }
        seen += 1;
        let Some((old_size, old_mtime, old_sha)) = old.get(&(f.root.clone(), f.rel.clone())) else {
            return false;
        };
        let Ok(meta) = fs::metadata(&f.path) else { return false };
        if meta.len() != *old_size {
            return false;
        }
        if manifest::mtime_ns(&meta) != *old_mtime {
            if old_sha.is_empty() {
                return false;
            }
            let Ok(sha) = manifest::sha256_file(&f.path) else { return false };
            if sha != *old_sha {
                return false;
            }
        }
    }
    seen > 0 && seen == old.len()
}

fn previous_fingerprints(prev: &(PathBuf, Manifest)) -> std::collections::HashMap<(String, String), (&str, Fingerprint)> {
    let mut map = std::collections::HashMap::new();
    for f in &prev.1.files {
        if f.sha256.is_empty() {
            continue;
        }
        let Some(rel) = manifest::stored_rel(&f.root, &f.rel) else { continue };
        if prev.0.join(rel).is_file() {
            map.insert((f.root.clone(), f.rel.clone()), (f.sha256.as_str(), (f.size, f.mtime_ns)));
        }
    }
    map
}

fn write_backup(
    dir: &Path,
    game: &SavesGame,
    roots: &GameRoots,
    files: &[scan::ScannedFile],
    mode: &str,
    previous: Option<&(PathBuf, Manifest)>,
) -> Result<Manifest> {
    let mut manifest = Manifest {
        format: manifest::FORMAT,
        app: game.app_name.clone(),
        title: game.title.clone(),
        created: manifest::now_iso(),
        mode: mode.to_owned(),
        roots: used_roots(roots),
        files: Vec::new(),
        writer: manifest::WRITER.to_owned(),
        comment: String::new(),
        locked: false,
    };
    let fingerprints = previous.map(previous_fingerprints);
    for f in files {
        let Some(rel) = manifest::stored_rel(&f.root, &f.rel) else {
            log::warn!("skipping unsafe save path {}:{}", f.root, f.rel);
            continue;
        };
        let dst = dir.join(&rel);
        let reused: Option<(u64, String, u64)> = (|| {
            let (prev_dir, _) = previous?;
            let (sha, (size, mtime_ns)) = fingerprints.as_ref()?.get(&(f.root.clone(), f.rel.clone()))?;
            let src_meta = fs::metadata(&f.path).ok()?;
            let now = (src_meta.len(), manifest::mtime_ns(&src_meta));
            if now != (*size, *mtime_ns) {
                return None;
            }
            let prev_rel = manifest::stored_rel(&f.root, &f.rel)?;
            manifest::copy_file_atomic(&prev_dir.join(prev_rel), &dst).ok()?;
            Some((now.0, (*sha).to_owned(), now.1))
        })();
        let copied = match reused {
            Some(v) => Ok(v),
            None => manifest::copy_file_hashing(&f.path, &dst),
        };
        match copied {
            Ok((size, sha256, mtime_ns)) => {
                manifest.files.push(ManifestFile { root: f.root.clone(), rel: f.rel.clone(), size, mtime_ns, sha256 })
            }
            Err(e) => {
                log::warn!("saving {}: skipping unreadable file {}: {e}", game.title, f.path.display());
                let _ = fs::remove_file(&dst);
            }
        }
    }
    if !manifest.files.is_empty() {
        manifest::write_manifest(dir, &manifest)?;
    }
    Ok(manifest)
}

/// Arguments of `backupAfterPlay`.
#[derive(Debug, Clone)]
pub struct AfterPlay {
    pub app_name: String,
    pub title: String,
    pub runner: String,
    pub elapsed_seconds: u64,
}

/// `backupAfterPlay`: skips sessions shorter than [`SKIP_SESSION_SECONDS`]
/// (returns `None`), otherwise runs an automatic backup.
pub fn backup_after_play(env: &SavesEnv, play: &AfterPlay) -> Option<SavesBackupResult> {
    if play.elapsed_seconds < SKIP_SESSION_SECONDS {
        log::info!("Skipping saves auto backup; session was only {}s", play.elapsed_seconds);
        return None;
    }
    let game = SavesGame::of_session(env.paths, &play.app_name, &play.title, &play.runner);
    let result = backup_for_game(env, &game, BackupReason::Auto);
    if !result.ran {
        if let Some(e) = &result.error {
            log::error!("Saves backup after play failed: {e}");
        }
    }
    Some(result)
}

/// The desktop notification `(title, body)` for a finished backup.
pub fn notification(result: &SavesBackupResult, title: &str) -> Option<(String, String)> {
    if !result.ran {
        return None;
    }
    let body = match &result.backup_path {
        Some(p) => tr!("Saved {name} to {path}", name = title, path = p),
        None => tr!("Saved a backup for {name}", name = title),
    };
    Some(("Heronite".into(), body))
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_data::models::SavesPath;
    use heronite_launch::probe::FakeProbe;

    use crate::saves::BACKUP_IN_FLIGHT_LOCK;
    use crate::settings_ext::{
        set_saves_auto_backup, set_saves_auto_backup_override, set_saves_game_paths, set_saves_settings, SavesSettingsPatch,
    };

    fn roots(home: &Path) -> GameRoots {
        GameRoots {
            prefix: None,
            install: None,
            userdata: None,
            home: home.to_string_lossy().into_owned(),
            steam_app_id: None,
            dedicated_prefix: false,
            windows_game: false,
        }
    }

    fn scanned(path: &Path) -> scan::ScannedFile {
        scan::ScannedFile { root: "home".into(), rel: "save.sav".into(), path: path.to_path_buf(), source: scan::SaveSource::UserConfig }
    }

    #[test]
    fn unchanged_file_reuses_previous_hash_and_change_rehashes() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("save.sav");
        fs::write(&src, b"hello").unwrap();
        let roots = roots(dir.path());
        let game = SavesGame { app_name: "g".into(), title: "Game".into(), runner: "sideload".into(), steam_app_id: None };

        let b1 = dir.path().join("b1");
        fs::create_dir_all(&b1).unwrap();
        let m1 = write_backup(&b1, &game, &roots, &[scanned(&src)], "manual", None).unwrap();

        let b2 = dir.path().join("b2");
        fs::create_dir_all(&b2).unwrap();
        let prev1 = (b1.clone(), m1.clone());
        let m2 = write_backup(&b2, &game, &roots, &[scanned(&src)], "manual", Some(&prev1)).unwrap();
        assert_eq!(m1.files.len(), 1);
        assert_eq!(m2.files.len(), 1);
        assert_eq!(m1.files[0].sha256, m2.files[0].sha256);
        assert!(b2.join("home/save.sav").is_file());

        // Same path, different content: the mtime changes and it hashes anew.
        std::thread::sleep(Duration::from_millis(10));
        fs::write(&src, b"world").unwrap();
        let b3 = dir.path().join("b3");
        fs::create_dir_all(&b3).unwrap();
        let prev2 = (b2.clone(), m2.clone());
        let m3 = write_backup(&b3, &game, &roots, &[scanned(&src)], "manual", Some(&prev2)).unwrap();
        assert_ne!(m1.files[0].sha256, m3.files[0].sha256);
        assert_eq!(m3.files[0].sha256, manifest::sha256_bytes(b"world"));
    }

    #[test]
    fn newest_own_backup_skips_legacy_and_the_new_folder() {
        let dir = tempfile::tempdir().unwrap();
        let legacy = dir.path().join("legacy");
        fs::create_dir_all(&legacy).unwrap();
        let mut old = Manifest { format: manifest::FORMAT, created: "2025-01-01".into(), ..Default::default() };
        old.writer = "old-script".into();
        manifest::write_manifest(&legacy, &old).unwrap();
        let own = dir.path().join("own");
        fs::create_dir_all(&own).unwrap();
        let mut m = Manifest { format: manifest::FORMAT, created: "2026-01-01".into(), ..Default::default() };
        m.writer = manifest::WRITER.into();
        manifest::write_manifest(&own, &m).unwrap();
        let new = dir.path().join("new");
        fs::create_dir_all(&new).unwrap();
        let found = newest_own_backup(dir.path(), Some(&new)).unwrap();
        assert_eq!(found.0, own);
    }

    #[test]
    fn unchanged_scan_matches_previous_backup_until_a_file_changes() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("save.sav");
        fs::write(&src, b"hello").unwrap();
        let roots = roots(dir.path());
        let game = SavesGame { app_name: "g".into(), title: "Game".into(), runner: "sideload".into(), steam_app_id: None };
        let b1 = dir.path().join("b1");
        fs::create_dir_all(&b1).unwrap();
        let m1 = write_backup(&b1, &game, &roots, &[scanned(&src)], "auto", None).unwrap();
        let prev = (b1.clone(), m1.clone());

        assert!(unchanged_from_previous(Some(&prev), &[scanned(&src)]));

        // Touched but same bytes: still unchanged.
        std::thread::sleep(Duration::from_millis(10));
        fs::write(&src, b"hello").unwrap();
        assert!(unchanged_from_previous(Some(&prev), &[scanned(&src)]));

        // Same size, different bytes: changed.
        std::thread::sleep(Duration::from_millis(10));
        fs::write(&src, b"world").unwrap();
        assert!(!unchanged_from_previous(Some(&prev), &[scanned(&src)]));

        // An extra or missing file is a change too.
        let extra = dir.path().join("extra.sav");
        fs::write(&extra, b"x").unwrap();
        let mut extra_scanned = scanned(&extra);
        extra_scanned.rel = "extra.sav".into();
        assert!(!unchanged_from_previous(Some(&prev), &[scanned(&src), extra_scanned]));
        assert!(!unchanged_from_previous(Some(&prev), &[]));
        assert!(!unchanged_from_previous(None, &[scanned(&src)]));
    }

    #[test]
    fn previous_noise_entries_are_ignored_when_matching() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("save.sav");
        fs::write(&src, b"save").unwrap();
        let noise = dir.path().join("Engine.ini");
        fs::write(&noise, b"cfg").unwrap();
        let mut noise_scanned = scanned(&noise);
        noise_scanned.root = "prefix".into();
        noise_scanned.rel = "drive_c/users/steamuser/AppData/Local/SB/Saved/Config/WindowsNoEditor/Engine.ini".into();
        let crash = dir.path().join("CrashContext.runtime-xml");
        fs::write(&crash, b"crash").unwrap();
        let mut crash_scanned = scanned(&crash);
        crash_scanned.root = "prefix".into();
        crash_scanned.rel = "drive_c/users/steamuser/AppData/Local/SB/Saved/Crashes/cc/CrashContext.runtime-xml".into();
        let roots = roots(dir.path());
        let game = SavesGame { app_name: "g".into(), title: "Game".into(), runner: "sideload".into(), steam_app_id: None };
        let b1 = dir.path().join("b1");
        fs::create_dir_all(&b1).unwrap();
        let m1 = write_backup(&b1, &game, &roots, &[scanned(&src), noise_scanned, crash_scanned], "auto", None).unwrap();
        assert_eq!(m1.files.len(), 3);
        assert!(unchanged_from_previous(Some(&(b1, m1)), &[scanned(&src)]));
    }

    fn prepare_home_game(dir: &Path) -> (DataPaths, FakeProbe) {
        let home = dir.join("home");
        fs::create_dir_all(home.join("saves")).unwrap();
        let paths = DataPaths::at(dir.join("data"));
        let probe = FakeProbe::new(&home.to_string_lossy());
        set_saves_game_paths(
            &paths,
            "sideload",
            "g",
            &[SavesPath { root: "home".into(), path: "saves".into(), extra: Default::default() }],
        )
        .unwrap();
        // Isolate from the real Ludusavi config (XDG_CONFIG_HOME may point at
        // the user's actual backups folder).
        set_saves_settings(
            &paths,
            &SavesSettingsPatch { backup_path: Some(dir.join("backups").to_string_lossy().into_owned()), ..Default::default() },
        )
        .unwrap();
        (paths, probe)
    }

    fn simple_game() -> SavesGame {
        SavesGame { app_name: "g".into(), title: "Game".into(), runner: "sideload".into(), steam_app_id: None }
    }

    #[test]
    fn manual_backup_writes_a_manifest_and_runs_again_when_unchanged() {
        let _serial = BACKUP_IN_FLIGHT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let (paths, probe) = prepare_home_game(dir.path());
        fs::write(dir.path().join("home/saves/save.sav"), b"hello").unwrap();
        let env = SavesEnv::new(&paths, &probe);
        let game = simple_game();

        let first = backup_for_game(&env, &game, BackupReason::Manual);
        assert!(first.ran, "{first:?}");
        assert_eq!(first.skipped_reason, None);
        assert_eq!(first.files, Some(1));
        assert_eq!(first.bytes, Some(5));
        assert_eq!(first.error, None);
        let path = PathBuf::from(first.backup_path.clone().unwrap());
        let manifest = manifest::read_manifest(&path).unwrap();
        assert_eq!(manifest.app, "g");
        assert_eq!(manifest.title, "Game");
        assert_eq!(manifest.mode, "manual");
        assert!(manifest.is_own());
        let expected_home = dir.path().join("home").to_string_lossy().into_owned();
        assert_eq!(manifest.roots.get("home").map(String::as_str), Some(expected_home.as_str()));
        assert_eq!(manifest.files.len(), 1);
        assert_eq!(manifest.files[0].root, "home");
        assert_eq!(manifest.files[0].rel, "saves/save.sav");
        assert_eq!(manifest.files[0].sha256, manifest::sha256_bytes(b"hello"));
        assert!(path.join("home/saves/save.sav").is_file());

        let recorded = settings::load(&paths).unwrap().saves;
        assert_eq!(recorded.last_backup_game.as_deref(), Some("Game"));
        assert_eq!(recorded.last_backup_path.as_deref(), first.backup_path.as_deref());
        assert_eq!(recorded.last_backup_at, Some(manifest.created.clone()));
        assert_eq!(recorded.last_error, None);

        // Manual backups do not skip an unchanged scan.
        let second = backup_for_game(&env, &game, BackupReason::Manual);
        assert!(second.ran, "{second:?}");
        assert_ne!(second.backup_path, first.backup_path);
    }

    #[test]
    fn automatic_backup_skips_when_unchanged_and_runs_after_a_change() {
        let _serial = BACKUP_IN_FLIGHT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let (paths, probe) = prepare_home_game(dir.path());
        set_saves_settings(&paths, &SavesSettingsPatch { mode: Some("auto".into()), ..Default::default() }).unwrap();
        let save = dir.path().join("home/saves/save.sav");
        fs::write(&save, b"hello").unwrap();
        let env = SavesEnv::new(&paths, &probe);
        let game = simple_game();

        let first = backup_for_game(&env, &game, BackupReason::Auto);
        assert!(first.ran, "{first:?}");

        let second = backup_for_game(&env, &game, BackupReason::Auto);
        assert!(!second.ran);
        assert_eq!(second.skipped_reason.as_deref(), Some("unchanged"));
        assert_eq!(second.error, None);
        let periodic = backup_for_game(&env, &game, BackupReason::Periodic);
        assert_eq!(periodic.skipped_reason.as_deref(), Some("unchanged"));

        std::thread::sleep(Duration::from_millis(10));
        fs::write(&save, b"changed bytes").unwrap();
        let third = backup_for_game(&env, &game, BackupReason::Auto);
        assert!(third.ran, "{third:?}");
        assert_ne!(third.backup_path, first.backup_path);

        std::thread::sleep(Duration::from_millis(10));
        fs::write(&save, b"periodic bytes!").unwrap();
        let fourth = backup_for_game(&env, &game, BackupReason::Periodic);
        assert!(fourth.ran, "{fourth:?}");
        let manifest = manifest::read_manifest(&PathBuf::from(fourth.backup_path.unwrap())).unwrap();
        assert_eq!(manifest.mode, "periodic");
    }

    #[test]
    fn backup_reasons_honor_mode_and_per_game_overrides() {
        let _serial = BACKUP_IN_FLIGHT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let (paths, probe) = prepare_home_game(dir.path());
        let save = dir.path().join("home/saves/save.sav");
        fs::write(&save, b"v1").unwrap();
        let env = SavesEnv::new(&paths, &probe);
        let game = simple_game();

        assert!(backup_for_game(&env, &game, BackupReason::Auto).ran);

        // Automatic backups off for this game only.
        set_saves_auto_backup(&paths, "sideload", "g", false).unwrap();
        assert_eq!(backup_for_game(&env, &game, BackupReason::Auto).skipped_reason.as_deref(), Some("off-for-game"));
        assert_eq!(backup_for_game(&env, &game, BackupReason::Periodic).skipped_reason.as_deref(), Some("off-for-game"));
        fs::write(&save, b"v2--").unwrap();
        assert!(backup_for_game(&env, &game, BackupReason::Manual).ran, "manual backups stay allowed");

        // Manual mode: automatic backups stay off until this game is turned on.
        set_saves_auto_backup_override(&paths, "sideload", "g", None).unwrap();
        set_saves_settings(&paths, &SavesSettingsPatch { mode: Some("manual".into()), ..Default::default() }).unwrap();
        fs::write(&save, b"v3----").unwrap();
        assert_eq!(backup_for_game(&env, &game, BackupReason::Auto).skipped_reason.as_deref(), Some("off-for-game"));
        assert_eq!(backup_for_game(&env, &game, BackupReason::Periodic).skipped_reason.as_deref(), Some("off-for-game"));
        assert!(backup_for_game(&env, &game, BackupReason::Manual).ran);
        set_saves_auto_backup(&paths, "sideload", "g", true).unwrap();
        fs::write(&save, b"v4------").unwrap();
        assert!(backup_for_game(&env, &game, BackupReason::Auto).ran);

        // Off mode refuses every reason, including manual.
        set_saves_settings(&paths, &SavesSettingsPatch { mode: Some("off".into()), ..Default::default() }).unwrap();
        for reason in [BackupReason::Auto, BackupReason::Periodic, BackupReason::Manual] {
            let r = backup_for_game(&env, &game, reason);
            assert_eq!(r.skipped_reason.as_deref(), Some("disabled"), "{reason:?}: {r:?}");
            assert!(!r.ran);
        }
    }

    #[test]
    fn backup_without_save_files_reports_no_saves_and_creates_nothing() {
        let _serial = BACKUP_IN_FLIGHT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        fs::create_dir_all(home.join("empty")).unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        let probe = FakeProbe::new(&home.to_string_lossy());
        set_saves_game_paths(
            &paths,
            "sideload",
            "g",
            &[SavesPath { root: "home".into(), path: "empty".into(), extra: Default::default() }],
        )
        .unwrap();
        let env = SavesEnv::new(&paths, &probe);
        let game = simple_game();
        for reason in [BackupReason::Manual, BackupReason::Auto, BackupReason::Periodic] {
            let r = backup_for_game(&env, &game, reason);
            assert!(!r.ran);
            assert_eq!(r.skipped_reason.as_deref(), Some("no-saves"), "{reason:?}: {r:?}");
        }
        assert!(!paths.root.join("saves").exists(), "no backup folder is created when nothing was found");
    }

    #[test]
    fn backups_skip_a_save_folder_holding_only_game_options() {
        let _serial = BACKUP_IN_FLIGHT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let saves = home.join("saves");
        fs::create_dir_all(&saves).unwrap();
        fs::write(saves.join("dc_options.json"), b"{}").unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        let probe = FakeProbe::new(&home.to_string_lossy());
        set_saves_game_paths(
            &paths,
            "sideload",
            "g",
            &[SavesPath { root: "home".into(), path: "saves".into(), extra: Default::default() }],
        )
        .unwrap();
        let backups = dir.path().join("backups");
        set_saves_settings(&paths, &SavesSettingsPatch { backup_path: Some(backups.to_string_lossy().into_owned()), ..Default::default() })
            .unwrap();
        let env = SavesEnv::new(&paths, &probe);
        let game = simple_game();

        // Only the game's options file is present (no progress save yet): no backup.
        for reason in [BackupReason::Auto, BackupReason::Periodic, BackupReason::Manual] {
            let r = backup_for_game(&env, &game, reason);
            assert!(!r.ran, "{reason:?}: {r:?}");
            assert_eq!(r.skipped_reason.as_deref(), Some("no-saves"), "{reason:?}: {r:?}");
        }
        assert!(!backups.exists(), "options alone must not create a backup");

        // Once a real save appears it is backed up without the options file.
        fs::write(saves.join("user_0.dat"), b"progress").unwrap();
        let r = backup_for_game(&env, &game, BackupReason::Auto);
        assert!(r.ran, "{r:?}");
        assert_eq!(r.files, Some(1));
        let manifest = manifest::read_manifest(&PathBuf::from(r.backup_path.unwrap())).unwrap();
        let rels: Vec<&str> = manifest.files.iter().map(|f| f.rel.as_str()).collect();
        assert_eq!(rels, vec!["saves/user_0.dat"]);
    }

    #[test]
    fn backup_is_skipped_while_another_backup_is_in_flight() {
        let _serial = BACKUP_IN_FLIGHT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let (paths, probe) = prepare_home_game(dir.path());
        fs::write(dir.path().join("home/saves/save.sav"), b"hello").unwrap();
        let env = SavesEnv::new(&paths, &probe);
        let game = simple_game();

        let held = InFlight::acquire().expect("the in-flight flag should start free");
        assert!(InFlight::acquire().is_none());
        assert!(InFlight::acquire_within(Duration::ZERO).is_none());
        for reason in [BackupReason::Manual, BackupReason::Periodic] {
            let r = backup_for_game(&env, &game, reason);
            assert_eq!(r.skipped_reason.as_deref(), Some("already-running"), "{reason:?}");
            assert!(!r.ran);
        }
        let started = std::time::Instant::now();
        let r = backup_for_game_within(&env, &game, BackupReason::Auto, Duration::from_millis(20));
        assert_eq!(r.skipped_reason.as_deref(), Some("already-running"));
        assert!(started.elapsed() >= Duration::from_millis(15));
        drop(held);
        assert!(InFlight::acquire().is_some());
        let r = backup_for_game(&env, &game, BackupReason::Manual);
        assert!(r.ran, "{r:?}");
    }

    #[test]
    fn in_flight_acquire_within_waits_for_the_running_backup_to_finish() {
        let _serial = BACKUP_IN_FLIGHT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let held = InFlight::acquire().unwrap();
        let releaser = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(30));
            drop(held);
        });
        let acquired = InFlight::acquire_within(Duration::from_secs(2));
        assert!(acquired.is_some());
        drop(acquired);
        releaser.join().unwrap();
    }

    #[test]
    fn backup_reports_and_records_settings_read_errors() {
        let _serial = BACKUP_IN_FLIGHT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        let probe = FakeProbe::new(&dir.path().join("home").to_string_lossy());
        fs::create_dir_all(paths.collection_settings().parent().unwrap()).unwrap();
        fs::write(paths.collection_settings(), b"{ not json").unwrap();
        let env = SavesEnv::new(&paths, &probe);

        let r = backup_for_game(&env, &simple_game(), BackupReason::Manual);
        assert!(!r.ran);
        assert_eq!(r.skipped_reason, None);
        let error = r.error.expect("a settings read failure must be reported");
        assert!(error.contains("settings.json"), "{error}");
        assert_eq!(fs::read(paths.collection_settings()).unwrap(), b"{ not json");
    }

    #[test]
    fn after_play_skips_short_sessions_and_runs_an_automatic_backup_otherwise() {
        let _serial = BACKUP_IN_FLIGHT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let (paths, probe) = prepare_home_game(dir.path());
        fs::write(dir.path().join("home/saves/save.sav"), b"hello").unwrap();
        let env = SavesEnv::new(&paths, &probe);
        let play = |elapsed| AfterPlay { app_name: "g".into(), title: "Game".into(), runner: "sideload".into(), elapsed_seconds: elapsed };

        assert!(backup_after_play(&env, &play(SKIP_SESSION_SECONDS - 1)).is_none());
        assert!(!paths.root.join("saves").exists(), "a short session must not create backups");

        let result = backup_after_play(&env, &play(SKIP_SESSION_SECONDS)).expect("five seconds is long enough");
        assert!(result.ran, "{result:?}");
        let manifest = manifest::read_manifest(&PathBuf::from(result.backup_path.unwrap())).unwrap();
        assert_eq!(manifest.mode, "auto");

        set_saves_settings(&paths, &SavesSettingsPatch { mode: Some("off".into()), ..Default::default() }).unwrap();
        let skipped = backup_after_play(&env, &play(SKIP_SESSION_SECONDS)).unwrap();
        assert_eq!(skipped.skipped_reason.as_deref(), Some("disabled"));
    }

    #[test]
    fn of_session_reads_the_steam_app_id_from_the_overlay_meta() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        fs::create_dir_all(paths.local_meta().parent().unwrap()).unwrap();
        fs::write(
            paths.local_meta(),
            serde_json::json!({
                "games": {
                    "g": {
                        "appName": "g",
                        "runner": "steam",
                        "steamAppId": "12345",
                        "title": "Game"
                    }
                }
            })
            .to_string(),
        )
        .unwrap();
        let game = SavesGame::of_session(&paths, "g", "Game", "steam");
        assert_eq!(game.steam_app_id.as_deref(), Some("12345"));
        let missing = SavesGame::of_session(&paths, "other", "Other", "sideload");
        assert_eq!(missing.steam_app_id, None);
        assert_eq!(missing.app_name, "other");
        assert_eq!(missing.runner, "sideload");
    }

    #[test]
    fn notification_reports_only_finished_backups() {
        assert_eq!(notification(&SavesBackupResult::default(), "Game"), None);
        let skipped = SavesBackupResult { skipped_reason: Some("unchanged".into()), ..Default::default() };
        assert_eq!(notification(&skipped, "Game"), None);
        let failed = SavesBackupResult { error: Some("boom".into()), ..Default::default() };
        assert_eq!(notification(&failed, "Game"), None);

        let with_path = SavesBackupResult { ran: true, backup_path: Some("/b/1".into()), ..Default::default() };
        let expected = heronite_i18n::tr!("Saved {name} to {path}", name = "Game", path = "/b/1");
        assert_eq!(notification(&with_path, "Game"), Some(("Heronite".to_string(), expected)));
        let no_path = SavesBackupResult { ran: true, ..Default::default() };
        let expected = heronite_i18n::tr!("Saved a backup for {name}", name = "Game");
        assert_eq!(notification(&no_path, "Game"), Some(("Heronite".to_string(), expected)));
    }

    #[test]
    fn write_backup_skips_unsafe_paths_and_unreadable_files() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("save.sav");
        fs::write(&src, b"save").unwrap();
        let missing = dir.path().join("missing.sav");
        let roots = roots(dir.path());
        let game = simple_game();
        let mut unsafe_file = scanned(&src);
        unsafe_file.rel = "../escape.sav".into();
        let mut missing_file = scanned(&missing);
        missing_file.rel = "missing.sav".into();
        let out = dir.path().join("out");
        fs::create_dir_all(&out).unwrap();

        let manifest = write_backup(&out, &game, &roots, &[unsafe_file, missing_file], "manual", None).unwrap();
        assert!(manifest.files.is_empty());
        assert!(!out.join("manifest.json").exists(), "an empty backup gets no manifest");
        assert!(!out.parent().unwrap().join("escape.sav").exists());

        let mut missing_file = scanned(&missing);
        missing_file.rel = "missing.sav".into();
        let ok = write_backup(&out, &game, &roots, &[scanned(&src), missing_file], "manual", None).unwrap();
        assert_eq!(ok.files.len(), 1);
        assert_eq!(ok.files[0].rel, "save.sav");
        assert_eq!(ok.total_bytes(), 4);
        assert!(out.join("home/save.sav").is_file());
        assert!(!out.join("home/missing.sav").exists());
    }
}
