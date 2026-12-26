//! Renaming, locking and deleting this engine's own backups. The old formats
//! are read-only: nothing here touches them.

use heronite_i18n::tr;
use heronite_saves::engine::list::BackupEntry;
use heronite_saves::engine::manage::ManageError;

fn message(error: ManageError) -> String {
    match error {
        ManageError::ReadOnly => tr!("Old backups are read-only.").to_string(),
        ManageError::ManifestUnreadable => tr!("The backup's manifest is missing or unreadable.").to_string(),
        ManageError::Io(e) => e,
    }
}

/// Sets a backup's name (its comment); empty clears it.
pub fn set_name(entry: &BackupEntry, name: &str) -> Result<(), String> {
    heronite_saves::engine::manage::set_name(entry, name).map_err(message)
}

/// Locks or unlocks a backup (locked ones are never removed automatically).
pub fn set_locked(entry: &BackupEntry, locked: bool) -> Result<(), String> {
    heronite_saves::engine::manage::set_locked(entry, locked).map_err(message)
}

/// Deletes a backup folder of this engine.
pub fn delete_backup(entry: &BackupEntry) -> Result<(), String> {
    heronite_saves::engine::manage::delete_backup(entry).map_err(message)
}
