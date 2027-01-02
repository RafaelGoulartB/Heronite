pub mod animation;
mod avif;
mod decode;
mod error;
mod fetch;
pub mod fx;
pub mod geometry;
mod jxl;
mod loader;
mod look;
pub mod palette;
pub mod public;
pub mod render;
mod resize;
pub mod thumbs;

pub use avif::is_avif;
pub use decode::{file_dimensions, fits_source_pixels, source_size, MAX_SOURCE_PIXELS};
pub use error::{ImageError, Result};
pub use fetch::{cache_path, url_digest};
pub use jxl::{is_jxl, validate_jxl};
pub use loader::{LoadResult, Loader, LoaderConfig, Request, RequestKey};
pub use look::BackdropSource;
pub use resize::Filter;
pub use thumbs::{evict_downloads, evict_lru, evict_oldest, EvictStats};

use std::borrow::Cow;
use std::path::PathBuf;
use std::time::Duration;

/// Default blur (physical px) used behind translucent panels.
pub const PANEL_GLASS_BLUR_PX: f32 = 20.0;
/// Relative luminance (linear light) above which [`Variant::Backdrop`] at full
/// strength rolls the art off, and the level it never goes past: white text
/// keeps a 4.5:1 contrast over the brightest art once the Collection's scrims
/// are on top.
pub const BACKDROP_KNEE: f32 = 0.15;
pub const BACKDROP_CAP: f32 = 0.26;
/// The Collection's Darkening (0-1) from which the roll-off is at full
/// strength ([`backdrop_rolloff`]). The default Darkening is above it.
pub const BACKDROP_FULL_DIM: f32 = 0.15;

/// Strength (0-1) of [`Variant::Backdrop`]'s highlight roll-off for the
/// Collection's Darkening `dim` (0-1). The roll-off is part of the darkening
/// the user asked for: it eases out below [`BACKDROP_FULL_DIM`] and is off at
/// 0, where the art is shown as it is. Rounded to tenths, so moving the slider
/// does not make a new raster at every step.
pub fn backdrop_rolloff(dim: f32) -> f32 {
    if dim.is_nan() || dim <= 0. {
        return 0.;
    }
    ((dim / BACKDROP_FULL_DIM).min(1.) * 10.).round() / 10.
}

/// The knee and cap ([`fx::compress_highlights`]) of a roll-off of strength
/// `rolloff` (0-1): from 1 and 1 (nothing above the knee, so nothing
/// changes) to [`BACKDROP_KNEE`] and [`BACKDROP_CAP`] at full strength.
pub fn backdrop_knee_cap(rolloff: f32) -> (f32, f32) {
    if rolloff.is_nan() || rolloff <= 0. {
        return (1., 1.);
    }
    let rest = 1. - rolloff.min(1.);
    (BACKDROP_KNEE + (1. - BACKDROP_KNEE) * rest, BACKDROP_CAP + (1. - BACKDROP_CAP) * rest)
}
/// The part of a cover's height its [`Variant::Reflection`] mirrors.
pub const REFLECTION_PART: f32 = 0.3;

/// One place an image can come from.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ImageRef {
    File(PathBuf),
    Url(String),
    Find {
        dir: PathBuf,
        name: String,
    },
    /// A Steam library cache directory for one game. Its icon is named by hash.
    SteamIcon(PathBuf),
}

impl ImageRef {
    /// The file behind a local candidate; `None` for a URL or when
    /// [`Find`](Self::Find) finds nothing. Reads the folder: worker threads only.
    pub fn local_path(&self) -> Option<PathBuf> {
        match self {
            ImageRef::File(p) => Some(p.clone()),
            ImageRef::Url(_) => None,
            ImageRef::SteamIcon(dir) => std::fs::read_dir(dir)
                .ok()?
                .flatten()
                .filter_map(|entry| {
                    let name = entry.file_name();
                    let stem = name.to_str()?.strip_suffix(".jpg")?;
                    (stem.len() == 40 && stem.bytes().all(|b| b.is_ascii_hexdigit()) && entry.file_type().ok()?.is_file())
                        .then(|| entry.path())
                })
                .min(),
            ImageRef::Find { dir, name } => {
                let direct = dir.join(name);
                if direct.is_file() {
                    return Some(direct);
                }
                std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path().join(name)).filter(|p| p.is_file()).min()
            }
        }
    }
}

