//! Publish a new BuildPatch v18 save, with the manifest last. Passing a staging directory
//! to sync-saves would persist it as the game's installed save path, even on failure.

use std::io::{Read, Write};

use anyhow::{ensure, Context, Result};
use flate2::{write::ZlibEncoder, Compression, Crc};
use heronite_launch::cloud::{Files, Vault};
use ring::digest::SHA1_FOR_LEGACY_USE_ONLY;
use tempfile::TempPath;

use super::manifest::{chunk_name, sha1, Guid, CHUNK, MANIFEST, MAX_MANIFEST, WINDOW};

pub(super) struct Object {
    pub name: String,
    pub path: TempPath,
}

struct Chunk {
    guid: Guid,
    group: u8,
    rolling: u64,
    digest: [u8; 20],
    size: u64,
}

struct Entry<'a> {
    name: &'a str,
    digest: [u8; 20],
    parts: Vec<(Guid, u32, u32)>,
}

fn compress(bytes: &[u8]) -> Result<Vec<u8>> {
    let mut zip = ZlibEncoder::new(Vec::new(), Compression::default());
    zip.write_all(bytes)?;
    Ok(zip.finish()?)
}

// BuildPatch names chunks with a rotating checksum over a zero-padded 1 MiB window.
fn rolling_hash(bytes: &[u8]) -> u64 {
    let table: [u64; 256] = std::array::from_fn(|byte| {
        let mut word = byte as u64;
        for _ in 0..8 {
            word = (word >> 1) ^ if word & 1 == 1 { 0xc96c_5795_d787_0f42 } else { 0 };
        }
        word
    });
    bytes.iter().fold(0u64, |sum, &byte| sum.rotate_left(1) ^ table[byte as usize])
}

fn guid() -> Result<Guid> {
    let mut guid = [0; 16];
    getrandom::fill(&mut guid).map_err(|e| anyhow::anyhow!("Epic chunk id: {e}"))?;
    Ok(guid)
}

fn chunk(vault: &Vault, id: Guid, bytes: &[u8]) -> Result<(Chunk, Object)> {
    let mut crc = Crc::new();
    crc.update(&id);
    let group = (crc.sum() % 100) as u8;
    let rolling = rolling_hash(bytes);
    let digest = sha1(bytes);
    let compressed = compress(bytes)?;
    let mut out = vault.stage()?;
    for n in [CHUNK, 3, 66, compressed.len() as u32] {
        out.write_all(&n.to_le_bytes())?;
    }
    out.write_all(&id)?;
    out.write_all(&rolling.to_le_bytes())?;
    out.write_all(&[1])?; // zlib
    out.write_all(&digest)?;
    out.write_all(&[3])?; // rolling and SHA-1
    out.write_all(&(WINDOW as u32).to_le_bytes())?;
    out.write_all(&compressed)?;
    let size = out.as_file().metadata()?.len();
    let name = chunk_name(18, group, rolling, &id);
    Ok((Chunk { guid: id, group, rolling, digest, size }, Object { name, path: out.into_temp_path() }))
}

