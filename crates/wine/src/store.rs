use std::path::{Path, PathBuf};

use anyhow::{anyhow, Result};
use heronite_data::{json_store, DataPaths};
use serde_json::Value;

use crate::types::WineVersionInfo;

const KEY: &str = "wine-releases";

pub fn store_path(data_paths: &DataPaths) -> PathBuf {
    data_paths.wine_downloader_info()
}

/// Register the local build produced by install-xodus.sh. Custom Wine
/// paths and Steam builds remain selectable without becoming ours to delete.
#[cfg(target_os = "linux")]
pub fn register_xodus(paths: &DataPaths) -> Result<()> {
    let Some(entries) = std::fs::read_dir(paths.tools_dir().join("wine")).ok() else { return Ok(()) };
    let releases = std::cell::LazyCell::new(|| read_releases(paths));
    for entry in entries.flatten() {
        let dir = entry.path();
        let Some(name) = dir.file_name().and_then(|n| n.to_str()).filter(|s| s.starts_with("Xodus-Wine-")) else { continue };
        if !entry.file_type().is_ok_and(|m| m.is_dir()) || releases.iter().any(|r| r.version == name && r.installed()) {
            continue;
        }
        let marker = dir.join("REVISION");
        if !marker.symlink_metadata().is_ok_and(|m| m.is_file() && m.len() <= 42) {
            continue;
        }
        let Ok(revision) = std::fs::read_to_string(marker) else { continue };
        let hash = revision.trim();
        if hash.len() != 40
            || !hash.bytes().all(|b| b.is_ascii_hexdigit())
            || name != format!("Xodus-Wine-{}", &hash[..7])
            || !["bin/wine", "bin/wineserver"].iter().all(|bin| {
                let file = dir.join(bin);
                file.metadata().is_ok_and(|m| heronite_platform::fs::is_executable(&file, &m))
            })
        {
            continue;
        }
        mark_installed(
            paths,
            &WineVersionInfo {
                version: name.into(),
                kind: "Xodus".into(),
                install_dir: Some(dir.to_string_lossy().into_owned()),
                is_installed: Some(true),
                disksize: crate::install::folder_size(&dir),
                release_notes_link: format!("https://github.com/xodus-gaming/wine/commit/{hash}"),
                ..Default::default()
            },
        )?;
    }
    Ok(())
}

/// Cached releases (empty when the file or key is missing). Entries that do
/// not parse are skipped.
pub fn read_releases(data_paths: &DataPaths) -> Vec<WineVersionInfo> {
    read_from(&store_path(data_paths))
}

fn read_from(path: &Path) -> Vec<WineVersionInfo> {
    let doc = json_store::read_value(path).unwrap_or(Value::Null);
    doc.get(KEY)
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|v| serde_json::from_value(v.clone()).ok()).collect())
        .unwrap_or_default()
}

fn has_key(data_paths: &DataPaths) -> bool {
    json_store::read_value(&store_path(data_paths)).is_ok_and(|v| v.get(KEY).is_some())
}

fn write_releases(data_paths: &DataPaths, list: &[WineVersionInfo]) -> Result<()> {
    let value = serde_json::to_value(list)?;
    json_store::update_value(&store_path(data_paths), |doc| {
        doc[KEY] = value;
        Ok(())
    })
}

fn dir_exists(path: &str) -> bool {
    !path.is_empty() && Path::new(path).exists()
}

/// The merge of `updateWineVersionInfos`: keeps what is installed, marks
/// `hasUpdate` when the `-latest` checksum changed, adds new releases and
/// replaces the `-latest` entries; sorted by date, newest first.
/// `exists` tells whether an `installDir` is still on disk.
pub fn merge_releases(
    old_releases: Vec<WineVersionInfo>,
    mut fetched: Vec<WineVersionInfo>,
    exists: impl Fn(&str) -> bool,
) -> Vec<WineVersionInfo> {
    let mut to_store: Vec<WineVersionInfo> = Vec::new();
    for old in old_releases {
        to_store.push(old.clone());
        let index = fetched.iter().position(|release| {
            if release.kind == "GE-Proton" {
                // The "Proton" prefix got dropped from the version string.
                if format!("Proton-{}", release.version) == old.version {
                    return true;
                }
                // "Proton-GE-latest" was renamed to "GE-Proton-latest".
                if release.version == "GE-Proton-latest" && old.version == "Proton-GE-latest" {
                    return true;
                }
            }
            release.version == old.version
        });
        if let Some(dir) = old.install_dir.as_deref() {
            if exists(dir) {
                match index {
                    Some(i) => {
                        let r = &mut fetched[i];
                        r.install_dir = old.install_dir.clone();
                        r.is_installed = old.is_installed;
                        r.disksize = old.disksize;
                        if r.checksum != old.checksum
                            || (r.download.is_some() && r.download != old.download)
                            || old.has_update == Some(true)
                        {
                            r.has_update = Some(true);
                        }
                    }
                    None => fetched.push(old.clone()),
                }
            }
        }
    }
    for release in fetched {
        let found = to_store.iter().position(|o| o.version == release.version || o.version == format!("Proton-{}", release.version));
        match found {
            None => to_store.push(release),
            Some(i) if release.version.ends_with("-latest") => to_store[i] = release,
            Some(_) => {}
        }
    }
    // Stable sort, newest first (dates are `YYYY-MM-DD`).
    to_store.sort_by(|a, b| b.date.cmp(&a.date));
    to_store
}

