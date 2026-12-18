use std::collections::HashMap;
use std::io::Read;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use ashpd::zbus;
use ashpd::zbus::zvariant::{Fd, OwnedValue, Value};
use futures_util::future::{select, Either};
use heronite_data::proc::Run;

const KWIN_SERVICE: &str = "org.kde.KWin.ScreenShot2";
const KWIN_PATH: &str = "/org/kde/KWin/ScreenShot2";
const KWIN_INTERFACE: &str = "org.kde.KWin.ScreenShot2";
const KWIN_TIMEOUT: Duration = Duration::from_secs(5);
const SPECTACLE_TIMEOUT: Duration = Duration::from_secs(10);
const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

const MAX_FRAME_BYTES: usize = 256 * 1024 * 1024;

const PACKAGING_ENV: [&str; 6] = ["LD_LIBRARY_PATH", "LD_PRELOAD", "LD_AUDIT", "APPIMAGE", "APPDIR", "OWD"];

static NEXT_STAGING_ID: AtomicU64 = AtomicU64::new(1);

/// Whether this session is KDE Plasma (and not a nested gamescope session).
pub fn is_kde_session() -> bool {
    is_kde_env(|name| std::env::var_os(name).filter(|v| !v.is_empty()).map(|v| v.to_string_lossy().into_owned()))
}

fn is_kde_env(var: impl Fn(&str) -> Option<String>) -> bool {
    let desktop = var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    let names: Vec<String> = desktop.split(':').map(|d| d.trim().to_ascii_lowercase()).filter(|d| !d.is_empty()).collect();
    if var("GAMESCOPE_WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()) || names.iter().any(|n| n == "gamescope") {
        return false;
    }
    names.iter().any(|n| n == "kde") || var("KDE_FULL_SESSION").as_deref() == Some("true")
}

