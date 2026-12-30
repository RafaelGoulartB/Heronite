//! The unencrypted BuildPatch save format used by Legendary 0.21.1. Parse only data needed
//! for extraction. No archive-controlled filename ever reaches the filesystem here.

use std::collections::BTreeMap;
use std::io::{Read, Seek, Write};

use anyhow::{ensure, Context, Result};
use flate2::read::ZlibDecoder;
use heronite_launch::cloud::{valid_relative, Files, Vault};
use ring::digest::{digest, SHA1_FOR_LEGACY_USE_ONLY};

pub(super) const MANIFEST: u32 = 0x44bec00c;
pub(super) const CHUNK: u32 = 0xb1fe3aa2;
pub(super) const WINDOW: usize = 1 << 20;
pub(super) const MAX_MANIFEST: usize = 32 << 20;

pub(super) type Guid = [u8; 16];

pub(super) fn sha1(data: &[u8]) -> [u8; 20] {
    digest(&SHA1_FOR_LEGACY_USE_ONLY, data).as_ref().try_into().expect("SHA-1 has 20 bytes")
}

pub(super) fn chunk_name(version: u32, group: u8, hash: u64, guid: &Guid) -> String {
    let dir = if version >= 15 { "ChunksV4" } else { "ChunksV3" };
    let id: String = guid.as_chunks::<4>().0.iter().map(|&word| format!("{:08X}", u32::from_le_bytes(word))).collect();
    format!("{dir}/{group:02}/{hash:016X}_{id}.chunk")
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (bytes, rest) = self.0.split_at_checked(n).context("Truncated Epic save")?;
        self.0 = rest;
        Ok(bytes)
    }

    fn bytes<const N: usize>(&mut self) -> Result<[u8; N]> {
        Ok(self.take(N)?.try_into()?)
    }

    fn column<const N: usize>(&mut self, count: usize) -> Result<&'a [[u8; N]]> {
        let bytes = self.take(count.checked_mul(N).context("Oversized Epic column")?)?;
        Ok(bytes.as_chunks().0)
    }

    fn number(&mut self) -> Result<usize> {
        Ok(u32::from_le_bytes(self.bytes()?) as usize)
    }

    fn string(&mut self) -> Result<String> {
        let n = i32::from_le_bytes(self.bytes()?);
        if n == 0 {
            return Ok(String::new());
        }
        ensure!(n.unsigned_abs() <= 32768, "Invalid Epic filename length");
        if n < 0 {
            let bytes = self.take(n.unsigned_abs() as usize * 2)?;
            let units = bytes.strip_suffix(&[0, 0]).context("Invalid UTF-16 filename")?.as_chunks::<2>().0;
            let text: Result<String, _> = char::decode_utf16(units.iter().copied().map(u16::from_le_bytes)).collect();
            Ok(text?)
        } else {
            let name = self.take(n as usize)?.strip_suffix(&[0]).context("Invalid Epic filename")?;
            Ok(std::str::from_utf8(name)?.to_owned())
        }
    }

    fn section(&mut self) -> Result<Self> {
        let size = self.number()?.checked_sub(4).context("Invalid Epic section")?;
        Ok(Self(self.take(size)?))
    }

    fn payload(&mut self, size: usize, compressed: usize, flags: u8) -> Result<Vec<u8>> {
        ensure!(self.0.len() == compressed && flags <= 1, "Unsupported or incomplete Epic save");
        let mut bytes = Vec::new();
        if flags == 1 {
            ZlibDecoder::new(self.0).take(size as u64 + 1).read_to_end(&mut bytes)?;
        } else {
            bytes.extend_from_slice(self.0);
        }
        ensure!(bytes.len() == size, "Incomplete Epic save");
        Ok(bytes)
    }
}

struct Chunk {
    name: String,
    sha: [u8; 20],
    size: usize,
}

struct Part {
    guid: Guid,
    offset: usize,
    size: usize,
}

struct Save {
    name: String,
    sha: [u8; 20],
    parts: Vec<Part>,
}

pub(super) struct Manifest {
    pub app_id: String,
    chunks: BTreeMap<Guid, Chunk>,
    files: Vec<Save>,
}

