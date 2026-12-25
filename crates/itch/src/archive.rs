//! Bounded, streaming extraction of user-selected itch.io ZIP files.

use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

use anyhow::{bail, Context, Result};
use heronite_data::proc::Cancel;
use serde::{Deserialize, Serialize};

const MAX_ARCHIVE_BYTES: u64 = 100 * 1024 * 1024 * 1024;
const MAX_UNPACKED_BYTES: u64 = 100 * 1024 * 1024 * 1024;
const MAX_FILE_BYTES: u64 = 32 * 1024 * 1024 * 1024;
const MAX_ENTRIES: usize = 250_000;

/// The local source of a queued itch.io install.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalZip {
    pub path: PathBuf,
    pub profile_id: i64,
    pub program: Option<String>,
}

#[derive(Debug)]
pub struct ZipInfo {
    pub bytes: u64,
    pub programs: Vec<String>,
}

fn open_zip(path: &Path) -> Result<zip::ZipArchive<File>> {
    let metadata = fs::metadata(path)?;
    anyhow::ensure!(metadata.is_file() && metadata.len() <= MAX_ARCHIVE_BYTES, "expected a regular ZIP file up to 100 GiB");
    let archive = zip::ZipArchive::new(File::open(path)?).context("the selected file is not a readable ZIP archive")?;
    anyhow::ensure!(!archive.is_empty() && archive.len() <= MAX_ENTRIES, "the ZIP is empty or contains too many entries");
    Ok(archive)
}

/// Inspect the central directory without extracting files or running anything.
pub fn inspect(path: &Path, windows: bool) -> Result<ZipInfo> {
    let mut archive = open_zip(path)?;
    let mut bytes = 0u64;
    let mut programs = Vec::new();
    for i in 0..archive.len() {
        let entry = archive.by_index_raw(i)?;
        let name = entry.name()?.replace('\\', "/");
        safe_relative(&name)?;
        anyhow::ensure!(!entry.is_symlink() && !entry.encrypted(), "links and encrypted files are unsupported");
        if entry.is_dir() {
            continue;
        }
        anyhow::ensure!(entry.size() <= MAX_FILE_BYTES, "a ZIP entry exceeds the per-file size limit");
        bytes = bytes.checked_add(entry.size()).context("ZIP size overflow")?;
        anyhow::ensure!(bytes <= MAX_UNPACKED_BYTES, "the ZIP exceeds the extracted size limit");
        let lower = name.to_ascii_lowercase();
        let likely = if windows {
            lower.ends_with(".exe")
        } else {
            !lower.ends_with(".exe")
                && (entry.unix_mode().is_some_and(|mode| mode & 0o111 != 0)
                    || [".sh", ".x86_64", ".x86", ".appimage"].iter().any(|suffix| lower.ends_with(suffix)))
        };
        if likely {
            programs.push(name);
        }
    }
    anyhow::ensure!(bytes > 0, "the ZIP has no game data");
    programs.sort_by_key(|name| name.to_lowercase());
    programs.dedup();
    Ok(ZipInfo { bytes, programs })
}

pub(crate) fn extract(path: &Path, directory: &Path, cancel: &Cancel, mut progress: impl FnMut(u64, u64)) -> Result<()> {
    extract_into(path, directory, cancel, &mut progress)
}

