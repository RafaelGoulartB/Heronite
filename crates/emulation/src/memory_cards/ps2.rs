//! PS2 file cards use 512-byte pages in pairs. The superblock's indirect
//! FAT and FAT pointers are absolute. File and directory links are relative
//! to the start of the allocation area.

use std::io::{self, Write};

use super::library::save_serial;
use super::CardError::{self, Corrupt, Unsupported};
use super::{le16, le32, text, title, Claims, Content, MemoryCard, Save, System};

pub(super) const MAGIC: &[u8] = b"Sony PS2 Memory Card Format ";
const PAGE: usize = 512;
const RAW_PAGE: usize = PAGE + 16;
const CLUSTER: usize = 2 * PAGE;
const PER_TABLE: usize = CLUSTER / 4;
const END: usize = 0xffff_ffff;
const BAD: usize = 0xffff_fffd;
const ALLOCATED: usize = 0x8000_0000;
pub(super) const MAX_BYTES: u64 = 65536 * 2 * RAW_PAGE as u64;

pub(super) struct SaveFile {
    entry: usize,
    clusters: Vec<usize>,
}

struct Filesystem<'a> {
    image: &'a [u8],
    base: usize,
    fat: Vec<usize>,
    claims: Claims,
    owner: usize,
}

pub(super) fn parse(mut image: Vec<u8>) -> Result<MemoryCard, CardError> {
    if image.len() < PAGE {
        return Err(Corrupt);
    }
    let clusters = le32(&image, 0x30);
    if le16(&image, 0x28) != PAGE as u16 || le16(&image, 0x2a) != 2 || !matches!(clusters, 8192 | 16384 | 32768 | 65536) {
        return Err(Unsupported);
    }
    if image.len() == clusters * 2 * RAW_PAGE {
        // Discard the spare areas in place. They never belong to file data.
        for page in 1..clusters * 2 {
            let at = page * RAW_PAGE;
            image.copy_within(at..at + PAGE, page * PAGE);
        }
        image.truncate(clusters * CLUSTER);
    } else if image.len() != clusters * CLUSTER {
        return Err(Corrupt);
    }

    let block_size = le16(&image, 0x2c) as usize / 2;
    if block_size == 0 {
        return Err(Corrupt);
    }
    let base = le32(&image, 0x34);
    let mut count = le32(&image, 0x38);
    // Older 1.1 cards can store the absolute start of the backup area.
    if image[28..31] == *b"1.1" && Some(count) == le32(&image, 0x44).checked_mul(block_size) {
        count = count.checked_sub(base).ok_or(Corrupt)?;
    }
    if base == 0 || base >= clusters || count == 0 || count > clusters - base {
        return Err(Corrupt);
    }
    let mut fat = read_fat(&image, base, count)?;
    // The bad-block list uses absolute erase blocks, even though FAT links
    // are relative clusters. Neither data nor free space can use these.
    for i in 0..32 {
        let bad = le32(&image, 0xd0 + i * 4);
        if bad == END {
            break;
        }
        if bad >= clusters / block_size {
            return Err(Corrupt);
        }
        let start = (bad * block_size).saturating_sub(base).min(count);
        let end = ((bad + 1) * block_size).saturating_sub(base).min(count);
        fat[start..end].fill(BAD);
    }
    // Count usable clusters like the console, skipping bad blocks and
    // reserving the tail for replacements. The first cluster holds the root.
    let mut usable = 0;
    let mut free = 0;
    for &link in fat.iter().filter(|&&link| link != BAD).take(clusters / 1000 * 1000 + 1) {
        usable += CLUSTER;
        if link & ALLOCATED == 0 {
            free += CLUSTER;
        }
    }
    // The root's first cluster is permanent even on a freshly formatted card.
    if usable <= CLUSTER || free >= usable {
        return Err(Corrupt);
    }
    let mut fs = Filesystem { image: &image, base, fat, claims: Claims::new(count), owner: usize::MAX };
    let root = le32(&image, 0x3c);
    if root >= count {
        return Err(Corrupt);
    }
    let count = le32(&image, (base + root) * CLUSTER + 4);
    // If a write stopped after extending the root, trust only the declared
    // entries. The extra clusters still belong to the root.
    let (entries, mut intact) = fs.directory(root, count)?;
    let mut saves = vec![];
    for entry in entries {
        match fs.is_directory(entry) {
            Ok(true) => {
                fs.owner = saves.len();
                saves.push(fs.save(entry));
            }
            Ok(false) => {
                // A file in the root is not a save, but still owns its data.
                fs.owner = usize::MAX;
                intact &= fs.file(entry).is_ok();
            }
            Err(_) => intact = false,
        }
    }
    let claims = fs.claims;
    MemoryCard::assemble(System::Ps2, image, saves, usable - CLUSTER, intact.then_some(free), claims)
}

