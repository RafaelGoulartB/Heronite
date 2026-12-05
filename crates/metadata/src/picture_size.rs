//! A picture's size from its first bytes, without the rest: what a source
//! whose database gives no sizes (LaunchBox) reads to learn the shape of
//! its box art, and what the Metadata dialog shows of each picture. PNG
//! says it in its first 24 bytes, WebP in its first 30; a JPEG in its frame
//! header, after the metadata segments (EXIF, ICC, a Photoshop thumbnail),
//! usually within the first 16 KB; an AVIF in the `ispe` property of its
//! primary item, in the `meta` box that comes before its pixels. The size
//! decides the cover family box art belongs to ([`family_of`]).

use std::io::Read;
use std::path::Path;
use std::time::Duration;

use anyhow::Result;
use heronite_data::cover_family::CoverFamily;

use crate::http::{Http, APP_UA};

/// The most of a picture read to learn its size.
pub const HEAD_MAX: usize = 512 * 1024;
/// How long reading a picture's size over the network may take.
const HEAD_TIMEOUT: Duration = Duration::from_secs(10);

/// Width / height below which box art is a tall cover and up to which it
/// is a square one; above [`WIDE_FROM`] it is wide. The middles (in the
/// ratio) of 2:3..5:7 and 1:1, and of 1:1 and 16:9.
const SQUARE_FROM: f32 = 0.85;
const WIDE_FROM: f32 = 1.33;

/// The cover family a picture of `width` x `height` belongs to.
pub fn family_of(width: u32, height: u32) -> CoverFamily {
    let ratio = width as f32 / height.max(1) as f32;
    if ratio < SQUARE_FROM {
        CoverFamily::Tall
    } else if ratio < WIDE_FROM {
        CoverFamily::Square
    } else {
        CoverFamily::Wide
    }
}

/// A size as the dialogs caption a picture: `1920 × 1080`. `None` when
/// either side is 0, which is how the sources say "unknown": nothing is
/// shown rather than a guess.
pub fn resolution_label(width: u32, height: u32) -> Option<String> {
    (width > 0 && height > 0).then(|| format!("{width} \u{d7} {height}"))
}

/// What the bytes read so far say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Head {
    /// Width and height, in pixels.
    Size(u32, u32),
    /// A picture whose size comes later: read on.
    More,
    /// Not a PNG, JPEG, WebP or AVIF, or a broken one: no use reading on.
    Unknown,
}

const PNG: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

/// The size of the picture at `url`, from the first bytes of the answer
/// (read until [`read_head`] knows, at most [`HEAD_MAX`]; the rest is
/// dropped, for servers that ignore `Range`). `Err`: no answer, or one to
/// ask again (a server error, a timeout, too many requests); `Ok(None)`:
/// no picture whose size can be read there (gone, refused, not a picture).
pub fn fetch_size(http: &Http, url: &str) -> Result<Option<(u32, u32)>> {
    let r = http.get(url).header("User-Agent", APP_UA).timeout(HEAD_TIMEOUT).send_head(HEAD_MAX, |head| read_head(head) != Head::More)?;
    match r.status {
        _ if r.ok() => Ok(picture_size(&r.body)),
        408 | 429 | 500.. => anyhow::bail!("HTTP {}", r.status),
        _ => Ok(None),
    }
}

/// The size of the picture in the file `path`, from its first bytes.
pub fn file_size(path: &Path) -> Option<(u32, u32)> {
    let mut head = Vec::new();
    std::fs::File::open(path).ok()?.take(HEAD_MAX as u64).read_to_end(&mut head).ok()?;
    picture_size(&head)
}

/// What `head` (a file's first bytes) says of its size.
pub fn read_head(head: &[u8]) -> Head {
    if head.starts_with(&[0xff, 0xd8]) {
        return jpeg(head);
    }
    if head.starts_with(&PNG) {
        return png(head);
    }
    if head.starts_with(b"RIFF") {
        return webp(head);
    }
    if head.len() >= 8 && &head[4..8] == b"ftyp" {
        return avif(head);
    }
    // An `ftyp` box's size is small: its first bytes are 0.
    let iso = head.len() < 8 && head.iter().take(2).all(|&b| b == 0) && b"ftyp".starts_with(head.get(4..).unwrap_or_default());
    if PNG.starts_with(head) || b"RIFF".starts_with(head) || head == [0xff] || iso {
        Head::More
    } else {
        Head::Unknown
    }
}

/// [`read_head`]'s size, when it has one.
pub fn picture_size(head: &[u8]) -> Option<(u32, u32)> {
    match read_head(head) {
        Head::Size(w, h) => Some((w, h)),
        _ => None,
    }
}

