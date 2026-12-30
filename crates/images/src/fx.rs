/// RGBA <-> BGRA in place.
pub fn swap_rb(buf: &mut [u8]) {
    for p in buf.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
    }
}

/// Composite straight-alpha pixels over black and make them opaque.
pub fn flatten_over_black(buf: &mut [u8]) {
    for p in buf.as_chunks_mut::<4>().0 {
        let a = p[3] as u32;
        if a != 255 {
            for c in &mut p[..3] {
                *c = ((*c as u32 * a + 127) / 255) as u8;
            }
            p[3] = 255;
        }
    }
}

/// The bottom `rows` rows of a `w`×`h` 4-channel image, upside down (its last
/// row first): what a floor under it reflects.
pub fn mirror_bottom(buf: &[u8], w: usize, h: usize, rows: usize) -> Vec<u8> {
    let stride = w * 4;
    let rows = rows.min(h);
    let mut out = Vec::with_capacity(stride * rows);
    for y in 0..rows {
        let src = h - 1 - y;
        out.extend_from_slice(&buf[src * stride..(src + 1) * stride]);
    }
    out
}

/// Fades a `w`×`h` RGBA / BGRA image out downwards: its alpha scaled from 1
/// on the top row to 0 below the last, along a curve (a reflection fades
/// fast near the floor, then trails off).
pub fn fade_down(buf: &mut [u8], w: usize, h: usize) {
    for y in 0..h {
        let t = 1. - y as f32 / h as f32;
        let k = t * t;
        for p in buf[y * w * 4..(y + 1) * w * 4].as_chunks_mut::<4>().0 {
            p[3] = (p[3] as f32 * k).round() as u8;
        }
    }
}

/// Soft-caps the brightness of RGBA pixels so white text stays legible over
/// them: relative luminance (linear light) above `knee` is rolled off towards
/// `cap`, scaling the pixel's linear RGB so the hue is kept. Pixels at or
/// below `knee` are untouched, so dark art keeps its look.
pub fn compress_highlights(buf: &mut [u8], knee: f32, cap: f32) {
    if !(cap > knee && knee > 0.) {
        return;
    }
    let span = cap - knee;
    let to_lin: [f32; 256] = std::array::from_fn(|i| {
        let c = i as f32 / 255.;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    });
    const STEPS: usize = 4096;
    let to_srgb: Vec<u8> = (0..STEPS)
        .map(|i| {
            let l = i as f32 / (STEPS - 1) as f32;
            let c = if l <= 0.003_130_8 { l * 12.92 } else { 1.055 * l.powf(1. / 2.4) - 0.055 };
            (c * 255.).round().clamp(0., 255.) as u8
        })
        .collect();
    for p in buf.as_chunks_mut::<4>().0 {
        let (r, g, b) = (to_lin[p[0] as usize], to_lin[p[1] as usize], to_lin[p[2] as usize]);
        let l = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        if l <= knee {
            continue;
        }
        let k = (knee + span * (1. - (-(l - knee) / span).exp())) / l;
        let enc = |c: f32| to_srgb[((c * k).clamp(0., 1.) * (STEPS - 1) as f32).round() as usize];
        (p[0], p[1], p[2]) = (enc(r), enc(g), enc(b));
    }
}

/// Make a logo legible against a background opposite in tone to the ink.
/// On a dark surface most artwork already reads well. Only lift dark marks
/// when they dominate the logo, so black shadows and outlines stay intact.
pub fn ink_logo(buf: &mut [u8], ink: (u8, u8, u8)) {
    if (299 * ink.0 as u32 + 587 * ink.1 as u32 + 114 * ink.2 as u32) < 128_000 {
        return ink_light_parts(buf, ink);
    }
    let dark = |p: &[u8; 4]| {
        let hi = p[0].max(p[1]).max(p[2]);
        let lo = p[0].min(p[1]).min(p[2]);
        hi < 96 && hi - lo < 32
    };
    let (mut black, mut total) = (0u64, 0u64);
    for p in buf.as_chunks::<4>().0 {
        total += u64::from(p[3]);
        if dark(p) {
            black += u64::from(p[3]);
        }
    }
    if total == 0 || black * 5 < total * 4 {
        return;
    }
    for p in buf.as_chunks_mut::<4>().0 {
        if p[3] > 0 && dark(p) {
            (p[0], p[1], p[2]) = ink;
        }
    }
}

