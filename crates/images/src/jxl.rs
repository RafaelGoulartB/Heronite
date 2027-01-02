use std::io::BufRead;

use jxl_oxide::{AllocTracker, EnumColourEncoding, InitializeResult, JxlImage, RenderingIntent};

use crate::decode::{fits_source_pixels, Channels, Raster, MAX_SOURCE_PIXELS};
use crate::error::{ImageError, Result};

const CODESTREAM: &[u8] = b"\xff\x0a";
const CONTAINER: &[u8] = b"\0\0\0\x0cJXL \r\n\x87\n";
const CHUNK_BYTES: usize = 4096;

/// Whether the first bytes identify a JPEG XL codestream or container.
pub fn is_jxl(head: &[u8]) -> bool {
    head.starts_with(CODESTREAM) || head.starts_with(CONTAINER)
}

fn failed(e: impl std::fmt::Display) -> ImageError {
    ImageError::Decode(format!("jxl: {e}"))
}

fn header(input: &mut impl BufRead) -> Result<JxlImage> {
    let mut uninit = JxlImage::builder().alloc_tracker(AllocTracker::with_limit((MAX_SOURCE_PIXELS * 4) as usize)).build_uninit();
    loop {
        let bytes = input.fill_buf()?;
        if bytes.is_empty() {
            break;
        }
        let consumed = uninit.feed_bytes(&bytes[..bytes.len().min(CHUNK_BYTES)]).map_err(failed)?;
        if consumed == 0 {
            break;
        }
        input.consume(consumed);
        match uninit.try_init().map_err(failed)? {
            InitializeResult::Initialized(image) => return Ok(image),
            InitializeResult::NeedMoreData(next) => uninit = next,
        }
    }
    Err(failed("incomplete image header"))
}

pub(crate) fn source_size(mut input: impl BufRead) -> Result<(u32, u32)> {
    let image = header(&mut input)?;
    Ok((image.width(), image.height()))
}

/// Check the first frame with the same memory budget as the artwork loader.
/// A valid header alone doesn't mean the decoder can render the picture.
pub fn validate_jxl(input: impl BufRead) -> Result<(u32, u32)> {
    decode(input).map(|raster| (raster.w, raster.h))
}

pub(crate) fn decode(mut input: impl BufRead) -> Result<Raster> {
    let mut image = header(&mut input)?;
    let (w, h) = (image.width(), image.height());
    if !fits_source_pixels(w, h) || w == 0 || h == 0 {
        return Err(failed(format!("image too large or empty ({w}x{h})")));
    }
    // Only load the first displayed frame, as for the other still formats.
    while image.num_loaded_keyframes() == 0 {
        let rest = input.fill_buf()?;
        if rest.is_empty() {
            break;
        }
        let consumed = image.feed_bytes(&rest[..rest.len().min(CHUNK_BYTES)]).map_err(failed)?;
        if consumed == 0 {
            break;
        }
        input.consume(consumed);
    }
    if image.num_loaded_keyframes() == 0 {
        return Err(failed("incomplete first frame"));
    }
    let intent = RenderingIntent::Relative;
    let encoding =
        if image.pixel_format().is_grayscale() { EnumColourEncoding::gray_srgb(intent) } else { EnumColourEncoding::srgb(intent) };
    image.request_color_encoding(encoding);
    let render = image.render_frame(0).map_err(failed)?;
    let mut stream = render.stream();
    let channels = stream.channels() as usize;
    if (stream.width(), stream.height()) != (w, h) || !(1..=4).contains(&channels) {
        return Err(failed("unexpected pixel format"));
    }
    let mut data = vec![0u8; w as usize * h as usize * channels];
    if stream.write_to_buffer(&mut data) != data.len() {
        return Err(failed("incomplete pixel data"));
    }
    let ch = if channels.is_multiple_of(2) { Channels::Rgba } else { Channels::Rgb };
    if channels <= 2 {
        let mut rgb = Vec::with_capacity(w as usize * h as usize * (channels + 2));
        for px in data.chunks_exact(channels) {
            rgb.extend_from_slice(&[px[0]; 3]);
            if channels == 2 {
                rgb.push(px[1]);
            }
        }
        data = rgb;
    }
    let opaque = ch == Channels::Rgb || data.as_chunks::<4>().0.iter().all(|px| px[3] == 255);
    if !opaque && image.image_header().metadata.ec_info.iter().find_map(|ec| ec.alpha_associated()) == Some(true) {
        // The resize pipeline expects straight alpha, not associated color samples.
        for px in data.as_chunks_mut::<4>().0 {
            let a = u32::from(px[3]);
            if a < 255 {
                for c in &mut px[..3] {
                    *c = (u32::from(*c) * 255 + a / 2).checked_div(a).unwrap_or(0).min(255) as u8;
                }
            }
        }
    }
    Ok(Raster { w, h, ch, opaque, data })
}

