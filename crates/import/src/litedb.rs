//! The documents of a LiteDB 4 file, the database Playnite keeps its library
//! in.

use std::collections::{HashMap, HashSet};

use anyhow::{bail, ensure, Context, Result};

pub const PAGE_SIZE: usize = 4096;
pub const PAGE_HEADER: usize = 25;
/// What the first page holds after its header.
pub const HEADER_INFO: &[u8] = b"** This is a LiteDB file **";
pub const FILE_VERSION: u8 = 7;
const HEADER_PAGE: u8 = 1;
const COLLECTION_PAGE: u8 = 2;
const INDEX_PAGE: u8 = 3;
const DATA_PAGE: u8 = 4;
const EXTEND_PAGE: u8 = 5;
const NO_PAGE: u32 = u32::MAX;
const BLOCK_HEADER: usize = 2 + 4 + 2;
const LAST_PAGE_AT: usize = PAGE_HEADER + HEADER_INFO.len() + 1 + 2 + 4;
const PASSWORD_AT: usize = LAST_PAGE_AT + 4 + 2;
const SALT_AT: usize = PASSWORD_AT + 20;
const COLLECTIONS_AT: usize = SALT_AT + 16;
const RECOVERY_AT: usize = PAGE_SIZE - 1;

/// A BSON value.
#[derive(Debug, Clone, PartialEq)]
pub enum Bson {
    Double(f64),
    String(String),
    Document(Document),
    Array(Vec<Bson>),
    /// Subtype and bytes.
    Binary(u8, Vec<u8>),
    ObjectId([u8; 12]),
    Bool(bool),
    /// Milliseconds since 1970, UTC.
    DateTime(i64),
    Null,
    Int32(i32),
    Int64(i64),
    /// A .NET `decimal`, as its 16 bytes.
    Decimal([u8; 16]),
    MinValue,
    MaxValue,
}

/// A BSON document: its fields in order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Document(pub Vec<(String, Bson)>);

impl Document {
    pub fn get(&self, key: &str) -> Option<&Bson> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    pub fn str(&self, key: &str) -> Option<&str> {
        match self.get(key)? {
            Bson::String(s) => Some(s),
            _ => None,
        }
    }

    pub fn bool(&self, key: &str) -> Option<bool> {
        match self.get(key)? {
            Bson::Bool(b) => Some(*b),
            _ => None,
        }
    }

    /// A whole number, whichever way it was stored.
    pub fn int(&self, key: &str) -> Option<i64> {
        match self.get(key)? {
            Bson::Int32(n) => Some(i64::from(*n)),
            Bson::Int64(n) => Some(*n),
            Bson::Double(n) if n.is_finite() => Some(*n as i64),
            _ => None,
        }
    }

    /// A .NET `Guid`, as it is written (`3f2504e0-4f89-11d3-9a0c-0305e82c3301`).
    pub fn guid(&self, key: &str) -> Option<String> {
        match self.get(key)? {
            Bson::Binary(4, bytes) => guid(bytes),
            Bson::String(s) => Some(s.to_ascii_lowercase()),
            _ => None,
        }
    }

    /// Milliseconds since 1970, UTC.
    pub fn date(&self, key: &str) -> Option<i64> {
        match self.get(key)? {
            Bson::DateTime(ms) => Some(*ms),
            _ => None,
        }
    }
}

/// A .NET `Guid` of its 16 bytes (`Guid.ToByteArray`: the first three
/// groups little-endian).
pub fn guid(b: &[u8]) -> Option<String> {
    let b: &[u8; 16] = b.try_into().ok()?;
    let hex = |bytes: &[u8]| bytes.iter().map(|x| format!("{x:02x}")).collect::<String>();
    let rev = |bytes: &[u8]| hex(&bytes.iter().rev().copied().collect::<Vec<_>>());
    Some(format!("{}-{}-{}-{}-{}", rev(&b[0..4]), rev(&b[4..6]), rev(&b[6..8]), hex(&b[8..10]), hex(&b[10..16])))
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().expect("4 bytes"))
}

#[derive(Debug, PartialEq)]
struct Header {
    last_page: u32,
    recovery: bool,
}

