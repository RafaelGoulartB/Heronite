//! The files a theme brings, checked before anything draws them:
//!
//! - pictures ([`validate_image`]): a static PNG, JPEG or WebP, its header
//!   read before any decoding (at most [`MAX_IMAGE_SIDE`] px a side and
//!   [`MAX_IMAGE_PIXELS`] in all; no animated WebP, GIF or APNG), then
//!   decoded once within those limits;
//! - fonts ([`validate_font`]): one static TrueType or OpenType face (no
//!   collection, no variable font) with the tables a face needs, named as
//!   the theme says, and not one of the app's own families;
//! - icons ([`validate_svg`]): small SVG with nothing that reaches outside
//!   (no pictures, text, foreign content, external links or imports);
//! - colours ([`check_palette_contrast`]): text, muted and accent readable
//!   on page and panel, the on-colours on what they sit on.

use std::io::Cursor;

use heronite_data::appearance::contrast;

use crate::manifest::{BaseScheme, ThemeManifest, ThemePalette};
use crate::tokens::Rgba8;
use crate::ThemeError;

/// The longest side of a picture, px.
pub const MAX_IMAGE_SIDE: u32 = 4096;
/// The most pixels a picture may have (16 MP).
pub const MAX_IMAGE_PIXELS: u64 = 16_000_000;
/// The largest picture file.
pub const MAX_IMAGE_BYTES: u64 = 4 * 1024 * 1024;
/// The largest preview.
pub const MAX_PREVIEW_BYTES: u64 = 512 * 1024;
/// The largest font file.
pub const MAX_FONT_BYTES: u64 = 2 * 1024 * 1024;
/// The largest icon.
pub const MAX_SVG_BYTES: u64 = 64 * 1024;
/// The most elements an icon may have.
pub const MAX_SVG_NODES: usize = 500;
/// The contrast text must have on what it sits on.
pub const MIN_CONTRAST: f32 = 4.5;
/// The app's own families, which a theme's font may not take the name of.
pub const RESERVED_FAMILIES: &[&str] = &["Cabin", "Rubik", "Noto Sans Mono", ".SystemUIFont"];

/// What a picture file is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PictureFormat {
    Png,
    Jpeg,
    WebP,
}

/// A picture's header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PictureInfo {
    pub format: PictureFormat,
    pub width: u32,
    pub height: u32,
    pub animated: bool,
}

fn asset(msg: impl Into<String>) -> ThemeError {
    ThemeError::Asset(msg.into())
}

