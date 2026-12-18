/// A crop rectangle in source pixels (fractional).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CropRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// Centered crop of a `sw x sh` source that has the aspect ratio of `tw x th`
/// (what CSS `object-fit: cover; object-position: 50% 50%` shows).
pub fn cover_crop(sw: u32, sh: u32, tw: u32, th: u32) -> CropRect {
    let (sw, sh, tw, th) = (sw as f64, sh as f64, tw as f64, th as f64);
    // Compare sw/sh with tw/th via cross-multiplication (no division error).
    if sw * th > tw * sh {
        // Source is wider than the target: crop left/right.
        let w = sh * tw / th;
        CropRect { x: (sw - w) / 2.0, y: 0.0, w, h: sh }
    } else {
        let h = sw * th / tw;
        CropRect { x: 0.0, y: (sh - h) / 2.0, w: sw, h }
    }
}

/// Uniform scale applied by `cover` (target px per source px).
pub fn cover_scale(sw: u32, sh: u32, tw: u32, th: u32) -> f64 {
    (tw as f64 / sw as f64).max(th as f64 / sh as f64)
}

/// Size of a `sw x sh` source scaled to fit inside `tw x th` (CSS
/// `object-fit: contain`) without ever growing past its own size: each side
/// is at least 1 px and never above the box.
pub fn fit_size(sw: u32, sh: u32, tw: u32, th: u32) -> (u32, u32) {
    let scale = (tw as f64 / sw as f64).min(th as f64 / sh as f64).min(1.0);
    let w = ((sw as f64 * scale).round() as u32).clamp(1, tw.max(1));
    let h = ((sh as f64 * scale).round() as u32).clamp(1, th.max(1));
    (w, h)
}

/// Blur (px of sigma) a stage raster must keep to be stretched to the window
/// by the GPU without looking soft: under it, the raster is drawn larger
/// ([`stage_size`]'s `sharp_max_w`).
pub const STAGE_SHARP_SIGMA: f32 = 2.0;

/// Size of the (reduced-resolution) stage raster for a full-window target.
pub fn stage_size(tw: u32, th: u32, blur_px: f32, max_w: u32, sharp_max_w: u32, sigma_out: f32) -> (u32, u32, f32) {
    let mut s = 1.0f32;
    if tw > max_w {
        s = max_w as f32 / tw as f32;
    }
    if blur_px > 0.0 {
        s = s.min((sigma_out / blur_px).max(0.05));
    }
    // Light blur: big enough that the blur still hides the GPU's stretch.
    let sharp = if blur_px > 0.0 { STAGE_SHARP_SIGMA / blur_px } else { 1.0 };
    s = s.max(sharp.min(sharp_max_w as f32 / tw as f32).min(1.0));
    // Never go below 160 px wide (nor upscale).
    s = s.max((160.0 / tw as f32).min(1.0)).min(1.0);
    let w = ((tw as f32 * s).round() as u32).max(1);
    let h = ((th as f32 * s).round() as u32).max(1);
    // Effective scale after rounding (use the horizontal one; aspect is kept).
    (w, h, w as f32 / tw as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cover_crops_the_center_at_the_target_aspect() {
        let wide_w = 620.0 * 250.0 / 375.0;
        for (src, dst, want) in [
            ((1920, 620), (250, 375), CropRect { x: (1920.0 - wide_w) / 2.0, y: 0.0, w: wide_w, h: 620.0 }),
            ((600, 900), (400, 400), CropRect { x: 0.0, y: 150.0, w: 600.0, h: 600.0 }),
            ((600, 900), (200, 300), CropRect { x: 0.0, y: 0.0, w: 600.0, h: 900.0 }),
        ] {
            let c = cover_crop(src.0, src.1, dst.0, dst.1);
            let close = |a: f64, b: f64| (a - b).abs() < 1e-9;
            assert!(close(c.x, want.x) && close(c.y, want.y) && close(c.w, want.w) && close(c.h, want.h), "{src:?} -> {dst:?}: {c:?}");
        }
    }
}
