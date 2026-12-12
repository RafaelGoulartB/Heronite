//! Physical media in a prominent logo slot. Both originals stay separate.
//! All file access, hashing, resizing and blending here belongs on a worker.

use crate::decode::{Channels, Raster};
use crate::{cache_path, fetch, geometry::fit_size, resize, thumbs, Decoded, ImageError, ImageRef, Opts, Result, Variant};
use image::{imageops, RgbaImage};
use sha2::{Digest, Sha256};

const LAYOUT_VERSION: u8 = 2;
const MAX_CANDIDATES: usize = 4;

/// Compose the exact displayed (possibly inked) foreground with the first
/// usable transparent physical image. An error leaves the ordinary logo in
/// place. Decoded uses straight-alpha BGRA throughout, including blending.
pub fn compose_physical_logo(logo: &Decoded, media: &[ImageRef], width: u32, height: u32, opts: &Opts) -> Result<Decoded> {
    compose_physical_logo_while(logo, media, width, height, opts, &|| true).map(|art| art.pixels)
}

/// The physical original observed by the worker. A changed fingerprint after
/// the read also catches a concurrent replacement while decoding.
pub struct PhysicalLogo {
    pub pixels: Decoded,
    pub media: ImageRef,
    pub identity: String,
}

/// As [`compose_physical_logo`], cancelling between candidates and after
/// network I/O when the user leaves the console or switches this feature off.
pub fn compose_physical_logo_while(
    logo: &Decoded,
    media: &[ImageRef],
    width: u32,
    height: u32,
    opts: &Opts,
    active: &dyn Fn() -> bool,
) -> Result<PhysicalLogo> {
    if !active() {
        return Err(ImageError::NoCandidates);
    }
    if width < 2 || height == 0 || logo.width == 0 || logo.height == 0 {
        return Err(ImageError::Decode("empty physical logo slot".into()));
    }
    let (width, height) = fit_size(width, height, 4096, 1536);
    if width < 2 || u64::from(logo.width) * u64::from(logo.height) != (logo.bgra.len() / 4) as u64 || !logo.bgra.len().is_multiple_of(4) {
        return Err(ImageError::Decode("invalid physical logo dimensions".into()));
    }
    let mut hash = Sha256::new();
    hash.update(logo.width.to_le_bytes());
    hash.update(logo.height.to_le_bytes());
    hash.update(&logo.bgra);
    let foreground = fetch::hex(&hash.finalize());
    let mut errors = Vec::new();
    for source in media.iter().take(MAX_CANDIDATES) {
        if !active() {
            return Err(ImageError::NoCandidates);
        }
        match with_media(logo, &foreground, source, width, height, opts, active) {
            Ok((pixels, identity)) => return Ok(PhysicalLogo { pixels, media: source.clone(), identity }),
            Err(error) => errors.push(error.to_string()),
        }
    }
    Err(ImageError::AllFailed(errors))
}

