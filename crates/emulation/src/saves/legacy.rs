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
