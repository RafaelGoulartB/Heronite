//! PC downloads are data. No installer, archive tool or program from the download runs here.

use std::cmp::Reverse;
use std::collections::{hash_map::Entry, HashMap};
use std::fs::{self, File, Metadata};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use heronite_data::proc::Cancel;
use heronite_launch::net::CANCELLED;
use heronite_package::id::is_windows_reserved;
use heronite_platform::fs as platform_fs;

const MAX_BYTES: u64 = 128 << 30;
const MAX_ENTRIES: usize = 100_000;
const MAX_DEPTH: usize = 32;
const MAX_PATH: usize = 1024;
const TOO_LARGE: &str = "PC game archive exceeds the extraction limits";

fn expanded_limit(compressed: u64) -> u64 {
    compressed.saturating_mul(200).clamp(1 << 20, MAX_BYTES)
}

fn linux(platform: &str) -> io::Result<bool> {
    if platform.eq_ignore_ascii_case("linux") {
        Ok(true)
    } else if platform.eq_ignore_ascii_case("windows") {
        Ok(false)
    } else {
        Err(io::Error::other("unsupported PC game platform"))
    }
}

fn check_cancel(cancel: &Cancel) -> io::Result<()> {
    if cancel.is_requested() {
        return Err(io::Error::other(CANCELLED));
    }
    Ok(())
}

// Poll even while a decoder is consuming input without producing any output.
struct Input<'a> {
    file: File,
    cancel: &'a Cancel,
}

impl Read for Input<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        check_cancel(self.cancel)?;
        self.file.read(buf)
    }
}

impl Seek for Input<'_> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.file.seek(pos)
    }
}

fn link(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Also refuse junctions and other reparse points.
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    meta.is_symlink()
}

fn check_root(dest: &Path) -> io::Result<()> {
    let meta = dest.symlink_metadata()?;
    if !meta.is_dir() || link(&meta) {
        return Err(io::Error::other("expected a private game folder"));
    }
    Ok(())
}

fn safe_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().trim_end_matches(' ');
    name.len() <= 255 && !is_windows_reserved(name) && !stem.eq_ignore_ascii_case("COM0") && !stem.eq_ignore_ascii_case("LPT0")
}

/// Extract a ZIP, a plain or gzip-compressed tar, or save a Windows installer as
/// `setup.exe`. The caller owns a private, empty staging folder and discards it on error.
pub fn unpack(file: &Path, format: &str, dest: &Path, platform: &str, cancel: &Cancel) -> Result<(), String> {
    extract(file, format, dest, platform, cancel).map_err(|e| if cancel.is_requested() { CANCELLED.to_owned() } else { e.to_string() })
}

fn extract(file: &Path, format: &str, dest: &Path, platform: &str, cancel: &Cancel) -> io::Result<()> {
    check_cancel(cancel)?;
    check_root(dest)?;
    if dest.read_dir()?.next().is_some() {
        return Err(io::Error::other("game folder is not empty"));
    }
    let meta = file.symlink_metadata()?;
    if !meta.is_file() || link(&meta) || meta.len() == 0 || meta.len() > MAX_BYTES {
        return Err(io::Error::other("expected a nonempty, regular game download of at most 128 GiB"));
    }
    let mut input = BufReader::new(Input { file: File::open(file)?, cancel });
    let mut out = Output {
        dest,
        cancel,
        linux: linux(platform)?,
        remaining: expanded_limit(meta.len()),
        names: HashMap::new(),
        buffer: vec![0; 128 * 1024],
    };
    match format {
        "zip" => unzip(input, meta.len(), &mut out)?,
        "tar" => {
            let magic = input.fill_buf()?;
            if magic.starts_with(&[0x1f, 0x8b]) {
                untar(flate2::bufread::MultiGzDecoder::new(input), &mut out)?;
            } else if magic.starts_with(b"\xfd7zXZ\0") {
                return Err(io::Error::other("XZ-compressed tar archives are unsupported"));
            } else {
                untar(input, &mut out)?;
            }
        }
        "installer" => {
            if out.linux || !input.fill_buf()?.starts_with(b"MZ") {
                return Err(io::Error::other("expected a Windows installer"));
            }
            out.entry("setup.exe", false, meta.len(), 0, &mut input)?;
        }
        _ => return Err(io::Error::other("unsupported PC download format")),
    }
    check_cancel(cancel)
}

#[derive(PartialEq)]
enum Kind {
    Parent,
    Directory,
    File,
}

struct Output<'a> {
    dest: &'a Path,
    cancel: &'a Cancel,
    linux: bool,
    remaining: u64,
    // A parent created for a child may have one explicit directory entry later.
    names: HashMap<String, (String, Kind)>,
    buffer: Vec<u8>,
}