fn header(p: &[u8]) -> Result<Header> {
    let info = &p[PAGE_HEADER..PAGE_HEADER + HEADER_INFO.len()];
    ensure!(info == HEADER_INFO, "not a LiteDB file");
    let version = p[PAGE_HEADER + HEADER_INFO.len()];
    if version != FILE_VERSION {
        bail!("LiteDB file version {version} (only {FILE_VERSION}, LiteDB 4, is read)");
    }
    if p[PASSWORD_AT..COLLECTIONS_AT].iter().any(|b| *b != 0) {
        bail!("the LiteDB file is encrypted with a password, which is not read");
    }
    Ok(Header { last_page: u32_at(p, LAST_PAGE_AT), recovery: p[RECOVERY_AT] != 0 })
}

fn collections(p: &[u8]) -> Result<Vec<(String, u32)>> {
    let mut r = Reader { b: &p[..RECOVERY_AT], at: COLLECTIONS_AT };
    (0..r.byte()?).map(|_| Ok((r.string()?, r.u32()?))).collect::<Result<_>>().context("the collections of the header page")
}

struct Pages<'a>(Vec<&'a [u8]>);

impl<'a> Pages<'a> {
    fn open(bytes: &'a [u8]) -> Result<Self> {
        ensure!(bytes.len() >= PAGE_SIZE, "too short for a LiteDB file");
        let mut pages: Vec<&[u8]> = bytes.as_chunks::<PAGE_SIZE>().0.iter().map(|p| p.as_slice()).collect();
        let mut head = header(pages[0])?;
        if head.recovery {
            recover(&mut pages, head.last_page);
            head = header(pages[0]).context("the LiteDB file's header, put back from its journal")?;
        }
        let live = usize::try_from(head.last_page).map_or(usize::MAX, |last| last.saturating_add(1));
        if live > pages.len() {
            log::debug!("LiteDB file: its last page is {}, past its {} pages", head.last_page, pages.len());
        }
        pages.truncate(live);
        Ok(Self(pages))
    }

    fn len(&self) -> u32 {
        self.0.len() as u32
    }

    /// Page `id` if it is one of the file's and of `kind`.
    fn get(&self, id: u32, kind: u8) -> Option<&'a [u8]> {
        let p = *self.0.get(usize::try_from(id).ok()?)?;
        (u32_at(p, 0) == id && p[4] == kind).then_some(p)
    }

    fn header(&self) -> &'a [u8] {
        self.0[0]
    }
}

/// Puts the journal back, as LiteDB's recovery does: each page after
/// `last_page` is a copy of the page it names.
fn recover(pages: &mut [&[u8]], last_page: u32) {
    let first = usize::try_from(last_page).map_or(usize::MAX, |last| last.saturating_add(1));
    let journal: Vec<&[u8]> = pages.get(first..).unwrap_or_default().to_vec();
    log::debug!("LiteDB file: a write was cut short, putting back its {} journal pages", journal.len());
    for copy in journal {
        let id = u32_at(copy, 0);
        let valid = id <= last_page && copy[4] <= EXTEND_PAGE && (id != 0 || (copy[4] == HEADER_PAGE && header(copy).is_ok()));
        match pages.get_mut(id as usize) {
            Some(page) if valid => *page = copy,
            _ => log::debug!("LiteDB journal: a copy of page {id} cannot be one"),
        }
    }
}

fn blocks(p: &[u8], id: u32) -> Vec<(u16, u32, &[u8])> {
    let mut out = Vec::new();
    let mut at = PAGE_HEADER;
    for _ in 0..u16_at(p, 13) {
        if at + BLOCK_HEADER > PAGE_SIZE {
            log::debug!("LiteDB page {id}: its blocks overrun it");
            break;
        }
        let index = u16_at(p, at);
        let extend = u32_at(p, at + 2);
        let start = at + BLOCK_HEADER;
        at = start + usize::from(u16_at(p, at + 6));
        if at > PAGE_SIZE {
            log::debug!("LiteDB page {id}: a block overruns it");
            break;
        }
        out.push((index, extend, &p[start..at]));
    }
    out
}

