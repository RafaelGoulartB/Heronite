//! Extension cover/image render pipeline: decode, resize (`Contain` or `Cover`),
//! composite over a background color, encode (PNG, WebP, or JPEG), and write
//! atomically to disk.

use std::io::Cursor;
use std::path::Path;

use fast_image_resize::images::Image;
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, ImageFormat, RgbImage, RgbaImage};

use crate::decode::{Channels, Raster};
use crate::error::{ImageError, Result};
use crate::resize::Filter;

/// Hard upper bound on rendered width and height (pixels).
pub const MAX_RENDER_DIM: u32 = 2048;

/// How the source image is placed into the target canvas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderFit {
    /// Whole source scaled proportionally to fit inside `width x height`,
    /// centered over `background`.
    Contain,
    /// Source scaled and center-cropped to fill `width x height`.
    Cover,
}

/// Output encoding format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderFormat {
    Png,
    Webp,
    Jpeg,
}

/// Parameters controlling [`render_to_file`]. `width` and `height` are clamped
/// to `1..=2048` ([`MAX_RENDER_DIM`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenderSpec {
    pub width: u32,
    pub height: u32,
    pub fit: RenderFit,
    /// Straight-alpha RGBA canvas background (`[r, g, b, a]`).
    pub background: [u8; 4],
    pub format: RenderFormat,
}

/// Metadata returned after [`render_to_file`] succeeds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenderOutput {
    pub width: u32,
    pub height: u32,
    /// Encoded file size in bytes.
    pub bytes: usize,
}

/// Renders `src` into `dst` according to `spec`, writing atomically via a temp
/// file + rename in `dst`'s directory.
pub fn render_to_file(src: &Path, dst: &Path, spec: &RenderSpec) -> Result<RenderOutput> {
    let tw = spec.width.clamp(1, MAX_RENDER_DIM);
    let th = spec.height.clamp(1, MAX_RENDER_DIM);

    let raw = crate::fetch::read_file(src)?;
    let raster = crate::decode::decode(&raw, tw, th, true)?;
    drop(raw);

    let rgba = match spec.fit {
        RenderFit::Cover => render_cover(raster, tw, th, spec.background)?,
        RenderFit::Contain => render_contain(raster, tw, th, spec.background)?,
    };

    let encoded = encode(&rgba, tw, th, spec.format)?;
    write_atomic_any_path(dst, &encoded)?;

    Ok(RenderOutput { width: tw, height: th, bytes: encoded.len() })
}

fn render_cover(raster: Raster, tw: u32, th: u32, bg: [u8; 4]) -> Result<Vec<u8>> {
    let mut px = crate::resize::cover_to_rgba(raster, tw, th, Filter::Lanczos3)?;
    for p in px.as_chunks_mut::<4>().0 {
        if p[3] < 255 {
            *p = blend_over(*p, bg);
        }
    }
    Ok(px)
}

fn render_contain(raster: Raster, tw: u32, th: u32, bg: [u8; 4]) -> Result<Vec<u8>> {
    if raster.w == 0 || raster.h == 0 {
        return Err(ImageError::Decode("empty image".into()));
    }
    let scale = (tw as f64 / raster.w as f64).min(th as f64 / raster.h as f64);
    let fw = ((raster.w as f64 * scale).round() as u32).clamp(1, tw);
    let fh = ((raster.h as f64 * scale).round() as u32).clamp(1, th);

    let fg = resize_exact_rgba(raster, fw, fh)?;
    let mut canvas = Vec::with_capacity(tw as usize * th as usize * 4);
    for _ in 0..(tw as usize * th as usize) {
        canvas.extend_from_slice(&bg);
    }

    let ox = ((tw - fw) / 2) as usize;
    let oy = ((th - fh) / 2) as usize;
    let (tw_u, fw_u, fh_u) = (tw as usize, fw as usize, fh as usize);
    for y in 0..fh_u {
        let src_row = &fg[y * fw_u * 4..(y + 1) * fw_u * 4];
        let dst_row = &mut canvas[((oy + y) * tw_u + ox) * 4..((oy + y) * tw_u + ox + fw_u) * 4];
        for (s, d) in src_row.as_chunks::<4>().0.iter().zip(dst_row.as_chunks_mut::<4>().0.iter_mut()) {
            *d = blend_over(*s, *d);
        }
    }
    Ok(canvas)
}

fn resize_exact_rgba(src: Raster, tw: u32, th: u32) -> Result<Vec<u8>> {
    let (w0, h0, opaque, data) = match src.ch {
        Channels::Rgba => (src.w, src.h, src.opaque, src.data),
        Channels::Rgb => {
            let mut out = Vec::with_capacity(src.w as usize * src.h as usize * 4);
            for p in src.data.as_chunks::<3>().0 {
                out.extend_from_slice(&[p[0], p[1], p[2], 255]);
            }
            (src.w, src.h, true, out)
        }
    };
    let src_img = Image::from_vec_u8(w0, h0, data, PixelType::U8x4).map_err(|e| ImageError::Decode(e.to_string()))?;
    let mut dst = Image::new(tw, th, PixelType::U8x4);
    let opts = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::Lanczos3)).use_alpha(!opaque);
    Resizer::new().resize(&src_img, &mut dst, &opts).map_err(|e| ImageError::Decode(e.to_string()))?;
    Ok(dst.into_vec())
}