fn read_fat(image: &[u8], base: usize, count: usize) -> Result<Vec<usize>, CardError> {
    let mut tables = vec![false; base];
    let mut table = |cluster: usize| {
        if cluster == 0 || cluster >= base || tables[cluster] {
            return Err(Corrupt);
        }
        tables[cluster] = true;
        Ok(&image[cluster * CLUSTER..(cluster + 1) * CLUSTER])
    };
    let mut fat = Vec::with_capacity(count);
    for i in 0..count.div_ceil(PER_TABLE * PER_TABLE) {
        let indirect = table(le32(image, 0x50 + i * 4))?;
        for j in 0..(count - fat.len()).div_ceil(PER_TABLE).min(PER_TABLE) {
            let entries = table(le32(indirect, j * 4))?;
            for k in 0..(count - fat.len()).min(PER_TABLE) {
                fat.push(le32(entries, k * 4));
            }
        }
    }
    Ok(fat)
}

impl Filesystem<'_> {
    /// Follow the actual chain even when an interrupted write left a stale
    /// length, so an overlapping save is never treated as independent.
    fn chain(&mut self, mut next: usize) -> Result<Vec<usize>, CardError> {
        let mut offsets = Vec::new();
        loop {
            self.claims.claim(next, self.owner)?;
            offsets.push((self.base + next) * CLUSTER);
            let link = self.fat[next];
            if link & ALLOCATED == 0 || link == BAD {
                return Err(Corrupt);
            }
            if link == END {
                return Ok(offsets);
            }
            next = link & !ALLOCATED;
        }
    }

    fn is_directory(&self, entry: usize) -> Result<bool, CardError> {
        match le16(self.image, entry) & 0x8030 {
            0x8020 => Ok(true),
            0x8010 => Ok(false),
            _ => Err(Corrupt),
        }
    }

    fn name(&self, at: usize) -> String {
        text(&self.image[at + 64..at + 96])
    }

    fn directory(&mut self, start: usize, count: usize) -> Result<(Vec<usize>, bool), CardError> {
        let clusters = self.chain(start)?;
        if count < 2 || count > clusters.len() * 2 {
            return Err(Corrupt);
        }
        let at = clusters[0];
        if !self.is_directory(at)? || !self.is_directory(at + PAGE)? || self.name(at) != "." || self.name(at + PAGE) != ".." {
            return Err(Corrupt);
        }
        let mut entries = vec![];
        for i in 2..count {
            let entry = clusters[i / 2] + (i % 2) * PAGE;
            if le16(self.image, entry) & 0x8000 == 0 {
                continue;
            }
            entries.push(entry);
        }
        Ok((entries, clusters.len() == count.div_ceil(2)))
    }

    fn file(&mut self, entry: usize) -> Result<SaveFile, CardError> {
        let length = le32(self.image, entry + 4);
        let clusters = if length == 0 { vec![] } else { self.chain(le32(self.image, entry + 16))? };
        if clusters.len() != length.div_ceil(CLUSTER) {
            return Err(Corrupt);
        }
        Ok(SaveFile { entry, clusters })
    }

    fn save(&mut self, entry: usize) -> Save {
        let identifier = self.name(entry);
        let mut title = None;
        let mut bytes = 0;
        let mut files = vec![];
        let mut nested = false;
        let mut damaged = !valid_name(&identifier);
        let mut pending = vec![entry];
        // Traverse subfolders as well to detect shared clusters. PSU cannot
        // represent these saves, even when their contents are intact.
        while let Some(dir) = pending.pop() {
            let Ok((entries, exact)) = self.directory(le32(self.image, dir + 16), le32(self.image, dir + 4)) else {
                damaged = true;
                continue;
            };
            damaged |= !exact;
            for at in entries {
                let name = self.name(at);
                damaged |= !valid_name(&name);
                match self.is_directory(at) {
                    Ok(true) => {
                        nested = true;
                        pending.push(at);
                    }
                    Ok(false) => {
                        let Ok(file) = self.file(at) else {
                            damaged = true;
                            continue;
                        };
                        let len = le32(self.image, at + 4);
                        bytes += len;
                        if dir == entry && len >= 260 && name.eq_ignore_ascii_case("icon.sys") {
                            let start = file.clusters[0];
                            title = icon_title(&self.image[start..start + 260]);
                        }
                        files.push(file);
                    }
                    Err(_) => damaged = true,
                }
            }
        }
        let content = if damaged {
            Content::Damaged
        } else if nested {
            Content::Nested
        } else {
            Content::Psu { entry, files }
        };
        Save { serial: save_serial(&identifier), identifier, title, bytes, content }
    }
}