impl Manifest {
    pub(super) fn parse(input: &[u8]) -> Result<Self> {
        let mut head = Reader(input);
        ensure!(head.number()? == MANIFEST as usize && head.number()? == 41, "Unsupported Epic save manifest");
        let size = head.number()?;
        let compressed = head.number()?;
        let sha: [u8; 20] = head.bytes()?;
        let [flags] = head.bytes()?;
        let version = head.number()? as u32;
        ensure!(size <= MAX_MANIFEST && (6..=21).contains(&version), "Unsupported Epic manifest version or size");
        let data = head.payload(size, compressed, flags)?;
        ensure!(sha1(&data) == sha, "Damaged Epic manifest");
        let mut body = Reader(&data);
        let mut meta = body.section()?;
        meta.take(1)?; // metadata version
        let level = meta.number()? as u32;
        ensure!((6..=21).contains(&level) && meta.bytes::<1>()? == [0], "Unsupported Epic save data");
        meta.take(4)?; // numeric id
        let app_id = meta.string()?;
        let mut chunks = body.section()?;
        ensure!(chunks.bytes::<1>()? == [0], "Unsupported Epic chunk list");
        let count = chunks.number()?;
        ensure!(count <= 65536 && chunks.0.len() == 57 * count, "Invalid Epic chunk count");
        let ids = chunks.column::<16>(count)?;
        let hashes = chunks.column::<8>(count)?;
        let shas = chunks.column::<20>(count)?;
        let groups = chunks.take(count)?;
        let windows = chunks.column::<4>(count)?;
        let mut by_id = BTreeMap::new();
        for ((((&guid, &hash), &sha), &group), &window) in ids.iter().zip(hashes).zip(shas).zip(groups).zip(windows) {
            let name = chunk_name(level, group, u64::from_le_bytes(hash), &guid);
            let size = u32::from_le_bytes(window) as usize;
            ensure!(size <= WINDOW && size > 0, "Unsupported Epic chunk size");
            let chunk = Chunk { name, sha, size };
            ensure!(by_id.insert(guid, chunk).is_none(), "Duplicate Epic chunk");
        }
        let mut entries = body.section()?;
        ensure!(entries.bytes::<1>()?[0] <= 2, "Unsupported Epic file list");
        let count = entries.number()?;
        ensure!((1..=100_000).contains(&count), "Invalid Epic file count");
        let mut files = Vec::with_capacity(count);
        for _ in 0..count {
            let name = entries.string()?;
            ensure!(valid_relative(&name), "Unsafe Epic save filename");
            files.push(Save { name, sha: [0; 20], parts: Vec::new() });
        }
        for _ in 0..count {
            ensure!(entries.string()?.is_empty(), "Unexpected link in Epic save");
        }
        for file in &mut files {
            file.sha = entries.bytes()?;
        }
        entries.take(count)?; // flags
        for _ in 0..count {
            ensure!(entries.number()? == 0, "Unexpected install tags in Epic save");
        }
        for file in &mut files {
            let mut total = 0u64;
            for _ in 0..entries.number()? {
                ensure!(entries.number()? == 28, "Invalid Epic chunk reference");
                let part = Part { guid: entries.bytes()?, offset: entries.number()?, size: entries.number()? };
                let chunk = by_id.get(&part.guid).context("Missing Epic chunk reference")?;
                total += part.size as u64;
                let end = part.offset.checked_add(part.size).context("Invalid Epic save extent")?;
                ensure!(end <= chunk.size && total <= 4 << 30, "Invalid Epic save extent");
                file.parts.push(part);
            }
        }
        Ok(Self { app_id, chunks: by_id, files })
    }

    pub(super) fn objects(&self) -> impl Iterator<Item = &str> {
        self.chunks.values().map(|c| c.name.as_str())
    }

    pub(super) fn extract(&self, vault: &Vault, modified: Option<i64>, mut fetch: impl FnMut(&str) -> Result<Vec<u8>>) -> Result<Files> {
        let mut result = Files::new();
        // Consecutive files often share a chunk. Keep only that chunk in memory.
        let mut cached = None;
        let mut bytes = Vec::new();
        for file in &self.files {
            let mut out = vault.stage()?;
            let mut hash = ring::digest::Context::new(&SHA1_FOR_LEGACY_USE_ONLY);
            for part in &file.parts {
                if cached != Some(part.guid) {
                    let chunk = &self.chunks[&part.guid];
                    let input = fetch(&chunk.name)?;
                    let mut head = Reader(&input);
                    ensure!(head.number()? == CHUNK as usize, "Invalid Epic chunk");
                    let version = head.number()?;
                    let header = head.number()?;
                    let compressed = head.number()?;
                    ensure!((1..=3).contains(&version) && head.bytes::<16>()? == part.guid, "Wrong Epic chunk");
                    head.take(8)?; // rolling hash
                    let [flags] = head.bytes()?;
                    head.take(header.checked_sub(41).context("Invalid Epic header")?)?;
                    bytes = head.payload(chunk.size, compressed, flags)?;
                    ensure!(sha1(&bytes) == chunk.sha, "Damaged Epic chunk");
                    cached = Some(part.guid);
                }
                let data = &bytes[part.offset..part.offset + part.size];
                hash.update(data);
                out.write_all(data)?;
            }
            ensure!(hash.finish().as_ref() == file.sha, "Damaged Epic save");
            out.rewind()?;
            let item = vault.put(out, modified)?;
            ensure!(result.insert(format!("saves/{}", file.name), item).is_none(), "Duplicate Epic save");
        }
        Ok(result)
    }
}