impl Output<'_> {
    fn prepare(&mut self, raw: &str, dir: bool) -> io::Result<PathBuf> {
        if raw.len() > MAX_PATH {
            return Err(io::Error::other(TOO_LARGE));
        }
        let name = if dir { raw.strip_suffix('/').unwrap_or(raw) } else { raw };
        if dir && name == "." {
            return Ok(self.dest.to_owned());
        }
        let name = name.strip_prefix("./").unwrap_or(name);
        let parts: Vec<_> = name.split('/').collect();
        if parts.len() > MAX_DEPTH || !parts.iter().all(|part| safe_name(part)) {
            return Err(io::Error::other(format!("unsafe archive path {raw:?}")));
        }

        let mut path = self.dest.to_owned();
        let mut key = String::new();
        for (i, &part) in parts.iter().enumerate() {
            path.push(part);
            key.push('/');
            key.push_str(&part.to_lowercase());
            let kind = if i + 1 < parts.len() {
                Kind::Parent
            } else if dir {
                Kind::Directory
            } else {
                Kind::File
            };
            let full = self.names.len() >= MAX_ENTRIES;
            match self.names.entry(key.clone()) {
                Entry::Vacant(slot) => {
                    if full {
                        return Err(io::Error::other(TOO_LARGE));
                    }
                    if kind != Kind::File {
                        fs::create_dir(&path)?;
                    }
                    slot.insert((part.to_owned(), kind));
                }
                Entry::Occupied(mut slot) => {
                    let (spelling, old) = slot.get_mut();
                    let duplicate = *old == Kind::Directory && kind == Kind::Directory;
                    if spelling.as_str() != part || *old == Kind::File || kind == Kind::File || duplicate {
                        return Err(io::Error::other(format!("conflicting archive path {raw:?}")));
                    }
                    if kind == Kind::Directory {
                        *old = Kind::Directory;
                    }
                }
            }
        }
        Ok(path)
    }

    fn entry(&mut self, name: &str, dir: bool, size: u64, mode: u32, reader: &mut dyn Read) -> io::Result<()> {
        check_cancel(self.cancel)?;
        if dir && size != 0 {
            return Err(io::Error::other("archive directory contains data"));
        }
        self.remaining = self.remaining.checked_sub(size).ok_or_else(|| io::Error::other(TOO_LARGE))?;
        let path = self.prepare(name, dir)?;
        if dir {
            return copy_exact(reader, &mut io::sink(), 0, &mut self.buffer, self.cancel);
        }
        let mut file = File::create_new(&path)?;
        copy_exact(reader, &mut file, size, &mut self.buffer, self.cancel)?;
        // Never import ownership, special bits or group/world write permissions.
        let executable = self.linux && mode & 0o111 != 0;
        platform_fs::set_mode(&path, if executable { 0o700 } else { 0o600 })
    }
}

fn copy_exact(reader: &mut dyn Read, writer: &mut dyn Write, mut left: u64, buf: &mut [u8], cancel: &Cancel) -> io::Result<()> {
    // Read through EOF for ZIP's CRC, and check the actual length before every write.
    loop {
        check_cancel(cancel)?;
        let n = reader.read(buf)?;
        if n == 0 {
            break;
        }
        left = left.checked_sub(n as u64).ok_or_else(|| io::Error::other("entry exceeds its declared size"))?;
        check_cancel(cancel)?;
        writer.write_all(&buf[..n])?;
    }
    if left != 0 {
        return Err(io::Error::other("truncated game download"));
    }
    Ok(())
}