fn valid_name(name: &str) -> bool {
    !matches!(name, "" | "." | "..") && !name.contains(['/', '\\'])
}

fn icon_title(icon: &[u8]) -> Option<String> {
    if !icon.starts_with(b"PS2D") {
        return None;
    }
    let bytes = &icon[192..260];
    let offset = le16(icon, 6) as usize;
    if (1..bytes.len()).contains(&offset) {
        if let (Some(first), Some(second)) = (title(&bytes[..offset]), title(&bytes[offset..])) {
            return Some(format!("{first} {second}"));
        }
    }
    title(bytes)
}

/// PSU stores three directory entries followed by each file's entry and
/// payload, padded individually to 1 KiB. Cluster references are local to
/// the source card and unused bytes may contain old data.
fn header(image: &[u8], entry: usize) -> [u8; PAGE] {
    let mut data = [0; PAGE];
    data[..16].copy_from_slice(&image[entry..entry + 16]);
    data[24..36].copy_from_slice(&image[entry + 24..entry + 36]);
    let name = &image[entry + 64..entry + 96];
    let len = name.iter().position(|&b| b == 0).unwrap_or(name.len());
    data[64..64 + len].copy_from_slice(&name[..len]);
    data
}

pub(super) fn write_psu(image: &[u8], entry: usize, files: &[SaveFile], out: &mut impl Write) -> io::Result<()> {
    let mut dir = header(image, entry);
    dir[4..8].copy_from_slice(&(files.len() as u32 + 2).to_le_bytes());
    out.write_all(&dir)?;
    let mut dot = [0; PAGE];
    dot[..2].copy_from_slice(&0x8427u16.to_le_bytes());
    dot[8..16].copy_from_slice(&dir[8..16]);
    dot[24..32].copy_from_slice(&dir[8..16]);
    for index in [64, 65] {
        dot[index] = b'.';
        out.write_all(&dot)?;
    }
    for file in files {
        out.write_all(&header(image, file.entry))?;
        let mut left = le32(image, file.entry + 4);
        for &start in &file.clusters {
            let len = left.min(CLUSTER);
            out.write_all(&image[start..start + len])?;
            if len < CLUSTER {
                out.write_all(&[0; CLUSTER][len..])?;
            }
            left -= len;
        }
    }
    Ok(())
}