#[cfg(test)]
mod tests {
    use super::*;

    const OPAQUE: &[u8] = include_bytes!("../tests/fixtures/opaque-4x3.jxl");
    const ALPHA: &[u8] = include_bytes!("../tests/fixtures/alpha-4x3.jxl");
    const BOXED: &[u8] = include_bytes!("../tests/fixtures/container-4x3.jxl");

    #[test]
    fn signatures_and_dimensions() {
        for bytes in [OPAQUE, ALPHA, BOXED] {
            assert!(is_jxl(bytes));
            assert!(crate::decode::sniff(bytes));
            assert_eq!(crate::source_size(bytes).unwrap(), (4, 3));
        }
        assert!(!is_jxl(b"\xff\xd8\xff"));
        assert!(!is_jxl(b"\0\0\0\x18ftypavif"));
        assert!(!is_jxl(b"\xff"));
    }

    #[test]
    fn lossless_rgb_and_alpha() {
        let expected_rgb = [255, 0, 0, 0, 255, 0, 0, 0, 255, 20, 40, 60];
        for bytes in [OPAQUE, BOXED] {
            let raster = crate::decode::decode(bytes, 4, 3, false).unwrap();
            assert_eq!((raster.w, raster.h, raster.ch, raster.opaque), (4, 3, Channels::Rgb, true));
            assert_eq!(raster.data, expected_rgb.repeat(3));
        }
        let raster = crate::decode::decode(ALPHA, 4, 3, false).unwrap();
        assert_eq!((raster.w, raster.h, raster.ch, raster.opaque), (4, 3, Channels::Rgba, false));
        assert_eq!(raster.data.as_chunks::<4>().0.iter().map(|p| p[3]).collect::<Vec<_>>(), [255, 128, 0, 255].repeat(3));
    }

    #[test]
    fn lossy_frame_spans_multiple_chunks() {
        let bytes = include_bytes!("../tests/fixtures/lossy-96x96.jxl");
        assert!(bytes.len() > CHUNK_BYTES);
        let raster = decode(bytes.as_slice()).unwrap();
        assert_eq!((raster.w, raster.h, raster.ch, raster.opaque), (96, 96, Channels::Rgb, true));
        assert_eq!(raster.data.len(), 96 * 96 * 3);
        for (x, y, expected) in [(16, 16, [190u8, 50, 30]), (80, 80, [25, 150, 200])] {
            let start = (y * 96 + x) * 3;
            for (&actual, target) in raster.data[start..start + 3].iter().zip(expected) {
                assert!(actual.abs_diff(target) <= 8, "{actual} differs from {target}");
            }
        }
    }

    #[test]
    fn grayscale_expands_to_rgb() {
        let gray = include_bytes!("../tests/fixtures/gray-4x3.jxl");
        let raster = decode(gray.as_slice()).unwrap();
        assert_eq!((raster.w, raster.h, raster.ch, raster.opaque), (4, 3, Channels::Rgb, true));
        assert_eq!(raster.data, [0, 0, 0, 64, 64, 64, 128, 128, 128, 255, 255, 255].repeat(3));
    }

    #[test]
    fn oversized_header_is_rejected_before_rendering() {
        // A square 12,000 x 12,000 codestream header with default metadata.
        // No frame data is needed to reject it.
        let bytes = [0xff, 0x0a, 0xfc, 0x76, 0x21, 0x03];
        assert_eq!(source_size(&bytes[..]).unwrap(), (12_000, 12_000));
        assert!(matches!(decode(&bytes[..]), Err(ImageError::Decode(ref e)) if e.contains("image too large")));
    }

    #[test]
    fn incomplete_input() {
        for bytes in [CODESTREAM, CONTAINER, &OPAQUE[..8]] {
            assert!(decode(bytes).is_err());
        }
    }
}
