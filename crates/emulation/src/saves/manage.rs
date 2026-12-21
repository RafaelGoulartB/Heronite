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

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::{Path, PathBuf};

    use heronite_i18n::tr;

    fn entry(format: BackupFormat, path: &Path) -> BackupEntry {
        BackupEntry {
            format,
            id: "id".into(),
            path: path.to_path_buf(),
            when: String::new(),
            mode: "manual".into(),
            files: 0,
            bytes: 0,
            comment: String::new(),
            locked: false,
            app: "g".into(),
            title: "Game".into(),
        }
    }

    fn own_manifest() -> manifest::Manifest {
        manifest::Manifest {
            format: manifest::FORMAT,
            app: "g".into(),
            title: "Game".into(),
            created: "2026-01-01T00:00:00.000Z".into(),
            mode: "manual".into(),
            writer: manifest::WRITER.into(),
            ..Default::default()
        }
    }

    fn own_dir(dir: &Path) -> (PathBuf, BackupEntry) {
        let path = dir.join("backup");
        fs::create_dir_all(&path).unwrap();
        manifest::write_manifest(&path, &own_manifest()).unwrap();
        (path.clone(), entry(BackupFormat::Own, &path))
    }

    #[test]
    fn set_name_and_lock_edit_an_own_manifest_and_keep_other_fields() {
        let dir = tempfile::tempdir().unwrap();
        let (path, e) = own_dir(dir.path());

        set_name(&e, "  before boss  ").unwrap();
        let stored = manifest::read_manifest(&path).unwrap();
        assert_eq!(stored.comment, "before boss");
        assert_eq!(stored.created, "2026-01-01T00:00:00.000Z");
        assert_eq!(stored.writer, manifest::WRITER);
        assert!(stored.is_own());

        set_locked(&e, true).unwrap();
        assert!(manifest::read_manifest(&path).unwrap().locked);
        set_locked(&e, false).unwrap();
        let stored = manifest::read_manifest(&path).unwrap();
        assert!(!stored.locked);
        assert_eq!(stored.comment, "before boss", "locking keeps the name");

        set_name(&e, "   ").unwrap();
        let stored = manifest::read_manifest(&path).unwrap();
        assert_eq!(stored.comment, "");
        assert!(!stored.locked);
    }

    #[test]
    fn old_backups_are_read_only_for_every_edit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("legacy");
        fs::create_dir_all(&path).unwrap();
        let expected = tr!("Old backups are read-only.");

        for format in [BackupFormat::LegacyScript, BackupFormat::LegacyLudusavi] {
            let e = entry(format, &path);
            assert_eq!(set_name(&e, "x").unwrap_err(), expected);
            assert_eq!(set_locked(&e, true).unwrap_err(), expected);
            assert_eq!(delete_backup(&e).unwrap_err(), expected);
        }
        assert!(path.is_dir(), "a read-only backup is never deleted");
    }

    #[test]
    fn own_backups_with_missing_unreadable_or_foreign_manifests_fail_to_edit() {
        let dir = tempfile::tempdir().unwrap();
        let expected = tr!("The backup's manifest is missing or unreadable.");

        let missing = dir.path().join("missing");
        fs::create_dir_all(&missing).unwrap();
        let e = entry(BackupFormat::Own, &missing);
        assert_eq!(set_name(&e, "x").unwrap_err(), expected);
        assert_eq!(set_locked(&e, true).unwrap_err(), expected);

        let foreign = dir.path().join("foreign");
        fs::create_dir_all(&foreign).unwrap();
        let legacy = manifest::Manifest { format: manifest::FORMAT, mode: "manual".into(), writer: String::new(), ..Default::default() };
        manifest::write_manifest(&foreign, &legacy).unwrap();
        let e = entry(BackupFormat::Own, &foreign);
        assert_eq!(set_name(&e, "x").unwrap_err(), expected);
        assert_eq!(set_locked(&e, true).unwrap_err(), expected);

        let broken = dir.path().join("broken");
        fs::create_dir_all(&broken).unwrap();
        fs::write(broken.join(manifest::MANIFEST_NAME), b"{ not json").unwrap();
        let e = entry(BackupFormat::Own, &broken);
        assert_eq!(set_name(&e, "x").unwrap_err(), expected);
        assert_eq!(set_locked(&e, true).unwrap_err(), expected);
    }

    #[test]
    fn delete_backup_removes_the_own_folder_and_tolerates_a_missing_one() {
        let dir = tempfile::tempdir().unwrap();
        let (path, e) = own_dir(dir.path());
        fs::create_dir_all(path.join("home/saves")).unwrap();
        fs::write(path.join("home/saves/slot.sav"), b"save").unwrap();

        delete_backup(&e).unwrap();
        assert!(!path.exists());
        delete_backup(&e).unwrap();
    }
}