fn string(out: &mut Vec<u8>, text: &str) {
    if text.is_empty() {
        out.extend(0i32.to_le_bytes());
    } else if text.is_ascii() {
        out.extend((text.len() as i32 + 1).to_le_bytes());
        out.extend(text.as_bytes());
        out.push(0);
    } else {
        out.extend((-(text.encode_utf16().count() as i32 + 1)).to_le_bytes());
        out.extend(text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
    }
}

fn section(out: &mut Vec<u8>, fields: impl FnOnce(&mut Vec<u8>)) {
    let start = out.len();
    out.extend([0; 5]); // size and section version
    fields(out);
    let size = (out.len() - start) as u32;
    out[start..start + 4].copy_from_slice(&size.to_le_bytes());
}

fn manifest(vault: &Vault, app_id: &str, build: &str, folders: &[(&str, &str)], chunks: &[Chunk], files: &[Entry]) -> Result<Object> {
    let mut data = Vec::new();
    section(&mut data, |m| {
        m.extend(18u32.to_le_bytes());
        m.extend([0; 5]); // chunk data, no numeric app id
        string(m, app_id);
        string(m, build);
        m.extend([0; 24]); // launch and prerequisite fields
    });
    // BuildPatch stores the columns of each table consecutively.
    section(&mut data, |m| {
        m.extend((chunks.len() as u32).to_le_bytes());
        m.extend(chunks.iter().flat_map(|c| c.guid));
        m.extend(chunks.iter().flat_map(|c| c.rolling.to_le_bytes()));
        m.extend(chunks.iter().flat_map(|c| c.digest));
        m.extend(chunks.iter().map(|c| c.group));
        m.extend(chunks.iter().flat_map(|_| (WINDOW as u32).to_le_bytes()));
        m.extend(chunks.iter().flat_map(|c| c.size.to_le_bytes()));
    });
    section(&mut data, |m| {
        m.extend((files.len() as u32).to_le_bytes());
        for file in files {
            string(m, file.name);
        }
        m.resize(m.len() + files.len() * 4, 0); // no links
        m.extend(files.iter().flat_map(|file| file.digest));
        m.resize(m.len() + files.len() * 5, 0); // flags and install tags
        for file in files {
            m.extend((file.parts.len() as u32).to_le_bytes());
            for (guid, offset, size) in &file.parts {
                m.extend(28u32.to_le_bytes());
                m.extend(guid);
                m.extend(offset.to_le_bytes());
                m.extend(size.to_le_bytes());
            }
        }
    });
    section(&mut data, |m| {
        m.extend((folders.len() as u32).to_le_bytes());
        for (key, _) in folders {
            string(m, key);
        }
        for (_, value) in folders {
            string(m, value);
        }
    });
    ensure!(data.len() <= MAX_MANIFEST, "Epic save manifest is too large");
    let compressed = compress(&data)?;
    let mut out = vault.stage()?;
    for n in [MANIFEST, 41, data.len() as u32, compressed.len() as u32] {
        out.write_all(&n.to_le_bytes())?;
    }
    out.write_all(&sha1(&data))?;
    out.write_all(&[1])?;
    out.write_all(&18u32.to_le_bytes())?;
    out.write_all(&compressed)?;
    Ok(Object { name: format!("manifests/{build}.manifest"), path: out.into_temp_path() })
}

pub(super) fn package(
    vault: &Vault,
    files: &Files,
    app_id: &str,
    build: &str,
    folders: &[(&str, &str)],
    check: &dyn Fn() -> Result<()>,
) -> Result<Vec<Object>> {
    let mut chunks = Vec::new();
    let mut objects = Vec::new();
    let mut entries = Vec::new();
    let mut id = guid()?;
    let mut buffer = vec![0; WINDOW];
    let mut offset = 0;
    for (name, item) in files {
        let name = name.strip_prefix("saves/").context("Unexpected Epic location")?;
        let mut source = vault.open_copy(item)?;
        let mut remaining = item.size;
        let mut hash = ring::digest::Context::new(&SHA1_FOR_LEGACY_USE_ONLY);
        let mut parts = Vec::new();
        while remaining > 0 {
            check()?;
            let size = remaining.min((WINDOW - offset) as u64) as usize;
            let bytes = &mut buffer[offset..offset + size];
            source.read_exact(bytes)?;
            hash.update(bytes);
            parts.push((id, offset as u32, size as u32));
            offset += size;
            remaining -= size as u64;
            if offset == WINDOW {
                let (info, object) = chunk(vault, id, &buffer)?;
                objects.push(object);
                chunks.push(info);
                id = guid()?;
                offset = 0;
            }
        }
        entries.push(Entry { name, digest: hash.finish().as_ref().try_into()?, parts });
    }
    ensure!(!entries.is_empty(), "Empty Epic save");
    // Legendary 0.21.1 aborts a download after clearing the destination if
    // the manifest has no chunks. An all-marker save needs one regular padded
    // window. Reference an empty slice so its files stay exactly zero bytes.
    let markers_only = offset == 0 && chunks.is_empty();
    if markers_only {
        entries[0].parts.push((id, 0, 0));
    }
    if offset > 0 || markers_only {
        buffer[offset..].fill(0);
        let (info, object) = chunk(vault, id, &buffer)?;
        objects.push(object);
        chunks.push(info);
    }
    ensure!(chunks.len() <= 65536, "Oversized Epic save");
    objects.push(manifest(vault, app_id, build, folders, &chunks, &entries)?);
    Ok(objects)
}