fn block_document(pages: &Pages, extend: u32, inline: &[u8]) -> Result<Document> {
    if extend == NO_PAGE {
        document(inline)
    } else {
        document(&extended(pages, extend)?)
    }
}

fn extended(pages: &Pages, first: u32) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut id = first;
    while id != NO_PAGE {
        ensure!(seen.insert(id), "extend pages loop at page {id}");
        let p = pages.get(id, EXTEND_PAGE).with_context(|| format!("page {id} is not an extend page of the file"))?;
        let len = usize::from(u16_at(p, 13));
        ensure!(PAGE_HEADER + len <= PAGE_SIZE, "extend page {id} overruns");
        out.extend_from_slice(&p[PAGE_HEADER..PAGE_HEADER + len]);
        id = u32_at(p, 9);
    }
    Ok(out)
}

/// The documents of the LiteDB 4 file `bytes`, of every collection.
pub fn documents(bytes: &[u8]) -> Result<Vec<Document>> {
    let pages = Pages::open(bytes)?;
    let mut out = Vec::new();
    let mut ids = HashSet::new();
    for id in 1..pages.len() {
        let Some(p) = pages.get(id, DATA_PAGE) else { continue };
        for (_, extend, inline) in blocks(p, id) {
            match block_document(&pages, extend, inline) {
                Ok(doc) => match doc.get("_id") {
                    Some(Bson::Binary(4, guid)) if !ids.insert(guid.clone()) => {
                        log::warn!("LiteDB page {id}: a second document of _id {}, left out", self::guid(guid).unwrap_or_default());
                    }
                    _ => out.push(doc),
                },
                Err(e) => log::debug!("LiteDB page {id}: a document cannot be read: {e:#}"),
            }
        }
    }
    Ok(out)
}

