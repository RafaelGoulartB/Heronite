use crate::decode::{Channels, Raster};
use crate::error::{ImageError, Result};
use crate::geometry::{cover_crop, fit_size};
use fast_image_resize::images::Image;
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};

/// Resampling filter used for the cover resize.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Filter {
    Lanczos3,
    CatmullRom,
    Bilinear,
}

impl Filter {
    fn alg(self) -> ResizeAlg {
        ResizeAlg::Convolution(match self {
            Filter::Lanczos3 => FilterType::Lanczos3,
            Filter::CatmullRom => FilterType::CatmullRom,
            Filter::Bilinear => FilterType::Bilinear,
        })
    }
    pub(crate) fn id(self) -> u8 {
        self as u8
    }
}

pub(crate) fn cover_to_rgba(src: Raster, tw: u32, th: u32, filter: Filter) -> Result<Vec<u8>> {
    if src.w == 0 || src.h == 0 || tw == 0 || th == 0 {
        return Err(ImageError::Decode("empty image".into()));
    }
    let crop = cover_crop(src.w, src.h, tw, th);
    let (w0, h0, ch, opaque) = (src.w, src.h, src.ch, src.opaque);
    let pt = match ch {
        Channels::Rgb => PixelType::U8x3,
        Channels::Rgba => PixelType::U8x4,
    };
    let src_img = Image::from_vec_u8(w0, h0, src.data, pt).map_err(|e| ImageError::Decode(e.to_string()))?;
    let mut dst = Image::new(tw, th, pt);
    let opts = ResizeOptions::new().resize_alg(filter.alg()).crop(crop.x, crop.y, crop.w, crop.h).use_alpha(!opaque);
    Resizer::new().resize(&src_img, &mut dst, &opts).map_err(|e| ImageError::Decode(e.to_string()))?;
    drop(src_img); // free the (possibly large) source before expanding
    let small = dst.into_vec();
    Ok(match ch {
        Channels::Rgba => {
            let mut v = small;
            v.shrink_to_fit();
            v
        }
        Channels::Rgb => {
            let mut out = Vec::with_capacity(tw as usize * th as usize * 4);
            for p in small.as_chunks::<3>().0 {
                out.extend_from_slice(&[p[0], p[1], p[2], 255]);
            }
            out
        }
    })
}

/// Fit a title mark by its visible pixels. Store images often have an
/// oversized transparent canvas. Crop in place before downsampling to
/// preserve lettering and keep memory bounded even for a large source.
pub(crate) fn trim_logo(mut src: Raster) -> Result<Raster> {
    if src.w == 0 || src.h == 0 {
        return Err(ImageError::Decode("empty logo".into()));
    }
    if src.opaque || src.ch == Channels::Rgb {
        return Ok(src);
    }
    let (w, h) = (src.w as usize, src.h as usize);
    let (mut left, mut top, mut right, mut bottom) = (w, h, 0, 0);
    for (y, row) in src.data.chunks_exact(w * 4).enumerate() {
        let pixels = row.as_chunks::<4>().0;
        // A tiny amount of compression noise in a transparent margin
        // should not count as part of a logo.
        if let Some(x) = pixels.iter().position(|p| p[3] >= 5) {
            left = left.min(x);
            top = top.min(y);
            right = right.max(pixels.iter().rposition(|p| p[3] >= 5).unwrap_or(x) + 1);
            bottom = y + 1;
        }
    }
    if right == 0 {
        return Err(ImageError::Decode("empty logo".into()));
    }
    let stride = (right - left) * 4;
    for y in top..bottom {
        let start = (y * w + left) * 4;
        src.data.copy_within(start..start + stride, (y - top) * stride);
    }
    src.data.truncate(stride * (bottom - top));
    src.w = (right - left) as u32;
    src.h = (bottom - top) as u32;
    Ok(src)
}

pub(crate) fn fit_to_rgba(src: Raster, tw: u32, th: u32, filter: Filter) -> Result<(u32, u32, Vec<u8>)> {
    if src.w == 0 || src.h == 0 || tw == 0 || th == 0 {
        return Err(ImageError::Decode("empty image".into()));
    }
    let (ow, oh) = fit_size(src.w, src.h, tw, th);
    // Straight alpha: the resizer premultiplies while it filters, so the
    // transparent edge of a logo does not bleed a dark or white halo.
    let rgba = match src.ch {
        Channels::Rgba => src,
        Channels::Rgb => {
            let mut data = Vec::with_capacity(src.w as usize * src.h as usize * 4);
            for p in src.data.as_chunks::<3>().0 {
                data.extend_from_slice(&[p[0], p[1], p[2], 255]);
            }
            Raster { ch: Channels::Rgba, opaque: true, data, ..src }
        }
    };
    let (w0, h0, opaque) = (rgba.w, rgba.h, rgba.opaque);
    let src_img = Image::from_vec_u8(w0, h0, rgba.data, PixelType::U8x4).map_err(|e| ImageError::Decode(e.to_string()))?;
    let mut dst = Image::new(ow, oh, PixelType::U8x4);
    let opts = ResizeOptions::new().resize_alg(filter.alg()).use_alpha(!opaque);
    Resizer::new().resize(&src_img, &mut dst, &opts).map_err(|e| ImageError::Decode(e.to_string()))?;
    drop(src_img);
    let mut px = dst.into_vec();
    px.shrink_to_fit();
    Ok((ow, oh, px))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raster_rgb(w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 3]) -> Raster {
        let mut data = Vec::new();
        for y in 0..h {
            for x in 0..w {
                data.extend_from_slice(&f(x, y));
            }
        }
        Raster { w, h, ch: Channels::Rgb, opaque: true, data }
    }

    #[test]
    fn trims_canvas_before_fitting_and_rejects_empty_marks() {
        let empty = || Raster { w: 5, h: 4, ch: Channels::Rgba, opaque: false, data: vec![0; 5 * 4 * 4] };
        assert!(trim_logo(empty()).is_err());
        assert!(trim_logo(Raster { w: 0, h: 0, data: Vec::new(), ..empty() }).is_err());
        let mut src = empty();
        src.data[3] = 2;
        src.data[28..32].copy_from_slice(&[1, 2, 3, 240]);
        src.data[52..56].copy_from_slice(&[4, 5, 6, 120]);
        let mark = trim_logo(src).unwrap();
        assert_eq!((mark.w, mark.h), (2, 2));
        assert_eq!(mark.data, [1, 2, 3, 240, 0, 0, 0, 0, 0, 0, 0, 0, 4, 5, 6, 120]);
        let opaque = trim_logo(raster_rgb(2, 4, |_, _| [1, 2, 3])).unwrap();
        assert_eq!((opaque.w, opaque.h), (2, 4));
    }

    #[test]
    fn cover_crops_center_wide_source() {
        let src = raster_rgb(30, 10, |x, _| {
            if x < 7 {
                [255, 0, 0]
            } else if x < 23 {
                [0, 255, 0]
            } else {
                [0, 0, 255]
            }
        });
        let out = cover_to_rgba(src, 8, 8, Filter::Bilinear).unwrap();
        assert_eq!(out.len(), 8 * 8 * 4);
        for p in out.chunks(4) {
            assert!(p[0] < 8 && p[2] < 8 && p[1] > 247 && p[3] == 255, "{p:?}");
        }
    }
}
