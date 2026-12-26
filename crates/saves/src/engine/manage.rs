//! Renaming, locking and deleting this engine's own backups. The old formats
//! are read-only: nothing here touches them.

use super::list::{BackupEntry, BackupFormat};
use super::manifest;

/// Why a backup could not be edited or removed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManageError {
    /// The backup was written by an old format and is read-only.
    ReadOnly,
    /// The backup's manifest is missing or unreadable.
    ManifestUnreadable,
    /// A filesystem operation failed.
    Io(String),
}

fn own(entry: &BackupEntry) -> Result<(), ManageError> {
    if entry.format != BackupFormat::Own {
        return Err(ManageError::ReadOnly);
    }
    Ok(())
}

fn edit(entry: &BackupEntry, change: impl FnOnce(&mut manifest::Manifest)) -> Result<(), ManageError> {
    own(entry)?;
    let mut m = manifest::read_manifest(&entry.path).filter(|m| m.is_own()).ok_or(ManageError::ManifestUnreadable)?;
    change(&mut m);
    manifest::write_manifest(&entry.path, &m).map_err(|e| ManageError::Io(e.to_string()))
}

/// Sets a backup's name (its comment); empty clears it.
pub fn set_name(entry: &BackupEntry, name: &str) -> Result<(), ManageError> {
    let name = name.trim().to_owned();
    edit(entry, |m| m.comment = name)
}

/// Locks or unlocks a backup (locked ones are never removed automatically).
pub fn set_locked(entry: &BackupEntry, locked: bool) -> Result<(), ManageError> {
    edit(entry, |m| m.locked = locked)
}

/// Deletes a backup folder of this engine.
pub fn delete_backup(entry: &BackupEntry) -> Result<(), ManageError> {
    own(entry)?;
    manifest::remove_dir_all_if_exists(&entry.path).map_err(|e| ManageError::Io(e.to_string()))
}
