//! Host services the save engine reads from and records into.

use std::path::PathBuf;

use anyhow::Result;

use crate::config::SavesSettings;
use crate::engine::backup::SavesGame;

/// Local metadata kept by the host for a game.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LocalMetaInfo {
    pub steam_app_id: Option<String>,
    pub windows_executable: Option<String>,
    pub windows_install_directory: Option<String>,
}

/// A game's entry in the host's sideload library.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SideloadInfo {
    pub install_path: Option<String>,
    pub folder_name: Option<String>,
    pub executable: Option<String>,
    pub platform: Option<String>,
}

/// Steam folders resolved for a Steam app id.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SteamData {
    pub install: Option<String>,
    pub userdata: Option<String>,
    pub library_roots: Vec<String>,
}

/// Outcome of a save backup to record in the host's settings/status.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BackupRecord {
    pub at: Option<String>,
    pub game: Option<String>,
    pub path: Option<String>,
    pub error: Option<String>,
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

/// What the save engine needs from the application hosting it.
pub trait SavesHost {
    /// The user's home folder.
    fn home(&self) -> String;
    /// Whether a path exists on this machine.
    fn exists(&self, path: &str) -> bool;
    /// The host's data folder (`<data>/saves` is the default backup folder).
    fn data_root(&self) -> PathBuf;
    /// The host's current save settings.
    fn load_saves_settings(&self) -> Result<SavesSettings>;

    /// Overlay metadata of a game.
    fn local_meta(&self, app_name: &str) -> LocalMetaInfo;
    /// The game's entry in the sideload library, if any.
    fn sideload(&self, game: &SavesGame) -> Option<SideloadInfo>;
    /// Install folder from Legendary's `installed.json` (raw path).
    fn legendary_install_path(&self, game: &SavesGame) -> Option<String>;
    /// Steam install/userdata/library folders for an app id.
    fn steam_data(&self, steam_app_id: &str) -> SteamData;
    /// The Wine prefix configured in the game's settings (raw path).
    fn configured_wine_prefix(&self, app_name: &str) -> Option<String>;
    /// The shared Wine prefix folders games share by default.
    fn shared_wine_prefixes(&self, home: &str) -> Vec<String>;

    /// The Epic/Legendary save path from `installed.json` (raw path).
    fn epic_save_path(&self, app_name: &str) -> Option<String>;
    /// Save locations recorded in the game's config (raw paths).
    fn game_config_save_locations(&self, app_name: &str, home: &str) -> Vec<String>;

    /// Records a backup attempt/status.
    fn record_saves_backup(&self, record: &BackupRecord) -> Result<()>;
    /// Removes learned locations that match current noise rules.
    fn cleanup_learned_noise(&self) -> Result<usize>;
    /// Records locations learned by a session snapshot diff.
    fn record_learned_saves(&self, runner: &str, app_name: &str, observations: &[LearnedObservation]) -> Result<()>;
    /// Records verified locations imported from an external manifest.
    fn import_learned_saves(&self, runner: &str, app_name: &str, observations: &[LearnedObservation]) -> Result<usize>;
}