/// The documents of collection `name` (in any case, as LiteDB names them)
/// of the LiteDB 4 file `bytes`, in the order of their `_id`.
pub fn collection_documents(bytes: &[u8], name: &str) -> Result<Vec<Document>> {
    let pages = Pages::open(bytes)?;
    let Some((_, page)) = collections(pages.header())?.into_iter().find(|(n, _)| n.eq_ignore_ascii_case(name)) else {
        return Ok(Vec::new());
    };
    let collection = pages.get(page, COLLECTION_PAGE).with_context(|| format!("page {page} is not collection {name}'s"))?;
    let (head, tail) = id_index(collection).with_context(|| format!("collection {name}'s page"))?;
    let mut index = Index { pages: &pages, nodes: HashMap::new() };
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut at = index.node(head)?.next;
    while at != tail {
        ensure!(seen.insert(at), "collection {name}'s _id index loops at {at:?}");
        let node = index.node(at)?;
        match index.document(node.data) {
            Ok(doc) => out.push(doc),
            Err(e) => log::debug!("LiteDB collection {name}: a document cannot be read: {e:#}"),
        }
        at = node.next;
    }
    Ok(out)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Address {
    page: u32,
    index: u16,
}

#[derive(Debug, Clone, Copy)]
struct Node {
    next: Address,
    data: Address,
}

fn id_index(p: &[u8]) -> Result<(Address, Address)> {
    let mut r = Reader { b: p, at: PAGE_HEADER };
    r.string()?; // The collection's name.
    r.take(8 + 4)?; // Its documents count and free data page.
                    // The field, and after a `=` its expression (`_id=$._id`).
    let field = r.string()?;
    ensure!(field.split('=').next() == Some("_id"), "its first index is of {field}, not _id");
    r.byte()?; // Unique.
    Ok((r.address()?, r.address()?))
}

struct Index<'p, 'a> {
    pages: &'p Pages<'a>,
    nodes: HashMap<u32, HashMap<u16, Node>>,
}

impl Index<'_, '_> {
    fn node(&mut self, at: Address) -> Result<Node> {
        if !self.nodes.contains_key(&at.page) {
            let p = self.pages.get(at.page, INDEX_PAGE).with_context(|| format!("page {} is not an index page of the file", at.page))?;
            let nodes = index_nodes(p).with_context(|| format!("index page {}", at.page))?;
            self.nodes.insert(at.page, nodes);
        }
        self.nodes[&at.page].get(&at.index).copied().with_context(|| format!("index page {} has no node {}", at.page, at.index))
    }

    fn document(&self, at: Address) -> Result<Document> {
        let p = self.pages.get(at.page, DATA_PAGE).with_context(|| format!("page {} is not a data page of the file", at.page))?;
        let (_, extend, inline) = blocks(p, at.page)
            .into_iter()
            .find(|(i, ..)| *i == at.index)
            .with_context(|| format!("data page {} has no block {}", at.page, at.index))?;
        block_document(self.pages, extend, inline)
    }
}

fn index_nodes(p: &[u8]) -> Result<HashMap<u16, Node>> {
    let mut r = Reader { b: p, at: PAGE_HEADER };
    let mut out = HashMap::new();
    for _ in 0..u16_at(p, 13) {
        let index = r.u16()?;
        let levels = r.byte()?;
        ensure!(levels > 0, "node {index} has no levels");
        r.take(1 + 6 + 6)?; // Slot, the previous and next node of its document.
        let len = usize::from(r.u16()?);
        let kind = r.byte()?;
        // A document or array key (LiteDB's types 7 and 8) is its BSON,
        // which says its length.
        let len = if matches!(kind, 7 | 8) { Reader { b: r.b, at: r.at }.len()? } else { len };
        r.take(len)?;
        let data = r.address()?;
        r.take(6)?; // The previous node at level 0.
        let next = r.address()?;
        r.take((usize::from(levels) - 1) * 12)?;
        out.insert(index, Node { next, data });
    }
    Ok(out)
}

/// A BSON document, all of `bytes`.
pub fn document(bytes: &[u8]) -> Result<Document> {
    let mut r = Reader { b: bytes, at: 0 };
    Ok(Document(r.fields(0)?))
}

struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8]> {
        let end = self.at.checked_add(n).filter(|e| *e <= self.b.len()).context("BSON ends early")?;
        let out = &self.b[self.at..end];
        self.at = end;
        Ok(out)
    }

    fn byte(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn i32(&mut self) -> Result<i32> {
        Ok(i32::from_le_bytes(self.take(4)?.try_into()?))
    }

    fn i64(&mut self) -> Result<i64> {
        Ok(i64::from_le_bytes(self.take(8)?.try_into()?))
    }

    fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into()?))
    }

    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into()?))
    }

    fn string(&mut self) -> Result<String> {
        let len = self.len()?;
        Ok(String::from_utf8_lossy(self.take(len)?).into_owned())
    }

    fn address(&mut self) -> Result<Address> {
        Ok(Address { page: self.u32()?, index: self.u16()? })
    }

    fn len(&mut self) -> Result<usize> {
        usize::try_from(self.i32()?).context("negative BSON length")
    }

    fn cstring(&mut self) -> Result<String> {
        let rest = &self.b[self.at..];
        let n = rest.iter().position(|b| *b == 0).context("BSON name without its end")?;
        let s = String::from_utf8_lossy(&rest[..n]).into_owned();
        self.at += n + 1;
        Ok(s)
    }

    fn fields(&mut self, depth: usize) -> Result<Vec<(String, Bson)>> {
        // A malformed backup can nest a document or array at every few bytes.
        ensure!(depth < 64, "BSON nesting limit exceeded");
        let start = self.at;
        let len = self.len()?;
        ensure!(len >= 5 && start + len <= self.b.len(), "BSON document of a wrong length");
        let end = start + len - 1;
        let mut out = Vec::new();
        while self.at < end {
            let kind = self.byte()?;
            let name = self.cstring()?;
            out.push((name, self.value(kind, depth)?));
        }
        ensure!(self.at == end && self.byte()? == 0, "BSON document does not end where it says");
        Ok(out)
    }

    fn value(&mut self, kind: u8, depth: usize) -> Result<Bson> {
        Ok(match kind {
            0x01 => Bson::Double(f64::from_le_bytes(self.take(8)?.try_into()?)),
            0x02 => {
                let len = self.len()?;
                ensure!(len >= 1, "BSON string of a wrong length");
                let bytes = self.take(len)?;
                Bson::String(String::from_utf8_lossy(&bytes[..len - 1]).into_owned())
            }
            0x03 => Bson::Document(Document(self.fields(depth + 1)?)),
            0x04 => Bson::Array(self.fields(depth + 1)?.into_iter().map(|(_, v)| v).collect()),
            0x05 => {
                let len = self.len()?;
                let subtype = self.byte()?;
                Bson::Binary(subtype, self.take(len)?.to_vec())
            }
            0x07 => Bson::ObjectId(self.take(12)?.try_into()?),
            0x08 => Bson::Bool(self.byte()? != 0),
            0x09 => Bson::DateTime(self.i64()?),
            0x0A => Bson::Null,
            0x10 => Bson::Int32(self.i32()?),
            0x12 => Bson::Int64(self.i64()?),
            0x13 => Bson::Decimal(self.take(16)?.try_into()?),
            0xFF => Bson::MinValue,
            0x7F => Bson::MaxValue,
            other => bail!("BSON type {other:#04x} is not LiteDB's"),
        })
    }
}