fn be32(b: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn be16(b: &[u8], at: usize) -> u32 {
    u32::from(u16::from_be_bytes([b[at], b[at + 1]]))
}

fn sized(w: u32, h: u32) -> Head {
    if w > 0 && h > 0 {
        Head::Size(w, h)
    } else {
        Head::Unknown
    }
}

/// The `IHDR` chunk comes first.
fn png(head: &[u8]) -> Head {
    if head.len() < 24 {
        return Head::More;
    }
    if &head[12..16] != b"IHDR" {
        return Head::Unknown;
    }
    sized(be32(head, 16), be32(head, 20))
}

/// A RIFF file of WebP: its first chunk says the size, each kind its way
/// (`VP8X` the canvas, `VP8L` a lossless frame, `VP8 ` a lossy one).
fn webp(head: &[u8]) -> Head {
    if head.len() < 16 {
        return Head::More;
    }
    if &head[8..12] != b"WEBP" {
        return Head::Unknown;
    }
    let le24 = |at: usize| u32::from_le_bytes([head[at], head[at + 1], head[at + 2], 0]);
    match &head[12..16] {
        b"VP8X" if head.len() >= 30 => sized(le24(24) + 1, le24(27) + 1),
        b"VP8L" if head.len() >= 25 => {
            if head[20] != 0x2f {
                return Head::Unknown;
            }
            let bits = u32::from_le_bytes([head[21], head[22], head[23], head[24]]);
            sized((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1)
        }
        b"VP8 " if head.len() >= 30 => {
            if head[23..26] != [0x9d, 0x01, 0x2a] {
                return Head::Unknown;
            }
            let le16 = |at: usize| u32::from(u16::from_le_bytes([head[at], head[at + 1]])) & 0x3fff;
            sized(le16(26), le16(28))
        }
        b"VP8X" | b"VP8L" | b"VP8 " => Head::More,
        _ => Head::Unknown,
    }
}

/// ISO media boxes one after the other: `(type, body)`, or `Err` for one
/// cut short (`More`) or broken (`Unknown`), after which there are no more.
struct Boxes<'a>(&'a [u8]);

impl<'a> Iterator for Boxes<'a> {
    type Item = Result<(&'a [u8], &'a [u8]), Head>;

    fn next(&mut self) -> Option<Self::Item> {
        let b = std::mem::take(&mut self.0);
        if b.is_empty() {
            return None;
        }
        if b.len() < 8 {
            return Some(Err(Head::More));
        }
        // Size 1: a 64-bit size follows the type; 0: the box runs to the end.
        let (start, size) = match be32(b, 0) {
            0 => (8, b.len()),
            1 if b.len() < 16 => return Some(Err(Head::More)),
            1 => (16, usize::try_from(u64::from_be_bytes(b[8..16].try_into().unwrap())).unwrap_or(usize::MAX)),
            size => (8, size as usize),
        };
        if size < start {
            return Some(Err(Head::Unknown));
        }
        if size > b.len() {
            return Some(Err(Head::More));
        }
        self.0 = &b[size..];
        Some(Ok((&b[4..8], &b[start..size])))
    }
}

/// The body of the first box of type `kind` among the boxes of `b`.
fn find_box<'a>(b: &'a [u8], kind: &[u8; 4]) -> Result<&'a [u8], Head> {
    for found in Boxes(b) {
        let (t, body) = found?;
        if t == kind {
            return Ok(body);
        }
    }
    Err(Head::Unknown)
}

fn be32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn be16_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from(u16::from_be_bytes(b.get(at..at + 2)?.try_into().ok()?)))
}