fn u32_le(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn u32_be(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn u16_be(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u24_le(b: &[u8], at: usize) -> Option<u32> {
    let s = b.get(at..at + 3)?;
    Some(s[0] as u32 | (s[1] as u32) << 8 | (s[2] as u32) << 16)
}

/// Reads a picture's header: its format, size and whether it moves. Only
/// PNG, JPEG and WebP are pictures a theme may bring.
pub fn sniff_picture(b: &[u8]) -> Result<PictureInfo, String> {
    if b.starts_with(b"GIF8") {
        return Err("a GIF; use a static PNG, JPEG or WebP".into());
    }
    if b.len() >= 12 && &b[..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        return sniff_webp(b);
    }
    if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        return sniff_png(b);
    }
    if b.starts_with(b"\xff\xd8\xff") {
        return sniff_jpeg(b);
    }
    Err("not a PNG, JPEG or WebP picture".into())
}

fn sniff_webp(b: &[u8]) -> Result<PictureInfo, String> {
    let riff = u32_le(b, 4).ok_or("a broken WebP")? as usize;
    if riff + 8 != b.len() {
        return Err("the WebP's RIFF size does not match the file".into());
    }
    let mut size = None;
    let mut animated = false;
    let mut at = 12;
    while at + 8 <= b.len() {
        let tag = &b[at..at + 4];
        let len = u32_le(b, at + 4).ok_or("a broken WebP chunk")? as usize;
        let data = at + 8;
        let end = data.checked_add(len).filter(|e| *e <= b.len()).ok_or("a WebP chunk runs past the file")?;
        match tag {
            b"VP8X" => {
                let flags = *b.get(data).ok_or("a broken VP8X chunk")?;
                animated |= flags & 0x02 != 0;
                let w = u24_le(b, data + 4).ok_or("a broken VP8X chunk")? + 1;
                let h = u24_le(b, data + 7).ok_or("a broken VP8X chunk")? + 1;
                size = size.or(Some((w, h)));
            }
            b"VP8 " => {
                if b.get(data + 3..data + 6) != Some(b"\x9d\x01\x2a") {
                    return Err("not a valid lossy WebP".into());
                }
                let w = u16::from_le_bytes(b.get(data + 6..data + 8).ok_or("short")?.try_into().map_err(|_| "short")?) & 0x3fff;
                let h = u16::from_le_bytes(b.get(data + 8..data + 10).ok_or("short")?.try_into().map_err(|_| "short")?) & 0x3fff;
                size = size.or(Some((w as u32, h as u32)));
            }
            b"VP8L" => {
                if b.get(data) != Some(&0x2f) {
                    return Err("not a valid lossless WebP".into());
                }
                let bits = u32_le(b, data + 1).ok_or("a broken VP8L chunk")?;
                size = size.or(Some(((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1)));
            }
            b"ANIM" | b"ANMF" => animated = true,
            _ => {}
        }
        at = end + (len & 1);
    }
    let (width, height) = size.ok_or("a WebP without a picture")?;
    Ok(PictureInfo { format: PictureFormat::WebP, width, height, animated })
}

fn sniff_png(b: &[u8]) -> Result<PictureInfo, String> {
    if b.get(12..16) != Some(b"IHDR") {
        return Err("a PNG without its header".into());
    }
    let width = u32_be(b, 16).ok_or("a broken PNG")?;
    let height = u32_be(b, 20).ok_or("a broken PNG")?;
    let mut animated = false;
    let mut at = 8;
    while at + 8 <= b.len() {
        let len = u32_be(b, at).ok_or("a broken PNG chunk")? as usize;
        let tag = &b[at + 4..at + 8];
        if tag == b"acTL" {
            animated = true;
        }
        if tag == b"IDAT" || tag == b"IEND" {
            break;
        }
        at = at.checked_add(12 + len).ok_or("a broken PNG chunk")?;
    }
    Ok(PictureInfo { format: PictureFormat::Png, width, height, animated })
}

fn sniff_jpeg(b: &[u8]) -> Result<PictureInfo, String> {
    let mut i = 2;
    while i + 9 < b.len() {
        if b[i] != 0xff {
            i += 1;
            continue;
        }
        let marker = b[i + 1];
        if matches!(marker, 0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf) {
            let height = u16_be(b, i + 5).ok_or("a broken JPEG")? as u32;
            let width = u16_be(b, i + 7).ok_or("a broken JPEG")? as u32;
            return Ok(PictureInfo { format: PictureFormat::Jpeg, width, height, animated: false });
        }
        if marker == 0xff || marker == 0x01 || (0xd0..=0xd9).contains(&marker) {
            i += if marker == 0xff { 1 } else { 2 };
            continue;
        }
        let len = u16_be(b, i + 2).ok_or("a broken JPEG")? as usize;
        i += 2 + len;
    }
    Err("no size in the JPEG".into())
}

/// Checks a picture of the theme (`name` is what errors name): a static
/// PNG, JPEG or WebP within the size limits, which decodes.
pub fn validate_image(bytes: &[u8], name: &str) -> Result<PictureInfo, ThemeError> {
    if bytes.len() as u64 > MAX_IMAGE_BYTES {
        return Err(ThemeError::TooLarge(format!("{name} is larger than {MAX_IMAGE_BYTES} bytes")));
    }
    let info = sniff_picture(bytes).map_err(|e| asset(format!("{name}: {e}")))?;
    if info.animated {
        return Err(asset(format!("{name}: animated pictures are not allowed")));
    }
    if info.width == 0 || info.height == 0 || info.width > MAX_IMAGE_SIDE || info.height > MAX_IMAGE_SIDE {
        return Err(asset(format!("{name}: is {}x{}; a side may be 1 to {MAX_IMAGE_SIDE} px", info.width, info.height)));
    }
    if info.width as u64 * info.height as u64 > MAX_IMAGE_PIXELS {
        return Err(asset(format!("{name}: is {}x{}; at most {MAX_IMAGE_PIXELS} pixels", info.width, info.height)));
    }
    let format = match info.format {
        PictureFormat::Png => image::ImageFormat::Png,
        PictureFormat::Jpeg => image::ImageFormat::Jpeg,
        PictureFormat::WebP => image::ImageFormat::WebP,
    };
    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_SIDE);
    limits.max_image_height = Some(MAX_IMAGE_SIDE);
    limits.max_alloc = Some(MAX_IMAGE_PIXELS * 8 + 16 * 1024 * 1024);
    reader.limits(limits);
    let decoded = reader.decode().map_err(|e| asset(format!("{name}: does not decode: {e}")))?;
    if (decoded.width(), decoded.height()) != (info.width, info.height) {
        return Err(asset(format!(
            "{name}: its header says {}x{}, it decodes to {}x{}",
            info.width,
            info.height,
            decoded.width(),
            decoded.height()
        )));
    }
    Ok(info)
}

/// Checks a preview (`preview.webp`, `preview-light.webp`): a static WebP
/// picture of at most [`MAX_PREVIEW_BYTES`].
pub fn validate_preview(bytes: &[u8], name: &str) -> Result<PictureInfo, ThemeError> {
    if bytes.len() as u64 > MAX_PREVIEW_BYTES {
        return Err(ThemeError::TooLarge(format!("{name} is larger than {MAX_PREVIEW_BYTES} bytes")));
    }
    let info = validate_image(bytes, name)?;
    if info.format != PictureFormat::WebP {
        return Err(asset(format!("{name}: a preview is a WebP picture")));
    }
    Ok(info)
}

/// What a font's name table says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FontInfo {
    /// nameID 1.
    pub family: String,
    /// nameID 16, when it has one.
    pub typographic_family: Option<String>,
    /// nameID 2.
    pub subfamily: Option<String>,
}

fn names_of(face: &ttf_parser::Face, id: u16) -> Vec<String> {
    let mut out: Vec<String> =
        face.names().into_iter().filter(|n| n.name_id == id).filter_map(|n| n.to_string()).map(|s| s.trim().to_owned()).collect();
    out.dedup();
    out
}

/// Checks a font file the theme declares as `family`: one static face
/// (`.ttf` or `.otf`, no collection, no `fvar`) of at most
/// [`MAX_FONT_BYTES`], with `head`, `hhea`, `maxp`, `cmap` and `name`,
/// whose family name (nameID 1, and nameID 16 when it has one) is `family`,
/// and not one of [`RESERVED_FAMILIES`].
pub fn validate_font(bytes: &[u8], family: &str, name: &str) -> Result<FontInfo, ThemeError> {
    if bytes.len() as u64 > MAX_FONT_BYTES {
        return Err(ThemeError::TooLarge(format!("{name} is larger than {MAX_FONT_BYTES} bytes")));
    }
    let lower = name.to_ascii_lowercase();
    if !(lower.ends_with(".ttf") || lower.ends_with(".otf")) {
        return Err(asset(format!("{name}: a font is a .ttf or .otf file")));
    }
    if bytes.starts_with(b"ttcf") || ttf_parser::fonts_in_collection(bytes).is_some() {
        return Err(asset(format!("{name}: a font collection; use one face a file")));
    }
    if bytes.starts_with(b"wOFF") || bytes.starts_with(b"wOF2") {
        return Err(asset(format!("{name}: a WOFF font; use the .ttf or .otf")));
    }
    let face = ttf_parser::Face::parse(bytes, 0).map_err(|e| asset(format!("{name}: not a font: {e}")))?;
    let raw = face.raw_face();
    for table in [b"head", b"hhea", b"maxp", b"cmap", b"name"] {
        if raw.table(ttf_parser::Tag::from_bytes(table)).is_none() {
            return Err(asset(format!("{name}: has no {} table", String::from_utf8_lossy(table))));
        }
    }
    if raw.table(ttf_parser::Tag::from_bytes(b"fvar")).is_some() {
        return Err(asset(format!("{name}: a variable font; use static faces")));
    }
    let families = names_of(&face, ttf_parser::name_id::FAMILY);
    let typographic = names_of(&face, ttf_parser::name_id::TYPOGRAPHIC_FAMILY);
    let reserved = |f: &str| RESERVED_FAMILIES.iter().any(|r| r.eq_ignore_ascii_case(f.trim()));
    if reserved(family) || families.iter().chain(&typographic).any(|f| reserved(f)) {
        return Err(asset(format!("{name}: \"{family}\" is one of the app's own fonts ({})", RESERVED_FAMILIES.join(", "))));
    }
    if !families.iter().any(|f| f == family) {
        return Err(asset(format!("{name}: its family is {:?}, the theme says \"{family}\"", families.first().map_or("", String::as_str))));
    }
    if !typographic.is_empty() && !typographic.iter().any(|f| f == family) {
        return Err(asset(format!("{name}: its typographic family is \"{}\", the theme says \"{family}\"", typographic[0])));
    }
    Ok(FontInfo {
        family: family.to_owned(),
        typographic_family: typographic.into_iter().next(),
        subfamily: names_of(&face, ttf_parser::name_id::SUBFAMILY).into_iter().next(),
    })
}

/// Elements an icon may not have: they show pictures, text or other
/// documents, run scripts or link elsewhere.
const SVG_FORBIDDEN: &[&str] =
    &["image", "text", "tspan", "textPath", "foreignObject", "script", "a", "iframe", "audio", "video", "feImage", "font", "font-face"];

/// Checks an icon: UTF-8 SVG of at most [`MAX_SVG_BYTES`] and
/// [`MAX_SVG_NODES`] elements, nothing in it that shows a picture or text
/// or reaches outside (external `href`, `url(...)` but to itself,
/// `@import`, scripts, event attributes), which `usvg` reads with no folder
/// to look up resources in.
pub fn validate_svg(bytes: &[u8], name: &str) -> Result<(), ThemeError> {
    if bytes.len() as u64 > MAX_SVG_BYTES {
        return Err(ThemeError::TooLarge(format!("{name} is larger than {MAX_SVG_BYTES} bytes")));
    }
    let bad = |msg: &str| asset(format!("{name}: {msg}"));
    let text = std::str::from_utf8(bytes).map_err(|_| bad("not UTF-8 text (a compressed .svgz is not allowed)"))?;
    let opts = roxmltree::ParsingOptions { allow_dtd: false, nodes_limit: 8 * 1024, ..Default::default() };
    let doc = roxmltree::Document::parse_with_options(text, opts).map_err(|e| bad(&format!("not SVG: {e}")))?;
    if doc.root_element().tag_name().name() != "svg" {
        return Err(bad("the root element must be <svg>"));
    }
    let outside = |v: &str| {
        let lower = v.to_ascii_lowercase();
        lower.contains("@import")
            || lower.match_indices("url(").any(|(i, _)| !lower[i + 4..].trim_start().trim_start_matches(['\'', '"']).starts_with('#'))
    };
    let mut elements = 0;
    for node in doc.descendants() {
        if node.is_text() && node.parent_element().is_some_and(|p| p.tag_name().name() == "style") && node.text().is_some_and(outside) {
            return Err(bad("a style may not @import or use url(...) outside the icon"));
        }
        if !node.is_element() {
            continue;
        }
        elements += 1;
        if elements > MAX_SVG_NODES {
            return Err(bad(&format!("more than {MAX_SVG_NODES} elements")));
        }
        let tag = node.tag_name().name();
        if SVG_FORBIDDEN.contains(&tag) {
            return Err(bad(&format!("<{tag}> is not allowed in an icon")));
        }
        for a in node.attributes() {
            let attr = a.name();
            if attr.to_ascii_lowercase().starts_with("on") {
                return Err(bad(&format!("the {attr} attribute is not allowed in an icon")));
            }
            if attr == "href" && !a.value().trim().starts_with('#') {
                return Err(bad("an href may only point inside the icon (#id)"));
            }
            if outside(a.value()) {
                return Err(bad(&format!("{attr} may not @import or use url(...) outside the icon")));
            }
        }
    }
    let options = usvg::Options { resources_dir: None, ..usvg::Options::default() };
    usvg::Tree::from_str(text, &options).map_err(|e| bad(&format!("not an SVG this build draws: {e}")))?;
    Ok(())
}

/// A pair of colours of a palette with too little contrast.
#[derive(Clone, Debug, PartialEq)]
pub struct ContrastIssue {
    pub scheme: BaseScheme,
    /// The variant's id, `None` for the theme's own colours.
    pub variant: Option<String>,
    pub fg: &'static str,
    pub bg: &'static str,
    pub ratio: f32,
}

impl std::fmt::Display for ContrastIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let variant = self.variant.as_deref().map(|v| format!(" (variant {v})")).unwrap_or_default();
        write!(
            f,
            "palette.{}{variant}: {} on {} is {:.2}:1; it should be at least {MIN_CONTRAST}:1",
            self.scheme.as_str(),
            self.fg,
            self.bg,
            self.ratio
        )
    }
}

