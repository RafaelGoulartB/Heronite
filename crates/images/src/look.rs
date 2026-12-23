//! The Collection background while its look is being changed: the picture is
//! decoded once and drawn again with each blur, colour intensity and roll-off,
//! without the disk cache, as [`crate::Variant::Backdrop`] draws it.

use crate::decode::{Channels, Raster};
use crate::error::Result;
use crate::geometry::STAGE_SHARP_SIGMA;
use crate::resize::{cover_to_rgba, Filter};
use crate::{backdrop_knee_cap, fx, load, Decoded, ImageRef, Opts, Variant};

/// Width of the small copy, for the looks blurred enough to hide its stretch.
const SMALL_W: u32 = 640;

struct Copy {
    w: u32,
    h: u32,
    /// Pixels of the copy per pixel of the target.
    scale: f32,
    rgba: Vec<u8>,
}

/// A background picture, cut to its target and not blurred yet.
pub struct BackdropSource {
    /// From the smallest to the sharpest.
    copies: Vec<Copy>,
}

impl BackdropSource {
    /// The first picture of `chain` that loads, for a `target_w x target_h` window.
    pub fn load(chain: &[ImageRef], target_w: u32, target_h: u32, opts: &Opts) -> Result<Self> {
        let opts = Opts { thumbs_dir: None, ..opts.clone() };
        let plain = Variant::Backdrop { blur_px: 0., saturation: 1., rolloff: 0. };
        let Decoded { width, height, bgra: mut rgba } = load(chain, target_w, target_h, plain, &opts)?;
        fx::swap_rb(&mut rgba);
        let scale = |w: u32| w as f32 / target_w as f32;
        let mut copies = Vec::with_capacity(2);
        if width > SMALL_W {
            let h = ((height as f32 * SMALL_W as f32 / width as f32).round() as u32).max(1);
            let whole = Raster { w: width, h: height, ch: Channels::Rgba, opaque: true, data: rgba.clone() };
            copies.push(Copy { w: SMALL_W, h, scale: scale(SMALL_W), rgba: cover_to_rgba(whole, SMALL_W, h, Filter::Bilinear)? });
        }
        copies.push(Copy { w: width, h: height, scale: scale(width), rgba });
        Ok(Self { copies })
    }

    /// The picture with this look; `blur_px` in pixels of the target.
    pub fn draw(&self, blur_px: f32, saturation: f32, rolloff: f32) -> Decoded {
        let last = self.copies.len() - 1;
        let copy = self.copies.iter().find(|c| blur_px * c.scale >= STAGE_SHARP_SIGMA).unwrap_or(&self.copies[last]);
        let mut px = copy.rgba.clone();
        fx::gaussian_blur(&mut px, copy.w as usize, copy.h as usize, blur_px * copy.scale);
        fx::saturate(&mut px, saturation, false);
        let (knee, cap) = backdrop_knee_cap(rolloff);
        fx::compress_highlights(&mut px, knee, cap);
        fx::swap_rb(&mut px);
        Decoded { width: copy.w, height: copy.h, bgra: px }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_look_drawn_from_the_source_matches_the_one_the_page_loads() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("art.png");
        image::RgbaImage::from_fn(1600, 900, |x, y| {
            image::Rgba([(x * 255 / 1600) as u8, (y * 255 / 900) as u8, if (x / 200 + y / 200) % 2 == 0 { 230 } else { 40 }, 255])
        })
        .save(&path)
        .unwrap();
        let chain = [ImageRef::File(path)];
        let opts = Opts::new(dir.path().join("cache"), Some(dir.path().join("thumbs")));
        let source = BackdropSource::load(&chain, 1600, 900, &opts).unwrap();
        assert!(!dir.path().join("thumbs").exists(), "the disk cache is left alone");

        for (blur, saturation, rolloff) in [(0., 0.9, 1.), (3., 1.5, 0.), (12., 0.2, 0.5), (40., 1., 1.)] {
            let got = source.draw(blur, saturation, rolloff);
            let want = crate::load_backdrop(&chain, 1600, 900, blur, saturation, rolloff, &opts).unwrap();
            let at = |d: &Decoded, fx: f32, fy: f32| {
                let (x, y) = ((d.width as f32 * fx) as usize, (d.height as f32 * fy) as usize);
                let i = (y * d.width as usize + x) * 4;
                [d.bgra[i], d.bgra[i + 1], d.bgra[i + 2]]
            };
            for (fx, fy) in [(0.06, 0.11), (0.31, 0.33), (0.56, 0.55), (0.81, 0.77), (0.94, 0.94)] {
                let (g, w) = (at(&got, fx, fy), at(&want, fx, fy));
                let off = g.iter().zip(w).map(|(a, b)| a.abs_diff(b)).max().unwrap();
                assert!(off <= 8, "blur {blur} at {fx},{fy}: {g:?} for {w:?}");
            }
        }
        assert_eq!(source.draw(12., 1., 0.).width, SMALL_W);
        assert_eq!(source.draw(0., 1., 0.).width, 1600);
    }
}
