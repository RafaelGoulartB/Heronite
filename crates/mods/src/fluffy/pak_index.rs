//! Read-only inspection of RE Engine mod archives. KPKA stores pairs of
//! path IDs, not filenames. Never read payloads or try to open protected tables.
//! Layout reference: NSACloud/RE-Asset-Library, modules/pak/file_re_pak.py.

use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

use heronite_i18n::tr;

use crate::fsutil::find_ci;

// Bound the work of a complete UI refresh, including malformed archives.
pub(crate) const MAX_ENTRIES: usize = 1_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Problem {
    Unreadable,
    Invalid,
    Empty,
    Unsupported,
    TooLarge,
    Version(u8, u8),
}

impl Problem {
    pub fn message(self, name: &str, file: &str) -> String {
        match self {
            Self::Unreadable => tr!("{name} — Could not read {file}. Check the file permissions.", name, file),
            Self::Invalid => tr!("{name} — {file} is damaged or is not an RE Engine PAK. Check the download.", name, file),
            Self::Empty => tr!("{name} — {file} contains no assets. Check the download.", name, file),
            Self::Unsupported => {
                tr!("{name} — {file} uses a protected or unsupported PAK index. Its conflicts could not be checked.", name, file)
            }
            Self::TooLarge => tr!("{name} — {file} exceeded the PAK scan limit. Its conflicts could not be checked.", name, file),
            Self::Version(archive, game) => tr!(
                "{name} — {file} uses PAK version {archive}. The game uses version {game}. Check that the mod matches this game build.",
                name,
                file,
                archive,
                game
            ),
        }
    }
}

pub(crate) fn game_version(dir: &Path) -> Option<u8> {
    let (name, false) = find_ci(dir, "re_chunk_000.pak")? else { return None };
    let mut header = [0; 16];
    File::open(dir.join(name)).ok()?.read_exact(&mut header).ok()?;
    (&header[..4] == b"KPKA").then_some(header[4])
}

/// All or nothing, so a truncated table cannot imply that a mod wins.
pub(crate) fn read(path: &Path, budget: &mut usize) -> Result<(u8, Vec<u64>), Problem> {
    let mut file = File::open(path).map_err(|_| Problem::Unreadable)?;
    let len = file.metadata().map_err(|_| Problem::Unreadable)?.len();
    if len == 0 {
        return Err(Problem::Empty);
    }
    let mut header = [0; 16];
    file.read_exact(&mut header).map_err(|_| Problem::Invalid)?;
    if &header[..4] != b"KPKA" {
        return Err(Problem::Invalid);
    }
    let major = header[4];
    let stride = match (major, header[5]) {
        (2, 0) => 24,
        (4, 0..=2) => 48,
        _ => return Err(Problem::Unsupported),
    };
    let count = u32::from_le_bytes(header[8..12].try_into().unwrap()) as usize;
    if count == 0 {
        return Err(Problem::Empty);
    }
    let end = 16 + count as u64 * stride as u64;
    if end > len {
        return Err(Problem::Invalid);
    }
    if header[6..8] != [0, 0] {
        return Err(Problem::Unsupported);
    }
    *budget = budget.checked_sub(count).ok_or(Problem::TooLarge)?;
    let mut table = BufReader::new(file.take(end - 16));
    let mut ids = Vec::with_capacity(count);
    let mut row = [0; 48];
    for _ in 0..count {
        table.read_exact(&mut row[..stride]).map_err(|_| Problem::Invalid)?;
        let field = |i| u64::from_le_bytes(row[i..i + 8].try_into().unwrap());
        let (id, offset, size) = if major == 2 { (field(16), field(0), field(8)) } else { (field(0), field(8), field(16)) };
        if id == 0 || offset < end || offset.checked_add(size).is_none_or(|stop| stop > len) {
            return Err(Problem::Invalid);
        }
        ids.push(id);
    }
    Ok((major, ids))
}