fn with_media(
    logo: &Decoded,
    foreground: &str,
    source: &ImageRef,
    width: u32,
    height: u32,
    opts: &Opts,
    active: &dyn Fn() -> bool,
) -> Result<(Decoded, String)> {
    // Read a downloaded original as a file so replacing it under the same
    // URL also changes its thumbnail and composite identity.
    let fetch = |url: &str, observed: Option<&str>| {
        fetch_candidate(url, opts, || {
            fetch::cache_physical(url, observed, opts, |bytes| {
                if !active() {
                    return Err(ImageError::NoCandidates);
                }
                decode_media(bytes)
            })
        })
    };
    let mut downloaded = None;
    let path = match source {
        ImageRef::Url(url) => {
            let path = cache_path(&opts.images_cache_dir, url);
            if !path.is_file() {
                downloaded = fetch(url, None)?;
            }
            path
        }
        _ => source.local_path().ok_or(ImageError::NoCandidates)?,
    };
    if !active() {
        return Err(ImageError::NoCandidates);
    }
    let file = ImageRef::File(path.clone());
    let mut identity = thumbs::source_identity(&file).ok_or(ImageError::NoCandidates)?;
    let key_for = |identity: &str| {
        let pair = format!("physical-{LAYOUT_VERSION}:{foreground}:{identity}");
        thumbs::thumb_key(&pair, Variant::Fit { ink: None }, width, height, opts)
    };
    let mut key = key_for(&identity);
    if let Some(hit) = opts.thumbs_dir.as_ref().and_then(|dir| thumbs::read(dir, &key)) {
        return Ok((hit, identity));
    }

    let media_width = (width * 44 / 100).max(1);
    let media_height = (height * 94 / 100).max(1);
    let load = || {
        use std::io::Read;
        let mut bytes = Vec::new();
        std::fs::File::open(&path)?.take(opts.max_download_bytes.saturating_add(1)).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > opts.max_download_bytes {
            return Err(ImageError::Decode("physical artwork exceeds the download limit".into()));
        }
        decode_media(&bytes)
    };
    let physical = match downloaded.map_or_else(load, Ok) {
        Ok(decoded) => decoded,
        Err(error) => {
            let ImageRef::Url(url) = source else { return Err(error) };
            // An opaque scan or a blank cutout is unsuitable, not corrupt.
            if !opts.allow_network || !active() || !matches!(error, ImageError::Decode(_)) {
                return Err(error);
            }
            let replacement = fetch(url, Some(&identity))?;
            if !active() {
                return Err(ImageError::NoCandidates);
            }
            identity = thumbs::source_identity(&file).ok_or(ImageError::NoCandidates)?;
            key = key_for(&identity);
            replacement.map_or_else(load, Ok)?
        }
    };
    if !active() {
        return Err(ImageError::NoCandidates);
    }
    // Check transparency and remove empty margins at source resolution: a
    // tiny slot can resample all of a cartridge's clear edge into its outline.
    let mut media = fit_visible(physical, media_width, media_height, opts)?;
    crate::fx::swap_rb(&mut media);
    let original =
        RgbaImage::from_raw(logo.width, logo.height, logo.bgra.clone()).ok_or_else(|| ImageError::Decode("invalid logo".into()))?;
    let max_logo_width = width - media.width() + media.width() / 5;
    let front = fit_visible(original, max_logo_width, height, opts)?;
    if !active() {
        return Err(ImageError::NoCandidates);
    }
    let (lw, lh) = front.dimensions();
    let media_x = lw - lw.min(media.width()) / 5;
    let union_height = lh.max(media.height());
    let mut result = RgbaImage::new(media_x + media.width(), union_height);
    imageops::replace(&mut result, &media, media_x.into(), ((union_height - media.height()) / 2).into());
    over(&mut result, &front, (union_height - lh) / 2);
    let (width, height) = result.dimensions();
    let result = Decoded { width, height, bgra: result.into_raw() };
    if let Some(dir) = &opts.thumbs_dir {
        if let Err(error) = thumbs::write(dir, &key, &result, opts.thumb_compression) {
            log::debug!("could not cache physical logo: {error}");
        }
    }
    Ok((result, identity))
}

/// A catalog suffix alone does not imply a supported or usable cutout.
/// Bound decoded dimensions before allocating the full raster.
fn decode_media(bytes: &[u8]) -> Result<RgbaImage> {
    let fmt = image::guess_format(bytes).map_err(|e| ImageError::Decode(e.to_string()))?;
    if !matches!(fmt, image::ImageFormat::Png | image::ImageFormat::WebP) {
        return Err(ImageError::NotAnImage("physical art must be PNG or WebP".into()));
    }
    let (w, h) = image::ImageReader::with_format(std::io::Cursor::new(bytes), fmt)
        .into_dimensions()
        .map_err(|e| ImageError::Decode(e.to_string()))?;
    if w == 0 || h == 0 || w.max(h) > 8192 || u64::from(w) * u64::from(h) > 32_000_000 {
        return Err(ImageError::NotAnImage("physical artwork dimensions out of bounds".into()));
    }
    let decoded = crate::decode::decode(bytes, w, h, false)?;
    if decoded.opaque || decoded.ch != Channels::Rgba {
        return Err(ImageError::NotAnImage("physical artwork is opaque".into()));
    }
    let image =
        RgbaImage::from_raw(decoded.w, decoded.h, decoded.data).ok_or_else(|| ImageError::Decode("invalid physical artwork".into()))?;
    if !has_clear_edge(&image) || !image.pixels().any(|pixel| pixel[3] != 0) {
        return Err(ImageError::NotAnImage("physical artwork has no usable cutout".into()));
    }
    Ok(image)
}

/// Straight-alpha source-over, with integer rounding. In particular an opaque
/// background remains exactly opaque beneath a translucent letter or shadow.
fn over(background: &mut RgbaImage, foreground: &RgbaImage, top: u32) {
    for (x, y, front) in foreground.enumerate_pixels() {
        let a = u32::from(front[3]);
        if a == 0 {
            continue;
        }
        let back = &mut background[(x, top + y)];
        if a == 255 || back[3] == 0 {
            *back = *front;
            continue;
        }
        let front_weight = 255 * a;
        let back_weight = u32::from(back[3]) * (255 - a);
        let sum = front_weight + back_weight;
        for channel in 0..3 {
            let colour = u32::from(front[channel]) * front_weight + u32::from(back[channel]) * back_weight;
            back[channel] = ((colour + sum / 2) / sum) as u8;
        }
        back[3] = ((sum + 127) / 255) as u8;
    }
}

