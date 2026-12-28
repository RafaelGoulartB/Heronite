//! The first block contains one 128-byte directory frame per data block.
//! A link is zero-based, relative to the first data block.

use std::io::{self, Write};

use super::library::save_serial;
use super::{le16, le32, text, title, CardError, Claims, Content, MemoryCard, Save, System};

const FRAME: usize = 128;
const BLOCK: usize = 8192;
const SLOTS: usize = 15;
pub(super) const SIZE: usize = (SLOTS + 1) * BLOCK;

pub(super) fn parse(mut image: Vec<u8>) -> Result<MemoryCard, CardError> {
    let offset = if image.starts_with(b"VgsM") {
        64
    } else if image.starts_with(b"PSV") {
        256
    } else if image.starts_with(b"123-456-STD") {
        0xf40
    } else if image.starts_with(b"MC") {
        0
    } else {
        return Err(CardError::Unsupported);
    };
    if image.len() != offset + SIZE || !image[offset..].starts_with(b"MC") {
        return Err(CardError::Corrupt);
    }
    image.drain(..offset);
    if !valid_frame(&image[..FRAME]) {
        return Err(CardError::Corrupt);
    }
    let mut saves = vec![];
    let mut claims = Claims::new(SLOTS);
    let mut free = 0;
    let mut intact = true;
    for slot in 0..SLOTS {
        let frame = (slot + 1) * FRAME;
        let entry = &image[frame..frame + FRAME];
        intact &= valid_frame(entry);
        match entry[0] {
            0xa0..=0xa3 => free += BLOCK,
            0x52 | 0x53 => {}
            0x51 => {
                let bytes = le32(entry, 4);
                let identifier = text(&entry[10..30]);
                let header = &image[(slot + 1) * BLOCK..][..FRAME];
                let title = if header.starts_with(b"SC") { title(&header[4..68]) } else { None };
                let content = match chain(&image, slot, saves.len(), &mut claims) {
                    Ok(blocks) if !identifier.is_empty() && bytes == blocks.len() * BLOCK => Content::Mcs { frame, blocks },
                    _ => Content::Damaged,
                };
                saves.push(Save { serial: save_serial(&identifier), identifier, title, bytes, content });
            }
            _ => intact = false,
        }
    }
    // Unclaimed continuation blocks have no directory entry to display.
    intact &= free / BLOCK + claims.owners.iter().flatten().count() == SLOTS;
    MemoryCard::assemble(System::Ps1, image, saves, SLOTS * BLOCK, intact.then_some(free), claims)
}

fn valid_frame(frame: &[u8]) -> bool {
    frame.iter().fold(0, |sum, b| sum ^ b) == 0
}

fn chain(image: &[u8], mut slot: usize, save: usize, claims: &mut Claims) -> Result<Vec<usize>, CardError> {
    let mut blocks = vec![];
    let (directory, _) = image[FRAME..(SLOTS + 1) * FRAME].as_chunks::<FRAME>();
    loop {
        let entry = directory.get(slot).ok_or(CardError::Corrupt)?;
        let next = le16(entry, 8);
        let state = match (blocks.is_empty(), next) {
            (true, _) => 0x51,
            (false, 0xffff) => 0x53,
            _ => 0x52,
        };
        if entry[0] != state || !valid_frame(entry) {
            return Err(CardError::Corrupt);
        }
        // A wrong link to a different save's first frame does not own it.
        claims.claim(slot, save)?;
        blocks.push((slot + 1) * BLOCK);
        if next == 0xffff {
            return Ok(blocks);
        }
        slot = next as usize;
    }
}

pub(super) fn write_mcs(image: &[u8], frame: usize, blocks: &[usize], out: &mut impl Write) -> io::Result<()> {
    out.write_all(&image[frame..frame + FRAME])?;
    for &at in blocks {
        out.write_all(&image[at..at + BLOCK])?;
    }
    Ok(())
}