/// RE Engine's non-cryptographic filename ID: lower and upper case Murmur3
/// (x86-32, seed 0xffffffff) over UTF-16LE, with forward slash separators.
pub(crate) fn path_id(path: &str) -> u64 {
    fn hash(text: &str) -> u32 {
        let mix = |word: u32| word.wrapping_mul(0xcc9e2d51).rotate_left(15).wrapping_mul(0x1b873593);
        let mut hash = u32::MAX;
        let mut bytes = 0;
        let mut units = text.encode_utf16();
        while let Some(low) = units.next() {
            bytes += 2;
            let Some(high) = units.next() else {
                hash ^= mix(low as u32);
                break;
            };
            bytes += 2;
            hash ^= mix(low as u32 | (high as u32) << 16);
            hash = hash.rotate_left(13).wrapping_mul(5).wrapping_add(0xe6546b64);
        }
        hash ^= bytes;
        hash = (hash ^ (hash >> 16)).wrapping_mul(0x85ebca6b);
        hash = (hash ^ (hash >> 13)).wrapping_mul(0xc2b2ae35);
        hash ^ (hash >> 16)
    }
    u64::from(hash(&path.to_lowercase())) | (u64::from(hash(&path.to_uppercase())) << 32)
}

#[cfg(test)]
pub(crate) fn sample(major: u8, ids: &[u64]) -> Vec<u8> {
    let mut bytes = b"KPKA".to_vec();
    bytes.extend([major, 0, 0, 0]);
    bytes.extend((ids.len() as u32).to_le_bytes());
    bytes.extend([0; 4]);
    let start = 16 + ids.len() * if major == 2 { 24 } else { 48 };
    for (i, id) in ids.iter().enumerate() {
        let offset = (start + i) as u64;
        if major == 2 {
            bytes.extend(offset.to_le_bytes());
            bytes.extend(1u64.to_le_bytes());
            bytes.extend(id.to_le_bytes());
        } else {
            bytes.extend(id.to_le_bytes());
            bytes.extend(offset.to_le_bytes());
            bytes.extend(1u64.to_le_bytes());
            bytes.extend(1u64.to_le_bytes());
            bytes.extend([0; 16]);
        }
    }
    bytes.resize(start + ids.len(), 42);
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_ids_match_independent_murmur3_vectors_with_both_cases() {
        // SDL_murmur3_32 on lower/upper UTF-16LE, odd and even unit counts.
        assert_eq!(path_id("natives/STM/pl/a.tex.28"), 0x40a78f84a3a72218);
        assert_eq!(path_id("NATIVES/msg/PL/a.tex.143221028"), 0xbb99b87c4d9e6840);
    }

    #[test]
    fn bounds_check_every_entry_before_returning_any_ids() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("test.pak");
        let check = |data: &[u8]| {
            std::fs::write(&path, data).unwrap();
            read(&path, &mut 10)
        };
        for major in [2, 4] {
            let bytes = sample(major, &[123, 456]);
            assert_eq!(check(&bytes), Ok((major, vec![123, 456])));
            assert_eq!(check(&bytes[..bytes.len() - 1]), Err(Problem::Invalid));
            assert_eq!(check(&bytes[..19]), Err(Problem::Invalid));
        }
        let mut bytes = sample(4, &[1]);
        bytes[5] = 2;
        assert!(check(&bytes).is_ok());
        assert_eq!(read(&path, &mut 0), Err(Problem::TooLarge));
        bytes[6] = 8;
        assert_eq!(check(&bytes), Err(Problem::Unsupported));
        bytes[6] = 0;
        bytes[24..32].copy_from_slice(&u64::MAX.to_le_bytes());
        assert_eq!(check(&bytes), Err(Problem::Invalid));
        bytes[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(check(&bytes), Err(Problem::Invalid));
        assert_eq!(check(b""), Err(Problem::Empty));
        assert_eq!(check(&sample(4, &[])), Err(Problem::Empty));
        assert_eq!(check(&sample(9, &[99])), Err(Problem::Unsupported));
        assert_eq!(check(&[42; 64]), Err(Problem::Invalid));
    }
}