/// Writes LiteDB 4 files for tests (this crate's and its integration
/// tests'): documents in data pages, the big ones in extend pages.
#[doc(hidden)]
pub mod write {
    use super::*;

    fn cstring(out: &mut Vec<u8>, s: &str) {
        out.extend_from_slice(s.as_bytes());
        out.push(0);
    }

    fn value(out: &mut Vec<u8>, v: &Bson) -> u8 {
        match v {
            Bson::Double(n) => {
                out.extend_from_slice(&n.to_le_bytes());
                0x01
            }
            Bson::String(s) => {
                out.extend_from_slice(&(s.len() as i32 + 1).to_le_bytes());
                cstring(out, s);
                0x02
            }
            Bson::Document(d) => {
                out.extend(document(d));
                0x03
            }
            Bson::Array(items) => {
                let d = Document(items.iter().enumerate().map(|(i, v)| (i.to_string(), v.clone())).collect());
                out.extend(document(&d));
                0x04
            }
            Bson::Binary(subtype, bytes) => {
                out.extend_from_slice(&(bytes.len() as i32).to_le_bytes());
                out.push(*subtype);
                out.extend_from_slice(bytes);
                0x05
            }
            Bson::ObjectId(b) => {
                out.extend_from_slice(b);
                0x07
            }
            Bson::Bool(b) => {
                out.push(u8::from(*b));
                0x08
            }
            Bson::DateTime(ms) => {
                out.extend_from_slice(&ms.to_le_bytes());
                0x09
            }
            Bson::Null => 0x0A,
            Bson::Int32(n) => {
                out.extend_from_slice(&n.to_le_bytes());
                0x10
            }
            Bson::Int64(n) => {
                out.extend_from_slice(&n.to_le_bytes());
                0x12
            }
            Bson::Decimal(b) => {
                out.extend_from_slice(b);
                0x13
            }
            Bson::MinValue => 0xFF,
            Bson::MaxValue => 0x7F,
        }
    }

    pub fn document(d: &Document) -> Vec<u8> {
        let mut body = Vec::new();
        for (k, v) in &d.0 {
            let mut bytes = Vec::new();
            let kind = value(&mut bytes, v);
            body.push(kind);
            cstring(&mut body, k);
            body.extend(bytes);
        }
        let mut out = ((body.len() + 5) as i32).to_le_bytes().to_vec();
        out.extend(body);
        out.push(0);
        out
    }

    /// A .NET `Guid`'s bytes of its text.
    pub fn guid_bytes(text: &str) -> Vec<u8> {
        let hex: Vec<u8> = (0..16).map(|i| u8::from_str_radix(&text.replace('-', "")[i * 2..i * 2 + 2], 16).unwrap()).collect();
        let mut b = hex.clone();
        b[0..4].reverse();
        b[4..6].reverse();
        b[6..8].reverse();
        b
    }

