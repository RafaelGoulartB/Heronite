//! Reading the old backup formats read-only: Ludusavi's `mapping.yaml` +
//! `backup-*.zip` (or the unpacked `drive-*` folders) and the old helper
//! script's manifests are handled by `manifest` / `list`.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::Value;

/// One file of an old Ludusavi backup (its original absolute path).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LegacyFile {
    pub original: String,
    pub size: u64,
    pub hash: String,
}

/// One backup listed in `mapping.yaml`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LegacyBackup {
    /// The game folder holding `mapping.yaml`.
    pub game_dir: PathBuf,
    pub game_name: String,
    /// Zip name, or `.` for an unpacked (simple-format) backup.
    pub name: String,
    pub when: String,
    pub os: Option<String>,
    /// `(drive-0, "")` style drive map from `mapping.yaml`.
    pub drives: Vec<(String, String)>,
    pub files: Vec<LegacyFile>,
}

fn text(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn size_of(v: &Value) -> u64 {
    match v.get("size") {
        Some(Value::Number(n)) => n.as_u64().unwrap_or(0),
        Some(Value::String(s)) => s.trim().parse().unwrap_or(0),
        _ => 0,
    }
}

/// Parses `<game_dir>/mapping.yaml`; returns its backups newest first.
pub fn read_mapping(game_dir: &Path) -> Result<Vec<LegacyBackup>, String> {
    let path = game_dir.join("mapping.yaml");
    let text = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let doc: Value = serde_saphyr::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    let game_name = text_at(&doc, "name").unwrap_or_default();
    let drives: Vec<(String, String)> = doc
        .get("drives")
        .and_then(Value::as_object)
        .map(|m| m.iter().filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_owned()))).collect())
        .unwrap_or_default();
    let mut out = Vec::new();
    for b in doc.get("backups").and_then(Value::as_array).into_iter().flatten() {
        let Some(name) = text_at(b, "name").filter(|n| !n.is_empty()) else { continue };
        let when = text_at(b, "when").unwrap_or_default();
        let os = text_at(b, "os").filter(|s| !s.is_empty());
        let mut files = Vec::new();
        if let Some(map) = b.get("files").and_then(Value::as_object) {
            for (original, info) in map {
                files.push(LegacyFile { original: original.clone(), size: size_of(info), hash: text_at(info, "hash").unwrap_or_default() });
            }
        }
        out.push(LegacyBackup {
            game_dir: game_dir.to_path_buf(),
            game_name: game_name.clone(),
            name,
            when,
            os,
            drives: drives.clone(),
            files,
        });
    }
    out.sort_by(|a, b| b.when.cmp(&a.when));
    Ok(out)
}

fn text_at(v: &Value, key: &str) -> Option<String> {
    text(v, key)
}

/// The path the backup occupies: its zip file, or the game folder for `.`.
pub fn backup_path(backup: &LegacyBackup) -> PathBuf {
    if backup.name == "." {
        backup.game_dir.clone()
    } else {
        backup.game_dir.join(&backup.name)
    }
}

/// Candidate zip entry names for an original absolute path.
fn candidate_entries(original: &str, drives: &[(String, String)]) -> Vec<String> {
    let orig = original.replace('\\', "/");
    let mut out = Vec::new();
    for (key, val) in drives {
        let rest = if val.is_empty() {
            orig.as_str()
        } else {
            match orig.strip_prefix(val.as_str()) {
                Some(r) => r,
                None => continue,
            }
        };
        out.push(format!("{key}/{}", rest.trim_start_matches('/')));
        out.push(format!("{}/{}", key, rest.trim_start_matches('/')));
    }
    for (key, _) in drives {
        out.push(format!("{}/{}", key, orig.trim_start_matches('/')));
    }
    out
}

fn zip_entry_name(names: &[String], file: &LegacyFile, drives: &[(String, String)]) -> Option<String> {
    let candidates = candidate_entries(&file.original, drives);
    if let Some(found) = candidates.iter().find(|c| names.iter().any(|n| n == *c)) {
        return Some(found.clone());
    }
    let orig = file.original.replace('\\', "/");
    let tail = orig.trim_start_matches('/');
    if tail.is_empty() {
        return None;
    }
    names.iter().find(|n| n.trim_start_matches('/').ends_with(tail)).cloned().or_else(|| {
        // Windows-style drive paths: compare the last two components.
        let mut parts: Vec<&str> = tail.split('/').rev().take(2).collect();
        parts.reverse();
        let needle = parts.join("/");
        names.iter().find(|n| n.replace('\\', "/").ends_with(&needle)).cloned()
    })
}

