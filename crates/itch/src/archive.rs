//! Bounded, streaming extraction of user-selected itch.io ZIP files.

use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use heronite_data::proc::Cancel;
use heronite_i18n::tr;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zip::read::{ArchiveOffset, Config};

mod directory;

type Zip = zip::ZipArchive<directory::Input>;

const MAX_ARCHIVE_BYTES: u64 = 100 * 1024 * 1024 * 1024;
const MAX_UNPACKED_BYTES: u64 = 100 * 1024 * 1024 * 1024;
const MAX_FILE_BYTES: u64 = 32 * 1024 * 1024 * 1024;
const MAX_ENTRIES: u64 = 250_000;

/// The local source of a queued itch.io install.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalZip {
    pub path: PathBuf,
    pub profile_id: i64,
    pub program: Option<String>,
    /// Jobs queued before the source was verified must be selected again.
    #[serde(default)]
    pub source: Option<ZipSource>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZipSource {
    packed_bytes: u64,
    pub unpacked_bytes: u64,
    #[serde(flatten)]
    identity: SourceIdentity,
    directory_digest: [u8; 32],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
enum SourceIdentity {
    Version { file_version: FileVersion },
    // Keep accepting jobs queued by builds that hashed the whole file at preview time.
    Digest { digest: [u8; 32] },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct FileVersion {
    #[cfg(unix)]
    modified: (i64, i64),
    #[cfg(not(unix))]
    modified: std::time::SystemTime,
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
    #[cfg(unix)]
    changed: (i64, i64),
}

impl FileVersion {
    fn of(metadata: &fs::Metadata) -> std::io::Result<Self> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt as _;

        Ok(Self {
            #[cfg(unix)]
            modified: (metadata.mtime(), metadata.mtime_nsec()),
            #[cfg(not(unix))]
            modified: metadata.modified()?,
            #[cfg(unix)]
            device: metadata.dev(),
            #[cfg(unix)]
            inode: metadata.ino(),
            #[cfg(unix)]
            changed: (metadata.ctime(), metadata.ctime_nsec()),
        })
    }
}

impl ZipSource {
    pub fn workspace_bytes(&self) -> u64 {
        self.packed_bytes.saturating_add(self.unpacked_bytes)
    }
}

#[derive(Debug)]
pub struct ZipInfo {
    pub source: ZipSource,
    pub programs: Vec<String>,
}

fn open_source(path: &Path) -> Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    anyhow::ensure!(metadata.is_file() && metadata.len() <= MAX_ARCHIVE_BYTES, "expected a regular ZIP file up to 100 GiB");
    Ok(file)
}

fn open_zip(file: File, len: u64) -> Result<(Zip, [u8; 32])> {
    let input = directory::Input::open(file, len, MAX_ENTRIES)?;
    let digest = input.directory_digest();
    let config = Config { archive_offset: ArchiveOffset::Known(0) };
    let archive = zip::ZipArchive::with_config(config, input).context("the selected file is not a readable ZIP archive")?;
    anyhow::ensure!(!archive.has_duplicate_names(), "the ZIP contains duplicate paths");
    Ok((archive, digest))
}

fn copy_snapshot(
    file: &mut File,
    source: &ZipSource,
    destination: &mut File,
    cancel: &Cancel,
    mut progress: impl FnMut(u64),
) -> Result<()> {
    let bytes = source.packed_bytes;
    let before = file.metadata()?;
    let version = FileVersion::of(&before)?;
    anyhow::ensure!(
        before.len() == bytes
            && match &source.identity {
                SourceIdentity::Version { file_version } => file_version == &version,
                SourceIdentity::Digest { .. } => true,
            },
        tr!("The ZIP file changed. Choose the file again.")
    );
    file.seek(SeekFrom::Start(0))?;
    let mut input = file.take(bytes + 1);
    let mut digest = matches!(&source.identity, SourceIdentity::Digest { .. }).then(Sha256::new);
    let mut copied = 0;
    let mut buffer = [0; 128 * 1024];
    loop {
        anyhow::ensure!(!cancel.is_requested(), "archive extraction was canceled");
        let n = input.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        copied += n as u64;
        anyhow::ensure!(copied <= bytes, tr!("The ZIP file changed. Choose the file again."));
        if let Some(digest) = &mut digest {
            digest.update(&buffer[..n]);
        }
        destination.write_all(&buffer[..n])?;
        progress(copied);
    }
    let after = file.metadata()?;
    anyhow::ensure!(
        copied == bytes && after.len() == bytes && FileVersion::of(&after)? == version,
        tr!("The ZIP file changed. Choose the file again.")
    );
    if let (SourceIdentity::Digest { digest: expected }, Some(digest)) = (&source.identity, digest) {
        let hash: [u8; 32] = digest.finalize().into();
        anyhow::ensure!(&hash == expected, tr!("The ZIP file changed. Choose the file again."));
    }
    Ok(())
}

