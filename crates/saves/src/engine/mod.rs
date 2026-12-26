//! The save backup engine: finds a game's save files, copies them into
//! self-describing backup folders (`manifest.json`), restores them into the
//! game's current prefix/folders with an undo copy, and lists the backups of
//! the old Ludusavi and helper-script formats read-only.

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
pub mod vdf;
pub mod watch;
pub mod wine;
pub mod yaml;

pub use crate::host::{BackupRecord, LearnedObservation, LocalMetaInfo, SavesHost, SideloadInfo, SteamData};
pub use scan::{SaveSource, ScannedFile};

/// Serializes tests that take the process-wide backup in-flight flag.
#[cfg(test)]
pub(crate) static IN_FLIGHT_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