fn fit_visible(image: RgbaImage, width: u32, height: u32, opts: &Opts) -> Result<RgbaImage> {
    let image = visible_pixels(image)?;
    let raster = Raster { w: image.width(), h: image.height(), ch: Channels::Rgba, opaque: false, data: image.into_raw() };
    let (w, h, pixels) = resize::fit_to_rgba(raster, width, height, opts.filter)?;
    Ok(RgbaImage::from_raw(w, h, pixels).expect("fitted image size"))
}

fn fetch_candidate<T>(url: &str, opts: &Opts, fetch: impl FnOnce() -> Result<T>) -> Result<T> {
    // An opaque scan can be a valid cover. A failed cutout must never
    // hide the same URL from the ordinary image loader.
    let identity = format!("physical-url:{url}");
    if opts.thumbs_dir.as_ref().is_some_and(|dir| thumbs::is_negative(dir, &identity, opts.negative_ttl)) {
        return Err(ImageError::Http("physical artwork recently unavailable".into()));
    }
    let result = fetch();
    if let Err(error) = &result {
        if let Some(dir) = opts.thumbs_dir.as_ref().filter(|_| crate::is_definitive(error)) {
            thumbs::mark_negative(dir, &identity);
        }
    }
    result
}

fn has_clear_edge(image: &RgbaImage) -> bool {
    let (w, h) = image.dimensions();
    // A stray transparent pixel in an otherwise opaque scan is not a cutout.
    let clear = (0..w)
        .flat_map(|x| [image[(x, 0)][3], image[(x, h - 1)][3]])
        .chain((0..h).flat_map(|y| [image[(0, y)][3], image[(w - 1, y)][3]]))
        .filter(|&alpha| alpha < 16)
        .count();
    clear * 32 >= 2 * (w + h) as usize
}