/// An AVIF (HEIF of AV1): the `meta` box names the primary item (`pitm`)
/// and, in `iprp`, its properties (`ipma`, indices into `ipco`), among them
/// its size (`ispe`). Any other ISO media file (an MP4) is `Unknown`.
fn avif(head: &[u8]) -> Head {
    let ftyp_size = be32(head, 0) as usize;
    if head.len() < ftyp_size.max(16) {
        return Head::More;
    }
    if !heronite_images::is_avif(head) {
        return Head::Unknown;
    }
    // A box cut short at the top is read on; one inside the `meta` box read
    // whole is broken.
    let meta = match find_box(head, b"meta") {
        Ok(meta) => meta,
        Err(more_or_not) => return more_or_not,
    };
    let size = (|| {
        // `meta`, `pitm` and `ipma` are full boxes: a version byte and 24 bits of flags first.
        let meta = meta.get(4..)?;
        let pitm = find_box(meta, b"pitm").ok()?;
        let primary = if *pitm.first()? == 0 { be16_at(pitm, 4)? } else { be32_at(pitm, 4)? };
        let iprp = find_box(meta, b"iprp").ok()?;
        let ipco = find_box(iprp, b"ipco").ok()?;
        let ipma = find_box(iprp, b"ipma").ok()?;
        let (version, wide) = (*ipma.first()?, ipma.get(3)? & 1 != 0);
        let mut at = 8;
        for _ in 0..be32_at(ipma, 4)? {
            let item = if version == 0 { be16_at(ipma, at)? } else { be32_at(ipma, at)? };
            at += if version == 0 { 2 } else { 4 };
            let n = usize::from(*ipma.get(at)?);
            at += 1;
            let width = if wide { 2 } else { 1 };
            let props = ipma.get(at..at + n * width)?;
            at += n * width;
            if item != primary {
                continue;
            }
            // Each: an "essential" bit, then the index (from 1) in `ipco`.
            for p in props.chunks_exact(width) {
                let index = if wide { be16_at(p, 0)? & 0x7fff } else { u32::from(p[0] & 0x7f) } as usize;
                let Some(Ok((kind, body))) = index.checked_sub(1).and_then(|i| Boxes(ipco).nth(i)) else { continue };
                if kind == b"ispe" {
                    return Some((be32_at(body, 4)?, be32_at(body, 8)?));
                }
            }
            return None;
        }
        None
    })();
    size.map_or(Head::Unknown, |(w, h)| sized(w, h))
}