// ZipArchive allocates its directory before exposing len(). Check the maximum
// span and ZIP64 count first. Known(0) below disables searching for shifted
// records elsewhere in a prefixed or damaged archive.
fn bound_zip_directory(input: &mut (impl Read + Seek), size: u64) -> io::Result<()> {
    const MAX_DIRECTORY: u64 = 32 << 20;
    // ZIP64 end and locator, ordinary end, maximum comment.
    let mut tail = vec![0; size.min(56 + 20 + 22 + 65536) as usize];
    let start = size - tail.len() as u64;
    input.seek(SeekFrom::Start(start))?;
    input.read_exact(&mut tail)?;
    let invalid = || io::Error::other("invalid or ambiguous ZIP directory");
    // Stored JARs, .love files and ZIPs may have their own end markers in
    // this window. Only the outer record's comment must end exactly at EOF.
    let mut ends = tail
        .windows(22)
        .enumerate()
        .rev()
        .filter_map(|(i, record)| {
            if !record.starts_with(b"PK\x05\x06") {
                return None;
            }
            let stop = i + 22 + usize::from(u16::from_le_bytes([record[20], record[21]]));
            (stop <= tail.len()).then_some((i, record, stop))
        })
        .peekable();
    let (end, record, stop) = ends.next().ok_or_else(invalid)?;
    // The ZIP reader also accepts trailing bytes. Don't let an apparent end
    // record in the comment take priority over the one we checked.
    let nested = ends.peek().is_some();
    if stop != tail.len() || ends.any(|(_, _, stop)| stop == tail.len()) {
        return Err(invalid());
    }
    let mut offset = u32::from_le_bytes(record[16..20].try_into().unwrap()) as u64;
    let mut span = u32::from_le_bytes(record[12..16].try_into().unwrap()) as u64;
    let mut count = u16::from_le_bytes(record[10..12].try_into().unwrap()) as u64;
    let mut directory_end = start + end as u64;
    let wide = offset == u32::MAX as u64 || span == u32::MAX as u64 || count == u16::MAX as u64;
    if end >= 20 && &tail[end - 20..end - 16] == b"PK\x06\x07" {
        let at = end.checked_sub(76).ok_or_else(invalid)?;
        let field = |i: usize| u64::from_le_bytes(tail[i..i + 8].try_into().unwrap());
        if &tail[at..at + 4] != b"PK\x06\x06" || field(end - 12) != start + at as u64 || field(at + 4) != 44 {
            return Err(invalid());
        }
        count = field(at + 32);
        if count > MAX_ENTRIES as u64 {
            return Err(io::Error::other(TOO_LARGE));
        }
        if offset != u32::MAX as u64 && offset != field(at + 48) {
            return Err(invalid());
        }
        let single_disk = tail[end - 16..end - 12] == [0; 4] && tail[end - 4..end] == 1u32.to_le_bytes();
        if nested && (!wide || !single_disk || field(at + 16) != 0 || field(at + 24) != count) {
            return Err(invalid());
        }
        offset = field(at + 48);
        span = field(at + 40);
        directory_end = start + at as u64;
    } else if nested && (record[4..8] != [0; 4] || record[8..10] != record[10..12]) {
        return Err(invalid());
    }
    if offset > size || size - offset > MAX_DIRECTORY {
        return Err(io::Error::other(TOO_LARGE));
    }
    if !nested {
        return Ok(());
    }
    // With a contiguous directory and a valid first header, a malformed
    // directory fails closed in ZipArchive instead of falling back to a
    // nested record whose allocation limits were never checked.
    if offset.checked_add(span) != Some(directory_end) || count > span / 46 {
        return Err(invalid());
    }
    if count > 0 {
        input.seek(SeekFrom::Start(offset))?;
        let mut magic = [0; 4];
        input.read_exact(&mut magic)?;
        if &magic != b"PK\x01\x02" {
            return Err(invalid());
        }
    }
    Ok(())
}

fn unzip(mut input: impl Read + Seek, size: u64, out: &mut Output<'_>) -> io::Result<()> {
    bound_zip_directory(&mut input, size)?;
    let config = zip::read::Config { archive_offset: zip::read::ArchiveOffset::Known(0) };
    let mut zip = zip::ZipArchive::with_config(config, input)?;
    if zip.len() > MAX_ENTRIES {
        return Err(io::Error::other(TOO_LARGE));
    }
    zip.validate_header_consistency()?;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        let attrs = entry.external_attributes();
        // Some writers put Unix type bits in a DOS entry. Also reject DOS
        // volume labels, devices and Windows reparse points.
        let kind = (attrs >> 16) & 0o170000;
        let dir = entry.is_dir();
        let expected = if dir { 0o040000 } else { 0o100000 };
        if entry.encrypted() || attrs & 0x448 != 0 || (kind != 0 && kind != expected) {
            return Err(io::Error::other("encrypted or special ZIP entry"));
        }
        // Game assets sometimes include large stretches of zero padding.
        // Output::entry still charges every byte to the archive-wide limit.
        if entry.size() > expanded_limit(entry.compressed_size()).max(64 << 20) {
            return Err(io::Error::other(TOO_LARGE));
        }
        let mut name = entry.name()?.into_owned();
        if name.contains('\\') {
            if name.contains('/') {
                return Err(io::Error::other("mixed separators in ZIP path"));
            }
            name = name.replace('\\', "/");
        }
        out.entry(&name, dir, entry.size(), entry.unix_mode().unwrap_or_default(), &mut entry)?;
    }
    Ok(())
}