/// Captures the active monitor as PNG bytes: KWin `ScreenShot2` first, then
/// Spectacle. `host_fallback_dir` is a host-visible writable directory used as
/// a last-resort staging base inside a Flatpak when `$XDG_RUNTIME_DIR` has no
/// app folder.
pub fn capture_active_screen_png(host_fallback_dir: &Path) -> Result<Vec<u8>, String> {
    match kwin_active_screen_png() {
        Ok(png) => Ok(png),
        Err(kwin_err) => {
            log::warn!("KWin ScreenShot2 capture failed; trying Spectacle: {kwin_err}");
            spectacle_active_screen_png(host_fallback_dir).map_err(|spec_err| format!("{kwin_err}; Spectacle: {spec_err}"))
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PixelFormat {
    Argb32,
    Rgba8888,
    Rgb888,
    Bgr888,
}

impl PixelFormat {
    fn from_qimage_format(code: u32) -> Option<Self> {
        match code {
            4..=6 => Some(Self::Argb32),
            16..=18 => Some(Self::Rgba8888),
            13 => Some(Self::Rgb888),
            29 => Some(Self::Bgr888),
            _ => None,
        }
    }

    fn bytes_per_pixel(self) -> usize {
        match self {
            Self::Argb32 | Self::Rgba8888 => 4,
            Self::Rgb888 | Self::Bgr888 => 3,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FrameMeta {
    width: u32,
    height: u32,
    stride: usize,
    format: PixelFormat,
}

impl FrameMeta {
    fn expected_bytes(self) -> Option<usize> {
        self.stride.checked_mul(self.height as usize)
    }
}

fn meta_u32(meta: &HashMap<String, OwnedValue>, key: &str) -> Result<u32, String> {
    let val = meta.get(key).ok_or_else(|| format!("KWin screenshot metadata missing {key}"))?;
    if let Ok(v) = u32::try_from(val) {
        return Ok(v);
    }
    if let Ok(v) = i32::try_from(val) {
        return u32::try_from(v).map_err(|_| format!("KWin screenshot {key} is negative ({v})"));
    }
    if let Ok(v) = u64::try_from(val) {
        return u32::try_from(v).map_err(|_| format!("KWin screenshot {key} overflows u32 ({v})"));
    }
    Err(format!("KWin screenshot {key} has unexpected D-Bus type"))
}

fn parse_metadata(meta: &HashMap<String, OwnedValue>) -> Result<FrameMeta, String> {
    if let Some(kind) = meta.get("type") {
        let kind: &str = kind.try_into().map_err(|_| "KWin screenshot type is not a string".to_owned())?;
        if kind != "raw" {
            return Err(format!("unsupported KWin screenshot type {kind:?}"));
        }
    }
    let width = meta_u32(meta, "width")?;
    let height = meta_u32(meta, "height")?;
    let stride = meta_u32(meta, "stride")? as usize;
    let format_code = meta_u32(meta, "format")?;
    if width == 0 || height == 0 {
        return Err(format!("KWin returned an empty image ({width}x{height})"));
    }
    let format = PixelFormat::from_qimage_format(format_code).ok_or_else(|| format!("unsupported KWin QImage::Format {format_code}"))?;
    let row_bytes = (width as usize).checked_mul(format.bytes_per_pixel()).ok_or("KWin image dimensions overflow")?;
    if stride < row_bytes {
        return Err(format!("KWin screenshot stride {stride} is smaller than row width {row_bytes}"));
    }
    let total = stride.checked_mul(height as usize).ok_or("KWin image size overflows")?;
    if total > MAX_FRAME_BYTES {
        return Err(format!("KWin screenshot size ({total} bytes) exceeds limit"));
    }
    Ok(FrameMeta { width, height, stride, format })
}

fn raw_to_png(raw: &[u8], meta: FrameMeta) -> Result<Vec<u8>, String> {
    let w = meta.width as usize;
    let h = meta.height as usize;
    let bpp = meta.format.bytes_per_pixel();
    let row_bytes = w * bpp;
    let min_bytes = meta.stride.checked_mul(h - 1).and_then(|n| n.checked_add(row_bytes)).ok_or("KWin image size overflows")?;
    if raw.len() < min_bytes {
        return Err(format!("KWin screenshot pipe ended early ({} of {min_bytes} bytes)", raw.len()));
    }
    let mut rgb = Vec::with_capacity(w * h * 3);
    for y in 0..h {
        let row = &raw[y * meta.stride..y * meta.stride + row_bytes];
        match meta.format {
            PixelFormat::Argb32 => {
                for &p in row.as_chunks::<4>().0 {
                    let px = u32::from_ne_bytes(p);
                    rgb.extend_from_slice(&[(px >> 16) as u8, (px >> 8) as u8, px as u8]);
                }
            }
            PixelFormat::Rgba8888 => {
                for p in row.as_chunks::<4>().0 {
                    rgb.extend_from_slice(&[p[0], p[1], p[2]]);
                }
            }
            PixelFormat::Rgb888 => rgb.extend_from_slice(row),
            PixelFormat::Bgr888 => {
                for p in row.as_chunks::<3>().0 {
                    rgb.extend_from_slice(&[p[2], p[1], p[0]]);
                }
            }
        }
    }
    encode_rgb_png(meta.width, meta.height, &rgb)
}

fn encode_rgb_png(width: u32, height: u32, rgb: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(rgb.len() / 2);
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder.write_header().map_err(|e| format!("PNG header: {e}"))?;
        writer.write_image_data(rgb).map_err(|e| format!("PNG encode: {e}"))?;
        writer.finish().map_err(|e| format!("PNG finish: {e}"))?;
    }
    Ok(out)
}

async fn unless<T, O>(future: impl std::future::Future<Output = T>, other: impl std::future::Future<Output = O> + Unpin) -> Option<T> {
    futures_util::pin_mut!(future);
    match select(future, other).await {
        Either::Left((value, _)) => Some(value),
        Either::Right(_) => None,
    }
}

async fn read_pipe_bounded(reader: std::io::PipeReader, expected: usize, timeout: Duration) -> Result<Vec<u8>, String> {
    let reader = async_io::Async::new(reader).map_err(|e| format!("KWin pipe async: {e}"))?;
    let read_all = async {
        let mut buf = Vec::with_capacity(expected);
        let mut chunk = [0u8; 65_536];
        while buf.len() < expected {
            let want = (expected - buf.len()).min(chunk.len());
            let n = match reader.read_with(|mut r| r.read(&mut chunk[..want])).await {
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(format!("reading KWin screenshot pipe: {e}")),
            };
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
        }
        Ok::<_, String>(buf)
    };
    match unless(read_all, async_io::Timer::after(timeout)).await {
        Some(res) => res,
        None => Err("timed out reading KWin screenshot data".into()),
    }
}

fn kwin_active_screen_png() -> Result<Vec<u8>, String> {
    let (reader, writer) = std::io::pipe().map_err(|e| format!("pipe: {e}"))?;
    let (meta, raw) = pollster::block_on(async {
        let conn = match unless(zbus::Connection::session(), async_io::Timer::after(KWIN_TIMEOUT)).await {
            Some(Ok(c)) => c,
            Some(Err(e)) => return Err(format!("session D-Bus: {e}")),
            None => return Err("timed out connecting to session D-Bus".into()),
        };
        let mut options: HashMap<&str, Value<'_>> = HashMap::new();
        options.insert("native-resolution", Value::from(true));
        options.insert("include-cursor", Value::from(false));
        options.insert("hide-caller-windows", Value::from(true));

        let reply = {
            let args = (options, Fd::from(&writer));
            let call = conn.call_method(Some(KWIN_SERVICE), KWIN_PATH, Some(KWIN_INTERFACE), "CaptureActiveScreen", &args);
            match unless(call, async_io::Timer::after(KWIN_TIMEOUT)).await {
                Some(Ok(r)) => r,
                Some(Err(e)) => return Err(format!("CaptureActiveScreen: {e}")),
                None => return Err("KWin CaptureActiveScreen timed out".into()),
            }
        };
        // Drop our write end before reading so EOF arrives as soon as KWin
        // finishes writing to its duplicated fd.
        drop(writer);

        let dict: HashMap<String, OwnedValue> = reply.body().deserialize().map_err(|e| format!("KWin metadata: {e}"))?;
        let meta = parse_metadata(&dict)?;
        let expected = meta.expected_bytes().ok_or("KWin image size overflows")?;
        let raw = read_pipe_bounded(reader, expected, KWIN_TIMEOUT).await?;
        Ok::<_, String>((meta, raw))
    })?;
    raw_to_png(&raw, meta)
}

struct StagingDir(PathBuf);

impl StagingDir {
    fn create(base: &Path) -> Result<Self, String> {
        let _ = std::fs::create_dir_all(base);
        let id = NEXT_STAGING_ID.fetch_add(1, Ordering::Relaxed);
        let dir = base.join(format!(".heronite-spectacle-{}-{id}", std::process::id()));
        let mut builder = std::fs::DirBuilder::new();
        builder.mode(0o700);
        builder.create(&dir).map_err(|e| format!("creating staging dir {}: {e}", dir.display()))?;
        Ok(Self(dir))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for StagingDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn staging_base(host_fallback_dir: &Path) -> PathBuf {
    if heronite_platform::flatpak::active() {
        if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
            let dir = PathBuf::from(runtime).join("app").join("app.heronite.Heronite");
            if std::fs::create_dir_all(&dir).is_ok() {
                return dir;
            }
        }
        return host_fallback_dir.to_path_buf();
    }
    std::env::temp_dir()
}

fn spectacle_command(out_path: &Path, config_dir: &Path, data_dir: &Path) -> Command {
    let mut cmd = Command::new("spectacle");
    cmd.args(["--new-instance", "--background", "--nonotify", "--current", "--output"]).arg(out_path);
    if !heronite_platform::flatpak::active() {
        for key in PACKAGING_ENV {
            cmd.env_remove(key);
        }
    }
    cmd.env("XDG_CONFIG_HOME", config_dir).env("XDG_DATA_HOME", data_dir);
    heronite_platform::flatpak::host(cmd)
}

fn spectacle_active_screen_png(host_fallback_dir: &Path) -> Result<Vec<u8>, String> {
    let staging = StagingDir::create(&staging_base(host_fallback_dir))?;
    let config_dir = staging.path().join("config");
    let data_dir = staging.path().join("data");
    std::fs::create_dir_all(&config_dir).map_err(|e| format!("staging config dir: {e}"))?;
    std::fs::create_dir_all(&data_dir).map_err(|e| format!("staging data dir: {e}"))?;
    let out_path = staging.path().join("capture.png");

    let mut cmd = spectacle_command(&out_path, &config_dir, &data_dir);
    let out =
        Run::new().timeout(SPECTACLE_TIMEOUT).grace(Duration::from_secs(2)).run(&mut cmd).map_err(|e| format!("running spectacle: {e}"))?;
    if out.timed_out {
        return Err("spectacle timed out".into());
    }
    if !out.success() {
        let err = out.stderr_text();
        let detail = err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
        return Err(if detail.is_empty() {
            format!("spectacle exited with {:?}", out.code)
        } else {
            format!("spectacle failed: {detail}")
        });
    }
    let mut bytes = Vec::new();
    std::fs::File::open(&out_path).and_then(|mut f| f.read_to_end(&mut bytes)).map_err(|e| format!("reading spectacle output: {e}"))?;
    if bytes.is_empty() {
        return Err("spectacle returned an empty image".into());
    }
    if !bytes.starts_with(&PNG_MAGIC) {
        return Err("spectacle did not return a PNG".into());
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_truncated_or_invalid_metadata() {
        let mut dict: HashMap<String, OwnedValue> = HashMap::new();
        dict.insert("type".into(), Value::from("raw").try_to_owned().unwrap());
        dict.insert("width".into(), Value::from(2u32).try_to_owned().unwrap());
        dict.insert("height".into(), Value::from(2u32).try_to_owned().unwrap());
        dict.insert("stride".into(), Value::from(8u32).try_to_owned().unwrap());
        dict.insert("format".into(), Value::from(16u32).try_to_owned().unwrap());
        let meta = parse_metadata(&dict).unwrap();
        assert_eq!(meta, FrameMeta { width: 2, height: 2, stride: 8, format: PixelFormat::Rgba8888 });
        assert!(raw_to_png(&[0u8; 10], meta).is_err());

        dict.insert("format".into(), Value::from(99u32).try_to_owned().unwrap());
        assert!(parse_metadata(&dict).is_err());

        dict.insert("format".into(), Value::from(16u32).try_to_owned().unwrap());
        dict.insert("stride".into(), Value::from(4u32).try_to_owned().unwrap());
        assert!(parse_metadata(&dict).is_err());

        dict.insert("stride".into(), Value::from(8u32).try_to_owned().unwrap());
        dict.insert("type".into(), Value::from("jpeg").try_to_owned().unwrap());
        assert!(parse_metadata(&dict).is_err());
    }
}