    fn page(id: u32, kind: u8, next: u32, items: u16) -> Vec<u8> {
        let mut p = vec![0u8; PAGE_SIZE];
        p[0..4].copy_from_slice(&id.to_le_bytes());
        p[4] = kind;
        p[5..9].copy_from_slice(&NO_PAGE.to_le_bytes());
        p[9..13].copy_from_slice(&next.to_le_bytes());
        p[13..15].copy_from_slice(&items.to_le_bytes());
        p
    }

    /// A file with `docs`: small ones in data pages, big ones in extend pages.
    pub fn file(docs: &[Document]) -> Vec<u8> {
        let mut pages = vec![page(0, HEADER_PAGE, NO_PAGE, 1)];
        pages[0][PAGE_HEADER..PAGE_HEADER + HEADER_INFO.len()].copy_from_slice(HEADER_INFO);
        pages[0][PAGE_HEADER + HEADER_INFO.len()] = FILE_VERSION;
        pages[0][LAST_PAGE_AT - 4..LAST_PAGE_AT].copy_from_slice(&NO_PAGE.to_le_bytes());
        // Blocks of the data page being filled: (extend page, bytes).
        let mut blocks: Vec<(u32, Vec<u8>)> = Vec::new();
        let mut extends = 0u32;
        let mut data_pages: Vec<Vec<(u32, Vec<u8>)>> = Vec::new();
        let room = PAGE_SIZE - PAGE_HEADER;
        let used = |b: &[(u32, Vec<u8>)]| b.iter().map(|(_, d)| BLOCK_HEADER + d.len()).sum::<usize>();
        for d in docs {
            let bytes = document(d);
            let block = if BLOCK_HEADER + bytes.len() > room { (u32::MAX - 1, bytes) } else { (NO_PAGE, bytes) };
            let size = if block.0 == NO_PAGE { BLOCK_HEADER + block.1.len() } else { BLOCK_HEADER };
            if used(&blocks) + size > room {
                data_pages.push(std::mem::take(&mut blocks));
            }
            blocks.push(block);
        }
        data_pages.push(blocks);
        let first_extend = 1 + data_pages.len() as u32;
        for blocks in &data_pages {
            let id = pages.len() as u32;
            let mut p = page(id, DATA_PAGE, NO_PAGE, blocks.len() as u16);
            let mut at = PAGE_HEADER;
            for (i, (extend, bytes)) in blocks.iter().enumerate() {
                let (extend, inline) = if *extend == NO_PAGE {
                    (NO_PAGE, bytes.as_slice())
                } else {
                    let start = first_extend + extends;
                    extends += bytes.chunks(room).count() as u32;
                    (start, &[][..])
                };
                p[at..at + 2].copy_from_slice(&(i as u16).to_le_bytes());
                p[at + 2..at + 6].copy_from_slice(&extend.to_le_bytes());
                p[at + 6..at + 8].copy_from_slice(&(inline.len() as u16).to_le_bytes());
                p[at + 8..at + 8 + inline.len()].copy_from_slice(inline);
                at += BLOCK_HEADER + inline.len();
            }
            pages.push(p);
        }
        // The extend pages, in the order they were handed out: a document's
        // chain runs through consecutive pages.
        let mut id = first_extend;
        for blocks in &data_pages {
            for (extend, bytes) in blocks {
                if *extend == NO_PAGE {
                    continue;
                }
                let chunks: Vec<&[u8]> = bytes.chunks(room).collect();
                for (i, chunk) in chunks.iter().enumerate() {
                    let next = if i + 1 < chunks.len() { id + 1 } else { NO_PAGE };
                    let mut p = page(id, EXTEND_PAGE, next, chunk.len() as u16);
                    p[PAGE_HEADER..PAGE_HEADER + chunk.len()].copy_from_slice(chunk);
                    pages.push(p);
                    id += 1;
                }
            }
        }
        let last = pages.len() as u32 - 1;
        pages[0][LAST_PAGE_AT..LAST_PAGE_AT + 4].copy_from_slice(&last.to_le_bytes());
        pages.concat()
    }
}

#[cfg(test)]
mod tests {
    use super::write::{file, guid_bytes};
    use super::*;