/// Turns the light, nearly colourless parts of straight-alpha RGBA pixels (the
/// white of a logo) to `ink`, softly, so they read on a light surface; dark
/// and coloured parts stay. A logo with almost no light part (under 15 %: a
/// gold or red one, whose pale bits are highlights) is left as it is; inking
/// those would wear it away, and it reads on a light surface anyway. White
/// lettering next to a coloured emblem or inside a dark outline still gets
/// inked (measured on store logos: Dota 2 0.33, Counter-Strike 2 0.28, Luna
/// Abyss 0.21; Elden Ring's gold 0.03).
pub fn ink_light_parts(buf: &mut [u8], ink: (u8, u8, u8)) {
    let smooth = |e0: f32, e1: f32, x: f32| {
        let t = ((x - e0) / (e1 - e0)).clamp(0., 1.);
        t * t * (3. - 2. * t)
    };
    // How much of a pixel is "the white of a logo" (0..=1).
    let light = |p: &[u8; 4]| {
        let (r, g, b) = (p[0] as f32, p[1] as f32, p[2] as f32);
        let (hi, lo) = (r.max(g).max(b), r.min(g).min(b));
        let l = (0.299 * r + 0.587 * g + 0.114 * b) / 255.;
        let sat = if hi > 0. { (hi - lo) / hi } else { 0. };
        smooth(0.62, 0.85, l) * (1. - smooth(0.18, 0.4, sat))
    };
    let (mut lit, mut all) = (0f32, 0f32);
    for p in buf.as_chunks::<4>().0 {
        let a = p[3] as f32 / 255.;
        lit += a * light(p);
        all += a;
    }
    if all <= 0. || lit / all < 0.15 {
        return;
    }
    for p in buf.as_chunks_mut::<4>().0 {
        if p[3] == 0 {
            continue;
        }
        let (r, g, b) = (p[0] as f32, p[1] as f32, p[2] as f32);
        let w = light(p);
        if w > 0. {
            let mix = |c: f32, i: u8| (c + (i as f32 - c) * w).round() as u8;
            (p[0], p[1], p[2]) = (mix(r, ink.0), mix(g, ink.1), mix(b, ink.2));
        }
    }
}

/// CSS `saturate(s)` (feColorMatrix type=saturate, in sRGB space like CSS
/// filter shorthand). Works for RGBA or BGRA alike when `bgra` is set.
pub fn saturate(buf: &mut [u8], s: f32, bgra: bool) {
    if (s - 1.0).abs() < 1e-4 {
        return;
    }
    let s = s.max(0.0) as f64;
    let m = [
        [0.213 + 0.787 * s, 0.715 - 0.715 * s, 0.072 - 0.072 * s],
        [0.213 - 0.213 * s, 0.715 + 0.285 * s, 0.072 - 0.072 * s],
        [0.213 - 0.213 * s, 0.715 - 0.715 * s, 0.072 + 0.928 * s],
    ];
    // 16.16 fixed point
    let f = |v: f64| (v * 65536.0).round() as i32;
    let mi = [[f(m[0][0]), f(m[0][1]), f(m[0][2])], [f(m[1][0]), f(m[1][1]), f(m[1][2])], [f(m[2][0]), f(m[2][1]), f(m[2][2])]];
    let (ri, bi) = if bgra { (2, 0) } else { (0, 2) };
    for p in buf.as_chunks_mut::<4>().0 {
        let (r, g, b) = (p[ri] as i32, p[1] as i32, p[bi] as i32);
        let o = |row: &[i32; 3]| {
            let v = (row[0] * r + row[1] * g + row[2] * b + 32768) >> 16;
            v.clamp(0, 255) as u8
        };
        p[ri] = o(&mi[0]);
        p[1] = o(&mi[1]);
        p[bi] = o(&mi[2]);
    }
}

