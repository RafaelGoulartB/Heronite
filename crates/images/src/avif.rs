//! AVIF: the container's primary picture and its alpha item (`avif-parse`),
//! each an AV1 frame decoded by rav1d (a Rust port of dav1d), turned from
//! YUV into RGB here. Rotation, mirroring and cropping properties of the
//! container are not applied.

use std::borrow::Cow;
use std::mem::MaybeUninit;
use std::ptr::NonNull;

use rav1d::include::dav1d::data::Dav1dData;
use rav1d::include::dav1d::dav1d::{Dav1dContext, Dav1dSettings};
use rav1d::include::dav1d::headers::{
    DAV1D_MC_BT2020_CL, DAV1D_MC_BT2020_NCL, DAV1D_MC_BT709, DAV1D_MC_FCC, DAV1D_MC_IDENTITY, DAV1D_MC_SMPTE240, DAV1D_PIXEL_LAYOUT_I400,
    DAV1D_PIXEL_LAYOUT_I420, DAV1D_PIXEL_LAYOUT_I422, DAV1D_PIXEL_LAYOUT_I444,
};
use rav1d::include::dav1d::picture::Dav1dPicture;
use rav1d::src::lib::{
    dav1d_close, dav1d_data_create, dav1d_data_unref, dav1d_default_settings, dav1d_get_picture, dav1d_open, dav1d_picture_unref,
    dav1d_send_data,
};

use crate::decode::{Channels, Raster, MAX_SOURCE_PIXELS};
use crate::error::{ImageError, Result};

/// Brands that make an ISO media file an AVIF: `avif` (a picture) and `avis`
/// (a sequence). `mif1` / `msf1` alone only say HEIF, which HEIC is too.
const BRANDS: [&[u8; 4]; 2] = [b"avif", b"avis"];

/// Whether `head` (a file's first bytes) is an AVIF: an ISO media file whose
/// `ftyp` box names an AVIF brand, as its major brand or a compatible one.
/// An MP4 video (`isom`, `mp42`) is not one.
pub fn is_avif(head: &[u8]) -> bool {
    if head.len() < 16 || &head[4..8] != b"ftyp" {
        return false;
    }
    // Size 0: the box runs to the end of the file.
    let size = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
    let end = if size == 0 { head.len() } else { size.min(head.len()) };
    if end < 16 {
        return false;
    }
    // Major brand, minor version, then the compatible brands.
    let brand = |b: &[u8; 4]| BRANDS.contains(&b);
    brand(head[8..12].try_into().unwrap()) || head[16..end].as_chunks::<4>().0.iter().any(brand)
}

fn failed(e: impl std::fmt::Display) -> ImageError {
    ImageError::Decode(format!("avif: {e}"))
}

