//! Backing up one game: scan its saves, copy them into a dated backup
//! folder with a `manifest.json`, record the last backup.

use std::fs;
use std::path::Path;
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
    /// 'disabled' | 'off-for-game' | 'already-running' | 'no-saves'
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

#[cfg(test)]
pub(super) fn test_lock() -> std::sync::MutexGuard<'static, ()> {
    static L: std::sync::Mutex<()> = std::sync::Mutex::new(());
    L.lock().unwrap_or_else(|e| e.into_inner())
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
    let stamp = manifest::backup_stamp();
    let dir = manifest::unique_backup_dir(&game_dir, mode, &stamp);
    fs::create_dir_all(&dir)?;

    let written = write_backup(&dir, game, &roots, &files, mode);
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

fn write_backup(dir: &Path, game: &SavesGame, roots: &GameRoots, files: &[scan::ScannedFile], mode: &str) -> Result<Manifest> {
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
    for f in files {
        let Some(rel) = manifest::stored_rel(&f.root, &f.rel) else {
            log::warn!("skipping unsafe save path {}:{}", f.root, f.rel);
            continue;
        };
        let dst = dir.join(&rel);
        match manifest::copy_file_hashing(&f.path, &dst) {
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
        Some(p) => tr!("Saved {name} to {path}", title, path = p),
        None => tr!("Saved a backup for {name}", title),
    };
    Some(("Heronite".into(), body))
}