/// A decoded, resized image ready to hand to GPUI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decoded {
    pub width: u32,
    pub height: u32,
    /// `width * height * 4` bytes, BGRA, straight alpha. `capacity == len`.
    pub bgra: Vec<u8>,
}

impl Decoded {
    /// Zero-copy wrap for `image::Frame::new` (data stays BGRA, as GPUI wants).
    pub fn into_image_buffer(self) -> image::RgbaImage {
        image::RgbaImage::from_raw(self.width, self.height, self.bgra).expect("buffer size matches dimensions")
    }

    /// Take ownership out of a shared result without copying when unique.
    pub fn from_shared(a: std::sync::Arc<Decoded>) -> Decoded {
        std::sync::Arc::try_unwrap(a).unwrap_or_else(|a| (*a).clone())
    }

    /// Heap bytes held by the pixel buffer.
    pub fn byte_len(&self) -> usize {
        self.bgra.len()
    }
}

/// What to produce from a source image.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Variant {
    Cover,
    Fit {
        ink: Option<[u8; 3]>,
    },
    /// A desktop title mark, fitted after removing transparent margins.
    Logo {
        ink: [u8; 3],
    },
    Stage {
        blur_px: f32,
        saturation: f32,
    },
    Glass {
        blur_px: f32,
        saturation: f32,
    },
    Backdrop {
        blur_px: f32,
        saturation: f32,
        rolloff: f32,
    },
    Reflection,
    /// A cover with parallel diagonal edges for the console gallery.
    Strip,
}

impl std::hash::Hash for Variant {
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        match *self {
            Variant::Cover => 0u8.hash(h),
            Variant::Fit { ink: None } => 4u8.hash(h),
            Variant::Fit { ink: Some(ink) } => (5u8, ink).hash(h),
            Variant::Logo { ink } => (7u8, ink).hash(h),
            Variant::Stage { blur_px, saturation } => (1u8, blur_px.to_bits(), saturation.to_bits()).hash(h),
            Variant::Glass { blur_px, saturation } => (2u8, blur_px.to_bits(), saturation.to_bits()).hash(h),
            Variant::Backdrop { blur_px, saturation, rolloff } => (3u8, blur_px.to_bits(), saturation.to_bits(), rolloff.to_bits()).hash(h),
            Variant::Reflection => 6u8.hash(h),
            Variant::Strip => 8u8.hash(h),
        }
    }
}

/// Pipeline configuration. Cheap to clone.
#[derive(Debug, Clone)]
pub struct Opts {
    /// HTTP cache of the data folder (`<data>/images-cache`).
    pub images_cache_dir: PathBuf,
    /// Resized-image cache (`~/.cache/heronite/thumbs`); `None` disables it.
    pub thumbs_dir: Option<PathBuf>,
    /// Allow downloading URLs that are not in `images_cache_dir`.
    pub allow_network: bool,
    pub connect_timeout: Duration,
    /// Whole-request timeout (connect + headers + body).
    pub http_timeout: Duration,
    pub max_download_bytes: u64,
    /// Resampling filter for the cover resize.
    pub filter: Filter,
    /// Decode JPEGs with DCT downscaling (1/2, 1/4, 1/8) when the target is smaller.
    pub jpeg_scaled_decode: bool,
    /// LZ4-compress thumbs on disk (~25-30% smaller, +~50us/250x375 on a warm
    /// read). Incompressible thumbs are stored raw regardless.
    pub thumb_compression: bool,
    /// How long a failed URL is not retried (needs `thumbs_dir`).
    pub negative_ttl: Duration,
    /// Upper bound on stage raster width (it is upscaled by the GPU) when the
    /// blur hides the stretch ([`geometry::stage_size`]).
    pub stage_max_width: u32,
    /// Upper bound on the width of a stage with little or no blur, which is
    /// drawn at the window's size: unblurred art on a 1080p window is sharp.
    pub stage_sharp_max_width: u32,
    /// Target sigma (px) of the blurred stage raster; smaller => fewer pixels.
    pub stage_sigma_out: f32,
    /// The first frame of the video at a path, as a picture's bytes (PNG):
    /// a video then loads as that frame wherever a picture would
    /// ([`animation::is_video`]). `None`: a video is not a picture.
    pub video_still: Option<fn(&std::path::Path) -> Option<Vec<u8>>>,
}