    fn doc(fields: &[(&str, Bson)]) -> Document {
        Document(fields.iter().map(|(k, v)| (k.to_string(), v.clone())).collect())
    }

    #[test]
    fn deeply_nested_data_cannot_exhaust_the_stack() {
        let mut value = Bson::Null;
        for _ in 0..70 {
            value = Bson::Array(vec![value]);
        }
        let bytes = write::document(&doc(&[("deep", value)]));
        assert!(document(&bytes).is_err());
    }

    #[test]
    fn reads_every_kind_of_value() {
        let id = "3f2504e0-4f89-11d3-9a0c-0305e82c3301";
        let d = doc(&[
            ("_id", Bson::Binary(4, guid_bytes(id))),
            ("Name", Bson::String("Hollow Knight".into())),
            ("IsInstalled", Bson::Bool(true)),
            ("Playtime", Bson::Int64(5430)),
            ("Small", Bson::Int32(7)),
            ("Score", Bson::Double(9.5)),
            ("LastActivity", Bson::DateTime(1_767_323_045_000)),
            ("Nothing", Bson::Null),
            ("Tags", Bson::Array(vec![Bson::String("a".into()), Bson::Int32(1)])),
            ("Inner", Bson::Document(doc(&[("x", Bson::MinValue), ("y", Bson::MaxValue)]))),
            ("Oid", Bson::ObjectId([1; 12])),
            ("Money", Bson::Decimal([2; 16])),
        ]);
        let back = document(&write::document(&d)).unwrap();
        assert_eq!(back, d);
        assert_eq!(back.guid("_id").as_deref(), Some(id));
        assert_eq!((back.str("Name"), back.bool("IsInstalled")), (Some("Hollow Knight"), Some(true)));
        assert_eq!((back.int("Playtime"), back.int("Small"), back.int("Score")), (Some(5430), Some(7), Some(9)));
        assert_eq!(back.date("LastActivity"), Some(1_767_323_045_000));
        assert_eq!(back.str("Missing"), None);
    }

    #[test]
    fn reads_the_documents_of_a_file_big_ones_too() {
        let long = "x".repeat(PAGE_SIZE * 2 + 100);
        let mut docs: Vec<Document> = (0..120).map(|i| doc(&[("n", Bson::Int32(i)), ("pad", Bson::String("p".repeat(50)))])).collect();
        docs.insert(40, doc(&[("n", Bson::Int32(-1)), ("Description", Bson::String(long.clone()))]));
        let file = file(&docs);
        let mut read = documents(&file).unwrap();
        read.sort_by_key(|d| d.int("n"));
        assert_eq!(read.len(), docs.len());
        assert_eq!(read[0].str("Description").map(str::len), Some(long.len()));
        let mut want = docs.clone();
        want.sort_by_key(|d| d.int("n"));
        assert_eq!(read, want);
    }

    const STATUSES: &[u8] = include_bytes!("../tests/fixtures/playnite10/library/completionstatuses.db");

    fn id(n: u32) -> String {
        format!("{n:08x}-0000-4000-8000-000000000000")
    }

    fn game(n: u32, name: &str) -> Document {
        doc(&[("_id", Bson::Binary(4, guid_bytes(&id(n)))), ("Name", Bson::String(name.into()))])
    }

