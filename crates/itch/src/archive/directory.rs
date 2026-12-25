//! Preflight the ZIP directory before giving metadata to the ZIP parser.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};

use anyhow::{ensure, Context, Result};
use sha2::{Digest, Sha256};

const END: &[u8] = b"PK\x05\x06";
const END64: &[u8] = b"PK\x06\x06";
const LOCATOR64: &[u8] = b"PK\x06\x07";
const ENTRY: &[u8] = b"PK\x01\x02";
const MAX_DIRECTORY: u64 = 64 * 1024 * 1024;

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(bytes[at..at + 2].try_into().unwrap())
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

fn u64_at(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap())
}

/// Supplies the validated directory and end records from memory, even when
/// the original file is being changed during inspection.
pub(super) struct Input {
    file: File,
    end: Vec<u8>,
    start: u64,
    len: u64,
    pos: u64,
    file_pos: u64,
}

impl Input {
    pub(super) fn directory_digest(&self) -> [u8; 32] {
        Sha256::digest(&self.end).into()
    }

    pub(super) fn open(mut file: File, len: u64, max_entries: u64) -> Result<Self> {
        let tail_start = len.saturating_sub(22 + u16::MAX as u64);
        let mut tail = vec![0; (len - tail_start) as usize];
        file.seek(SeekFrom::Start(tail_start))?;
        file.read_exact(&mut tail)?;
        let end_index = tail.windows(4).rposition(|window| window == END).context("missing ZIP end record")?;
        let end = &tail[end_index..];
        ensure!(end.len() >= 22 && end.len() == 22 + u16_at(end, 20) as usize, "invalid ZIP end record");
        ensure!(u16_at(end, 4) == 0 && u16_at(end, 6) == 0 && u16_at(end, 8) == u16_at(end, 10), "split ZIP archives are unsupported");
        let end_pos = tail_start + end_index as u64;

        let mut locator = [0; 20];
        let mut has_zip64 = false;
        if let Some(pos) = end_pos.checked_sub(locator.len() as u64) {
            file.seek(SeekFrom::Start(pos))?;
            file.read_exact(&mut locator)?;
            has_zip64 = &locator[..4] == LOCATOR64;
        }
        let mut record = [0; 56];
        let (count, size, start, directory_end) = if has_zip64 {
            ensure!(u32_at(&locator, 4) == 0 && u32_at(&locator, 16) == 1, "split ZIP archives are unsupported");
            let pos = u64_at(&locator, 8);
            ensure!(pos <= end_pos.saturating_sub(76), "invalid ZIP64 end position");
            file.seek(SeekFrom::Start(pos))?;
            file.read_exact(&mut record)?;
            let record_size = u64_at(&record, 4);
            ensure!(
                &record[..4] == END64
                    && (44..=65536).contains(&record_size)
                    && pos.checked_add(12 + record_size) == end_pos.checked_sub(20),
                "invalid ZIP64 end record"
            );
            ensure!(
                u32_at(&record, 16) == 0 && u32_at(&record, 20) == 0 && u64_at(&record, 24) == u64_at(&record, 32),
                "split ZIP archives are unsupported"
            );
            let count = u64_at(&record, 32);
            let size = u64_at(&record, 40);
            let start = u64_at(&record, 48);
            for (zip32, sentinel, zip64) in [
                (u16_at(end, 10) as u64, u16::MAX as u64, count),
                (u32_at(end, 12) as u64, u32::MAX as u64, size),
                (u32_at(end, 16) as u64, u32::MAX as u64, start),
            ] {
                ensure!(zip32 == sentinel || zip32 == zip64, "inconsistent ZIP64 end records");
            }
            (count, size, start, pos)
        } else {
            (u16_at(end, 10) as u64, u32_at(end, 12) as u64, u32_at(end, 16) as u64, end_pos)
        };

        ensure!((1..=max_entries).contains(&count) && size <= MAX_DIRECTORY, "the ZIP directory exceeds its size or entry limit");
        ensure!(start.checked_add(size) == Some(directory_end), "invalid ZIP directory bounds");

        // Read only the bounded directory and end records, then validate the
        // number and lengths of the central headers before ZipArchive allocates.
        let mut metadata = vec![0; (len - start) as usize];
        file.seek(SeekFrom::Start(start))?;
        file.read_exact(&mut metadata)?;
        ensure!(metadata.ends_with(end), "the ZIP directory changed while it was read");
        let dir_len = size as usize;
        let mut entries = &metadata[..dir_len];
        for _ in 0..count {
            ensure!(entries.len() >= 46 && &entries[..4] == ENTRY, "invalid ZIP directory entry");
            let length = 46 + u16_at(entries, 28) as usize + u16_at(entries, 30) as usize + u16_at(entries, 32) as usize;
            entries = entries.get(length..).context("truncated ZIP directory entry")?;
        }
        ensure!(entries.is_empty(), "the ZIP directory entry count is inconsistent");
        let locator_pos = (end_pos - start - 20) as usize;
        ensure!(metadata[locator_pos..locator_pos + 20] == locator, "the ZIP directory changed while it was read");
        if has_zip64 {
            // Keep the validated ZIP64 header exactly as preflight read it.
            ensure!(metadata[dir_len..dir_len + record.len()] == record, "the ZIP64 directory changed while it was read");
        }
        Ok(Self { file, end: metadata, start, len, pos: 0, file_pos: len })
    }
}

impl Read for Input {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let read = if self.pos >= self.len {
            0
        } else if self.pos >= self.start {
            (&self.end[(self.pos - self.start) as usize..]).read(buf)?
        } else {
            if self.file_pos != self.pos {
                self.file_pos = self.file.seek(SeekFrom::Start(self.pos))?;
            }
            let limit = (self.start - self.pos).min(buf.len() as u64) as usize;
            let read = self.file.read(&mut buf[..limit])?;
            self.file_pos += read as u64;
            read
        };
        self.pos += read as u64;
        Ok(read)
    }
}

impl Seek for Input {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        self.pos = match from {
            SeekFrom::Start(pos) => Some(pos),
            SeekFrom::Current(offset) => self.pos.checked_add_signed(offset),
            SeekFrom::End(offset) => self.len.checked_add_signed(offset),
        }
        .ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.pos)
    }
}
