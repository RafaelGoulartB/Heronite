//! Dominant, vibrant, muted, and high-contrast accent palette extraction from
//! decoded BGRA rasters or image files on disk.

use std::path::Path;

use crate::error::Result;
use crate::resize::Filter;

const MAX_SAMPLES: usize = 4096;
const MAX_SWATCHES: usize = 6;
/// Minimum squared Euclidean RGB distance between distinct swatches.
const MIN_SWATCH_DIST_SQ: i32 = 36 * 36;
/// Fallback neutral palette when an image has no opaque pixels.
const NEUTRAL_DARK: [u8; 3] = [0x24, 0x28, 0x30];
const NEUTRAL_ACCENT: [u8; 3] = [0xc8, 0xc8, 0xc8];

/// Extracted color palette for an image (RGB tuples, 0..=255 per channel).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImagePalette {
    pub dominant: [u8; 3],
    pub vibrant: [u8; 3],
    pub muted: [u8; 3],
    pub accent: [u8; 3],
    pub swatches: Vec<[u8; 3]>,
}

impl ImagePalette {
    pub fn dominant_hex(&self) -> String {
        rgb_to_hex(self.dominant)
    }

    pub fn vibrant_hex(&self) -> String {
        rgb_to_hex(self.vibrant)
    }

    pub fn muted_hex(&self) -> String {
        rgb_to_hex(self.muted)
    }

    pub fn accent_hex(&self) -> String {
        rgb_to_hex(self.accent)
    }

    pub fn swatches_hex(&self) -> Vec<String> {
        self.swatches.iter().copied().map(rgb_to_hex).collect()
    }
}

/// Formats an RGB triple as a lowercase `#rrggbb` hex string.
pub fn rgb_to_hex([r, g, b]: [u8; 3]) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// Extracts an [`ImagePalette`] from a tightly packed BGRA pixel buffer
/// (`width * height * 4` bytes, straight alpha).
pub fn extract_from_bgra(bgra: &[u8], width: u32, height: u32) -> ImagePalette {
    extract_from_4ch(bgra, width, height, true)
}

/// Decodes the image at `path`, downsamples it quickly, and extracts its
/// [`ImagePalette`].
pub fn extract_from_path(path: &Path) -> Result<ImagePalette> {
    let bytes = crate::fetch::read_file(path)?;
    let raster = crate::decode::decode(&bytes, 128, 128, true)?;
    let (w, h, rgba) = crate::resize::fit_to_rgba(raster, 64, 64, Filter::Bilinear)?;
    Ok(extract_from_4ch(&rgba, w, h, false))
}

#[derive(Clone, Copy, Default)]
struct Bucket {
    r: u64,
    g: u64,
    b: u64,
    count: u32,
}

#[derive(Clone, Copy)]
struct Cluster {
    rgb: [u8; 3],
    count: u32,
    h: f32,
    s: f32,
    l: f32,
}

fn extract_from_4ch(buf: &[u8], width: u32, height: u32, is_bgra: bool) -> ImagePalette {
    let (w, h) = (width as usize, height as usize);
    let expected = w.saturating_mul(h).saturating_mul(4);
    if w == 0 || h == 0 || buf.len() < expected {
        return empty_palette();
    }

    let total_px = w * h;
    let step = if total_px > MAX_SAMPLES { ((total_px as f64 / MAX_SAMPLES as f64).sqrt().ceil() as usize).max(1) } else { 1 };

    // 4-bit per channel (16^3 = 4096) histogram storing exact channel sums per bucket.
    let mut buckets = vec![Bucket::default(); 4096];
    let mut total_opaque = 0u32;

    let mut y = 0;
    while y < h {
        let row = y * w;
        let mut x = 0;
        while x < w {
            let off = (row + x) * 4;
            let a = buf[off + 3];
            if a >= 128 {
                let (r, g, b) = if is_bgra { (buf[off + 2], buf[off + 1], buf[off]) } else { (buf[off], buf[off + 1], buf[off + 2]) };
                let idx = (((r as usize) >> 4) << 8) | (((g as usize) >> 4) << 4) | ((b as usize) >> 4);
                let bucket = &mut buckets[idx];
                bucket.r += r as u64;
                bucket.g += g as u64;
                bucket.b += b as u64;
                bucket.count += 1;
                total_opaque += 1;
            }
            x += step;
        }
        y += step;
    }

    if total_opaque == 0 {
        return empty_palette();
    }

    let mut clusters: Vec<Cluster> = buckets
        .into_iter()
        .filter(|b| b.count > 0)
        .map(|b| {
            let c = b.count as u64;
            let rgb = [((b.r + c / 2) / c) as u8, ((b.g + c / 2) / c) as u8, ((b.b + c / 2) / c) as u8];
            let (h, s, l) = rgb_to_hsl(rgb);
            Cluster { rgb, count: b.count, h, s, l }
        })
        .collect();

    clusters.sort_unstable_by_key(|c| std::cmp::Reverse(c.count));

    let swatches = select_swatches(&clusters);
    let dominant = clusters[0].rgb;
    let min_pop = (total_opaque / 200).max(1);

    let vibrant_cluster = pick_vibrant(&clusters, min_pop);
    let vibrant = vibrant_cluster.rgb;
    let muted = pick_muted(&clusters, min_pop, dominant);
    let accent = derive_accent(&clusters, vibrant_cluster);

    ImagePalette { dominant, vibrant, muted, accent, swatches }
}

