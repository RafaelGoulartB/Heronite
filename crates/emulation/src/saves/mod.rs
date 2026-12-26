//! The save backup engine as integrated into Heronite: the engine itself
//! lives in `heronite_saves`; this module adapts Heronite's data folder,
//! settings, metadata and UI strings to it.

pub mod backup;
pub mod ludusavi;
pub mod manage;
pub mod restore;
pub mod roots;

pub use heronite_saves::engine::{features, legacy, list, manifest, periodic, precise, scan, snapshot, vdf, watch, wine, yaml};

use std::path::PathBuf;

use anyhow::Result;
use heronite_data::models::{LocalMetaFile, SideloadLibraryFile};
use heronite_data::{json_store, settings, DataPaths};
use heronite_launch::probe::Probe;
use heronite_launch::settings::{load_game_settings, GlobalSettings};
use heronite_launch::steam::SteamLocator;
use heronite_saves::config::SavesSettings;
use heronite_saves::host::{BackupRecord, LearnedObservation, LocalMetaInfo, SavesHost, SideloadInfo, SteamData};

/// What the engine reads from the machine: Heronite's data folder and the
/// host probe.
#[derive(Clone, Copy)]
pub struct SavesEnv<'a> {
    pub paths: &'a DataPaths,
    pub probe: &'a dyn Probe,
}

impl<'a> SavesEnv<'a> {
    pub fn new(paths: &'a DataPaths, probe: &'a dyn Probe) -> Self {
        Self { paths, probe }
    }
}

impl SavesHost for SavesEnv<'_> {
    fn home(&self) -> String {
        self.probe.home()
    }

    fn exists(&self, path: &str) -> bool {
        self.probe.exists(path)
    }

    fn data_root(&self) -> PathBuf {
        self.paths.root.clone()
    }

    fn load_saves_settings(&self) -> Result<SavesSettings> {
        settings::load(self.paths).map(|s| s.saves)
    }

    fn local_meta(&self, app_name: &str) -> LocalMetaInfo {
        let metas: LocalMetaFile = json_store::read(&self.paths.local_meta()).unwrap_or_default();
        let Some(m) = metas.games.get(app_name) else { return LocalMetaInfo::default() };
        LocalMetaInfo {
            steam_app_id: m.steam_app_id.clone(),
            windows_executable: m.windows_executable.clone(),
            windows_install_directory: m.windows_install_directory.clone(),
        }
    }

    fn sideload(&self, game: &heronite_saves::engine::backup::SavesGame) -> Option<SideloadInfo> {
        let file: SideloadLibraryFile = json_store::read(&self.paths.sideload_library()).ok()?;
        let g = file.games.into_iter().find(|g| g.app_name == game.app_name && (g.runner == game.runner || g.runner.is_empty()))?;
        Some(SideloadInfo {
            install_path: g.install.install_path.clone(),
            folder_name: g.folder_name.clone(),
            executable: g.install.executable.clone(),
            platform: g.install.platform.clone(),
        })
    }

    fn legendary_install_path(&self, game: &heronite_saves::engine::backup::SavesGame) -> Option<String> {
        if game.runner != "legendary" {
            return None;
        }
        let doc = json_store::read_value(&self.paths.legendary_config_dir().join("installed.json")).ok()?;
        let path = doc.get(game.app_name.as_str())?.get("install_path")?.as_str()?;
        Some(path.to_string())
    }

    fn steam_data(&self, steam_app_id: &str) -> SteamData {
        let global = GlobalSettings::load(self.paths);
        let locator = SteamLocator::detect(&global, self.probe);
        SteamData {
            install: locator.install_dir(steam_app_id).map(|p| p.to_string_lossy().into_owned()),
            userdata: locator.userdata_dir(steam_app_id).map(|p| p.to_string_lossy().into_owned()),
            library_roots: locator.library_roots().iter().map(|p| p.to_string_lossy().into_owned()).collect(),
        }
    }

    fn configured_wine_prefix(&self, app_name: &str) -> Option<String> {
        let global = GlobalSettings::load(self.paths);
        let settings = load_game_settings(self.paths, app_name, &global, self.probe);
        (!settings.wine_prefix.trim().is_empty()).then_some(settings.wine_prefix)
    }

    fn shared_wine_prefixes(&self, home: &str) -> Vec<String> {
        vec![
            format!("{}/default", heronite_data::game_config::default_wine_prefix_dir(home)),
            heronite_data::game_config::shared_wine_prefix(home),
        ]
    }

    fn epic_save_path(&self, app_name: &str) -> Option<String> {
        let doc = json_store::read_value(&self.paths.legendary_config_dir().join("installed.json")).ok()?;
        let path = doc.get(app_name)?.get("save_path")?.as_str()?;
        Some(path.to_string())
    }

    fn game_config_save_locations(&self, app_name: &str, home: &str) -> Vec<String> {
        let settings = heronite_data::game_config::load_game(self.paths, app_name, home);
        let mut out = Vec::new();
        if let Some(serde_json::Value::String(path)) = settings.get("savesPath") {
            if !path.trim().is_empty() {
                out.push(path.clone());
            }
        }
        if let Some(serde_json::Value::Array(list)) = settings.get("gogSaves") {
            for entry in list {
                if let Some(path) = entry.get("location").and_then(serde_json::Value::as_str).filter(|s| !s.trim().is_empty()) {
                    out.push(path.to_string());
                }
            }
        }
        out
    }

    fn record_saves_backup(&self, record: &BackupRecord) -> Result<()> {
        let rec = crate::settings_ext::SavesRecord {
            at: record.at.clone(),
            game: record.game.clone(),
            path: record.path.clone(),
            error: record.error.clone(),
        };
        crate::settings_ext::record_saves_backup(self.paths, &rec)
    }

    fn cleanup_learned_noise(&self) -> Result<usize> {
        crate::settings_ext::cleanup_learned_noise(self.paths)
    }

    fn record_learned_saves(&self, runner: &str, app_name: &str, observations: &[LearnedObservation]) -> Result<()> {
        crate::settings_ext::record_learned_saves(self.paths, runner, app_name, observations)
    }

    fn import_learned_saves(&self, runner: &str, app_name: &str, observations: &[LearnedObservation]) -> Result<usize> {
        crate::settings_ext::import_learned_saves(self.paths, runner, app_name, observations)
    }
}

/// Serializes tests that take the process-wide backup in-flight flag.
#[cfg(test)]
pub(crate) static BACKUP_IN_FLIGHT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub use backup::{
    backup_after_play, backup_for_game, notification, AfterPlay, BackupReason, SavesBackupResult, SavesGame, AFTER_PLAY_WAIT,
    SKIP_SESSION_SECONDS,
};
pub use list::{list_backups, BackupEntry, BackupFormat};
pub use manage::{delete_backup, set_locked, set_name};
pub use periodic::{periodic_backup, PeriodicBackups, PeriodicTick};
pub use restore::{
    apply_restore, plan_restore, steam_game_running, target_for_game, wine_user, PlannedFile, RestoreOutcome, RestorePlan, RestoreStatus,
    RestoreTarget,
};
pub use scan::{scan_game, SaveSource, ScannedFile};
pub use snapshot::{capture as capture_snapshot, finish_session, finish_session_after, Snapshot, AFTER_SESSION_GRACE};
pub use watch::SessionWatcher;

#[cfg(test)]
mod tests;
