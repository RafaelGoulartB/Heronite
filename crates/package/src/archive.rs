//! Reading a zip someone else made. Nothing in it is trusted:
//!
//! - a path that leaves the package (absolute, `..`, a drive letter, a
//!   backslash) refuses it ([`zip_parts`]), and so does a name Windows
//!   cannot hold ([`crate::id::is_windows_reserved`]);
//! - links and encrypted entries refuse it; folders are only implied by the
//!   files in them;
//! - what archivers on macOS add (`__MACOSX/`, `.DS_Store`) is left out;
//! - a name given twice, also in another case (`Theme.toml` and
//!   `theme.toml` are one file on Windows and macOS), or a file that is also
//!   a folder, refuses it;
//! - sizes are capped: the zip itself, each file (by its kind, `cap_for`),
//!   the whole unpacked, and how much a file may grow from its compressed
//!   bytes. Each is checked on what the zip declares and again on what is
//!   actually read, so a zip that lies about its sizes stops at the cap.
//!
//! The files may be at the top of the zip or all in one folder at the top
//! (what "compress this folder" makes); that folder is taken off.

use std::collections::HashSet;
use std::io::Read;

use crate::id::is_windows_reserved;

/// Why an archive (or a file in it) cannot be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArchiveError {
    /// Not a zip, or it cannot be read.
    NotAnArchive(String),
    /// A file, the whole, or how much it unpacks to is over its limit.
    TooLarge(String),
    /// A file it may not have (another name, a link, encrypted, repeated).
    UnexpectedFile(String),
    /// A path that leaves the package or that Windows cannot hold.
    UnsafePath(String),
}

impl std::fmt::Display for ArchiveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotAnArchive(m) => write!(f, "not a package: {m}"),
            Self::TooLarge(m) => write!(f, "too large: {m}"),
            Self::UnexpectedFile(m) => write!(f, "unexpected file: {m}"),
            Self::UnsafePath(m) => write!(f, "unsafe path: {m}"),
        }
    }
}

impl std::error::Error for ArchiveError {}

/// The limits a zip is read within.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ZipLimits {
    /// The largest zip file read, bytes.
    pub max_archive_bytes: u64,
    /// The most all its files may unpack to together, bytes.
    pub max_uncompressed_bytes: u64,
    /// The most entries it may have (folders and left-out files included).
    pub max_entries: usize,
    /// How many times its compressed size a file may unpack to, for a file
    /// larger than [`RATIO_FLOOR`] (a small file may compress far better
    /// without harm). `0`: no limit.
    pub max_compression_ratio: u64,
}

/// Files that unpack to no more than this are not held to
/// [`ZipLimits::max_compression_ratio`].
pub const RATIO_FLOOR: u64 = 64 * 1024;

/// A path inside the zip as plain parts; refuses absolute paths, `..`, `.`,
/// drive letters, backslashes and zero bytes. The error is the path.
pub fn zip_parts(raw: &str) -> Result<Vec<&str>, String> {
    if raw.starts_with('/') || raw.contains('\\') || raw.contains(':') || raw.contains('\0') {
        return Err(raw.to_owned());
    }
    let parts: Vec<&str> = raw.split('/').filter(|p| !p.is_empty()).collect();
    if parts.iter().any(|p| *p == ".." || *p == ".") {
        return Err(raw.to_owned());
    }
    Ok(parts)
}

/// Reads `r` whole when it is at most `max` bytes; `name` is what errors
/// name. Reads at most one byte more than `max`, whatever `r` would give.
pub fn read_capped(r: impl Read, max: u64, name: &str) -> Result<Vec<u8>, ArchiveError> {
    let bytes = read_up_to(r, max, name)?;
    if bytes.len() as u64 > max {
        return Err(ArchiveError::TooLarge(format!("{name} is larger than {max} bytes")));
    }
    Ok(bytes)
}

/// At most `max + 1` bytes of `r`.
fn read_up_to(r: impl Read, max: u64, name: &str) -> Result<Vec<u8>, ArchiveError> {
    let mut bytes = Vec::new();
    r.take(max.saturating_add(1)).read_to_end(&mut bytes).map_err(|e| ArchiveError::NotAnArchive(format!("{name}: {e}")))?;
    Ok(bytes)
}

fn not_an_archive(e: impl std::fmt::Display) -> ArchiveError {
    ArchiveError::NotAnArchive(e.to_string())
}