/// Straight-alpha Porter-Duff `source-over` (`src` over `dst`).
fn blend_over(src: [u8; 4], dst: [u8; 4]) -> [u8; 4] {
    let sa = src[3] as u32;
    if sa == 255 {
        return src;
    }
    if sa == 0 {
        return dst;
    }
    let da = dst[3] as u32;
    let inv_sa = 255 - sa;
    let out_a = sa * 255 + da * inv_sa;
    if out_a == 0 {
        return [0, 0, 0, 0];
    }
    let ch = |sc: u8, dc: u8| -> u8 {
        let num = sc as u32 * sa * 255 + dc as u32 * da * inv_sa;
        ((num + out_a / 2) / out_a).min(255) as u8
    };
    [ch(src[0], dst[0]), ch(src[1], dst[1]), ch(src[2], dst[2]), ((out_a + 127) / 255).min(255) as u8]
}

fn encode(rgba: &[u8], w: u32, h: u32, format: RenderFormat) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    match format {
        RenderFormat::Png => {
            let img = RgbaImage::from_raw(w, h, rgba.to_vec()).ok_or_else(|| ImageError::Decode("invalid RGBA buffer".into()))?;
            DynamicImage::ImageRgba8(img)
                .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
                .map_err(|e| ImageError::Decode(e.to_string()))?;
        }
        RenderFormat::Webp => {
            let img = RgbaImage::from_raw(w, h, rgba.to_vec()).ok_or_else(|| ImageError::Decode("invalid RGBA buffer".into()))?;
            DynamicImage::ImageRgba8(img)
                .write_to(&mut Cursor::new(&mut out), ImageFormat::WebP)
                .map_err(|e| ImageError::Decode(e.to_string()))?;
        }
        RenderFormat::Jpeg => {
            let mut rgb = Vec::with_capacity(w as usize * h as usize * 3);
            for p in rgba.as_chunks::<4>().0 {
                let a = p[3] as u32;
                if a == 255 {
                    rgb.extend_from_slice(&[p[0], p[1], p[2]]);
                } else {
                    rgb.push(((p[0] as u32 * a + 127) / 255) as u8);
                    rgb.push(((p[1] as u32 * a + 127) / 255) as u8);
                    rgb.push(((p[2] as u32 * a + 127) / 255) as u8);
                }
            }
            let img = RgbImage::from_raw(w, h, rgb).ok_or_else(|| ImageError::Decode("invalid RGB buffer".into()))?;
            let enc = JpegEncoder::new_with_quality(&mut out, 90);
            img.write_with_encoder(enc).map_err(|e| ImageError::Decode(e.to_string()))?;
        }
    }
    Ok(out)
}