impl Opts {
    pub fn new(images_cache_dir: PathBuf, thumbs_dir: Option<PathBuf>) -> Self {
        Self {
            images_cache_dir,
            thumbs_dir,
            allow_network: true,
            connect_timeout: Duration::from_secs(8),
            http_timeout: Duration::from_secs(30),
            max_download_bytes: 32 * 1024 * 1024,
            filter: Filter::Lanczos3,
            jpeg_scaled_decode: true,
            thumb_compression: true,
            negative_ttl: Duration::from_secs(24 * 3600),
            stage_max_width: 960,
            stage_sharp_max_width: 1920,
            stage_sigma_out: 8.0,
            video_still: None,
        }
    }
}

/// Resize `chain`'s first loadable image to exactly `target_w x target_h`
/// physical pixels with CSS `object-fit: cover` (centered crop).
pub fn load_cover(chain: &[ImageRef], target_w: u32, target_h: u32, opts: &Opts) -> Result<Decoded> {
    load(chain, target_w, target_h, Variant::Cover, opts)
}

/// Full-window background: cover-fit to `target_w x target_h`, Gaussian blur of
/// `blur_px` and CSS `saturate(saturation)`.
pub fn load_stage(chain: &[ImageRef], target_w: u32, target_h: u32, blur_px: f32, saturation: f32, opts: &Opts) -> Result<Decoded> {
    load(chain, target_w, target_h, Variant::Stage { blur_px, saturation }, opts)
}

/// [`load_stage`] for art behind text, with its highlights rolled off by
/// `rolloff` (0-1, [`Variant::Backdrop`]).
pub fn load_backdrop(
    chain: &[ImageRef],
    target_w: u32,
    target_h: u32,
    blur_px: f32,
    saturation: f32,
    rolloff: f32,
    opts: &Opts,
) -> Result<Decoded> {
    load(chain, target_w, target_h, Variant::Backdrop { blur_px, saturation, rolloff }, opts)
}

/// Like [`load_stage`] with a stronger blur ([`PANEL_GLASS_BLUR_PX`] is a good
/// value) for use behind translucent panels. Cached independently.
pub fn load_panel_glass(chain: &[ImageRef], target_w: u32, target_h: u32, blur_px: f32, saturation: f32, opts: &Opts) -> Result<Decoded> {
    load(chain, target_w, target_h, Variant::Glass { blur_px, saturation }, opts)
}

/// Generic entry point behind the `load_*` helpers.
pub fn load(chain: &[ImageRef], target_w: u32, target_h: u32, variant: Variant, opts: &Opts) -> Result<Decoded> {
    load_with_source(chain, target_w, target_h, variant, opts).map(|(image, _)| image)
}