/// Decode an AVIF (`bytes` passes [`is_avif`]) into straight-alpha RGBA when
/// it has an alpha item, else RGB.
pub(crate) fn decode(bytes: &[u8]) -> Result<Raster> {
    // The parser wants `avif` as the major brand. A file with another one
    // (`mif1`, or `avis` for a sequence) that lists `avif` among its
    // compatible brands still has a still primary picture: read that.
    let bytes = match bytes.get(8..12) {
        Some(b"avif") | None => Cow::Borrowed(bytes),
        Some(_) => {
            let mut b = bytes.to_vec();
            b[8..12].copy_from_slice(b"avif");
            Cow::Owned(b)
        }
    };
    let avif = avif_parse::read_avif(&mut &*bytes).map_err(failed)?;
    // The sequence header bounds every frame: refuse a bomb before any pixel
    // buffer exists.
    let meta = avif.primary_item_metadata().map_err(failed)?;
    let (mw, mh) = (meta.max_frame_width.get(), meta.max_frame_height.get());
    if u64::from(mw) * u64::from(mh) > MAX_SOURCE_PIXELS {
        return Err(ImageError::Decode(format!("image too large ({mw}x{mh})")));
    }
    let color = Picture::decode(&avif.primary_item)?;
    let (w, h) = color.size();
    let alpha = match &avif.alpha_item {
        Some(item) => {
            let alpha = Picture::decode(item)?;
            if alpha.size() != (w, h) {
                return Err(failed(format!("alpha is {:?}, picture {w}x{h}", alpha.size())));
            }
            Some(alpha)
        }
        None => None,
    };

    let ch = if alpha.is_some() { 4 } else { 3 };
    let mut data = vec![0u8; w as usize * h as usize * ch];
    color.write_rgb(&mut data, ch)?;
    let Some(alpha) = alpha else {
        return Ok(Raster { w, h, ch: Channels::Rgb, opaque: true, data });
    };
    let plane = alpha.plane(0)?;
    let range = Range::of(&alpha);
    let mut opaque = true;
    for (y, row) in data.chunks_exact_mut(w as usize * 4).enumerate() {
        for (x, px) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let a = to8(range.luma(plane.at(x, y)));
            px[3] = a;
            opaque &= a == 255;
            if avif.premultiplied_alpha && a < 255 {
                for c in &mut px[..3] {
                    *c = if a == 0 { 0 } else { ((u32::from(*c) * 255 + u32::from(a) / 2) / u32::from(a)).min(255) as u8 };
                }
            }
        }
    }
    Ok(Raster { w, h, ch: Channels::Rgba, opaque, data })
}

/// A decoded AV1 frame, owned (rav1d counts its references).
struct Picture(Dav1dPicture);

impl Drop for Picture {
    fn drop(&mut self) {
        // SAFETY: `self.0` is a picture rav1d filled in, or its default (empty)
        // value, and is unreferenced only here.
        unsafe { dav1d_picture_unref(Some(NonNull::from(&mut self.0))) };
    }
}

/// A rav1d decoder, closed on drop.
struct Decoder(Option<Dav1dContext>);

impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: the context comes from `dav1d_open` and is closed only here;
        // pictures it gave out stay valid after it is closed.
        unsafe { dav1d_close(Some(NonNull::from(&mut self.0))) };
    }
}

impl Decoder {
    fn open() -> Result<Self> {
        let mut settings = MaybeUninit::<Dav1dSettings>::uninit();
        // SAFETY: `dav1d_default_settings` writes every field of `settings`.
        let settings = unsafe {
            dav1d_default_settings(NonNull::from(&mut settings).cast());
            settings.assume_init_mut()
        };
        // One thread and one frame in flight: no hidden thread pool, and the
        // picture is out as soon as its data is in.
        settings.n_threads = 1;
        settings.max_frame_delay = 1;
        // Only the highest layer of a layered picture: the whole one.
        settings.all_layers = 0;
        settings.frame_size_limit = MAX_SOURCE_PIXELS as u32;
        let mut ctx = None;
        // SAFETY: both pointers are to live, initialised values.
        let res = unsafe { dav1d_open(Some(NonNull::from(&mut ctx)), Some(NonNull::from(settings))) };
        match ctx {
            Some(_) if res.0 == 0 => Ok(Self(ctx)),
            _ => Err(failed(format!("rav1d open failed ({})", res.0))),
        }
    }

    /// The next picture out, if one is ready.
    fn picture(&self) -> Option<Picture> {
        let mut pic = Picture(Dav1dPicture::default());
        // SAFETY: the context is open and `pic.0` is a live picture to write to.
        let res = unsafe { dav1d_get_picture(self.0, Some(NonNull::from(&mut pic.0))) };
        (res.0 == 0).then_some(pic)
    }
}