fn write_atomic_any_path(path: &Path, bytes: &[u8]) -> Result<()> {
    // `fetch::write_atomic` expects a non-empty parent directory; normalize bare filenames to `./name`.
    let normalized;
    let target = match path.parent() {
        Some(p) if p.as_os_str().is_empty() => {
            normalized = Path::new(".").join(path);
            normalized.as_path()
        }
        _ => path,
    };
    crate::fetch::write_atomic(target, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_test_png(path: &Path, w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 4]) {
        let img = RgbaImage::from_fn(w, h, |x, y| image::Rgba(f(x, y)));
        img.save(path).unwrap();
    }

    #[test]
    fn contain_centers_with_background_bars() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("wide.png");
        let dst = dir.path().join("out/contain.png");
        // 40x20 solid green image into 20x20 box -> 20x10 centered, 5px bars top & bottom.
        write_test_png(&src, 40, 20, |_, _| [0, 255, 0, 255]);

        let spec = RenderSpec { width: 20, height: 20, fit: RenderFit::Contain, background: [10, 20, 30, 255], format: RenderFormat::Png };
        let out = render_to_file(&src, &dst, &spec).unwrap();
        assert_eq!((out.width, out.height), (20, 20));
        assert!(out.bytes > 0);
        assert_eq!(std::fs::read_dir(dst.parent().unwrap()).unwrap().count(), 1, "no leftover temp files");

        let decoded = image::open(&dst).unwrap().to_rgba8();
        assert_eq!(decoded.dimensions(), (20, 20));
        assert_eq!(decoded.get_pixel(10, 1).0, [10, 20, 30, 255], "top bar is background");
        assert_eq!(decoded.get_pixel(10, 10).0, [0, 255, 0, 255], "center is source");
        assert_eq!(decoded.get_pixel(10, 18).0, [10, 20, 30, 255], "bottom bar is background");
    }

    #[test]
    fn cover_center_crops_to_fill_canvas() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("strip.png");
        let dst = dir.path().join("cover.png");
        // 30x10: red left, green center, blue right.
        write_test_png(&src, 30, 10, |x, _| {
            if x < 8 {
                [255, 0, 0, 255]
            } else if x < 22 {
                [0, 255, 0, 255]
            } else {
                [0, 0, 255, 255]
            }
        });

        let spec = RenderSpec { width: 10, height: 10, fit: RenderFit::Cover, background: [0, 0, 0, 255], format: RenderFormat::Png };
        let out = render_to_file(&src, &dst, &spec).unwrap();
        assert_eq!((out.width, out.height), (10, 10));

        let decoded = image::open(&dst).unwrap().to_rgba8();
        for p in decoded.pixels() {
            assert!(p[1] > 240 && p[0] < 16 && p[2] < 16, "expected green crop: {:?}", p.0);
        }
    }

    #[test]
    fn encodes_png_jpeg_and_webp_formats() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src.png");
        write_test_png(&src, 16, 16, |_, _| [200, 100, 50, 200]);

        for (name, format, expected_fmt) in [
            ("out.png", RenderFormat::Png, ImageFormat::Png),
            ("out.jpg", RenderFormat::Jpeg, ImageFormat::Jpeg),
            ("out.webp", RenderFormat::Webp, ImageFormat::WebP),
        ] {
            let dst = dir.path().join(name);
            let spec = RenderSpec { width: 12, height: 12, fit: RenderFit::Cover, background: [0, 0, 0, 255], format };
            let out = render_to_file(&src, &dst, &spec).unwrap();
            assert_eq!((out.width, out.height), (12, 12));
            let bytes = std::fs::read(&dst).unwrap();
            assert_eq!(bytes.len(), out.bytes);
            assert_eq!(image::guess_format(&bytes).unwrap(), expected_fmt);
            let img = image::load_from_memory(&bytes).unwrap();
            assert_eq!((img.width(), img.height()), (12, 12));
        }
    }

    #[test]
    fn dimensions_are_clamped_to_safe_bounds() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src.png");
        write_test_png(&src, 4, 4, |_, _| [50, 60, 70, 255]);

        let dst_min = dir.path().join("min.png");
        let min_out = render_to_file(
            &src,
            &dst_min,
            &RenderSpec { width: 0, height: 0, fit: RenderFit::Cover, background: [0, 0, 0, 255], format: RenderFormat::Png },
        )
        .unwrap();
        assert_eq!((min_out.width, min_out.height), (1, 1));

        let dst_max = dir.path().join("max.png");
        let max_out = render_to_file(
            &src,
            &dst_max,
            &RenderSpec { width: 99_999, height: 4096, fit: RenderFit::Cover, background: [0, 0, 0, 255], format: RenderFormat::Png },
        )
        .unwrap();
        assert_eq!((max_out.width, max_out.height), (MAX_RENDER_DIM, MAX_RENDER_DIM));
    }

    #[test]
    fn atomic_write_replaces_existing_file_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src.png");
        let dst = dir.path().join("cover.png");
        write_test_png(&src, 8, 8, |_, _| [255, 0, 0, 255]);
        std::fs::write(&dst, b"stale data").unwrap();

        let out = render_to_file(
            &src,
            &dst,
            &RenderSpec { width: 8, height: 8, fit: RenderFit::Cover, background: [0, 0, 0, 255], format: RenderFormat::Png },
        )
        .unwrap();
        assert_eq!(std::fs::metadata(&dst).unwrap().len() as usize, out.bytes);
        assert_eq!(image::guess_format(&std::fs::read(&dst).unwrap()).unwrap(), ImageFormat::Png);
        // Only src.png and cover.png exist (no temp files left behind).
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn renders_an_avif_source() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("cover.jpg");
        let dst = dir.path().join("out.png");
        std::fs::write(&src, crate::avif::fixtures::OPAQUE_6X4).unwrap();
        let spec = RenderSpec { width: 6, height: 4, fit: RenderFit::Cover, background: [0, 0, 0, 255], format: RenderFormat::Png };
        let out = render_to_file(&src, &dst, &spec).unwrap();
        assert_eq!((out.width, out.height), (6, 4));
        let decoded = image::open(&dst).unwrap().to_rgba8();
        let near = |p: [u8; 4], want: [u8; 4]| p.iter().zip(want).all(|(&x, y)| x.abs_diff(y) <= 12);
        assert!(near(decoded.get_pixel(0, 0).0, [200, 40, 40, 255]), "{:?}", decoded.get_pixel(0, 0));
        assert!(near(decoded.get_pixel(5, 3).0, [40, 40, 200, 255]), "{:?}", decoded.get_pixel(5, 3));
    }
}