/// Keep the winning candidate with the pixels, including on a thumbnail hit.
fn load_with_source<'a>(
    chain: &'a [ImageRef],
    target_w: u32,
    target_h: u32,
    variant: Variant,
    opts: &Opts,
) -> Result<(Decoded, Cow<'a, ImageRef>)> {
    if chain.is_empty() {
        return Err(ImageError::NoCandidates);
    }
    if target_w == 0 || target_h == 0 {
        return Err(ImageError::Decode("zero-sized target".into()));
    }
    let mut errors = Vec::new();
    for cand in chain {
        // Resolve a Find just once, including for a consumer which needs the winning file.
        let source = match cand {
            ImageRef::Find { .. } | ImageRef::SteamIcon(_) => match cand.local_path() {
                Some(p) => Cow::Owned(ImageRef::File(p)),
                None => {
                    errors.push(format!("{cand:?}: missing"));
                    continue;
                }
            },
            _ => Cow::Borrowed(cand),
        };
        let cand = source.as_ref();
        let Some(identity) = thumbs::source_identity(cand) else {
            errors.push(format!("{cand:?}: missing"));
            continue;
        };
        let key = opts.thumbs_dir.as_ref().map(|_| thumbs::thumb_key(&identity, variant, target_w, target_h, opts));
        if let (Some(dir), Some(key)) = (&opts.thumbs_dir, &key) {
            if let Some(hit) = thumbs::read(dir, key) {
                return Ok((hit, source));
            }
            if matches!(cand, ImageRef::Url(_)) && thumbs::is_negative(dir, &identity, opts.negative_ttl) {
                errors.push(format!("{cand:?}: recently failed"));
                continue;
            }
        }
        match produce(cand, target_w, target_h, variant, opts) {
            Ok(d) => {
                if let (Some(dir), Some(key)) = (&opts.thumbs_dir, &key) {
                    if let Err(e) = thumbs::write(dir, key, &d, opts.thumb_compression) {
                        log::warn!("thumb cache write failed: {e}");
                    }
                }
                return Ok((d, source));
            }
            Err(e) => {
                log::debug!("candidate {cand:?} failed: {e}");
                // Only remember definitive failures of remote sources
                // (404, HTML, undecodable) - not offline/timeouts.
                if let (ImageRef::Url(_), Some(dir)) = (cand, &opts.thumbs_dir) {
                    if is_definitive(&e) {
                        thumbs::mark_negative(dir, &identity);
                    }
                }
                errors.push(format!("{cand:?}: {e}"));
            }
        }
    }
    Err(ImageError::AllFailed(errors))
}

fn file_bytes(path: &std::path::Path, opts: &Opts) -> Result<Vec<u8>> {
    // A video can be hundreds of MB: only its first bytes are read here.
    let mut head = [0u8; 16];
    let read = {
        use std::io::Read;
        std::fs::File::open(path).and_then(|mut f| f.read(&mut head)).unwrap_or(0)
    };
    if animation::is_video(&head[..read]) {
        return video_still(path, opts);
    }
    fetch::read_file(path)
}

fn url_picture_bytes(url: &str, opts: &Opts) -> Result<Vec<u8>> {
    let bytes = fetch::url_bytes(url, opts)?;
    if !animation::is_video(&bytes) {
        return Ok(bytes);
    }
    drop(bytes);
    video_still(&cache_path(&opts.images_cache_dir, url), opts)
}

fn video_still(path: &std::path::Path, opts: &Opts) -> Result<Vec<u8>> {
    let read = opts.video_still.ok_or_else(|| ImageError::NotAnImage("a video".into()))?;
    read(path).ok_or_else(|| ImageError::Decode("no frame could be read from the video".into()))
}

/// The raster a video frame of the stage is drawn at for a `tw`x`th` window
/// target with `blur_px` of blur: [`Variant::Backdrop`]'s size
/// ([`geometry::stage_size`]), but at most `max_w` wide even with no blur (a
/// moving picture is not looked at as closely), and the scale applied.
pub fn stage_frame_size(tw: u32, th: u32, blur_px: f32, max_w: u32, opts: &Opts) -> (u32, u32, f32) {
    geometry::stage_size(tw, th, blur_px, opts.stage_max_width.min(max_w), opts.stage_sharp_max_width.min(max_w), opts.stage_sigma_out)
}

/// Gives a video frame of the stage ([`stage_frame_size`], BGRA, opaque) the
/// highlights' `rolloff` [`Variant::Backdrop`] gives a picture; its blur and
/// colour are ffmpeg's (`gblur`, `eq`), done before it reaches here.
pub fn backdrop_frame_rolloff(frame: &mut Decoded, rolloff: f32) {
    let px = &mut frame.bgra;
    fx::swap_rb(px);
    let (knee, cap) = backdrop_knee_cap(rolloff);
    fx::compress_highlights(px, knee, cap);
    fx::swap_rb(px);
}