/// What a file may unpack to, given its compressed size.
fn ratio_cap(limits: &ZipLimits, compressed: u64) -> u64 {
    if limits.max_compression_ratio == 0 {
        return u64::MAX;
    }
    compressed.saturating_mul(limits.max_compression_ratio).max(RATIO_FLOOR)
}

fn u16_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?).into())
}

fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

/// How many entries the zip's directory says it has (its end record, or the
/// zip64 one it points to). The zip reader keeps one entry per name, the
/// last: a name given twice shows only here, as more entries than it reads.
fn declared_entries(b: &[u8]) -> Option<u64> {
    const END: &[u8; 4] = b"PK\x05\x06";
    const LOCATOR: &[u8; 4] = b"PK\x06\x07";
    const END64: &[u8; 4] = b"PK\x06\x06";
    // The end record is 22 bytes and a comment of up to 64 KiB.
    let from = b.len().saturating_sub(22 + 0xffff);
    let end = (from..=b.len().checked_sub(22)?).rev().find(|&i| &b[i..i + 4] == END)?;
    let count = u16_at(b, end + 10)?;
    if count != 0xffff {
        return Some(count);
    }
    let locator = end.checked_sub(20)?;
    if &b[locator..locator + 4] != LOCATOR {
        return Some(count);
    }
    // Where the zip64 end record is, counted from the archive's start: the
    // locator sits right after it, so a zip with data before it (a
    // self-extracting one) is found by its place too.
    let at = usize::try_from(u64_at(b, locator + 8)?).ok()?;
    let at = if b.get(at..at + 4) == Some(END64) { at } else { locator.checked_sub(56)? };
    if b.get(at..at + 4) != Some(END64) {
        return None;
    }
    u64_at(b, at + 32)
}