/// Inspect only the bounded ZIP directory. The worker checks the file
/// version and directory again, then validates headers on the staged copy.
pub fn inspect(path: &Path, windows: bool) -> Result<ZipInfo> {
    let file = open_source(path)?;
    let before = file.metadata()?;
    let file_version = FileVersion::of(&before)?;
    let packed_bytes = before.len();
    let (archive, directory_digest) = open_zip(file.try_clone()?, packed_bytes)?;
    let mut bytes = 0u64;
    let mut programs = Vec::new();
    for i in 0..archive.len() {
        let entry = archive.by_index_data(i)?;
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
    let after = file.metadata()?;
    anyhow::ensure!(
        packed_bytes == after.len() && file_version == FileVersion::of(&after)?,
        tr!("The ZIP file changed. Choose the file again.")
    );
    let identity = SourceIdentity::Version { file_version };
    Ok(ZipInfo { source: ZipSource { packed_bytes, unpacked_bytes: bytes, identity, directory_digest }, programs })
}

/// Copy into an anonymous file so the bytes being extracted cannot change after verification.
pub(crate) fn extract(local: &LocalZip, directory: &Path, cancel: &Cancel, mut progress: impl FnMut(u64, u64)) -> Result<()> {
    let source = local.source.as_ref().context(tr!("Choose the ZIP file again to verify its contents."))?;
    let mut file = open_source(&local.path)?;
    let mut snapshot = tempfile::tempfile_in(directory)?;
    let total = source.workspace_bytes();
    let mut next_report = Instant::now();
    let mut report = |written| {
        let now = Instant::now();
        if now >= next_report || written == total {
            next_report = now + Duration::from_millis(150);
            progress(written, total);
        }
    };
    copy_snapshot(&mut file, source, &mut snapshot, cancel, &mut report)?;
    let (mut archive, directory_digest) = open_zip(snapshot, source.packed_bytes)?;
    anyhow::ensure!(directory_digest == source.directory_digest, tr!("The ZIP file changed. Choose the file again."));
    archive.validate_header_consistency().context("the ZIP directory or entry headers are inconsistent")?;
    extract_into(archive, source.unpacked_bytes, directory, cancel, &mut |written, _| report(source.packed_bytes + written))
}

fn extract_into(mut archive: Zip, expected: u64, destination: &Path, cancel: &Cancel, progress: &mut impl FnMut(u64, u64)) -> Result<()> {
    anyhow::ensure!((1..=MAX_UNPACKED_BYTES).contains(&expected), "the ZIP exceeds the extracted size limit");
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
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let mut file = options.open(&out).with_context(|| format!("creating {}", out.display()))?;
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
            if actual > entry.size() || actual > MAX_FILE_BYTES || written > expected {
                bail!("archive expanded beyond the configured size limit");
            }
            file.write_all(&buffer[..n]).with_context(|| format!("writing {}", out.display()))?;
            progress(written, expected);
        }
        if actual != entry.size() {
            bail!("archive entry has an unexpected size: {raw}");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let exec = entry.unix_mode().is_some_and(|mode| mode & 0o111 != 0);
            file.set_permissions(fs::Permissions::from_mode(if exec { 0o700 } else { 0o600 }))?;
        }
    }
    anyhow::ensure!(written == expected, "the ZIP has an unexpected extracted size");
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

    fn local(path: &Path) -> LocalZip {
        LocalZip { path: path.into(), profile_id: 1, program: None, source: Some(inspect(path, false).unwrap().source) }
    }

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
        extract(&local(&archive_path), &destination, &Cancel::default(), |_, _| {}).unwrap();
        assert_eq!(fs::read(destination.join("Game/bin/start.sh")).unwrap(), b"#!/bin/sh\n");

        let evil_path = dir.path().join("evil.zip");
        let evil_destination = dir.path().join("evil");
        fs::write(&evil_path, archive(&[("../outside", b"bad")])).unwrap();
        let (archive, _) = open_zip(File::open(&evil_path).unwrap(), fs::metadata(&evil_path).unwrap().len()).unwrap();
        assert!(extract_into(archive, 3, &evil_destination, &Cancel::default(), &mut |_, _| {}).is_err());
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
        assert!(extract(&local(&path), &dest, &cancel, |_, _| {}).is_err());
        assert!(fs::read_dir(&dest).unwrap().next().is_none());
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn preview_reads_the_directory_without_reading_the_payload() {
        fn read_chars() -> Option<u64> {
            let stats = fs::read_to_string("/proc/thread-self/io").ok()?;
            stats.lines().find_map(|line| line.strip_prefix("rchar: "))?.parse().ok()
        }

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("large.zip");
        let mut zip = zip::ZipWriter::new(File::create(&path).unwrap());
        zip.start_file("game.bin", zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored)).unwrap();
        let block = [0; 64 * 1024];
        for _ in 0..256 {
            zip.write_all(&block).unwrap();
        }
        zip.finish().unwrap();

        let before = read_chars();
        let info = inspect(&path, false).unwrap();
        let after = read_chars();
        assert_eq!(info.source.unpacked_bytes, 16 * 1024 * 1024);
        if let (Some(before), Some(after)) = (before, after) {
            let read = after - before;
            println!("Preview read {read} bytes for a 16 MiB ZIP");
            assert!(read < 512 * 1024, "preview read {read} bytes for a ZIP with a single directory entry");
        }
    }

    #[test]
    fn previously_queued_digest_sources_still_extract() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("game.zip");
        let dest = dir.path().join("install");
        fs::create_dir(&dest).unwrap();
        let bytes = archive(&[("game.txt", b"game data")]);
        fs::write(&path, &bytes).unwrap();
        let mut local = local(&path);
        let mut serialized = serde_json::to_value(local.source.as_ref().unwrap()).unwrap();
        serialized.as_object_mut().unwrap().remove("file_version");
        let digest: [u8; 32] = Sha256::digest(&bytes).into();
        serialized["digest"] = serde_json::to_value(digest).unwrap();
        local.source = Some(serde_json::from_value(serialized).unwrap());
        extract(&local, &dest, &Cancel::default(), |_, _| {}).unwrap();
        assert_eq!(fs::read(dest.join("game.txt")).unwrap(), b"game data");
    }

    #[test]
    fn changing_the_source_requires_selecting_the_zip_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("game.zip");
        let dest = dir.path().join("install");
        fs::create_dir(&dest).unwrap();
        fs::write(&path, archive(&[("game.txt", b"first")])).unwrap();
        let local = local(&path);
        fs::write(&path, archive(&[("game.txt", b"other")])).unwrap();
        assert_eq!(fs::metadata(&path).unwrap().len(), local.source.as_ref().unwrap().packed_bytes);
        assert!(extract(&local, &dest, &Cancel::default(), |_, _| {}).is_err());
        assert!(fs::read_dir(&dest).unwrap().next().is_none());
    }

    #[test]
    fn directory_entry_budget_is_checked_on_an_ordinary_zip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("game.zip");
        let bytes = archive(&[("one.txt", b"one"), ("two.txt", b"two")]);
        fs::write(&path, &bytes).unwrap();
        assert!(directory::Input::open(File::open(&path).unwrap(), bytes.len() as u64, 1).is_err());
        assert!(directory::Input::open(File::open(&path).unwrap(), bytes.len() as u64, 2).is_ok());
    }

    #[test]
    #[cfg(unix)]
    fn installed_modes_keep_execute_permission_for_the_owner() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("game.zip");
        let out = dir.path().join("install");
        let mut zip = zip::ZipWriter::new(File::create(&path).unwrap());
        zip.start_file("play.sh", zip::write::SimpleFileOptions::default().unix_permissions(0o755)).unwrap();
        zip.write_all(b"#!/bin/sh\nexit 0\n").unwrap();
        zip.start_file("game.txt", zip::write::SimpleFileOptions::default().unix_permissions(0o644)).unwrap();
        zip.write_all(b"game data").unwrap();
        zip.finish().unwrap();
        fs::create_dir(&out).unwrap();
        extract(&local(&path), &out, &Cancel::default(), |_, _| {}).unwrap();
        assert_eq!(fs::metadata(out.join("play.sh")).unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(fs::metadata(out.join("game.txt")).unwrap().permissions().mode() & 0o777, 0o600);
    }

    #[test]
    fn launch_candidates_follow_the_selected_platform() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("game.zip");
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let exec = zip::write::SimpleFileOptions::default().system(zip::System::Unix).unix_permissions(0o755);
        zip.start_file("Linux/Game", exec).unwrap();
        zip.write_all(b"#!/bin/sh\n").unwrap();
        let windows = zip::write::SimpleFileOptions::default().system(zip::System::Dos);
        zip.start_file("Windows/Game.exe", windows).unwrap();
        zip.write_all(b"exe").unwrap();
        fs::write(&path, zip.finish().unwrap().into_inner()).unwrap();
        assert_eq!(inspect(&path, false).unwrap().programs, ["Linux/Game"]);
        assert_eq!(inspect(&path, true).unwrap().programs, ["Windows/Game.exe"]);
    }
}
