//! Read-only PlayStation memory cards. A listing and every export from it
//! refer to the same snapshot, even if the emulator later reuses a slot.

mod discover;
mod library;
mod ps1;
mod ps2;
#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::fs::{self, File, Metadata};
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};

use encoding_rs::SHIFT_JIS;
use tempfile::NamedTempFile;

pub use discover::{discover, CardLocation};
pub use library::GameIndex;

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, PartialOrd, Ord)]
pub enum System {
    Ps1,
    Ps2,
}

impl System {
    pub fn label(self) -> &'static str {
        match self {
            Self::Ps1 => "PS1",
            Self::Ps2 => "PS2",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Ps1 => "mcs",
            Self::Ps2 => "psu",
        }
    }
}

#[derive(Debug)]
pub enum CardError {
    Read(io::Error),
    Unsupported,
    Unformatted,
    Changed,
    Corrupt,
}

impl From<io::Error> for CardError {
    fn from(err: io::Error) -> Self {
        Self::Read(err)
    }
}

pub struct MemoryCard {
    pub system: System,
    /// Usable space in bytes, excluding filesystem metadata and reserved space.
    pub capacity: usize,
    /// Unknown when some of the allocation records are inconsistent.
    pub free: Option<usize>,
    saves: Vec<Save>,
    image: Vec<u8>,
}

pub struct Save {
    pub identifier: String,
    pub title: Option<String>,
    pub serial: Option<String>,
    pub bytes: usize,
    content: Content,
}

enum Content {
    Mcs {
        frame: usize,
        blocks: Vec<usize>,
    },
    Psu {
        entry: usize,
        files: Vec<ps2::SaveFile>,
    },
    /// PSU represents one flat directory. Never silently drop nested files.
    Nested,
    Damaged,
}

impl Save {
    pub fn blocks(&self) -> Option<usize> {
        match &self.content {
            Content::Mcs { blocks, .. } => Some(blocks.len()),
            _ => None,
        }
    }

    pub fn file_count(&self) -> Option<usize> {
        match &self.content {
            Content::Psu { files, .. } => Some(files.len()),
            _ => None,
        }
    }

    pub fn can_export(&self) -> bool {
        matches!(self.content, Content::Mcs { .. } | Content::Psu { .. })
    }

    pub fn is_damaged(&self) -> bool {
        matches!(self.content, Content::Damaged)
    }
}

/// One owner per physical block or cluster. A later collision invalidates
/// the first save too. The root and loose files have no exportable owner.
struct Claims {
    owners: Vec<Option<usize>>,
    conflicts: HashSet<usize>,
}

impl Claims {
    fn new(count: usize) -> Self {
        Self { owners: vec![None; count], conflicts: HashSet::new() }
    }

    fn claim(&mut self, block: usize, save: usize) -> Result<(), CardError> {
        let owner = self.owners.get_mut(block).ok_or(CardError::Corrupt)?;
        if let Some(previous) = *owner {
            self.conflicts.insert(previous);
            self.conflicts.insert(save);
            return Err(CardError::Corrupt);
        }
        *owner = Some(save);
        Ok(())
    }
}

impl MemoryCard {
    pub fn open(path: &Path) -> Result<Self, CardError> {
        // Check before opening too, so choosing a pipe cannot block a worker.
        if !fs::metadata(path)?.is_file() {
            return Err(CardError::Unsupported);
        }
        for _ in 0..2 {
            let file = File::open(path)?;
            let Some(image) = snapshot(&file, file.metadata()?)? else { continue };
            if image.starts_with(ps2::MAGIC) {
                return ps2::parse(image);
            }
            if image.len() >= ps1::SIZE && (image.iter().all(|&b| b == 0xff) || image.iter().all(|&b| b == 0)) {
                return Err(CardError::Unformatted);
            }
            return ps1::parse(image);
        }
        Err(CardError::Changed)
    }