/// The files of the zip in `bytes`, as `(path, bytes)` with `/`-separated
/// paths relative to the package (one folder at the top taken off), in the
/// zip's order. `cap_for(path)` gives the largest a file of that path may
/// be, or `None` for a file the package may not have.
pub fn read_zip_entries(
    bytes: &[u8],
    limits: ZipLimits,
    cap_for: impl Fn(&str) -> Option<u64>,
) -> Result<Vec<(String, Vec<u8>)>, ArchiveError> {
    if bytes.len() as u64 > limits.max_archive_bytes {
        return Err(ArchiveError::TooLarge(format!("the zip is larger than {} bytes", limits.max_archive_bytes)));
    }
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(not_an_archive)?;
    let declared = declared_entries(bytes).ok_or_else(|| not_an_archive("its directory cannot be read"))?;
    if zip.len() > limits.max_entries || declared > limits.max_entries as u64 {
        return Err(ArchiveError::UnexpectedFile(format!("{} entries", declared.max(zip.len() as u64))));
    }
    if declared != zip.len() as u64 {
        return Err(ArchiveError::UnexpectedFile("a name given twice".into()));
    }
    let mut entries: Vec<(Vec<String>, usize)> = Vec::new();
    for i in 0..zip.len() {
        let file = zip.by_index_raw(i).map_err(not_an_archive)?;
        let raw = file.name().map_err(not_an_archive)?.into_owned();
        let parts: Vec<String> = zip_parts(&raw).map_err(ArchiveError::UnsafePath)?.into_iter().map(str::to_owned).collect();
        // What archivers on macOS add.
        if parts.first().is_some_and(|p| p == "__MACOSX") || parts.last().is_some_and(|p| p == ".DS_Store") {
            continue;
        }
        if file.is_symlink() {
            return Err(ArchiveError::UnexpectedFile(format!("{raw} (a link)")));
        }
        if file.encrypted() {
            return Err(ArchiveError::UnexpectedFile(format!("{raw} (encrypted)")));
        }
        if let Some(bad) = parts.iter().find(|p| is_windows_reserved(p)) {
            return Err(ArchiveError::UnsafePath(format!("{raw} (\"{bad}\" is a name Windows cannot hold)")));
        }
        if file.is_dir() || parts.is_empty() {
            continue;
        }
        entries.push((parts, i));
    }
    // The files at the top, or all in one folder at the top.
    let prefix = match entries.first() {
        Some((first, _)) if first.len() >= 2 && entries.iter().all(|(p, _)| p.len() >= 2 && p[0] == first[0]) => 1,
        _ => 0,
    };
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    let mut exact: HashSet<String> = HashSet::new();
    let mut files_lc: HashSet<String> = HashSet::new();
    let mut dirs_lc: HashSet<String> = HashSet::new();
    let mut total: u64 = 0;
    for (parts, i) in entries {
        let rest = &parts[prefix..];
        let path = rest.join("/");
        let max = cap_for(&path).ok_or_else(|| ArchiveError::UnexpectedFile(path.clone()))?;
        let lower = path.to_lowercase();
        if exact.contains(&path) {
            return Err(ArchiveError::UnexpectedFile(format!("{path} (twice)")));
        }
        if files_lc.contains(&lower) {
            return Err(ArchiveError::UnexpectedFile(format!("{path} (twice, in another case)")));
        }
        let folders: Vec<String> = (1..rest.len()).map(|n| rest[..n].join("/").to_lowercase()).collect();
        if dirs_lc.contains(&lower) || folders.iter().any(|d| files_lc.contains(d)) {
            return Err(ArchiveError::UnexpectedFile(format!("{path} (both a file and a folder)")));
        }
        let file = zip.by_index(i).map_err(not_an_archive)?;
        let left = limits.max_uncompressed_bytes.saturating_sub(total);
        let ratio_max = ratio_cap(&limits, file.compressed_size());
        // What the zip says first, then what it gives; the error names the
        // tightest of the limits.
        let limit = max.min(left).min(ratio_max);
        let too_large = || {
            ArchiveError::TooLarge(if limit == max {
                format!("{path} is larger than {max} bytes")
            } else if limit == ratio_max {
                format!("{path} unpacks to more than {} times its compressed size", limits.max_compression_ratio)
            } else {
                format!("the zip unpacks to more than {} bytes", limits.max_uncompressed_bytes)
            })
        };
        if file.size() > limit {
            return Err(too_large());
        }
        let bytes = read_up_to(file, limit, &path)?;
        if bytes.len() as u64 > limit {
            return Err(too_large());
        }
        total += bytes.len() as u64;
        exact.insert(path.clone());
        files_lc.insert(lower);
        dirs_lc.extend(folders);
        files.push((path, bytes));
    }
    Ok(files)
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use zip::write::SimpleFileOptions;

    use super::*;

    const LIMITS: ZipLimits = ZipLimits {
        max_archive_bytes: 2 * 1024 * 1024,
        max_uncompressed_bytes: 8 * 1024 * 1024,
        max_entries: 64,
        max_compression_ratio: 100,
    };

    fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, bytes) in entries {
            w.start_file(*name, SimpleFileOptions::default()).unwrap();
            w.write_all(bytes).unwrap();
        }
        w.finish().unwrap().into_inner()
    }

    /// Any file under 4 MiB.
    fn anything(_: &str) -> Option<u64> {
        Some(4 * 1024 * 1024)
    }

    fn read(entries: &[(&str, &[u8])]) -> Result<Vec<(String, Vec<u8>)>, ArchiveError> {
        read_zip_entries(&zip_of(entries), LIMITS, anything)
    }

    fn names(files: &[(String, Vec<u8>)]) -> Vec<&str> {
        files.iter().map(|(n, _)| n.as_str()).collect()
    }

    #[test]
    fn parts_of_a_path() {
        assert_eq!(zip_parts("a/b/c.txt").unwrap(), ["a", "b", "c.txt"]);
        assert_eq!(zip_parts("a//b/").unwrap(), ["a", "b"]);
        for evil in ["/etc/passwd", "../x", "a/../../x", "./x", "a/./x", "C:/x", "a\\..\\x", "a\0b"] {
            assert_eq!(zip_parts(evil), Err(evil.to_owned()), "{evil}");
        }
    }

    #[test]
    fn nested_paths_and_one_top_folder() {
        let files = read(&[("theme.toml", b"t"), ("fonts/a.ttf", b"f"), ("layouts/focus.xml", b"x")]).unwrap();
        assert_eq!(names(&files), ["theme.toml", "fonts/a.ttf", "layouts/focus.xml"]);
        let files = read(&[("nord/theme.toml", b"t"), ("nord/fonts/a.ttf", b"f"), ("nord/", b"")]).unwrap();
        assert_eq!(names(&files), ["theme.toml", "fonts/a.ttf"], "the folder at the top is taken off");
        let files = read(&[("a/theme.toml", b"t"), ("b/fonts.ttf", b"f")]).unwrap();
        assert_eq!(names(&files), ["a/theme.toml", "b/fonts.ttf"], "two folders at the top stay");
        let junk = read(&[("nord/theme.toml", b"t"), ("__MACOSX/nord/._theme.toml", b"j"), ("nord/.DS_Store", b"j")]).unwrap();
        assert_eq!(names(&junk), ["theme.toml"]);
    }

    #[test]
    fn zip_slip_is_refused() {
        for evil in ["../theme.toml", "/etc/theme.toml", "nord/../../theme.toml", "C:/theme.toml", "nord\\..\\theme.toml", "./theme.toml"] {
            assert!(matches!(read(&[("theme.toml", b"t"), (evil, b"x")]), Err(ArchiveError::UnsafePath(_))), "{evil}");
        }
    }

    #[test]
    fn names_windows_cannot_hold_are_refused() {
        for evil in ["fonts/CON.ttf", "nul", "fonts./a.ttf", "a /b.txt", "com1/x.png", "aux.xml"] {
            assert!(matches!(read(&[("theme.toml", b"t"), (evil, b"x")]), Err(ArchiveError::UnsafePath(_))), "{evil}");
        }
    }

    #[test]
    fn a_name_twice_in_any_case_is_refused() {
        // A writer refuses to repeat a name: the second one is renamed by hand.
        let mut bytes = zip_of(&[("theme.toml", b"t"), ("theme.tomm", b"u")]);
        for at in (0..bytes.len() - 10).filter(|&i| &bytes[i..i + 10] == b"theme.tomm").collect::<Vec<_>>() {
            bytes[at + 9] = b'l';
        }
        let twice = read_zip_entries(&bytes, LIMITS, anything);
        assert!(matches!(&twice, Err(ArchiveError::UnexpectedFile(m)) if m.contains("twice")), "{twice:?}");
        let case = read(&[("theme.toml", b"t"), ("Theme.TOML", b"u")]);
        assert!(matches!(case, Err(ArchiveError::UnexpectedFile(m)) if m.contains("another case")));
        let folder_case = read(&[("Fonts/a.ttf", b"t"), ("fonts/A.ttf", b"u")]);
        assert!(matches!(folder_case, Err(ArchiveError::UnexpectedFile(m)) if m.contains("another case")));
        let both = read(&[("theme.toml", b"t"), ("fonts", b"f"), ("Fonts/a.ttf", b"u")]);
        assert!(matches!(both, Err(ArchiveError::UnexpectedFile(m)) if m.contains("file and a folder")));
        let both = read(&[("theme.toml", b"t"), ("fonts/a.ttf", b"u"), ("FONTS", b"f")]);
        assert!(matches!(both, Err(ArchiveError::UnexpectedFile(m)) if m.contains("file and a folder")));
    }

    #[test]
    fn a_comment_or_data_before_the_zip_is_fine() {
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        w.set_comment("made by hand").unwrap();
        w.start_file("theme.toml", SimpleFileOptions::default()).unwrap();
        w.write_all(b"t").unwrap();
        let bytes = w.finish().unwrap().into_inner();
        assert_eq!(names(&read_zip_entries(&bytes, LIMITS, anything).unwrap()), ["theme.toml"]);
        let large = SimpleFileOptions::default().large_file(true);
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        w.start_file("theme.toml", large).unwrap();
        w.write_all(b"t").unwrap();
        let bytes = w.finish().unwrap().into_inner();
        assert_eq!(names(&read_zip_entries(&bytes, LIMITS, anything).unwrap()), ["theme.toml"], "zip64 headers");
    }

    #[test]
    fn links_and_encrypted_entries_are_refused() {
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        w.start_file("theme.toml", SimpleFileOptions::default()).unwrap();
        w.write_all(b"t").unwrap();
        w.add_symlink("fonts/a.ttf", "/etc/passwd", SimpleFileOptions::default()).unwrap();
        let bytes = w.finish().unwrap().into_inner();
        assert!(matches!(read_zip_entries(&bytes, LIMITS, anything), Err(ArchiveError::UnexpectedFile(m)) if m.contains("link")));
        // The "encrypted" bit of the general purpose flags, set by hand.
        let mut bytes = zip_of(&[("theme.toml", b"t")]);
        let local = bytes.windows(4).position(|w| w == b"PK\x03\x04").unwrap();
        bytes[local + 6] |= 1;
        let central = bytes.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
        bytes[central + 8] |= 1;
        assert!(matches!(read_zip_entries(&bytes, LIMITS, anything), Err(ArchiveError::UnexpectedFile(m)) if m.contains("encrypted")));
    }

    #[test]
    fn only_the_files_the_caller_takes() {
        let only_toml = |p: &str| p.ends_with(".toml").then_some(1024);
        let r = read_zip_entries(&zip_of(&[("theme.toml", b"t"), ("evil.so", b"x")]), LIMITS, only_toml);
        assert_eq!(r, Err(ArchiveError::UnexpectedFile("evil.so".into())));
        let many: Vec<(String, Vec<u8>)> = (0..=LIMITS.max_entries).map(|i| (format!("f{i}.toml"), vec![b'x'])).collect();
        let many: Vec<(&str, &[u8])> = many.iter().map(|(n, b)| (n.as_str(), b.as_slice())).collect();
        assert!(matches!(read(&many), Err(ArchiveError::UnexpectedFile(m)) if m.contains("entries")));
        assert!(matches!(read_zip_entries(b"not a zip", LIMITS, anything), Err(ArchiveError::NotAnArchive(_))));
    }

    #[test]
    fn sizes_are_capped() {
        let small = |_: &str| Some(10);
        let r = read_zip_entries(&zip_of(&[("theme.toml", &[b'x'; 11])]), LIMITS, small);
        assert!(matches!(r, Err(ArchiveError::TooLarge(m)) if m.contains("theme.toml is larger than 10")));
        assert!(read_zip_entries(&zip_of(&[("theme.toml", &[b'x'; 10])]), LIMITS, small).is_ok());
        let huge = vec![0u8; LIMITS.max_archive_bytes as usize + 1];
        assert!(matches!(read_zip_entries(&huge, LIMITS, anything), Err(ArchiveError::TooLarge(m)) if m.contains("the zip is larger")));
    }

    #[test]
    fn a_zip_bomb_stops_at_the_ratio_or_the_total() {
        // 64 MiB of one byte compresses to about 64 KiB.
        let bomb = vec![b'a'; 64 * 1024 * 1024];
        let bytes = zip_of(&[("theme.toml", b"t"), ("fonts/a.ttf", &bomb)]);
        assert!(bytes.len() < 1024 * 1024);
        let open = |_: &str| Some(u64::MAX);
        let r = read_zip_entries(&bytes, LIMITS, open);
        assert!(matches!(r, Err(ArchiveError::TooLarge(m)) if m.contains("times its compressed size")), "the ratio");
        let no_ratio = ZipLimits { max_compression_ratio: 0, ..LIMITS };
        let r = read_zip_entries(&bytes, no_ratio, open);
        assert!(matches!(r, Err(ArchiveError::TooLarge(m)) if m.contains("unpacks to more than")), "the total");
        // Many files each under every cap still stop at the total.
        let part = vec![b'z'; 3 * 1024 * 1024];
        let parts: Vec<(String, &[u8])> = (0..4).map(|i| (format!("f{i}.bin"), part.as_slice())).collect();
        let parts: Vec<(&str, &[u8])> = parts.iter().map(|(n, b)| (n.as_str(), *b)).collect();
        let r = read_zip_entries(&zip_of(&parts), no_ratio, open);
        assert!(matches!(r, Err(ArchiveError::TooLarge(m)) if m.contains("the zip unpacks to more than")));
        // A small file that compresses very well is fine.
        assert!(read(&[("theme.toml", &[b' '; 60 * 1024])]).is_ok());
    }

    #[test]
    fn a_zip_that_lies_about_its_sizes_stops_at_the_cap() {
        // A stored file whose headers say 1 byte while it holds 4096.
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let stored = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        w.start_file("theme.toml", stored).unwrap();
        w.write_all(&[b'x'; 4096]).unwrap();
        let mut bytes = w.finish().unwrap().into_inner();
        // Uncompressed size: offset 22 in the local header, 24 in the central one.
        let local = bytes.windows(4).position(|w| w == b"PK\x03\x04").unwrap();
        bytes[local + 22..local + 26].copy_from_slice(&1u32.to_le_bytes());
        let central = bytes.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
        bytes[central + 24..central + 28].copy_from_slice(&1u32.to_le_bytes());
        let small = |_: &str| Some(100);
        match read_zip_entries(&bytes, LIMITS, small) {
            // The reader stops at the declared size, or the cap catches the rest.
            Ok(files) => assert!(files[0].1.len() <= 100),
            Err(e) => assert!(matches!(e, ArchiveError::TooLarge(_) | ArchiveError::NotAnArchive(_)), "{e:?}"),
        }
    }

    #[test]
    fn read_capped_reads_one_byte_more_at_most() {
        assert_eq!(read_capped(&b"abc"[..], 3, "x").unwrap(), b"abc");
        assert_eq!(read_capped(&b"abcd"[..], 3, "x"), Err(ArchiveError::TooLarge("x is larger than 3 bytes".into())));
        let endless = std::io::repeat(b'a');
        assert!(matches!(read_capped(endless, 1024, "pipe"), Err(ArchiveError::TooLarge(_))));
    }
}