/// Merges already fetched releases into the cache file.
pub fn apply_fetched(data_paths: &DataPaths, fetched: Vec<WineVersionInfo>) -> Result<Vec<WineVersionInfo>> {
    let merged = if has_key(data_paths) { merge_releases(read_releases(data_paths), fetched, dir_exists) } else { fetched };
    write_releases(data_paths, &merged)?;
    Ok(merged)
}

/// Replaces the cached entry of `info.version` (after an install/update).
pub fn mark_installed(data_paths: &DataPaths, info: &WineVersionInfo) -> Result<()> {
    let mut list = read_releases(data_paths);
    match list.iter().position(|r| r.version == info.version) {
        Some(i) => list[i] = info.clone(),
        None => list.push(info.clone()),
    }
    write_releases(data_paths, &list)
}

/// Marks `version` as not installed (after a removal).
pub fn mark_removed(data_paths: &DataPaths, version: &str) -> Result<()> {
    let mut list = read_releases(data_paths);
    let r = list.iter_mut().find(|r| r.version == version).ok_or_else(|| anyhow!("{version} is not in wine-downloader-info.json"))?;
    r.is_installed = Some(false);
    r.install_dir = Some(String::new());
    r.disksize = 0;
    r.has_update = Some(false);
    write_releases(data_paths, &list)
}

/// Drops non-installed cached releases of `kind` (used when removing a custom
/// source; builds already installed on disk stay tracked).
pub fn remove_uninstalled_kind(data_paths: &DataPaths, kind: &str) -> Result<()> {
    if !has_key(data_paths) {
        return Ok(());
    }
    let mut list = read_releases(data_paths);
    let before = list.len();
    list.retain(|r| r.kind != kind || r.installed());
    if list.len() != before {
        write_releases(data_paths, &list)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(target_os = "linux")]
    fn only_register_complete_local_xodus_builds() {
        use std::fs;
        let tmp = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(tmp.path());
        let revision = "abcdef0123456789abcdef0123456789abcdef01";
        let dir = paths.tools_dir().join("wine/Xodus-Wine-abcdef0");
        let marker = dir.join("REVISION");
        fs::create_dir_all(dir.join("bin")).unwrap();
        fs::write(&marker, revision).unwrap();
        heronite_data::temps::write_atomic(&dir.join("bin/wine"), b"test", Some(0o700)).unwrap();
        fs::write(dir.join("bin/wineserver"), "").unwrap();
        register_xodus(&paths).unwrap();
        assert!(read_releases(&paths).is_empty());
        heronite_data::temps::write_atomic(&dir.join("bin/wineserver"), b"test", Some(0o700)).unwrap();
        fs::rename(&marker, dir.join("other")).unwrap();
        std::os::unix::fs::symlink("other", &marker).unwrap();
        register_xodus(&paths).unwrap();
        assert!(read_releases(&paths).is_empty());
        fs::rename(dir.join("other"), marker).unwrap();
        register_xodus(&paths).unwrap();
        assert_eq!(read_releases(&paths).len(), 1);
    }

    fn rel(v: &str, date: &str, checksum: &str) -> WineVersionInfo {
        WineVersionInfo {
            version: v.into(),
            kind: "GE-Proton".into(),
            date: date.into(),
            download: Some(format!("https://x/{v}.tar.gz")),
            downsize: Some(10),
            checksum: Some(checksum.into()),
            ..Default::default()
        }
    }

    fn installed(mut r: WineVersionInfo, dir: &str) -> WineVersionInfo {
        r.install_dir = Some(dir.into());
        r.is_installed = Some(true);
        r.disksize = 99;
        r
    }

    #[test]
    fn merge_keeps_install_and_flags_update() {
        let old =
            vec![installed(rel("GE-Proton-latest", "2026-08-01", "sumA"), "/t/GE-Proton-latest"), rel("GE-Proton11-5", "2026-08-01", "x")];
        let fetched = vec![
            rel("GE-Proton-latest", "2026-09-01", "sumB"),
            rel("GE-Proton11-6", "2026-09-01", "sumB"),
            rel("GE-Proton11-5", "2026-08-01", "x"),
        ];
        let merged = merge_releases(old, fetched, |p| p == "/t/GE-Proton-latest");
        let names: Vec<_> = merged.iter().map(|r| r.version.as_str()).collect();
        assert_eq!(names, ["GE-Proton-latest", "GE-Proton11-6", "GE-Proton11-5"]);
        let latest = &merged[0];
        assert_eq!(latest.date, "2026-09-01");
        assert_eq!(latest.install_dir.as_deref(), Some("/t/GE-Proton-latest"));
        assert_eq!(latest.is_installed, Some(true));
        assert_eq!(latest.disksize, 99);
        assert_eq!(latest.has_update, Some(true));
        assert!(!merged[1].installed());
    }
}