/// Remove only *fully transparent* padding. Large empty margins in scans
/// would otherwise separate the layers or make a narrow wordmark illegible.
fn visible_pixels(image: RgbaImage) -> Result<RgbaImage> {
    let (mut left, mut top) = image.dimensions();
    let (mut right, mut bottom) = (0, 0);
    for (x, y, pixel) in image.enumerate_pixels() {
        if pixel[3] != 0 {
            left = left.min(x);
            top = top.min(y);
            right = right.max(x + 1);
            bottom = bottom.max(y + 1);
        }
    }
    if right <= left || bottom <= top {
        return Err(ImageError::NotAnImage("empty transparent artwork".into()));
    }
    if (left, top) == (0, 0) && (right, bottom) == image.dimensions() {
        return Ok(image);
    }
    let stride = image.width() as usize * 4;
    let row = (right - left) as usize * 4;
    let mut pixels = image.into_raw();
    for (i, y) in (top..bottom).enumerate() {
        let start = y as usize * stride + left as usize * 4;
        pixels.copy_within(start..start + row, i * row);
    }
    pixels.truncate((bottom - top) as usize * row);
    Ok(RgbaImage::from_raw(right - left, bottom - top, pixels).expect("trimmed image size"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;
    use std::path::Path;

    // Distinct foreground/background RGB colours expose incorrect BGRA swaps
    // and reversed stacking order in the final texture.
    fn logo(w: u32, h: u32, bgra: [u8; 4]) -> Decoded {
        Decoded { width: w, height: h, bgra: bgra.repeat((w * h) as usize) }
    }

    fn physical(path: &Path, w: u32, h: u32, rgba: [u8; 4]) -> ImageRef {
        RgbaImage::from_fn(w + 2, h + 2, |x, y| Rgba(if x == 0 || x == w + 1 || y == 0 || y == h + 1 { [0; 4] } else { rgba }))
            .save_with_format(path, image::ImageFormat::Png)
            .unwrap();
        ImageRef::File(path.to_owned())
    }

    #[test]
    fn tall_square_and_wide_logos_keep_visible_bounds_and_layer_order() {
        let dir = tempfile::tempdir().unwrap();
        let opts = Opts::new(dir.path().to_owned(), None);
        for (mw, mh) in [(75, 40), (45, 45), (35, 72)] {
            let media = physical(&dir.path().join("front.png"), mw, mh, [6, 4, 210, 255]);
            for (lw, lh) in [(130, 20), (48, 48), (17, 66)] {
                let foreground = logo(lw, lh, [8, 12, 240, 255]);
                let result = compose_physical_logo(&foreground, std::slice::from_ref(&media), 300, 100, &opts).unwrap().into_image_buffer();
                let (w, h) = result.dimensions();
                let overlap = lw.min(mw) / 5;
                assert_eq!((w, h), (lw + mw - overlap, lh.max(mh)));
                assert_eq!(result[(lw - 1, h / 2)].0, [8, 12, 240, 255], "foreground wins throughout overlap");
                assert_eq!(result[(w - 1, h / 2)].0, [210, 4, 6, 255], "uncovered media retains original colour");
                assert!(result.pixels().any(|p| p[3] == 0), "transparent surroundings");
            }
        }
    }

    #[test]
    fn alpha_blend_is_straight_and_transparent_canvas_preserves_soft_edges() {
        let dir = tempfile::tempdir().unwrap();
        let opts = Opts::new(dir.path().to_owned(), None);
        let media = physical(&dir.path().join("disc.png"), 40, 50, [0, 0, 255, 255]);
        let front = logo(60, 30, [0, 0, 255, 128]);
        let out = compose_physical_logo(&front, &[media], 200, 64, &opts).unwrap().into_image_buffer();
        assert_eq!(out[(0, 25)].0, [0, 0, 255, 128]);
        let blend = out[(59, 25)].0;
        assert!((126..=128).contains(&blend[0]) && (127..=129).contains(&blend[2]) && blend[3] == 255, "{blend:?}");
    }

    #[test]
    fn offline_uses_cached_download_and_changes_to_either_asset_invalidate() {
        let dir = tempfile::tempdir().unwrap();
        let mut opts = Opts::new(dir.path().to_owned(), Some(dir.path().join("thumbs")));
        opts.allow_network = false;
        let url = "https://images.launchbox-app.com/example.png";
        let media = [ImageRef::Url(url.into())];
        let foreground = logo(60, 18, [20, 30, 40, 255]);
        assert!(compose_physical_logo(&foreground, &media, 200, 80, &opts).is_err());
        let path = cache_path(&opts.images_cache_dir, url);
        physical(&path, 40, 40, [0, 255, 0, 255]);
        let a = compose_physical_logo(&foreground, &media, 200, 80, &opts).unwrap();
        assert_eq!(a, compose_physical_logo(&foreground, &media, 200, 80, &opts).unwrap());
        physical(&path, 50, 34, [255, 0, 0, 255]);
        let b = compose_physical_logo(&foreground, &media, 200, 80, &opts).unwrap();
        assert_ne!(a, b);
        let manual = logo(42, 26, [200, 170, 10, 255]);
        let c = compose_physical_logo(&manual, &media, 200, 80, &opts).unwrap();
        assert_ne!(b, c);
        assert_eq!(c.into_image_buffer()[(2, 17)].0, [200, 170, 10, 255]);
        assert_ne!(b, compose_physical_logo(&foreground, &media, 50, 20, &opts).unwrap());
    }

    #[test]
    fn rejects_excessive_dimensions_and_files_and_keeps_the_original_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("oversize.png");
        let media = physical(&path, 8192, 1, [1, 2, 3, 255]);
        let logo = logo(20, 8, [1, 2, 3, 255]);
        let mut opts = Opts::new(dir.path().to_owned(), None);
        let before = std::fs::read(&path).unwrap();
        assert!(compose_physical_logo(&logo, &[media], 100, 48, &opts).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        let valid = physical(&path, 10, 8, [1, 2, 3, 255]);
        let before = std::fs::read(&path).unwrap();
        opts.max_download_bytes = 12;
        assert!(compose_physical_logo(&logo, &[valid], 100, 48, &opts).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn skips_bad_missing_opaque_and_blank_assets_with_a_bounded_candidate_count() {
        let dir = tempfile::tempdir().unwrap();
        let opts = Opts::new(dir.path().to_owned(), None);
        let path = |name: &str| dir.path().join(name);
        std::fs::write(path("bad.png"), b"bad").unwrap();
        RgbaImage::from_pixel(20, 12, Rgba([9, 9, 9, 255])).save(path("opaque.png")).unwrap();
        let mut media = vec![
            ImageRef::File(path("bad.png")),
            ImageRef::File(path("absent.png")),
            ImageRef::File(path("opaque.png")),
            physical(&path("blank.png"), 20, 12, [0; 4]),
            physical(&path("disc.png"), 20, 12, [4, 5, 6, 255]),
        ];
        let logo = logo(120, 30, [255; 4]);
        assert!(compose_physical_logo(&logo, &media, 300, 120, &opts).is_err());
        media.remove(0);
        assert!(compose_physical_logo(&logo, &media, 300, 120, &opts).is_ok());
    }
}