fn untar(input: impl Read, out: &mut Output<'_>) -> io::Result<()> {
    // Bound the entire decompressed stream, including headers, metadata and padding.
    let mut archive = tar::Archive::new(input.take(out.remaining + 1));
    let mut long_name = None;
    let mut pending = false;
    // Raw entries let us reject sparse maps and oversized GNU/PAX metadata
    // before the reader tries to buffer them.
    for (i, entry) in archive.entries()?.raw(true).enumerate() {
        check_cancel(out.cancel)?;
        if i >= MAX_ENTRIES {
            return Err(io::Error::other(TOO_LARGE));
        }
        let mut entry = entry?;
        let ty = entry.header().entry_type();
        let global = ty.is_pax_global_extensions();
        if ty.is_gnu_longname() || ty.is_pax_local_extensions() || global {
            if pending || entry.size() > 64 << 10 {
                return Err(io::Error::other("invalid or oversized tar metadata"));
            }
            pending = !global;
            if ty.is_gnu_longname() {
                let mut name = String::new();
                entry.read_to_string(&mut name)?;
                if name.ends_with('\0') {
                    name.pop();
                }
                long_name = Some(name);
            } else {
                for field in entry.pax_extensions()?.into_iter().flatten() {
                    let field = field?;
                    match field.key_bytes() {
                        b"path" if !global && long_name.is_none() => long_name = Some(field.value().map_err(io::Error::other)?.to_owned()),
                        b"path" | b"linkpath" | b"size" => return Err(io::Error::other("unsupported tar metadata")),
                        key if key.starts_with(b"GNU.sparse") => return Err(io::Error::other("sparse tar entry")),
                        _ => {}
                    }
                }
            }
            continue;
        }
        if (!ty.is_file() && !ty.is_dir()) || entry.link_name_bytes().is_some() {
            return Err(io::Error::other("link or special tar entry"));
        }
        pending = false;
        let name = match long_name.take() {
            Some(name) => name,
            None => String::from_utf8(entry.path_bytes().into_owned()).map_err(io::Error::other)?,
        };
        out.entry(&name, ty.is_dir(), entry.size(), entry.header().mode().unwrap_or_default(), &mut entry)?;
    }
    if pending {
        return Err(io::Error::other("missing tar entry after metadata"));
    }
    // The tar reader stops at the first zero block. Finish the stream for
    // gzip's checksum and reject a second archive hidden after the first.
    let mut tail = archive.into_inner();
    let mut padding = 0;
    loop {
        check_cancel(out.cancel)?;
        let n = tail.read(&mut out.buffer)?;
        if n == 0 {
            break;
        }
        padding += n;
        if tail.limit() == 0 || padding > 1 << 20 || out.buffer[..n].iter().any(|&b| b != 0) {
            return Err(io::Error::other("invalid or oversized tar padding"));
        }
    }
    if padding < 512 || !padding.is_multiple_of(512) {
        return Err(io::Error::other("truncated tar archive"));
    }
    Ok(())
}

/// Whether a Windows launch candidate looks like an installer by filename.
pub fn is_setup(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|s| s.to_str()) else { return false };
    let name = name.to_ascii_lowercase();
    name.ends_with(".exe") && (name.contains("setup") || name.contains("installer") || name.starts_with("install"))
}

/// Programs relative to the private game folder, most likely game first.
/// Setup programs sort last, including a standalone download's `setup.exe`.
pub fn candidates(dest: &Path, platform: &str) -> Result<Vec<PathBuf>, String> {
    discover(dest, platform).map_err(|e| e.to_string())
}

fn discover(dest: &Path, platform: &str) -> io::Result<Vec<PathBuf>> {
    let linux = linux(platform)?;
    check_root(dest)?;
    let mut found = Vec::new();
    let mut dirs = vec![(PathBuf::new(), 0)];
    let mut count = 0;
    while let Some((dir, depth)) = dirs.pop() {
        for item in dest.join(&dir).read_dir()? {
            count += 1;
            if count > MAX_ENTRIES {
                return Err(io::Error::other(TOO_LARGE));
            }
            let item = item?;
            let filename = item.file_name();
            let Some(name) = filename.to_str().filter(|n| safe_name(n) && !n.starts_with('.')) else { continue };
            let rel = dir.join(name);
            if rel.as_os_str().len() > MAX_PATH {
                continue;
            }
            // DirEntry::metadata does not follow symlinks.
            let meta = item.metadata()?;
            if link(&meta) {
                continue;
            }
            let lower = name.to_ascii_lowercase();
            if meta.is_dir() {
                if depth + 1 < MAX_DEPTH && !support_dir(&lower) {
                    dirs.push((rel, depth + 1));
                }
            } else if meta.is_file() && platform_fs::hard_link_id(&meta).is_none() && program(&item.path(), &lower, &meta, linux)? {
                let setup = is_setup(&rel);
                let tool = ["config", "settings", "editor", "benchmark", "launcher", "dedicatedserver"].iter().any(|s| lower.contains(s));
                let stem = lower.rsplit_once('.').map_or(lower.as_str(), |(stem, _)| stem);
                let play = matches!(stem, "play" | "game" | "start" | "run" | "launch")
                    || dir.file_name().is_some_and(|s| s.eq_ignore_ascii_case(stem));
                found.push((setup, tool, depth, !play, Reverse(meta.len()), rel));
            }
        }
    }
    found.sort_unstable();
    Ok(found.into_iter().map(|(_, _, _, _, _, path)| path).collect())
}