/// The contrast of `a` on `b`, opaque.
pub fn contrast_of(a: Rgba8, b: Rgba8) -> f32 {
    contrast(a.to_rgb(), b.to_rgb())
}

/// The pairs of `p` with less than [`MIN_CONTRAST`]: text, muted and
/// accent on page and panel, `on_accent` on accent, `play_text` on play.
pub fn check_palette_contrast(p: &ThemePalette) -> Vec<(&'static str, &'static str, f32)> {
    let mut pairs: Vec<(&'static str, &'static str)> = Vec::new();
    for fg in ["text", "muted", "accent"] {
        for bg in ["page", "panel"] {
            pairs.push((fg, bg));
        }
    }
    pairs.push(("on_accent", "accent"));
    pairs.push(("play_text", "play"));
    pairs
        .into_iter()
        .filter_map(|(fg, bg)| {
            let ratio = contrast_of(p.get(fg)?, p.get(bg)?);
            (ratio < MIN_CONTRAST).then_some((fg, bg, ratio))
        })
        .collect()
}

/// [`check_palette_contrast`] for every scheme of `m`, its own colours and
/// each variant's.
pub fn check_manifest_contrast(m: &ThemeManifest) -> Vec<ContrastIssue> {
    let mut out = Vec::new();
    for scheme in &m.schemes {
        let Some(base) = m.palette.get(*scheme) else { continue };
        let mut palettes = vec![(None, *base)];
        for v in &m.variants {
            let patched = v.patch.palette.get(*scheme).map_or(*base, |p| base.patched(p));
            palettes.push((Some(v.id.clone()), patched));
        }
        for (variant, p) in palettes {
            for (fg, bg, ratio) in check_palette_contrast(&p) {
                out.push(ContrastIssue { scheme: *scheme, variant: variant.clone(), fg, bg, ratio });
            }
        }
    }
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn png(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(w, h, image::Rgba([10, 20, 30, 255]));
        let mut out = Vec::new();
        image::DynamicImage::ImageRgba8(img).write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
        out
    }

    pub(crate) fn webp(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(w, h, image::Rgba([10, 20, 30, 255]));
        let mut out = Vec::new();
        image::DynamicImage::ImageRgba8(img).write_to(&mut Cursor::new(&mut out), image::ImageFormat::WebP).unwrap();
        out
    }

    fn jpeg(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbImage::from_pixel(w, h, image::Rgb([10, 20, 30]));
        let mut out = Vec::new();
        image::DynamicImage::ImageRgb8(img).write_to(&mut Cursor::new(&mut out), image::ImageFormat::Jpeg).unwrap();
        out
    }

    #[test]
    fn static_pictures_pass() {
        for (bytes, format) in [(png(64, 32), PictureFormat::Png), (jpeg(64, 32), PictureFormat::Jpeg), (webp(64, 32), PictureFormat::WebP)]
        {
            let info = validate_image(&bytes, "images/x").unwrap();
            assert_eq!((info.format, info.width, info.height, info.animated), (format, 64, 32, false));
        }
        assert!(validate_preview(&webp(960, 600), "preview.webp").is_ok());
        assert!(validate_preview(&png(96, 60), "preview.webp").is_err(), "a preview is a WebP");
    }

    #[test]
    fn the_real_pictures_pass() {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/showcase/");
        for rel in [
            "frosted-glass/preview.webp",
            "frosted-glass/preview-light.webp",
            "bento-grid/preview.webp",
            "bento-grid/preview-light.webp",
            "classic-client/preview.webp",
        ] {
            let bytes = std::fs::read(format!("{root}{rel}")).unwrap();
            let info = validate_image(&bytes, rel).unwrap();
            assert_eq!(info.format, PictureFormat::WebP, "{rel}");
        }
    }

    #[test]
    fn moving_large_or_broken_pictures_are_refused() {
        assert!(validate_image(b"GIF89a\x01\x00\x01\x00", "a.gif").unwrap_err().to_string().contains("GIF"));
        assert!(validate_image(b"<svg/>", "a.png").is_err());
        // An APNG: an acTL chunk before the picture's data.
        let mut apng = png(8, 8);
        let at = 8 + 25; // signature, IHDR (4 + 4 + 13 + 4)
        let mut actl = Vec::new();
        actl.extend_from_slice(&8u32.to_be_bytes());
        actl.extend_from_slice(b"acTL");
        actl.extend_from_slice(&[0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0]);
        apng.splice(at..at, actl);
        assert!(validate_image(&apng, "a.png").unwrap_err().to_string().contains("animated"));
        // An animated WebP: the VP8X flag.
        let mut anim = Vec::new();
        let mut body = b"WEBPVP8X".to_vec();
        body.extend_from_slice(&10u32.to_le_bytes());
        body.extend_from_slice(&[0x02, 0, 0, 0, 7, 0, 0, 7, 0, 0]);
        anim.extend_from_slice(b"RIFF");
        anim.extend_from_slice(&(body.len() as u32).to_le_bytes());
        anim.extend_from_slice(&body);
        assert!(validate_image(&anim, "a.webp").unwrap_err().to_string().contains("animated"));
        // Sizes come from the header, before any decoding: a PNG that says
        // it is 5000 px wide is refused without being decoded.
        let mut huge = png(8, 8);
        huge[16..20].copy_from_slice(&5000u32.to_be_bytes());
        assert!(validate_image(&huge, "a.png").unwrap_err().to_string().contains("5000x8"));
        let mut many = png(8, 8);
        many[16..20].copy_from_slice(&4096u32.to_be_bytes());
        many[20..24].copy_from_slice(&4096u32.to_be_bytes());
        assert!(validate_image(&many, "a.png").unwrap_err().to_string().contains("pixels"));
        // A header that lies about the rest does not decode.
        let mut broken = png(8, 8);
        let len = broken.len();
        broken.truncate(len - 20);
        assert!(validate_image(&broken, "a.png").is_err());
        let mut riff = webp(8, 8);
        riff.push(0);
        assert!(validate_image(&riff, "a.webp").unwrap_err().to_string().contains("RIFF"));
        assert!(validate_image(&vec![0; MAX_IMAGE_BYTES as usize + 1], "a.png").is_err());
    }

    /// A tiny sfnt with the given name records (nameID, text) and tables.
    pub(crate) fn tiny_font(names: &[(u16, &str)], fvar: bool) -> Vec<u8> {
        let mut head = vec![0u8; 54];
        head[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
        head[12..16].copy_from_slice(&0x5F0F_3CF5u32.to_be_bytes());
        head[18..20].copy_from_slice(&1000u16.to_be_bytes());
        let mut hhea = vec![0u8; 36];
        hhea[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
        hhea[34..36].copy_from_slice(&1u16.to_be_bytes());
        let mut maxp = Vec::new();
        maxp.extend_from_slice(&0x0000_5000u32.to_be_bytes());
        maxp.extend_from_slice(&1u16.to_be_bytes());
        let cmap = vec![0u8, 0, 0, 0];
        let mut strings = Vec::new();
        let mut records = Vec::new();
        for (id, text) in names {
            let utf16: Vec<u8> = text.encode_utf16().flat_map(|u| u.to_be_bytes()).collect();
            for v in [3u16, 1, 0x409, *id, utf16.len() as u16, strings.len() as u16] {
                records.extend_from_slice(&v.to_be_bytes());
            }
            strings.extend_from_slice(&utf16);
        }
        let mut name = Vec::new();
        for v in [0u16, names.len() as u16, (6 + records.len()) as u16] {
            name.extend_from_slice(&v.to_be_bytes());
        }
        name.extend_from_slice(&records);
        name.extend_from_slice(&strings);
        let mut tables: Vec<(&[u8; 4], Vec<u8>)> =
            vec![(b"cmap", cmap), (b"head", head), (b"hhea", hhea), (b"maxp", maxp), (b"name", name)];
        if fvar {
            tables.insert(1, (b"fvar", vec![0u8; 16]));
        }
        let mut out = Vec::new();
        out.extend_from_slice(&0x0001_0000u32.to_be_bytes());
        out.extend_from_slice(&(tables.len() as u16).to_be_bytes());
        out.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
        let mut offset = 12 + 16 * tables.len();
        let mut data = Vec::new();
        for (tag, bytes) in &tables {
            out.extend_from_slice(*tag);
            out.extend_from_slice(&0u32.to_be_bytes());
            out.extend_from_slice(&(offset as u32).to_be_bytes());
            out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
            let mut padded = bytes.clone();
            while padded.len() % 4 != 0 {
                padded.push(0);
            }
            offset += padded.len();
            data.extend_from_slice(&padded);
        }
        out.extend_from_slice(&data);
        out
    }

    #[test]
    fn fonts_named_as_declared() {
        let font = tiny_font(&[(1, "Atkinson"), (2, "Regular")], false);
        let info = validate_font(&font, "Atkinson", "fonts/a.ttf").unwrap();
        assert_eq!(info.subfamily.as_deref(), Some("Regular"));
        assert!(validate_font(&font, "Other", "fonts/a.ttf").unwrap_err().to_string().contains("family"));
        assert!(validate_font(&font, "Atkinson", "fonts/a.woff").is_err());
        let typo = tiny_font(&[(1, "Atkinson"), (16, "Atkinson Hyper")], false);
        assert!(validate_font(&typo, "Atkinson", "fonts/a.ttf").unwrap_err().to_string().contains("typographic"));
        let both = tiny_font(&[(1, "Atkinson"), (16, "Atkinson")], false);
        assert_eq!(validate_font(&both, "Atkinson", "fonts/a.otf").unwrap().typographic_family.as_deref(), Some("Atkinson"));
    }

    #[test]
    fn collections_variable_and_reserved_fonts_are_refused() {
        assert!(validate_font(&tiny_font(&[(1, "Atkinson")], true), "Atkinson", "fonts/a.ttf")
            .unwrap_err()
            .to_string()
            .contains("variable"));
        let mut ttc = b"ttcf\x00\x01\x00\x00\x00\x00\x00\x01\x00\x00\x00\x10".to_vec();
        ttc.extend(tiny_font(&[(1, "Atkinson")], false));
        assert!(validate_font(&ttc, "Atkinson", "fonts/a.ttf").unwrap_err().to_string().contains("collection"));
        assert!(validate_font(&tiny_font(&[(1, "rubik")], false), "rubik", "fonts/a.ttf").unwrap_err().to_string().contains("app's own"));
        assert!(validate_font(&tiny_font(&[(1, "Mine"), (16, "Noto Sans Mono")], false), "Mine", "fonts/a.ttf").is_err());
        let cabin = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../app/assets/fonts/Cabin-400.ttf")).unwrap();
        assert!(validate_font(&cabin, "Cabin", "fonts/Cabin.ttf").unwrap_err().to_string().contains("app's own"));
        assert!(validate_font(&cabin, "Not Cabin", "fonts/Cabin.ttf").is_err(), "named Cabin inside");
        assert!(validate_font(b"\x00\x01\x00\x00garbage", "X", "fonts/a.ttf").is_err());
        // No name table.
        let mut no_name = tiny_font(&[], false);
        let at = no_name.windows(4).position(|w| w == b"name").unwrap();
        no_name[at..at + 4].copy_from_slice(b"nome");
        assert!(validate_font(&no_name, "X", "fonts/a.ttf").unwrap_err().to_string().contains("name table"));
        assert!(validate_font(&vec![0; MAX_FONT_BYTES as usize + 1], "X", "fonts/a.ttf").is_err());
    }

    const ICON: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="currentColor"><path d="M7 4L20 12L7 20Z"/></svg>"#;

    #[test]
    fn plain_icons_pass() {
        validate_svg(ICON.as_bytes(), "icons/play.svg").unwrap();
        let local = r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 24 24"><defs><linearGradient id="g"><stop offset="0" stop-color="#fff"/></linearGradient><path id="p" d="M0 0H4V4Z"/></defs><use xlink:href="#p"/><rect width="4" height="4" fill="url(#g)"/><style>path { fill: url( '#g'); }</style></svg>"##;
        validate_svg(local.as_bytes(), "icons/local.svg").unwrap();
        for rel in ["frosted-glass/icons/settings.svg", "classic-client/icons/play_arrow.svg", "bento-grid/icons/grid_view.svg"] {
            let bytes = std::fs::read(format!("{}/tests/fixtures/showcase/{rel}", env!("CARGO_MANIFEST_DIR"))).unwrap();
            validate_svg(&bytes, rel).unwrap();
        }
    }

    #[test]
    fn icons_that_reach_outside_are_refused() {
        let wrap = |inner: &str| {
            format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 24 24">{inner}</svg>"#
            )
        };
        for bad in [
            wrap(r#"<image href="https://evil.org/x.png" width="4" height="4"/>"#),
            wrap(r#"<image href="data:image/png;base64,AAAA"/>"#),
            wrap(r#"<text x="0" y="10">hi</text>"#),
            wrap(r#"<foreignObject><div/></foreignObject>"#),
            wrap(r#"<script>alert(1)</script>"#),
            wrap(r#"<a href="https://x.org"><path d="M0 0H1V1Z"/></a>"#),
            wrap(r#"<use xlink:href="other.svg#p"/>"#),
            wrap(r#"<use href="/etc/passwd"/>"#),
            wrap(r#"<path d="M0 0H1V1Z" onclick="x()"/>"#),
            wrap(r#"<path d="M0 0H1V1Z" fill="url(https://x.org/a.svg#g)"/>"#),
            wrap(r#"<path d="M0 0H1V1Z" style="fill: url(file:///x)"/>"#),
            wrap(r#"<style>@import url(https://x.org/a.css);</style>"#),
            wrap(r#"<style>path { fill: url(x.svg#g) }</style>"#),
            "<html/>".to_owned(),
            "not xml".to_owned(),
            r#"<!DOCTYPE svg [<!ENTITY a "a">]><svg xmlns="http://www.w3.org/2000/svg"/>"#.to_owned(),
            wrap(&"<g/>".repeat(MAX_SVG_NODES)),
        ] {
            assert!(validate_svg(bad.as_bytes(), "icons/x.svg").is_err(), "{bad}");
        }
        assert!(validate_svg(&[0x1f, 0x8b, 8, 0], "icons/x.svg").is_err(), "svgz");
        let big = wrap(&format!("<!-- {} -->", "x".repeat(MAX_SVG_BYTES as usize)));
        assert!(validate_svg(big.as_bytes(), "icons/x.svg").is_err());
    }

    #[test]
    fn contrast() {
        let m = crate::manifest::ThemeManifest::parse(&format!(
            "{}\n[[variants]]\nid = \"dim\"\nname = \"Dim\"\n[variants.palette.dark]\nmuted = \"#20242c\"\n",
            crate::manifest::tests::MINIMAL
        ))
        .unwrap();
        assert!(check_palette_contrast(m.palette.dark.as_ref().unwrap()).is_empty());
        let issues = check_manifest_contrast(&m);
        assert_eq!(issues.len(), 2, "{issues:?}");
        assert!(issues.iter().all(|i| i.variant.as_deref() == Some("dim") && i.fg == "muted"));
        assert!(issues[0].to_string().contains("muted on page"));
        assert!((contrast_of(Rgba8::BLACK, Rgba8::WHITE) - 21.).abs() < 0.01);
    }
}