fn extract_into(archive_path: &Path, destination: &Path, cancel: &Cancel, progress: &mut impl FnMut(u64, u64)) -> Result<()> {
    let mut archive = open_zip(archive_path)?;
    let expected = (0..archive.len())
        .try_fold(0u64, |sum, i| archive.by_index_raw(i).ok().and_then(|f| sum.checked_add(f.size())))
        .context("the ZIP declares invalid or overflowing entry sizes")?;
    anyhow::ensure!(expected > 0 && expected <= MAX_UNPACKED_BYTES, "the ZIP has no game data or exceeds the extracted size limit");
    let mut names = HashSet::new();
    let mut written = 0u64;
    let mut buffer = [0; 128 * 1024];
    for i in 0..archive.len() {
        if cancel.is_requested() {
            bail!("archive extraction was canceled");
        }
        let mut entry = archive.by_index(i).with_context(|| format!("reading ZIP entry {i}"))?;
        let raw = entry.name()?.replace('\\', "/");
        let relative = safe_relative(&raw).with_context(|| format!("unsafe path in archive: {raw}"))?;
        anyhow::ensure!(!entry.is_symlink() && !entry.encrypted(), "links and encrypted files are unsupported: {raw}");
        if entry.is_dir() {
            fs::create_dir_all(destination.join(relative))?;
            continue;
        }
        if entry.size() > MAX_FILE_BYTES {
            bail!("archive file is larger than the 32 GiB per-file limit: {raw}");
        }
        let key = relative.to_string_lossy().to_lowercase();
        if !names.insert(key) {
            bail!("archive contains duplicate paths: {raw}");
        }
        let out = destination.join(relative);
        let out_parent = out.parent().context("archive entry has no parent")?;
        fs::create_dir_all(out_parent)?;
        let mut file = OpenOptions::new().write(true).create_new(true).open(&out).with_context(|| format!("creating {}", out.display()))?;
        let mut actual = 0u64;
        loop {
            if cancel.is_requested() {
                bail!("archive extraction was canceled");
            }
            let n = entry.read(&mut buffer).with_context(|| format!("extracting {raw}"))?;
            if n == 0 {
                break;
            }
            actual = actual.checked_add(n as u64).context("archive file size overflow")?;
            written = written.checked_add(n as u64).context("archive size overflow")?;
            if actual > MAX_FILE_BYTES || written > MAX_UNPACKED_BYTES {
                bail!("archive expanded beyond the configured size limit");
            }
            file.write_all(&buffer[..n]).with_context(|| format!("writing {}", out.display()))?;
            progress(written, expected);
        }
        if actual != entry.size() {
            bail!("archive entry has an unexpected size: {raw}");
        }
        #[cfg(unix)]
        if let Some(mode) = entry.unix_mode() {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&out, fs::Permissions::from_mode(mode & 0o777))?;
        }
    }
    Ok(())
}

pub fn safe_relative(raw: &str) -> Result<PathBuf> {
    if raw.is_empty() || raw.starts_with('/') || raw.contains(':') || raw.contains('\0') {
        bail!("absolute or invalid path");
    }
    let path = Path::new(raw);
    let mut relative = PathBuf::new();
    for part in path.components() {
        match part {
            Component::Normal(name) => relative.push(name),
            _ => bail!("path contains a traversal component"),
        }
    }
    if relative.as_os_str().is_empty() || relative.components().next().is_some_and(|p| p.as_os_str().eq_ignore_ascii_case(".itch")) {
        bail!("empty path or reserved itch.io metadata directory");
    }
    Ok(relative)
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    fn archive(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, bytes) in entries {
            zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    #[test]
    fn extraction_keeps_subfolders_and_refuses_traversal() {
        let dir = tempfile::tempdir().unwrap();
        let archive_path = dir.path().join("game.zip");
        let destination = dir.path().join("game");
        fs::write(&archive_path, archive(&[("Game/bin/start.sh", b"#!/bin/sh\n"), ("Game/data/a", b"a")])).unwrap();
        fs::create_dir(&destination).unwrap();
        extract(&archive_path, &destination, &Cancel::default(), |_, _| {}).unwrap();
        assert_eq!(fs::read(destination.join("Game/bin/start.sh")).unwrap(), b"#!/bin/sh\n");

        let evil_path = dir.path().join("evil.zip");
        let evil_destination = dir.path().join("evil");
        fs::write(&evil_path, archive(&[("../outside", b"bad")])).unwrap();
        assert!(extract(&evil_path, &evil_destination, &Cancel::default(), |_, _| {}).is_err());
        assert!(!dir.path().join("outside").exists());
    }

    #[test]
    fn archive_paths_reject_absolute_drive_and_parent_paths() {
        for path in ["/etc/passwd", "C:/game.exe", "../game", "a/../../b", ""] {
            assert!(safe_relative(path).is_err(), "{path}");
        }
        assert_eq!(safe_relative("bin/game").unwrap(), PathBuf::from("bin/game"));
    }

    #[test]
    fn a_cancelled_extract_does_not_write_game_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("game.zip");
        fs::write(&path, archive(&[("game", b"game bytes")])).unwrap();
        let dest = dir.path().join("install");
        fs::create_dir(&dest).unwrap();
        let cancel = Cancel::default();
        cancel.request();
        assert!(extract(&path, &dest, &cancel, |_, _| {}).is_err());
        assert!(fs::read_dir(&dest).unwrap().next().is_none());
    }

    #[test]
    fn launch_candidates_follow_the_selected_platform() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("game.zip");
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let exec = zip::write::SimpleFileOptions::default().unix_permissions(0o755);
        zip.start_file("Linux/Game", exec).unwrap();
        zip.write_all(b"#!/bin/sh\n").unwrap();
        zip.start_file("Windows/Game.exe", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(b"exe").unwrap();
        fs::write(&path, zip.finish().unwrap().into_inner()).unwrap();
        assert_eq!(inspect(&path, false).unwrap().programs, ["Linux/Game"]);
        assert_eq!(inspect(&path, true).unwrap().programs, ["Windows/Game.exe"]);
    }
}