fn empty_palette() -> ImagePalette {
    ImagePalette { dominant: NEUTRAL_DARK, vibrant: NEUTRAL_DARK, muted: NEUTRAL_DARK, accent: NEUTRAL_ACCENT, swatches: Vec::new() }
}

fn select_swatches(clusters: &[Cluster]) -> Vec<[u8; 3]> {
    let mut out: Vec<[u8; 3]> = Vec::with_capacity(MAX_SWATCHES);
    for c in clusters {
        if out.iter().all(|&prev| dist_sq(prev, c.rgb) >= MIN_SWATCH_DIST_SQ) {
            out.push(c.rgb);
            if out.len() == MAX_SWATCHES {
                break;
            }
        }
    }
    out
}

fn pick_vibrant(clusters: &[Cluster], min_pop: u32) -> Cluster {
    let score = |c: &Cluster| -> f32 {
        let l_weight = (1.0 - ((c.l - 0.50).abs() / 0.45)).clamp(0.05, 1.0);
        c.s * c.s * l_weight * (c.count as f32).sqrt()
    };
    clusters
        .iter()
        .filter(|c| c.count >= min_pop && c.s >= 0.20)
        .max_by(|a, b| score(a).total_cmp(&score(b)))
        .or_else(|| clusters.iter().max_by(|a, b| score(a).total_cmp(&score(b))))
        .copied()
        .unwrap_or(clusters[0])
}

fn pick_muted(clusters: &[Cluster], min_pop: u32, dominant: [u8; 3]) -> [u8; 3] {
    let score = |c: &Cluster| -> f32 {
        // Favor gentle saturation (0.05..=0.40) and mid-range lightness (0.25..=0.72).
        let s_weight = (1.0 - ((c.s - 0.22).abs() / 0.35)).clamp(0.05, 1.0);
        let l_weight = (1.0 - ((c.l - 0.48).abs() / 0.42)).clamp(0.05, 1.0);
        s_weight * l_weight * (c.count as f32).sqrt()
    };
    if let Some(c) = clusters
        .iter()
        .filter(|c| c.count >= min_pop && c.s <= 0.45 && (0.18..=0.82).contains(&c.l))
        .max_by(|a, b| score(a).total_cmp(&score(b)))
    {
        return c.rgb;
    }
    let (h, s, l) = rgb_to_hsl(dominant);
    hsl_to_rgb(h, s.min(0.30), l.clamp(0.35, 0.60))
}

/// High-contrast UI accent (HSL lightness ~0.72 so it stays legible on dark
/// surfaces while carrying the image's vivid hue).
fn derive_accent(clusters: &[Cluster], vibrant: Cluster) -> [u8; 3] {
    let max_sat = clusters.iter().map(|c| c.s).fold(0.0f32, f32::max);
    if max_sat < 0.08 {
        return NEUTRAL_ACCENT;
    }
    hsl_to_rgb(vibrant.h, vibrant.s.clamp(0.55, 0.78), 0.72)
}

fn dist_sq(a: [u8; 3], b: [u8; 3]) -> i32 {
    let dr = a[0] as i32 - b[0] as i32;
    let dg = a[1] as i32 - b[1] as i32;
    let db = a[2] as i32 - b[2] as i32;
    dr * dr + dg * dg + db * db
}