fn support_dir(name: &str) -> bool {
    matches!(
        name,
        "__macosx"
            | "__installer"
            | "__support"
            | "_commonredist"
            | "commonredist"
            | "redist"
            | "_redist"
            | "redistributables"
            | "directx"
            | "vcredist"
            | "dotnet"
            | "prerequisites"
            | "easyanticheat"
            | "battleye"
            | "monobleedingedge"
            | "jre"
            | "node_modules"
    )
}

fn program(path: &Path, name: &str, meta: &Metadata, linux: bool) -> io::Result<bool> {
    if name.ends_with(".exe") == linux || meta.len() < 2 {
        return Ok(false);
    }
    let ext = name.rsplit_once('.').map_or("", |(_, ext)| ext);
    if linux && (matches!(ext, "so" | "dll" | "dylib" | "o" | "a") || name.contains(".so.")) {
        return Ok(false);
    }
    // A ZIP made on Windows can lose the Unix mode. Still inspect likely
    // game names. Heronite can grant execute permission at launch.
    if linux
        && !matches!(ext, "" | "x86_64" | "x86" | "appimage" | "bin" | "run" | "sh" | "bash" | "py")
        && !platform_fs::is_executable(path, meta)
    {
        return Ok(false);
    }
    let excluded = [
        "unins",
        "unwise",
        "remove",
        "dxsetup",
        "dxwebsetup",
        "directx",
        "dotnet",
        "oalinst",
        "physx",
        "update",
        "patcher",
        "easyanticheat",
        "battleye",
        "python",
        "ffmpeg",
        "qtwebengine",
    ];
    let auxiliary =
        ["uninstall", "redist", "prereq", "crashhandler", "crashreport", "crash_report", "crashpad", "helper", "updater", "subprocess"];
    if excluded.iter().any(|s| name.starts_with(s)) || auxiliary.iter().any(|s| name.contains(s)) {
        return Ok(false);
    }
    let mut head = [0; 4];
    let len = meta.len().min(4) as usize;
    File::open(path)?.read_exact(&mut head[..len])?;
    Ok(if linux { head == *b"\x7fELF" || head.starts_with(b"#!") } else { head.starts_with(b"MZ") })
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use flate2::{write::GzEncoder, Compression};
    use tar::{Builder, EntryType, Header};
    use zip::write::SimpleFileOptions;
    use zip::ZipWriter;

    use super::*;

    fn fixture(bytes: &[u8], format: &str, platform: &str) -> Result<tempfile::TempDir, String> {
        let temp = tempfile::tempdir().unwrap();
        let download = temp.path().join("download");
        let out = temp.path().join("out");
        fs::write(&download, bytes).unwrap();
        fs::create_dir(&out).unwrap();
        let result = unpack(&download, format, &out, platform, &Cancel::default());
        assert!(!temp.path().join("escape").exists());
        result.map(|()| temp)
    }

    fn zip_bytes(write: impl FnOnce(&mut ZipWriter<Cursor<Vec<u8>>>)) -> Vec<u8> {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        write(&mut zip);
        zip.finish().unwrap().into_inner()
    }

    fn zip_files(names: &[&str]) -> Vec<u8> {
        zip_bytes(|zip| {
            for name in names {
                zip.start_file(name, SimpleFileOptions::default().unix_permissions(0o755)).unwrap();
                zip.write_all(b"MZgame").unwrap();
            }
        })
    }

    fn append(tar: &mut Builder<Vec<u8>>, name: &str, ty: EntryType, mode: u32, data: &[u8]) {
        let mut header = Header::new_gnu();
        // Also build names a normal archive writer would refuse.
        header.as_mut_bytes()[..name.len()].copy_from_slice(name.as_bytes());
        header.set_mode(mode);
        header.set_entry_type(ty);
        header.set_size(data.len() as u64);
        header.set_cksum();
        tar.append(&header, data).unwrap();
    }

    fn gzip(bytes: &[u8]) -> Vec<u8> {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(bytes).unwrap();
        encoder.finish().unwrap()
    }

    #[test]
    fn zip_preserves_the_tree_and_ranks_the_game_above_setup_and_tools() {
        let bytes = zip_files(&[
            "setup.exe",
            "Launcher.exe",
            "unins000.exe",
            "UnityCrashHandler64.exe",
            "Game/bin/Play.EXE",
            "Game/bin/Extra.exe",
            "redist/runtime.exe",
            "vc_redist.x64.exe",
            "Other.dll",
        ]);
        let temp = fixture(&bytes, "zip", "windows").unwrap();
        let out = temp.path().join("out");
        let game = out.join("Game/bin/Play.EXE");
        assert_eq!(fs::read(&game).unwrap(), b"MZgame");
        #[cfg(unix)]
        assert!(!platform_fs::is_executable(&game, &game.metadata().unwrap()));
        assert_eq!(
            candidates(&out, "Windows").unwrap(),
            ["Game/bin/Play.EXE", "Game/bin/Extra.exe", "Launcher.exe", "setup.exe"].map(PathBuf::from)
        );
        assert!(candidates(&out, "linux").unwrap().is_empty());
    }

    #[test]
    fn setup_detection_uses_the_exe_filename_and_sorts_installers_last() {
        for name in ["setup.exe", "Game/Gold_SetUp_v2.EXE", "GameInstaller.exe", "Install-Game.Exe"] {
            assert!(is_setup(Path::new(name)), "{name}");
        }
        for name in ["setup.sh", "install", "GameInstaller.run", "setup.exe.config", "setup/Game.exe"] {
            assert!(!is_setup(Path::new(name)), "{name}");
        }
        let temp = fixture(&zip_files(&["Install-Game.EXE", "GameInstaller.exe", "bin/Play.exe"]), "zip", "windows").unwrap();
        let found = candidates(&temp.path().join("out"), "windows").unwrap();
        assert_eq!(found[0], Path::new("bin/Play.exe"));
        assert_eq!(found.len(), 3);
        assert!(found[1..].iter().all(|path| is_setup(path)));
    }

    #[test]
    fn plain_and_gzipped_tar_keep_native_programs_and_scripts() {
        let mut tar = Builder::new(Vec::new());
        append(&mut tar, "./", EntryType::Directory, 0o755, b"");
        append(&mut tar, "./start.sh", EntryType::Regular, 0o6755, b"#!/bin/sh\n");
        append(&mut tar, "./bin/Game.x86_64", EntryType::Regular, 0o755, b"\x7fELF");
        append(&mut tar, "bin/", EntryType::Directory, 0o755, b"");
        append(&mut tar, "libgame.so.1", EntryType::Regular, 0o755, b"\x7fELF");
        append(&mut tar, "game.exe", EntryType::Regular, 0o644, b"MZ");
        append(&mut tar, "data", EntryType::Regular, 0o644, b"assets");
        let bytes = tar.into_inner().unwrap();
        let mut gz = gzip(&bytes);
        for input in [&bytes, &gz] {
            let temp = fixture(input, "tar", "linux").unwrap();
            let out = temp.path().join("out");
            assert_eq!(candidates(&out, "linux").unwrap(), ["start.sh", "bin/Game.x86_64"].map(PathBuf::from));
            assert_eq!(fs::read(out.join("data")).unwrap(), b"assets");
            #[cfg(unix)]
            {
                assert_eq!(platform_fs::mode(&out.join("start.sh").metadata().unwrap()), Some(0o700));
                assert_eq!(platform_fs::mode(&out.join("data").metadata().unwrap()), Some(0o600));
            }
        }
        gz.pop();
        assert!(fixture(&gz, "tar", "linux").is_err());
    }

    #[test]
    fn standalone_installer_is_only_saved_for_windows() {
        assert!(fixture(b"MZgame", "installer", "linux").is_err());
        assert!(fixture(b"#!/bin/sh", "installer", "windows").is_err());
        let temp = fixture(b"MZgame", "installer", "windows").unwrap();
        let out = temp.path().join("out");
        assert_eq!(out.read_dir().unwrap().count(), 1);
        assert_eq!(fs::read(out.join("setup.exe")).unwrap(), b"MZgame");
        assert_eq!(candidates(&out, "windows").unwrap(), [PathBuf::from("setup.exe")]);
    }

    #[test]
    fn discovery_checks_file_headers_even_when_zip_modes_are_missing() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::write(root.join("run.sh"), b"#!/bin/sh\n").unwrap();
        fs::write(root.join("Game"), b"\x7fELF").unwrap();
        fs::write(root.join("notes.sh"), b"notes").unwrap();
        fs::write(root.join("pretend.exe"), b"<html>").unwrap();
        assert_eq!(candidates(root, "linux").unwrap(), ["run.sh", "Game"].map(PathBuf::from));
        assert!(candidates(root, "windows").unwrap().is_empty());
    }

    #[test]
    fn zip_normalizes_windows_paths_before_validation_and_collision_checks() {
        let bytes = zip_bytes(|z| {
            z.add_directory("Game\\", SimpleFileOptions::default()).unwrap();
            z.start_file(r"Game\bin\Play.exe", SimpleFileOptions::default()).unwrap();
            z.write_all(b"MZgame").unwrap();
        });
        let temp = fixture(&bytes, "zip", "windows").unwrap();
        let out = temp.path().join("out");
        assert_eq!(fs::read(out.join("Game/bin/Play.exe")).unwrap(), b"MZgame");
        assert_eq!(candidates(&out, "windows").unwrap(), [PathBuf::from("Game/bin/Play.exe")]);
        assert!(fixture(&zip_files(&[r"Game\Play.exe", "Game/Play.exe"]), "zip", "windows").is_err());
    }

    #[test]
    fn rejects_unsafe_names_and_collisions_on_every_platform() {
        for name in [
            "../escape",
            "a/../../escape",
            "a/../b",
            "/escape",
            r"..\escape",
            r"dir\..\escape",
            r"\escape",
            r"C:\escape",
            r"dir\\escape",
            r"dir\bin/escape",
            r"dir/..\escape",
            r"dir\CON.txt",
            r"\\host\share",
            "C:/escape",
            "a:b",
            "a//b",
            "NUL.txt",
            "con .exe",
            "dir/COM¹",
            "Lpt0.dll",
            "CONOUT$",
            "AUX/foo",
            "game.",
            "game ",
            "tab\tname",
        ] {
            assert!(fixture(&zip_files(&[name]), "zip", "linux").is_err(), "{name:?}");
        }
        for pair in [["game", "GAME"], ["Game/x", "game/y"], ["a", "a/b"], ["a/b", "A"], ["game", "./game"]] {
            assert!(fixture(&zip_files(&pair), "zip", "windows").is_err(), "{pair:?}");
        }
    }

    #[test]
    fn rejects_zip_links_devices_and_excessive_expansion() {
        let link = zip_bytes(|z| z.add_symlink("link", "../escape", SimpleFileOptions::default()).unwrap());
        assert!(fixture(&link, "zip", "windows").is_err());
        for attrs in [0x400, 0o020600 << 16, 0o010600 << 16] {
            let special = zip_bytes(|z| z.start_file("special", SimpleFileOptions::default().external_attributes(attrs)).unwrap());
            assert!(fixture(&special, "zip", "linux").is_err());
        }
        let bomb = zip_bytes(|z| {
            z.start_file("bomb", SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated)).unwrap();
            z.write_all(&vec![0; 2 << 20]).unwrap();
        });
        assert_eq!(fixture(&bomb, "zip", "windows").unwrap_err(), TOO_LARGE);
    }

    #[test]
    fn permits_highly_compressible_padding_within_the_whole_zip_budget() {
        let bytes = zip_bytes(|z| {
            z.start_file("assets", SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored)).unwrap();
            z.write_all(&[1; 16 << 10]).unwrap();
            z.start_file("padding", SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated)).unwrap();
            z.write_all(&vec![0; 2 << 20]).unwrap();
        });
        let temp = fixture(&bytes, "zip", "windows").unwrap();
        assert_eq!(temp.path().join("out/padding").metadata().unwrap().len(), 2 << 20);
    }

    #[test]
    fn stored_nested_archives_are_data_even_when_their_end_markers_are_in_the_tail() {
        let nested = zip_files(&["nested.exe"]);
        let bytes = zip_bytes(|z| {
            for name in ["game.jar", "game.love", "assets.zip"] {
                z.start_file(name, SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored)).unwrap();
                z.write_all(&nested).unwrap();
            }
            z.set_comment("outer archive").unwrap();
        });
        let temp = fixture(&bytes, "zip", "windows").unwrap();
        let out = temp.path().join("out");
        for name in ["game.jar", "game.love", "assets.zip"] {
            assert_eq!(fs::read(out.join(name)).unwrap(), nested);
        }
        assert!(!out.join("nested.exe").exists());
    }

    #[test]
    fn rejects_ambiguous_or_truncated_zip_end_records() {
        let mut bytes = zip_files(&["game.exe"]);
        let len = bytes.len();
        bytes[len - 2..].copy_from_slice(&22u16.to_le_bytes());
        assert!(fixture(&bytes, "zip", "windows").is_err());
        // Both the outer end with its comment and the empty end inside
        // that comment would terminate exactly at EOF.
        bytes.extend_from_slice(b"PK\x05\x06");
        bytes.extend_from_slice(&[0; 18]);
        assert!(fixture(&bytes, "zip", "windows").is_err());
        // The reader also accepts trailing garbage after the inner record.
        bytes[len - 2..len].copy_from_slice(&23u16.to_le_bytes());
        bytes.push(0);
        assert!(fixture(&bytes, "zip", "windows").is_err());
        // A broken outer directory must never allow fallback to an earlier
        // record, even if that earlier directory is otherwise readable.
        let mut damaged = zip_files(&["inner.exe"]);
        let mut outer = [0u8; 22];
        outer[..4].copy_from_slice(b"PK\x05\x06");
        outer[8..12].copy_from_slice(&[1, 0, 1, 0]);
        outer[12..16].copy_from_slice(&(damaged.len() as u32).to_le_bytes());
        damaged.extend_from_slice(&outer);
        assert!(fixture(&damaged, "zip", "windows").is_err());
    }

    #[test]
    fn limits_zip64_before_loading_the_directory_and_checks_file_crc() {
        let mut end = [0; 98];
        end[..4].copy_from_slice(b"PK\x06\x06");
        end[4] = 44;
        end[32..40].copy_from_slice(&u64::MAX.to_le_bytes());
        end[56..60].copy_from_slice(b"PK\x06\x07");
        end[76..80].copy_from_slice(b"PK\x05\x06");
        end[86..88].copy_from_slice(&u16::MAX.to_le_bytes());
        assert_eq!(fixture(&end, "zip", "linux").unwrap_err(), TOO_LARGE);

        let mut zip = zip_bytes(|z| {
            z.start_file("game", SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored)).unwrap();
            z.write_all(b"payload").unwrap();
        });
        let pos = zip.windows(7).position(|w| w == b"payload").unwrap();
        zip[pos] ^= 1;
        assert!(fixture(&zip, "zip", "linux").is_err());
    }

    #[test]
    fn rejects_special_tar_entries_and_traversal_in_extended_names() {
        for kind in [EntryType::Symlink, EntryType::Link, EntryType::Block, EntryType::Char, EntryType::Fifo, EntryType::GNUSparse] {
            let mut tar = Builder::new(Vec::new());
            append(&mut tar, "special", kind, 0o600, b"");
            assert!(fixture(&tar.into_inner().unwrap(), "tar", "linux").is_err(), "{kind:?}");
        }
        for kind in [EntryType::Regular, EntryType::GNULongName, EntryType::XHeader] {
            let mut tar = Builder::new(Vec::new());
            if kind.is_pax_local_extensions() {
                tar.append_pax_extensions([("path", b"../escape".as_slice())]).unwrap();
            } else if kind.is_gnu_longname() {
                append(&mut tar, "././@LongLink", kind, 0o644, b"../escape\0");
            }
            let name = if kind.is_file() { "../escape" } else { "safe" };
            append(&mut tar, name, EntryType::Regular, 0o644, b"bad");
            assert!(fixture(&tar.into_inner().unwrap(), "tar", "linux").is_err(), "{kind:?}");
        }
    }

    #[test]
    fn limits_tar_metadata_and_compressed_output() {
        for (ty, size) in [(EntryType::GNULongName, 65537), (EntryType::Regular, 2 << 20)] {
            let mut tar = Builder::new(Vec::new());
            append(&mut tar, "large", ty, 0o644, &vec![0; size]);
            assert!(fixture(&gzip(&tar.into_inner().unwrap()), "tar", "linux").is_err());
        }
    }

    #[cfg(unix)]
    #[test]
    fn neither_extraction_nor_discovery_follows_links() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out");
        let other = dir.path().join("other");
        fs::create_dir(&out).unwrap();
        fs::create_dir(&other).unwrap();
        let download = dir.path().join("download");
        fs::write(&download, zip_files(&["link/escape"])).unwrap();
        symlink(&other, out.join("link")).unwrap();
        assert!(unpack(&download, "zip", &out, "windows", &Cancel::default()).is_err());
        assert!(unpack(&download, "zip", &out.join("link"), "windows", &Cancel::default()).is_err());
        assert!(!other.join("escape").exists());
        let exe = other.join("game.exe");
        fs::write(&exe, b"MZgame").unwrap();
        symlink(&exe, out.join("play.exe")).unwrap();
        fs::hard_link(&exe, out.join("alias.exe")).unwrap();
        assert!(candidates(&out, "windows").unwrap().is_empty());
        assert!(candidates(&out.join("link"), "windows").is_err());
    }

    #[test]
    fn stops_mid_copy_and_checks_actual_sizes() {
        struct Stop<'a>(&'a Cancel);
        impl Read for Stop<'_> {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                self.0.request();
                buf[0] = 1;
                Ok(1)
            }
        }
        let cancel = Cancel::default();
        let mut bytes = Vec::new();
        let err = copy_exact(&mut Stop(&cancel), &mut bytes, 10, &mut [0; 4], &cancel).unwrap_err();
        assert_eq!(err.to_string(), CANCELLED);
        assert!(bytes.is_empty());
        for size in [2, 4] {
            assert!(copy_exact(&mut b"abc".as_slice(), &mut io::sink(), size, &mut [0; 4], &Cancel::default()).is_err());
        }
    }
}