/// Box sizes whose successive application approximates a Gaussian of `sigma`
/// (Kutskir's "boxes for gauss"). Returns box *radii*.
pub fn box_radii(sigma: f32, n: usize) -> Vec<usize> {
    let sigma = sigma as f64;
    let nf = n as f64;
    let w_ideal = (12.0 * sigma * sigma / nf + 1.0).sqrt();
    let mut wl = w_ideal.floor() as i64;
    if wl % 2 == 0 {
        wl -= 1;
    }
    let wl = wl.max(1);
    let wu = wl + 2;
    let m_ideal = (12.0 * sigma * sigma - nf * (wl * wl) as f64 - 4.0 * nf * wl as f64 - 3.0 * nf) / (-4.0 * wl as f64 - 4.0);
    let m = m_ideal.round() as i64;
    (0..n as i64).map(|i| (if i < m { wl } else { wu } as usize - 1) / 2).collect()
}

#[inline(always)]
fn div_recip(n: usize) -> u64 {
    // round(2^24 / n); sum*recip + 2^23 >> 24 keeps constant images exact.
    ((1u64 << 24) + n as u64 / 2) / n as u64
}

fn box_h(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize) {
    let n = 2 * r + 1;
    let recip = div_recip(n);
    for y in 0..h {
        let row = &src[y * w * 4..(y + 1) * w * 4];
        let out = &mut dst[y * w * 4..(y + 1) * w * 4];
        let px = |i: usize| -> [u32; 4] {
            let o = i * 4;
            [row[o] as u32, row[o + 1] as u32, row[o + 2] as u32, row[o + 3] as u32]
        };
        // initial window for x = 0: indices -r..=r clamped
        let first = px(0);
        let mut sum = [first[0] * (r as u32 + 1), first[1] * (r as u32 + 1), first[2] * (r as u32 + 1), first[3] * (r as u32 + 1)];
        for k in 1..=r {
            let p = px(k.min(w - 1));
            for c in 0..4 {
                sum[c] += p[c];
            }
        }
        for x in 0..w {
            let o = x * 4;
            for c in 0..4 {
                out[o + c] = ((sum[c] as u64 * recip + (1 << 23)) >> 24) as u8;
            }
            let add = px((x + r + 1).min(w - 1));
            let sub = px(x.saturating_sub(r));
            for c in 0..4 {
                sum[c] = sum[c] + add[c] - sub[c];
            }
        }
    }
}

fn box_v(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize, sums: &mut Vec<u32>) {
    let n = 2 * r + 1;
    let recip = div_recip(n);
    let stride = w * 4;
    sums.clear();
    sums.resize(stride, 0);
    // window for y = 0: rows -r..=r clamped
    for (i, s) in sums.iter_mut().enumerate() {
        *s = src[i] as u32 * (r as u32 + 1);
    }
    for k in 1..=r {
        let row = &src[k.min(h - 1) * stride..][..stride];
        for (s, &v) in sums.iter_mut().zip(row) {
            *s += v as u32;
        }
    }
    for y in 0..h {
        let out = &mut dst[y * stride..(y + 1) * stride];
        for (o, &s) in out.iter_mut().zip(sums.iter()) {
            *o = ((s as u64 * recip + (1 << 23)) >> 24) as u8;
        }
        let add = &src[(y + r + 1).min(h - 1) * stride..][..stride];
        let sub = &src[y.saturating_sub(r) * stride..][..stride];
        for ((s, &a), &b) in sums.iter_mut().zip(add).zip(sub) {
            *s = *s + a as u32 - b as u32;
        }
    }
}