/// Extracts one file of the backup to `dst` (creating parent folders).
pub fn extract_to(backup: &LegacyBackup, file: &LegacyFile, dst: &Path) -> io::Result<()> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    if backup.name == "." {
        let mut candidates: Vec<PathBuf> = Vec::new();
        for (key, val) in &backup.drives {
            let orig = file.original.replace('\\', "/");
            let rest = if val.is_empty() {
                orig.as_str()
            } else {
                match orig.strip_prefix(val.as_str()) {
                    Some(r) => r,
                    None => continue,
                }
            };
            candidates.push(backup.game_dir.join(key).join(rest.trim_start_matches('/')));
        }
        candidates.push(backup.game_dir.join("drive-0").join(file.original.trim_start_matches(['/', '\\'])));
        for candidate in candidates {
            if candidate.is_file() {
                fs::copy(&candidate, dst)?;
                return Ok(());
            }
        }
        return Err(io::Error::new(io::ErrorKind::NotFound, format!("{} is not in the backup folder", file.original)));
    }
    let zip_path = backup.game_dir.join(&backup.name);
    let archive_file = fs::File::open(&zip_path)?;
    let mut archive = zip::ZipArchive::new(archive_file).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
    let mut names = Vec::with_capacity(archive.len());
    for i in 0..archive.len() {
        let Ok(entry) = archive.by_index(i) else { continue };
        if let Ok(name) = entry.name() {
            names.push(name.into_owned());
        }
    }
    let entry_name = zip_entry_name(&names, file, &backup.drives)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("{} is not in {}", file.original, backup.name)))?;
    let mut entry = archive.by_name(&entry_name).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
    let mut out = fs::File::create(dst)?;
    io::copy(&mut entry, &mut out)?;
    out.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::io::Write;

    #[test]
    fn read_mapping_parses_backups_newest_first_and_tolerates_missing_fields() {
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("Stardew Valley");
        fs::create_dir_all(&game).unwrap();
        let yaml = "\
name: Stardew Valley
drives:
  drive-0: ''
  drive-1: D:/
backups:
  - name: backup-old.zip
    when: 2024-01-01T00:00:00Z
    files:
      'C:\\Users\\steamuser\\save.dat': {hash: 'abc', size: 4}
      '/home/u/other.sav': {size: '12'}
      '/home/u/empty': {}
  - name: backup-new.zip
    when: 2024-06-01T00:00:00Z
    os: windows
    files:
      '/home/u/new.sav': {size: 9, hash: def}
  - when: 2025-01-01T00:00:00Z
    files:
      '/home/u/ignored.sav': {size: 1}
  - name: '.'
    when: 2024-03-01T00:00:00Z
";
        fs::write(game.join("mapping.yaml"), yaml).unwrap();
        let backups = read_mapping(&game).unwrap();
        assert_eq!(backups.iter().map(|b| b.name.as_str()).collect::<Vec<_>>(), vec!["backup-new.zip", ".", "backup-old.zip"]);
        assert!(backups.iter().all(|b| b.game_name == "Stardew Valley"));
        assert!(backups.iter().all(|b| b.game_dir == game));

        let old = &backups[2];
        assert_eq!(old.when, "2024-01-01T00:00:00Z");
        assert_eq!(old.os, None);
        assert_eq!(old.drives.len(), 2);
        assert!(old.drives.contains(&("drive-0".to_string(), String::new())));
        assert!(old.drives.contains(&("drive-1".to_string(), "D:/".to_string())));
        let by_orig: std::collections::HashMap<_, _> = old.files.iter().map(|f| (f.original.as_str(), f)).collect();
        assert_eq!(by_orig["C:\\Users\\steamuser\\save.dat"].size, 4);
        assert_eq!(by_orig["C:\\Users\\steamuser\\save.dat"].hash, "abc");
        assert_eq!(by_orig["/home/u/other.sav"].size, 12);
        assert_eq!(by_orig["/home/u/other.sav"].hash, "");
        assert_eq!(by_orig["/home/u/empty"].size, 0);

        let new = &backups[0];
        assert_eq!(new.os.as_deref(), Some("windows"));
        assert_eq!(new.files.len(), 1);
        assert_eq!(new.files[0].size, 9);
        assert_eq!(new.files[0].hash, "def");
        assert_eq!(backup_path(new), game.join("backup-new.zip"));
        assert_eq!(backup_path(&backups[1]), game);
    }

    #[test]
    fn read_mapping_reports_missing_and_invalid_files() {
        let dir = tempfile::tempdir().unwrap();
        let err = read_mapping(&dir.path().join("missing")).unwrap_err();
        assert!(err.contains("mapping.yaml"), "{err}");

        let bad = dir.path().join("bad");
        fs::create_dir_all(&bad).unwrap();
        fs::write(bad.join("mapping.yaml"), "backups: [unterminated").unwrap();
        let err = read_mapping(&bad).unwrap_err();
        assert!(err.contains("mapping.yaml"), "{err}");

        let empty = dir.path().join("empty");
        fs::create_dir_all(&empty).unwrap();
        fs::write(empty.join("mapping.yaml"), "{}").unwrap();
        assert!(read_mapping(&empty).unwrap().is_empty());
    }

    #[test]
    fn extract_to_copies_from_an_unpacked_drive_folder_using_the_drive_map() {
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("Game");
        let file_bytes = b"unpacked save";
        fs::create_dir_all(game.join("drive-0/Users/steamuser/AppData/Roaming/Game")).unwrap();
        fs::write(game.join("drive-0/Users/steamuser/AppData/Roaming/Game/save.dat"), file_bytes).unwrap();
        fs::create_dir_all(game.join("drive-1/Other")).unwrap();
        fs::write(game.join("drive-1/Other/file.bin"), b"other").unwrap();

        let backup = LegacyBackup {
            game_dir: game.clone(),
            game_name: "Game".into(),
            name: ".".into(),
            when: String::new(),
            os: None,
            drives: vec![("drive-0".into(), "C:/".into()), ("drive-1".into(), String::new())],
            files: Vec::new(),
        };
        let export = |original: &str| LegacyFile { original: original.into(), size: 0, hash: String::new() };

        // The drive prefix is stripped before looking inside the drive folder.
        let dst = dir.path().join("out1/save.dat");
        extract_to(&backup, &export("C:\\Users\\steamuser\\AppData\\Roaming\\Game\\save.dat"), &dst).unwrap();
        assert_eq!(fs::read(&dst).unwrap(), file_bytes);

        // An empty drive value keeps the whole original path under that drive.
        let dst = dir.path().join("out2/file.bin");
        extract_to(&backup, &export("/Other/file.bin"), &dst).unwrap();
        assert_eq!(fs::read(&dst).unwrap(), b"other");

        // Without a drive map, the original path under drive-0 is the fallback.
        let backup_bare = LegacyBackup { drives: Vec::new(), ..backup.clone() };
        let dst = dir.path().join("out3/save.dat");
        extract_to(&backup_bare, &export("/Users/steamuser/AppData/Roaming/Game/save.dat"), &dst).unwrap();
        assert_eq!(fs::read(&dst).unwrap(), file_bytes);

        let err = extract_to(&backup, &export("Z:\\missing.sav"), &dir.path().join("out4/missing")).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn extract_to_reads_a_zip_backup_and_matches_drive_and_tail_paths() {
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("Game");
        fs::create_dir_all(&game).unwrap();
        let zip_path = game.join("backup-1.zip");
        {
            let file = fs::File::create(&zip_path).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            let options = || zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
            zip.start_file("drive-0/Users/steamuser/Saved/slot.sav", options()).unwrap();
            zip.write_all(b"zip save").unwrap();
            zip.start_file("weird/prefix/Saved/other.sav", options()).unwrap();
            zip.write_all(b"tail match").unwrap();
            zip.finish().unwrap();
        }
        let backup = LegacyBackup {
            game_dir: game.clone(),
            game_name: "Game".into(),
            name: "backup-1.zip".into(),
            when: String::new(),
            os: None,
            drives: vec![("drive-0".into(), "C:/".into())],
            files: Vec::new(),
        };
        let file = |original: &str| LegacyFile { original: original.into(), size: 0, hash: String::new() };

        let dst = dir.path().join("out/slot.sav");
        extract_to(&backup, &file("C:\\Users\\steamuser\\Saved\\slot.sav"), &dst).unwrap();
        assert_eq!(fs::read(&dst).unwrap(), b"zip save");

        // Falls back to matching the tail of the original path.
        let dst = dir.path().join("out/other.sav");
        extract_to(&backup, &file("/home/somewhere/Saved/other.sav"), &dst).unwrap();
        assert_eq!(fs::read(&dst).unwrap(), b"tail match");

        let err = extract_to(&backup, &file("/not/there.sav"), &dir.path().join("out/missing.sav")).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
        assert!(err.to_string().contains("backup-1.zip"), "{err}");

        fs::write(game.join("corrupt.zip"), b"not a zip").unwrap();
        let bad = LegacyBackup { name: "corrupt.zip".into(), ..backup.clone() };
        let err = extract_to(&bad, &file("/anything.sav"), &dir.path().join("out/bad.sav")).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }
}