impl Picture {
    /// Decode one AVIF item (one AV1 temporal unit); a layered one yields a
    /// picture per layer, of which the last is the whole picture.
    fn decode(av1: &[u8]) -> Result<Self> {
        let dec = Decoder::open()?;
        let mut data = Dav1dData::default();
        // SAFETY: `data` is live; the buffer rav1d returns is `av1.len()` bytes.
        unsafe {
            let buf = dav1d_data_create(Some(NonNull::from(&mut data)), av1.len());
            let Some(buf) = NonNull::new(buf) else {
                return Err(failed("out of memory"));
            };
            std::ptr::copy_nonoverlapping(av1.as_ptr(), buf.as_ptr(), av1.len());
        }
        let mut last = None;
        let sent = loop {
            // SAFETY: the context is open and `data` is rav1d's own buffer.
            let res = unsafe { dav1d_send_data(dec.0, Some(NonNull::from(&mut data))) };
            let mut drained = false;
            while let Some(pic) = dec.picture() {
                last = Some(pic);
                drained = true;
            }
            if res.0 == 0 && data.sz == 0 {
                break Ok(());
            }
            // The decoder takes more only once a picture is out (or it broke).
            if res.0 != 0 && !drained {
                break Err(res.0);
            }
        };
        // SAFETY: `data` is rav1d's (empty once all of it was taken).
        unsafe { dav1d_data_unref(Some(NonNull::from(&mut data))) };
        let pic = last.or_else(|| dec.picture());
        match (pic, sent) {
            (Some(pic), _) => Ok(pic),
            (None, Err(code)) => Err(failed(format!("rav1d error {code}"))),
            (None, Ok(())) => Err(failed("no picture decoded")),
        }
    }

    fn size(&self) -> (u32, u32) {
        (self.0.p.w.max(0) as u32, self.0.p.h.max(0) as u32)
    }