/// Gaussian blur approximation (3 box passes per axis, clamp-to-edge).
/// `sigma` is in pixels of `buf`. All four channels are blurred identically.
pub fn gaussian_blur(buf: &mut Vec<u8>, w: usize, h: usize, sigma: f32) {
    if sigma < 0.5 || w == 0 || h == 0 {
        return;
    }
    assert_eq!(buf.len(), w * h * 4);
    let radii = box_radii(sigma, 3);
    let mut tmp = vec![0u8; buf.len()];
    let mut sums = Vec::new();
    // Ping-pong between the two buffers; 6 passes => result ends up in `tmp`.
    let mut a: &mut Vec<u8> = buf;
    let mut b: &mut Vec<u8> = &mut tmp;
    for &r in &radii {
        box_h(a, b, w, h, r);
        std::mem::swap(&mut a, &mut b);
    }
    for &r in &radii {
        box_v(a, b, w, h, r, &mut sums);
        std::mem::swap(&mut a, &mut b);
    }
    // After 6 swaps `a` points at the buffer holding the final data, which is
    // `buf` again (even number of passes).
}

/// Cut a fifth of the width from each row. Only the two edge pixels
/// need fractional coverage. Keep any transparency in the artwork.
pub fn strip(buf: &mut [u8], w: usize, h: usize) {
    let inset = w as f32 * 0.2;
    for (y, row) in buf.chunks_exact_mut(w * 4).enumerate() {
        let left = inset * (1. - (y as f32 + 0.5) / h as f32);
        let right = left + w as f32 - inset;
        for x in 0..left.ceil() as usize {
            let a = &mut row[x * 4 + 3];
            *a = (*a as f32 * (x as f32 + 1. - left).max(0.)) as u8;
        }
        for x in right as usize..w {
            let a = &mut row[x * 4 + 3];
            *a = (*a as f32 * (right - x as f32).max(0.)) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagonal_mask_keeps_the_art_and_mirrors_the_two_edges() {
        let mut px = [128; 10 * 4 * 4];
        strip(&mut px, 10, 4);
        let alpha: Vec<_> = px.as_chunks::<4>().0.iter().map(|p| p[3]).collect();
        assert_eq!(&alpha[..3], &[0, 32, 128]);
        assert_eq!(alpha.iter().rev().copied().collect::<Vec<_>>(), alpha);
        for row in alpha.as_chunks::<10>().0 {
            assert_eq!(row.iter().map(|&a| a as u32).sum::<u32>(), 128 * 8);
        }
    }

    #[test]
    fn ink_lifts_dark_wordmarks_but_not_the_outlines_of_coloured_logos() {
        let ink = (243, 248, 255);
        let mut mark = [12, 12, 13, 255, 24, 24, 24, 76, 200, 20, 30, 72, 0, 0, 0, 0];
        ink_logo(&mut mark, ink);
        assert_eq!(mark, [243, 248, 255, 255, 243, 248, 255, 76, 200, 20, 30, 72, 0, 0, 0, 0]);
        let original = [5, 5, 5, 255, 249, 192, 31, 255, 231, 225, 211, 170];
        let mut logo = original;
        ink_logo(&mut logo, ink);
        assert_eq!(logo, original);
        ink_logo(&mut logo, (23, 32, 41));
        assert_eq!(logo, [5, 5, 5, 255, 249, 192, 31, 255, 23, 32, 41, 170]);
    }

    #[test]
    fn blur_impulse_response_is_gaussian() {
        let (w, h) = (201usize, 201usize);
        let sigma = 8.0f32;
        let mut buf = vec![0u8; w * h * 4];
        for y in 98..103 {
            for x in 98..103 {
                for c in 0..4 {
                    buf[(y * w + x) * 4 + c] = 255;
                }
            }
        }
        gaussian_blur(&mut buf, w, h, sigma);
        let y = 100;
        let (mut m0, mut m2) = (0.0f64, 0.0f64);
        for x in 0..w {
            let v = buf[(y * w + x) * 4] as f64;
            m0 += v;
            let d = x as f64 - 100.0;
            m2 += v * d * d;
        }
        let var = m2 / m0 - 2.0;
        let got = var.sqrt();
        assert!((got - sigma as f64).abs() / (sigma as f64) < 0.12, "measured sigma {got}");
        assert!(buf[(y * w + 100) * 4] >= buf[(y * w + 110) * 4]);
        assert_eq!(buf[(y * w + 90) * 4], buf[(y * w + 110) * 4]);
        assert_eq!(buf[(90 * w + 100) * 4], buf[(110 * w + 100) * 4]);
    }
}
