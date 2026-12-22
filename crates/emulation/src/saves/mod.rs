//! The in-app save backup engine: finds a game's save files, copies them
//! into self-describing backup folders (`manifest.json`), restores them
//! into the game's current prefix/folders with an undo copy, and lists the
//! backups of the old Ludusavi and helper-script formats read-only.

pub mod backup;
pub mod features;
pub mod legacy;
pub mod list;
pub mod ludusavi;
pub mod manage;
pub mod manifest;
pub mod periodic;
pub mod precise;
pub mod restore;
pub mod roots;
pub mod scan;
pub mod snapshot;
pub mod watch;
pub mod wine;
pub mod yaml;

use heronite_data::DataPaths;
use heronite_launch::probe::Probe;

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