    fn games(docs: &[Document]) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = docs.iter().map(|d| (d.guid("_id").unwrap(), d.str("Name").unwrap().to_owned())).collect();
        out.sort();
        out
    }

    fn last_page(f: &[u8]) -> usize {
        u32_at(f, LAST_PAGE_AT) as usize
    }

    #[test]
    fn a_collections_documents_come_by_its_id_index() {
        let statuses = collection_documents(STATUSES, "CompletionStatus").unwrap();
        let names: Vec<&str> = statuses.iter().filter_map(|d| d.str("Name")).collect();
        assert_eq!(names.len(), 13);
        for name in ["Not Played", "Played", "Beaten", "Playing", "Completed", "On Hold", "Plan to Play", "Abandoned"] {
            assert!(names.contains(&name), "{name}");
        }
        assert!(statuses.iter().all(|d| d.guid("_id").is_some()));
        let settings = collection_documents(STATUSES, "completionstatussettings").unwrap();
        assert_eq!(settings.len(), 1);
        assert_eq!(settings[0].get("_id"), Some(&Bson::Int32(0)));
        let ids: Vec<String> = statuses.iter().filter_map(|d| d.guid("_id")).collect();
        for field in ["DefaultStatus", "PlayedStatus"] {
            assert!(ids.contains(&settings[0].guid(field).unwrap()), "{field}");
        }
        assert_eq!(collection_documents(STATUSES, "Game").unwrap(), vec![]);
        let mut all = documents(STATUSES).unwrap();
        assert_eq!(all.len(), 14);
        let mut by_index = [statuses, settings].concat();
        let key = |d: &Document| format!("{:?}", d.get("_id"));
        all.sort_by_key(key);
        by_index.sort_by_key(key);
        assert_eq!(all, by_index);
    }

    fn big(n: u32, name: &str) -> Document {
        let mut d = game(n, name);
        d.0.push(("Description".into(), Bson::String("x".repeat(PAGE_SIZE * 2 + 100))));
        d
    }

    #[derive(Clone, Copy, Debug)]
    enum Cut {
        Journaled,
        Writing(usize),
        Written,
    }

    fn cut_short(old: &[u8], new: &[u8], cut: Cut) -> Vec<u8> {
        let pages = last_page(new) + 1;
        assert!(last_page(old) < pages);
        let journal: Vec<u8> = old
            .chunks(PAGE_SIZE)
            .enumerate()
            .rev()
            .filter(|(id, p)| *id == 0 || new.chunks(PAGE_SIZE).nth(*id) != Some(*p))
            .flat_map(|(_, p)| p.to_vec())
            .collect();
        let mut f = match cut {
            Cut::Written => new.to_vec(),
            Cut::Journaled | Cut::Writing(_) => old.to_vec(),
        };
        f.resize(pages * PAGE_SIZE, 0);
        if let Cut::Writing(upto) = cut {
            let mut head = new[..PAGE_SIZE].to_vec();
            head[RECOVERY_AT] = 1;
            f[..PAGE_SIZE].copy_from_slice(&head);
            f[PAGE_SIZE..upto * PAGE_SIZE].copy_from_slice(&new[PAGE_SIZE..upto * PAGE_SIZE]);
        }
        f.extend(journal);
        f
    }

    #[test]
    fn a_write_cut_short_reads_as_before_it_or_after_it() {
        let old: Vec<Document> = (0..60).map(|n| if n == 7 { big(n, "Big") } else { game(n, &format!("Game {n}")) }).collect();
        let new: Vec<Document> = (10..300)
            .map(|n| if n < 25 { game(n, &format!("Game {n}, renamed")) } else { game(n, &format!("Game {n}")) })
            .chain([big(7, "Big, renamed")])
            .collect();
        let (old_file, new_file) = (file(&old), file(&new));
        assert!(last_page(&new_file) > last_page(&old_file) + 2);
        let pages = last_page(&new_file) + 1;
        let cuts =
            [Cut::Journaled, Cut::Writing(1), Cut::Writing(3), Cut::Writing(last_page(&old_file) + 2), Cut::Writing(pages), Cut::Written];
        for cut in cuts {
            let f = cut_short(&old_file, &new_file, cut);
            assert!(f.len() > pages * PAGE_SIZE, "{cut:?}: a journal");
            let want = if matches!(cut, Cut::Written) { &new } else { &old };
            assert_eq!(games(&documents(&f).unwrap()), games(want), "{cut:?}");
            let big = documents(&f).unwrap().into_iter().find(|d| d.guid("_id") == Some(id(7))).unwrap();
            assert_eq!(big.str("Description").map(str::len), Some(PAGE_SIZE * 2 + 100), "{cut:?}");
        }
        let mut f = cut_short(&old_file, &new_file, Cut::Writing(3));
        f[RECOVERY_AT] = 0;
        f[COLLECTIONS_AT + 1] = 1;
        assert_ne!(games(&documents(&f).unwrap()), games(&old));
    }
}