/// The segments one after the other until a frame header (`SOF0`..`SOF15`
/// but the three markers among them that are not frames).
fn jpeg(head: &[u8]) -> Head {
    let mut at = 2;
    loop {
        // A marker may be padded with any number of 0xFF.
        while at + 1 < head.len() && head[at] == 0xff && head[at + 1] == 0xff {
            at += 1;
        }
        match head.get(at) {
            None => return Head::More,
            Some(0xff) => {}
            Some(_) => return Head::Unknown,
        }
        if at + 4 > head.len() {
            return Head::More;
        }
        let marker = head[at + 1];
        match marker {
            // Markers without a length.
            0x01 | 0xd0..=0xd7 => {
                at += 2;
                continue;
            }
            // The image data or its end before any frame header.
            0xd9 | 0xda => return Head::Unknown,
            0xc0..=0xcf if !matches!(marker, 0xc4 | 0xc8 | 0xcc) => {
                if at + 9 > head.len() {
                    return Head::More;
                }
                return sized(be16(head, at + 7), be16(head, at + 5));
            }
            _ => {}
        }
        let len = be16(head, at + 2) as usize;
        if len < 2 {
            return Head::Unknown;
        }
        at += 2 + len;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_of(w: u32, h: u32) -> Vec<u8> {
        let mut b = PNG.to_vec();
        b.extend([0, 0, 0, 13]);
        b.extend(b"IHDR");
        b.extend(w.to_be_bytes());
        b.extend(h.to_be_bytes());
        b.extend([8, 2, 0, 0, 0]);
        b
    }

    /// A JPEG start: an APP1 segment of `app_len` bytes, then a frame header.
    fn jpeg_of(w: u16, h: u16, app_len: u16, frame: u8) -> Vec<u8> {
        let mut b = vec![0xff, 0xd8, 0xff, 0xe1];
        b.extend(app_len.to_be_bytes());
        b.extend(vec![0u8; app_len as usize - 2]);
        b.extend([0xff, 0xff, 0xff, 0xdb, 0x00, 0x04, 0x00, 0x00]); // padding, then a DQT of nothing
        b.extend([0xff, frame, 0x00, 0x11, 0x08]);
        b.extend(h.to_be_bytes());
        b.extend(w.to_be_bytes());
        b.extend([3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);
        b
    }

    #[test]
    fn png_sizes() {
        assert_eq!(picture_size(&png_of(1024, 1024)), Some((1024, 1024)));
        assert_eq!(read_head(&png_of(2460, 1716)[..20]), Head::More);
        assert_eq!(read_head(&png_of(10, 10)[..3]), Head::More);
        assert_eq!(read_head(&png_of(0, 10)), Head::Unknown);
    }

    #[test]
    fn jpeg_sizes_after_the_metadata() {
        let big = jpeg_of(4209, 2937, 15_000, 0xc0);
        assert_eq!(picture_size(&big), Some((4209, 2937)));
        assert_eq!(picture_size(&jpeg_of(1280, 2302, 40, 0xc2)), Some((1280, 2302)), "progressive");
        let frame = big.len() - 19;
        assert_eq!(big[frame..frame + 2], [0xff, 0xc0]);
        for cut in [0, 1, 2, 3, 100, 15_000, frame + 8] {
            assert_eq!(read_head(&big[..cut]), Head::More, "cut at {cut}");
        }
        // A DHT (0xC4) is no frame: its length is skipped like any segment's.
        let mut dht = vec![0xff, 0xd8, 0xff, 0xc4, 0x00, 0x04, 0x00, 0x00];
        dht.extend(&jpeg_of(300, 200, 10, 0xc0)[2..]);
        assert_eq!(picture_size(&dht), Some((300, 200)));
    }

    fn webp_of(chunk: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut b = b"RIFF\0\0\0\0WEBP".to_vec();
        b.extend(chunk);
        b.extend((data.len() as u32).to_le_bytes());
        b.extend(data);
        b
    }

    #[test]
    fn webp_sizes() {
        // VP8X: flags, then the canvas size minus one, 24 bits each.
        let x = webp_of(b"VP8X", &[0, 0, 0, 0, 0xff, 0x01, 0x00, 0xd6, 0x00, 0x00]);
        assert_eq!(picture_size(&x), Some((512, 215)));
        // VP8L: the signature, then 14 bits of width minus one and of height minus one.
        let (w, h) = (920u32 - 1, 430u32 - 1);
        let bits = w | (h << 14);
        let mut l = vec![0x2f];
        l.extend(bits.to_le_bytes());
        assert_eq!(picture_size(&webp_of(b"VP8L", &l)), Some((920, 430)));
        // VP8: a frame tag, the start code, then width and height.
        let mut v = vec![0x10, 0x02, 0x00, 0x9d, 0x01, 0x2a];
        v.extend(600u16.to_le_bytes());
        v.extend(900u16.to_le_bytes());
        assert_eq!(picture_size(&webp_of(b"VP8 ", &v)), Some((600, 900)));
        assert_eq!(read_head(&x[..20]), Head::More);
        assert_eq!(read_head(b"RIF"), Head::More);
        assert_eq!(read_head(b"RIFF\0\0\0\0WAVEfmt "), Head::Unknown, "a RIFF of sound");
    }

    #[test]
    fn avif_sizes_from_the_primary_items_ispe() {
        let lossless = include_bytes!("../../images/tests/fixtures/alpha-4x3.avif");
        let lossy = include_bytes!("../../images/tests/fixtures/opaque-6x4.avif");
        assert_eq!(picture_size(lossless), Some((4, 3)), "its alpha item has an ispe too");
        assert_eq!(picture_size(lossy), Some((6, 4)));
        // Cut anywhere before the end of `meta`: read on.
        let meta_end = 32 + be32(lossy, 32) as usize;
        for cut in [0, 2, 5, 8, 20, 31, 40, meta_end - 1] {
            assert_eq!(read_head(&lossy[..cut]), Head::More, "cut at {cut}");
        }
        assert_eq!(picture_size(&lossy[..meta_end]), Some((6, 4)));
        assert_eq!(read_head(b"\0\0\0\x18ftypisom\0\0\x02\0isomiso2\0\0\0\x08free"), Head::Unknown, "an MP4");
        // A `meta` box with a primary item but no properties.
        let mut broken = lossy[..32].to_vec();
        broken.extend(b"\0\0\0\x1ameta\0\0\0\0\0\0\0\x0epitm\0\0\0\0\0\x01");
        assert_eq!(read_head(&broken), Head::Unknown);
    }

    #[test]
    fn a_file_reads_its_start_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cover.png");
        let mut bytes = png_of(600, 900);
        bytes.extend(vec![0u8; HEAD_MAX * 2]);
        std::fs::write(&path, bytes).unwrap();
        assert_eq!(file_size(&path), Some((600, 900)));
        assert_eq!(file_size(&dir.path().join("missing.png")), None);
    }

    #[test]
    fn a_resolution_reads_as_width_by_height() {
        assert_eq!(resolution_label(1920, 1080).as_deref(), Some("1920 \u{d7} 1080"));
        assert_eq!(resolution_label(600, 900).as_deref(), Some("600 \u{d7} 900"));
        assert_eq!(resolution_label(0, 1080), None);
        assert_eq!(resolution_label(1920, 0), None);
        assert_eq!(resolution_label(0, 0), None);
    }

    #[test]
    fn anything_else_is_unknown() {
        assert_eq!(read_head(b"<html>busy</html>"), Head::Unknown);
        assert_eq!(read_head(b"GIF89a\x10\x00"), Head::Unknown);
        assert_eq!(read_head(&[0xff, 0xd8, 0xff, 0xda, 0x00, 0x04, 0, 0]), Head::Unknown, "image data before a frame");
        assert_eq!(read_head(&[0xff, 0xd8, 0x00, 0x00, 0x00]), Head::Unknown);
        assert_eq!(read_head(&[0xff, 0xd8, 0xff, 0xe0, 0x00, 0x01, 0, 0]), Head::Unknown, "a length below its own");
    }
}