fn is_definitive(e: &ImageError) -> bool {
    match e {
        ImageError::NotAnImage(_) | ImageError::Decode(_) => true,
        ImageError::Http(m) => m.contains("status 4") || m.contains("http status: 4"),
        _ => false,
    }
}

fn produce(cand: &ImageRef, tw: u32, th: u32, variant: Variant, opts: &Opts) -> Result<Decoded> {
    let bytes = match cand {
        ImageRef::File(p) => file_bytes(p, opts)?,
        ImageRef::Url(u) => url_picture_bytes(u, opts)?,
        ImageRef::Find { .. } | ImageRef::SteamIcon(_) => {
            file_bytes(&cand.local_path().ok_or_else(|| ImageError::Io(format!("{cand:?}: not found")))?, opts)?
        }
    };
    match variant {
        Variant::Fit { .. } | Variant::Logo { .. } => {
            let raster = decode::decode(&bytes, tw, th, opts.jpeg_scaled_decode)?;
            drop(bytes);
            let raster = if matches!(variant, Variant::Logo { .. }) { resize::trim_logo(raster)? } else { raster };
            let (w, h, mut px) = resize::fit_to_rgba(raster, tw, th, opts.filter)?;
            match variant {
                Variant::Logo { ink: [r, g, b] } => fx::ink_logo(&mut px, (r, g, b)),
                Variant::Fit { ink: Some([r, g, b]) } => fx::ink_light_parts(&mut px, (r, g, b)),
                _ => {}
            }
            fx::swap_rb(&mut px);
            Ok(Decoded { width: w, height: h, bgra: px })
        }
        Variant::Cover | Variant::Strip => {
            let raster = decode::decode(&bytes, tw, th, opts.jpeg_scaled_decode)?;
            drop(bytes);
            let mut px = resize::cover_to_rgba(raster, tw, th, opts.filter)?;
            if matches!(variant, Variant::Strip) {
                fx::strip(&mut px, tw as usize, th as usize);
            }
            fx::swap_rb(&mut px);
            Ok(Decoded { width: tw, height: th, bgra: px })
        }
        Variant::Reflection => {
            let raster = decode::decode(&bytes, tw, th, opts.jpeg_scaled_decode)?;
            drop(bytes);
            let mut px = resize::cover_to_rgba(raster, tw, th, opts.filter)?;
            fx::flatten_over_black(&mut px);
            let rows = ((th as f32 * REFLECTION_PART).round() as u32).clamp(1, th);
            let mut px = fx::mirror_bottom(&px, tw as usize, th as usize, rows as usize);
            // A floor is a little blurry: about 1/160 of the width.
            fx::gaussian_blur(&mut px, tw as usize, rows as usize, (tw as f32 / 160.).max(1.));
            fx::fade_down(&mut px, tw as usize, rows as usize);
            fx::swap_rb(&mut px);
            Ok(Decoded { width: tw, height: rows, bgra: px })
        }
        Variant::Stage { blur_px, saturation } | Variant::Glass { blur_px, saturation } | Variant::Backdrop { blur_px, saturation, .. } => {
            let (ow, oh, scale) =
                geometry::stage_size(tw, th, blur_px, opts.stage_max_width, opts.stage_sharp_max_width, opts.stage_sigma_out);
            let raster = decode::decode(&bytes, ow, oh, opts.jpeg_scaled_decode)?;
            drop(bytes);
            let mut px = resize::cover_to_rgba(raster, ow, oh, opts.filter)?;
            fx::flatten_over_black(&mut px);
            fx::gaussian_blur(&mut px, ow as usize, oh as usize, blur_px * scale);
            fx::saturate(&mut px, saturation, false);
            if let Variant::Backdrop { rolloff, .. } = variant {
                let (knee, cap) = backdrop_knee_cap(rolloff);
                fx::compress_highlights(&mut px, knee, cap);
            }
            fx::swap_rb(&mut px);
            Ok(Decoded { width: ow, height: oh, bgra: px })
        }
    }
}

#[cfg(test)]
mod tests;
