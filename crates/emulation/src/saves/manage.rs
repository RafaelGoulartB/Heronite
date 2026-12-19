//! Renaming, locking and deleting this engine's own backups. The old formats
//! are read-only: nothing here touches them.

use heronite_i18n::tr;

use super::list::{BackupEntry, BackupFormat};
use super::manifest;

fn own(entry: &BackupEntry) -> Result<(), String> {
    if entry.format != BackupFormat::Own {
        return Err(tr!("Old backups are read-only.").into());
    }
    Ok(())
}

fn edit(entry: &BackupEntry, change: impl FnOnce(&mut manifest::Manifest)) -> Result<(), String> {
    own(entry)?;
    let mut m = manifest::read_manifest(&entry.path)
        .filter(|m| m.is_own())
        .ok_or_else(|| tr!("The backup's manifest is missing or unreadable.").to_string())?;
    change(&mut m);
    manifest::write_manifest(&entry.path, &m).map_err(|e| e.to_string())
}

/// Sets a backup's name (its comment); empty clears it.
pub fn set_name(entry: &BackupEntry, name: &str) -> Result<(), String> {
    let name = name.trim().to_owned();
    edit(entry, |m| m.comment = name)
}

/// Locks or unlocks a backup (locked ones are never removed automatically).
pub fn set_locked(entry: &BackupEntry, locked: bool) -> Result<(), String> {
    edit(entry, |m| m.locked = locked)
}

/// Deletes a backup folder of this engine.
pub fn delete_backup(entry: &BackupEntry) -> Result<(), String> {
    own(entry)?;
    manifest::remove_dir_all_if_exists(&entry.path).map_err(|e| e.to_string())
}