fn rgb_to_hsl([r, g, b]: [u8; 3]) -> (f32, f32, f32) {
    let (rf, gf, bf) = (r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let l = (max + min) * 0.5;
    let d = max - min;
    if d < 1e-6 {
        return (0.0, 0.0, l);
    }
    let s = if l > 0.5 { d / (2.0 - max - min) } else { d / (max + min) };
    let h = if (max - rf).abs() < 1e-6 {
        ((gf - bf) / d).rem_euclid(6.0)
    } else if (max - gf).abs() < 1e-6 {
        (bf - rf) / d + 2.0
    } else {
        (rf - gf) / d + 4.0
    } * 60.0;
    (h, s.clamp(0.0, 1.0), l.clamp(0.0, 1.0))
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> [u8; 3] {
    if s <= 1e-6 {
        let v = (l * 255.0).round().clamp(0.0, 255.0) as u8;
        return [v, v, v];
    }
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let hp = h.rem_euclid(360.0) / 60.0;
    let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
    let (r1, g1, b1) = match hp as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c * 0.5;
    let to_u8 = |v: f32| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    [to_u8(r1), to_u8(g1), to_u8(b1)]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid_bgra(w: u32, h: u32, rgb: [u8; 3]) -> Vec<u8> {
        (0..w * h).flat_map(|_| [rgb[2], rgb[1], rgb[0], 255]).collect()
    }

    #[test]
    fn hex_formatting_is_lowercase_rrggbb() {
        assert_eq!(rgb_to_hex([0x0a, 0xbc, 0xff]), "#0abcff");
        assert_eq!(rgb_to_hex([0, 0, 0]), "#000000");
    }

    #[test]
    fn solid_color_image_yields_exact_dominant_and_readable_accent() {
        let bgra = solid_bgra(16, 16, [220, 40, 30]);
        let p = extract_from_bgra(&bgra, 16, 16);
        assert_eq!(p.dominant, [220, 40, 30]);
        assert_eq!(p.dominant_hex(), "#dc281e");
        assert_eq!(p.vibrant, [220, 40, 30]);
        assert_eq!(p.swatches, vec![[220, 40, 30]]);
        assert_eq!(p.swatches_hex(), vec!["#dc281e"]);
        // Accent keeps red hue while staying light enough on dark UI surfaces.
        assert!(p.accent[0] > p.accent[1] && p.accent[0] > p.accent[2], "{:?}", p.accent);
        assert!(p.accent[1] > 100, "accent should have readable contrast: {:?}", p.accent);
    }

    #[test]
    fn multi_color_image_separates_dominant_vibrant_and_muted() {
        // 20x20 image: 65% dark navy, 20% vivid orange, 15% muted sage.
        let mut bgra = Vec::with_capacity(20 * 20 * 4);
        for i in 0..400 {
            let rgb = if i < 260 {
                [20, 30, 52]
            } else if i < 340 {
                [240, 120, 20]
            } else {
                [115, 138, 120]
            };
            bgra.extend_from_slice(&[rgb[2], rgb[1], rgb[0], 255]);
        }
        let p = extract_from_bgra(&bgra, 20, 20);
        assert_eq!(p.dominant, [20, 30, 52]);
        assert_eq!(p.vibrant, [240, 120, 20]);
        assert_eq!(p.muted, [115, 138, 120]);
        assert_eq!(p.swatches.len(), 3);
        assert!(p.accent[0] > p.accent[2], "accent follows vivid orange: {:?}", p.accent);
    }

    #[test]
    fn empty_or_transparent_image_returns_neutral_fallback() {
        let p = extract_from_bgra(&[], 0, 0);
        assert!(p.swatches.is_empty());
        assert_eq!(p.accent, NEUTRAL_ACCENT);

        let clear = vec![0u8; 8 * 8 * 4];
        let p2 = extract_from_bgra(&clear, 8, 8);
        assert!(p2.swatches.is_empty());
        assert_eq!(p2.accent, NEUTRAL_ACCENT);
    }

    #[test]
    fn greyscale_image_gets_neutral_accent() {
        let bgra = solid_bgra(16, 16, [90, 90, 90]);
        let p = extract_from_bgra(&bgra, 16, 16);
        assert_eq!(p.dominant, [90, 90, 90]);
        assert_eq!(p.accent, NEUTRAL_ACCENT);
    }

    #[test]
    fn extract_from_path_reads_encoded_png() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("cover.png");
        let img = image::RgbaImage::from_pixel(32, 32, image::Rgba([30, 160, 230, 255]));
        img.save(&file).unwrap();

        let p = extract_from_path(&file).unwrap();
        assert_eq!(p.dominant, [30, 160, 230]);
        assert_eq!(p.vibrant_hex(), "#1ea0e6");
        assert!(p.accent[2] > p.accent[0], "{:?}", p.accent);
    }

    #[test]
    fn extract_from_path_reads_avif_whatever_its_name() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("cover.jpg");
        std::fs::write(&file, crate::avif::fixtures::OPAQUE_6X4).unwrap();
        let p = extract_from_path(&file).unwrap();
        // Half red (200, 40, 40), half blue (40, 40, 200).
        let near = |c: [u8; 3], want: [u8; 3]| c.iter().zip(want).all(|(&x, y)| x.abs_diff(y) <= 40);
        assert!(near(p.dominant, [200, 40, 40]) || near(p.dominant, [40, 40, 200]), "{:?}", p.dominant);
    }
}