    /// `plane`: 0 luma, 1 and 2 chroma.
    fn plane(&self, plane: usize) -> Result<Plane<'_>> {
        let wide = self.0.p.bpc > 8;
        let (sx, sy) = match (plane, self.0.p.layout) {
            (0, _) | (_, DAV1D_PIXEL_LAYOUT_I444) => (0, 0),
            (_, DAV1D_PIXEL_LAYOUT_I422) => (1, 0),
            (_, DAV1D_PIXEL_LAYOUT_I420) => (1, 1),
            _ => return Err(failed("no chroma")),
        };
        let (w, h) = self.size();
        let (w, h) = ((w as usize + sx) >> sx, (h as usize + sy) >> sy);
        let ptr = self.0.data[plane].ok_or_else(|| failed("missing plane"))?;
        // One stride for luma, one shared by both chroma planes, in bytes.
        let stride = self.0.stride[usize::from(plane != 0)];
        let stride = usize::try_from(stride).map_err(|_| failed("negative stride"))?;
        if w == 0 || h == 0 || stride < w << usize::from(wide) {
            return Err(failed("bad plane"));
        }
        // SAFETY: rav1d allocates whole rows, `stride` bytes each, for every
        // row of the plane, and the picture outlives the borrow.
        let bytes = unsafe { std::slice::from_raw_parts(ptr.as_ptr().cast::<u8>(), stride * h) };
        Ok(Plane { bytes, stride, wide, sx, sy })
    }

    /// The colour matrix from the AV1 sequence header (BT.601 when it says none).
    fn matrix(&self) -> Matrix {
        // SAFETY: the header lives as long as the picture holds its reference.
        let mtrx = self.0.seq_hdr.map(|h| unsafe { h.as_ref() }.mtrx);
        let (kr, kb) = match mtrx {
            Some(DAV1D_MC_IDENTITY) => return Matrix::Identity,
            Some(DAV1D_MC_BT709) => (0.2126, 0.0722),
            Some(DAV1D_MC_FCC) => (0.30, 0.11),
            Some(DAV1D_MC_SMPTE240) => (0.212, 0.087),
            Some(DAV1D_MC_BT2020_NCL | DAV1D_MC_BT2020_CL) => (0.2627, 0.0593),
            _ => (0.299, 0.114),
        };
        Matrix::Ycc { kr, kb }
    }

    /// Writes the picture as RGB into `out`, `ch` bytes a pixel (3 or 4, the
    /// fourth left alone).
    fn write_rgb(&self, out: &mut [u8], ch: usize) -> Result<()> {
        let (w, _) = self.size();
        let range = Range::of(self);
        let luma = self.plane(0)?;
        let chroma = if self.0.p.layout == DAV1D_PIXEL_LAYOUT_I400 { None } else { Some((self.plane(1)?, self.plane(2)?)) };
        let matrix = self.matrix();
        for (y, row) in out.chunks_exact_mut(w as usize * ch).enumerate() {
            for (x, px) in row.chunks_exact_mut(ch).enumerate() {
                let ey = luma.at(x, y);
                let rgb = match (&chroma, matrix) {
                    (None, _) => [range.luma(ey); 3],
                    (Some((u, v)), Matrix::Identity) => [range.luma(v.at(x, y)), range.luma(ey), range.luma(u.at(x, y))],
                    (Some((u, v)), Matrix::Ycc { kr, kb }) => {
                        let (ey, pb, pr) = (range.luma(ey), range.chroma(u.at(x, y)), range.chroma(v.at(x, y)));
                        let r = ey + 2.0 * (1.0 - kr) * pr;
                        let b = ey + 2.0 * (1.0 - kb) * pb;
                        [r, (ey - kr * r - kb * b) / (1.0 - kr - kb), b]
                    }
                };
                for (o, c) in px.iter_mut().zip(rgb) {
                    *o = to8(c);
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum Matrix {
    /// GBR: luma holds green, the chroma planes blue and red (lossless AVIF).
    Identity,
    Ycc {
        kr: f32,
        kb: f32,
    },
}

/// One plane's samples; chroma ones are subsampled by `sx` / `sy` (shifts).
struct Plane<'a> {
    bytes: &'a [u8],
    stride: usize,
    /// Two bytes a sample (10 and 12 bits), native-endian.
    wide: bool,
    sx: usize,
    sy: usize,
}

impl Plane<'_> {
    /// The sample under picture pixel `(x, y)` (nearest for chroma).
    fn at(&self, x: usize, y: usize) -> u32 {
        let (x, y) = (x >> self.sx, y >> self.sy);
        if self.wide {
            let i = y * self.stride + x * 2;
            u32::from(u16::from_ne_bytes([self.bytes[i], self.bytes[i + 1]]))
        } else {
            u32::from(self.bytes[y * self.stride + x])
        }
    }
}

/// Bit depth and range of a picture's samples, to map them onto `0.0..=1.0`
/// (chroma onto `-0.5..=0.5`).
#[derive(Clone, Copy)]
struct Range {
    /// `2^(depth - 8)`: the codes of limited range scale with the depth.
    scale: f32,
    full: bool,
}

impl Range {
    fn of(pic: &Picture) -> Self {
        // SAFETY: as in `Picture::matrix`.
        let full = pic.0.seq_hdr.is_some_and(|h| unsafe { h.as_ref() }.color_range != 0);
        Self { scale: (1u32 << (pic.0.p.bpc.clamp(8, 16) - 8)) as f32, full }
    }

    fn max(self) -> f32 {
        256.0 * self.scale - 1.0
    }

    fn luma(self, v: u32) -> f32 {
        if self.full {
            v as f32 / self.max()
        } else {
            (v as f32 - 16.0 * self.scale) / (219.0 * self.scale)
        }
    }

    fn chroma(self, v: u32) -> f32 {
        let mid = 128.0 * self.scale;
        if self.full {
            (v as f32 - mid) / self.max()
        } else {
            (v as f32 - mid) / (224.0 * self.scale)
        }
    }
}

fn to8(c: f32) -> u8 {
    (c.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

/// Real AVIF files made with `avifenc` (libavif): `alpha-4x3.avif` lossless
/// (`-l`, so 4:4:4 GBR), the others lossy 4:2:0 of a 6x4 picture whose left
/// half is (200, 40, 40) and right half (40, 40, 200).
#[cfg(test)]
pub(crate) mod fixtures {
    pub(crate) const ALPHA_4X3: &[u8] = include_bytes!("../tests/fixtures/alpha-4x3.avif");
    pub(crate) const OPAQUE_6X4: &[u8] = include_bytes!("../tests/fixtures/opaque-6x4.avif");
    pub(crate) const OPAQUE_10BIT_6X4: &[u8] = include_bytes!("../tests/fixtures/opaque-10bit-6x4.avif");

    /// The source pixels of [`ALPHA_4X3`], row by row.
    pub(crate) const ALPHA_4X3_PIXELS: [[u8; 4]; 12] = [
        [255, 0, 0, 255],
        [0, 255, 0, 255],
        [0, 0, 255, 255],
        [255, 255, 255, 255],
        [10, 20, 30, 255],
        [200, 100, 50, 128],
        [0, 0, 0, 0],
        [128, 128, 128, 255],
        [1, 2, 3, 255],
        [250, 240, 230, 255],
        [60, 70, 80, 64],
        [90, 180, 45, 255],
    ];
}

#[cfg(test)]
mod tests {
    use super::fixtures::*;
    use super::*;

    #[test]
    fn avif_brands_are_told_from_videos() {
        assert!(is_avif(ALPHA_4X3));
        assert!(is_avif(OPAQUE_6X4));
        // HEIF's generic major brand, AVIF only among the compatible ones.
        let mut mif1 = b"\0\0\0\x18ftypmif1\0\0\0\0miafavif".to_vec();
        assert!(is_avif(&mif1));
        mif1[20..24].copy_from_slice(b"heic");
        assert!(!is_avif(&mif1), "a HEIC");
        assert!(!is_avif(b"\0\0\0\x18ftypisom\0\0\x02\0isomiso2"), "an MP4");
        assert!(!is_avif(b"\0\0\0\x14ftypmp42\0\0\0\0mp42"));
        // A brand past the box's own size belongs to the next box.
        assert!(!is_avif(b"\0\0\0\x10ftypmif1\0\0\0\0avif"));
        assert!(!is_avif(b"\0\0\0\x0cftyp"));
        assert!(!is_avif(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"));
        assert!(crate::decode::sniff(ALPHA_4X3));
        assert!(!crate::decode::sniff(b"\0\0\0\x18ftypisom\0\0\x02\0isomiso2"));
    }

    #[test]
    fn lossless_rgba_decodes_exactly() {
        let r = decode(ALPHA_4X3).unwrap();
        assert_eq!((r.w, r.h, r.ch), (4, 3, Channels::Rgba));
        assert!(!r.opaque);
        assert_eq!(r.data.as_chunks::<4>().0, ALPHA_4X3_PIXELS);
    }

    #[test]
    fn lossy_yuv420_decodes_to_rgb() {
        for (bytes, depth) in [(OPAQUE_6X4, 8), (OPAQUE_10BIT_6X4, 10)] {
            let r = decode(bytes).unwrap();
            assert_eq!((r.w, r.h, r.ch, r.opaque), (6, 4, Channels::Rgb, true), "{depth} bits");
            let px = r.data.as_chunks::<3>().0;
            // Red on the left, blue on the right; lossy, so close enough.
            for (got, want) in [(px[0], [200, 40, 40]), (px[5], [40, 40, 200]), (px[23], [40, 40, 200])] {
                let off = got.iter().zip(want).map(|(&g, w)| (i32::from(g) - w).abs()).max().unwrap();
                assert!(off <= 12, "{depth} bits: {got:?} vs {want:?}");
            }
        }
    }

    #[test]
    fn another_major_brand_with_avif_compatible_decodes() {
        // `alpha-4x3.avif`'s compatible brands are `avif mif1 miaf MA1B`.
        for major in [b"mif1", b"avis"] {
            let mut bytes = ALPHA_4X3.to_vec();
            bytes[8..12].copy_from_slice(major);
            assert!(is_avif(&bytes));
            assert_eq!(decode(&bytes).unwrap().data.as_chunks::<4>().0, ALPHA_4X3_PIXELS);
        }
    }

    #[test]
    fn broken_avif_is_an_error() {
        assert!(decode(&ALPHA_4X3[..ALPHA_4X3.len() - 40]).is_err());
        assert!(decode(b"\0\0\0\x18ftypavif\0\0\0\0avifmif1").is_err());
    }
}