    fn assemble(
        system: System,
        image: Vec<u8>,
        mut saves: Vec<Save>,
        capacity: usize,
        mut free: Option<usize>,
        claims: Claims,
    ) -> Result<Self, CardError> {
        for index in claims.conflicts {
            if let Some(save) = saves.get_mut(index) {
                save.content = Content::Damaged;
            }
        }
        if saves.is_empty() && free.is_none() {
            return Err(CardError::Corrupt);
        }
        if saves.iter().any(Save::is_damaged) {
            free = None;
        }
        // Keep a game's saves together and preserve their on-card order.
        saves.sort_by(|a, b| (a.serial.is_none(), &a.serial).cmp(&(b.serial.is_none(), &b.serial)));
        Ok(Self { system, image, saves, capacity, free })
    }

    pub fn saves(&self) -> &[Save] {
        &self.saves
    }

    /// Publish one complete save in the chosen directory. The prefix avoids
    /// Windows device names. No card-controlled path component is used as-is.
    pub fn export(&self, index: usize, folder: &Path) -> io::Result<PathBuf> {
        let save = self.saves.get(index).ok_or(io::ErrorKind::InvalidInput)?;
        let mut temp = NamedTempFile::new_in(folder)?;
        match &save.content {
            Content::Mcs { frame, blocks } => ps1::write_mcs(&self.image, *frame, blocks, &mut temp)?,
            Content::Psu { entry, files } => ps2::write_psu(&self.image, *entry, files, &mut temp)?,
            Content::Nested | Content::Damaged => return Err(io::ErrorKind::Unsupported.into()),
        }
        temp.flush()?;
        temp.as_file().sync_all()?;
        let id: String = save.identifier.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
        let stem = format!("{}-{id}", self.system.label());
        for n in 1..=1000 {
            let suffix = if n == 1 { String::new() } else { format!(" ({n})") };
            let path = folder.join(format!("{stem}{suffix}.{}", self.system.extension()));
            match temp.persist_noclobber(&path) {
                Ok(_) => return Ok(path),
                Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => temp = e.file,
                Err(e) => return Err(e.error),
            }
        }
        Err(io::ErrorKind::AlreadyExists.into())
    }
}

/// Emulators can update a card in place without changing its length.
fn snapshot(file: &File, before: Metadata) -> Result<Option<Vec<u8>>, CardError> {
    let len = before.len();
    if len > ps2::MAX_BYTES || !before.is_file() {
        return Err(CardError::Unsupported);
    }
    let mut image = Vec::with_capacity(len as usize + 1);
    file.take(len + 1).read_to_end(&mut image)?;
    if image.len() as u64 != len || !unchanged(file, &before, &image)? {
        return Ok(None);
    }
    Ok(Some(image))
}

// The modification time may lag until the emulator closes its write handle.
// Compare a second pass in chunks so a large card needs only one full buffer.
fn unchanged(mut file: &File, before: &Metadata, mut image: &[u8]) -> io::Result<bool> {
    file.rewind()?;
    let mut buffer = [0; 16 * 1024];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        let Some(rest) = image.strip_prefix(&buffer[..n]) else { return Ok(false) };
        image = rest;
    }
    let after = file.metadata()?;
    Ok(image.is_empty() && before.len() == after.len() && before.modified().ok() == after.modified().ok())
}

fn le16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(bytes[offset..offset + 2].try_into().unwrap())
}

fn le32(bytes: &[u8], offset: usize) -> usize {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap()) as usize
}

fn text(bytes: &[u8]) -> String {
    let bytes = bytes.split(|&b| b == 0).next().unwrap_or_default();
    let (value, _) = SHIFT_JIS.decode_without_bom_handling(bytes);
    value.chars().filter(|c| !c.is_control()).collect::<String>().trim().to_owned()
}

/// Both consoles often use full-width Latin characters in Shift JIS titles.
fn title(bytes: &[u8]) -> Option<String> {
    let s = text(bytes);
    if s.is_empty() || s.contains(char::REPLACEMENT_CHARACTER) {
        return None;
    }
    Some(
        s.chars()
            .map(|c| match c {
                '\u{3000}' => ' ',
                '！'..='～' => char::from_u32(c as u32 - 0xfee0).unwrap(),
                _ => c,
            })
            .collect(),
    )
}
