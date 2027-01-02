use crate::posters::{self, Poster};
use heronite_images::{Decoded, Filter, ImageRef, Opts};
use image::codecs::jpeg::JpegEncoder;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, SystemTime};

pub const THUMB_WIDTH: u32 = 320;
pub const THUMB_HEIGHT: u32 = 180;
pub const THUMB_QUALITY: u8 = 60;
pub const MAX_CONCURRENT_JOBS: usize = 3;
type Meta = serde_json::Map<String, serde_json::Value>;
/// Quiet period after a generation before the cache is trimmed.
pub const MAINTENANCE_DELAY: Duration = Duration::from_millis(1500);

/// Size of the cache (`CollectionScreenshotCacheInfo`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CacheInfo {
    pub size_bytes: u64,
    pub item_count: usize,
    pub limit_bytes: u64,
}

#[derive(Debug)]
pub enum ThumbError {
    Cancelled,
    Io(std::io::Error),
    Image(String),
}

impl std::fmt::Display for ThumbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => f.write_str("thumbnail job cancelled"),
            Self::Io(e) => write!(f, "{e}"),
            Self::Image(e) => f.write_str(e),
        }
    }
}

impl std::error::Error for ThumbError {}

impl From<std::io::Error> for ThumbError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

#[derive(Default)]
struct State {
    active_jobs: usize,
    pending: HashSet<PathBuf>,
    writing: HashSet<PathBuf>,
    maintenance_epoch: u64,
    maintenance_thread: bool,
}

struct Inner {
    root: PathBuf,
    limit_bytes: AtomicU64,
    generation: AtomicU64,
    state: Mutex<State>,
    cv: Condvar,
}

/// Disk cache of 320x180 previews. Cheap to clone (shared state).
#[derive(Clone)]
pub struct ThumbnailCache {
    inner: Arc<Inner>,
}

fn limit_from_mb(mb: f64) -> u64 {
    if mb.is_finite() && mb > 0.0 {
        (mb * 1024.0 * 1024.0) as u64
    } else {
        0
    }
}

/// `sha256(sourcePath \0 320x180q60)` as lowercase hex (the cache file stem).
pub fn cache_key(source: &Path) -> String {
    let mut h = Sha256::new();
    h.update(source.to_string_lossy().as_bytes());
    h.update(format!("\0{THUMB_WIDTH}x{THUMB_HEIGHT}q{THUMB_QUALITY}").as_bytes());
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn mtime(meta: &fs::Metadata) -> SystemTime {
    meta.modified().unwrap_or(SystemTime::UNIX_EPOCH)
}

fn touch_access(path: &Path) {
    if let Ok(f) = fs::File::open(path) {
        let _ = f.set_times(fs::FileTimes::new().set_accessed(SystemTime::now()));
    }
}

fn bgra_from_rgb(rgb: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rgb.len() / 3 * 4);
    for p in rgb.as_chunks::<3>().0 {
        out.extend_from_slice(&[p[2], p[1], p[0], 255]);
    }
    out
}

fn decode_cached(path: &Path) -> Result<Decoded, ThumbError> {
    let img = image::open(path).map_err(|e| ThumbError::Image(e.to_string()))?;
    let rgb = img.to_rgb8();
    let (width, height) = rgb.dimensions();
    Ok(Decoded { width, height, bgra: bgra_from_rgb(rgb.as_raw()) })
}

fn render_preview(source: &Path) -> Result<Decoded, ThumbError> {
    let (sw, sh) = heronite_images::file_dimensions(source).map_err(|e| ThumbError::Image(e.to_string()))?;
    // Clamp both sides so the cover crop never enlarges a small screenshot.
    let (w, h) = (sw.min(THUMB_WIDTH), sh.min(THUMB_HEIGHT));
    let mut opts = Opts::new(PathBuf::new(), None);
    opts.allow_network = false;
    opts.filter = Filter::Lanczos3;
    heronite_images::load_cover(&[ImageRef::File(source.to_path_buf())], w, h, &opts).map_err(|e| ThumbError::Image(e.to_string()))
}

fn encode_jpeg(d: &Decoded) -> Result<Vec<u8>, ThumbError> {
    let mut rgb = Vec::with_capacity(d.bgra.len() / 4 * 3);
    for p in d.bgra.as_chunks::<4>().0 {
        rgb.extend_from_slice(&[p[2], p[1], p[0]]);
    }
    let mut out = Vec::new();
    JpegEncoder::new_with_quality(&mut out, THUMB_QUALITY)
        .encode(&rgb, d.width, d.height, image::ExtendedColorType::Rgb8)
        .map_err(|e| ThumbError::Image(e.to_string()))?;
    Ok(out)
}

impl ThumbnailCache {
    /// `root` is typically `DataPaths::screenshot_thumbnails_dir()`.
    pub fn new(root: impl Into<PathBuf>, limit_mb: f64) -> Self {
        Self {
            inner: Arc::new(Inner {
                root: root.into(),
                limit_bytes: AtomicU64::new(limit_from_mb(limit_mb)),
                generation: AtomicU64::new(0),
                state: Mutex::new(State::default()),
                cv: Condvar::new(),
            }),
        }
    }

    pub fn root(&self) -> &Path {
        &self.inner.root
    }

    pub fn limit_bytes(&self) -> u64 {
        self.inner.limit_bytes.load(Ordering::Relaxed)
    }

    /// Changes the budget (`screenshots.cacheLimitMb`); call [`maintain`](Self::maintain) to apply it.
    pub fn set_limit_mb(&self, limit_mb: f64) {
        self.inner.limit_bytes.store(limit_from_mb(limit_mb), Ordering::Relaxed);
    }

    /// Cache file for `source` (it may not exist yet).
    pub fn cache_path_for(&self, source: &Path) -> PathBuf {
        self.inner.root.join(format!("{}.jpg", cache_key(source)))
    }

    /// The cached preview if it exists and is not older than `source`.
    /// A hit refreshes its LRU clock.
    pub fn cached_path(&self, source: &Path) -> Option<PathBuf> {
        let cache = self.cache_path_for(source);
        self.current(source, &cache).then_some(cache)
    }

    fn current(&self, source: &Path, cache: &Path) -> bool {
        let (Ok(s), Ok(c)) = (fs::metadata(source), fs::metadata(cache)) else { return false };
        if c.len() > 0 && mtime(&c) >= mtime(&s) {
            touch_access(cache);
            true
        } else {
            false
        }
    }

    /// `from` became `to` with the same pixels and times (a lossless
    /// conversion): its preview moves to the new key instead of being rebuilt.
    pub fn rename_source(&self, from: &Path, to: &Path) {
        let (old, new) = (self.cache_path_for(from), self.cache_path_for(to));
        if !old.is_file() || fs::rename(&old, &new).is_err() {
            return;
        }
        let _ = fs::remove_file(sidecar(&old));
        let meta = serde_json::json!({ "sourcePath": to.to_string_lossy() });
        let _ = fs::write(sidecar(&new), meta.to_string());
    }

    /// Makes sure the preview exists and returns its JPEG path.
    pub fn thumbnail_path(&self, source: &Path) -> Result<PathBuf, ThumbError> {
        if posters::is_video(source) {
            return self.ensure_poster(source).map(|(p, _)| p);
        }
        self.ensure(source).map(|(p, _)| p)
    }

    /// Preview as a BGRA raster ready for the UI (320x180, or smaller for
    /// small sources).
    pub fn thumbnail(&self, source: &Path) -> Result<Decoded, ThumbError> {
        match self.ensure(source)? {
            (_, Some(fresh)) => Ok(fresh),
            (path, None) => decode_cached(&path),
        }
    }

    fn ensure(&self, source: &Path) -> Result<(PathBuf, Option<Decoded>), ThumbError> {
        let fresh = self.ensure_with(source, &self.cache_path_for(source), |s| Ok((render_preview(s)?, Meta::new())))?;
        Ok((fresh.0, fresh.1.map(|(d, _)| d)))
    }

    /// Poster of a replay (see [`crate::posters`]): a frame of the video as a
    /// 320x180 preview, and its length.
    pub fn poster(&self, video: &Path) -> Result<Poster, ThumbError> {
        match self.ensure_poster(video)? {
            (_, Some((image, meta))) => Ok(Poster { image, seconds: posters::seconds_in(&meta) }),
            (path, None) => {
                let meta = fs::read_to_string(sidecar(&path)).ok().and_then(|t| serde_json::from_str::<Meta>(&t).ok()).unwrap_or_default();
                Ok(Poster { image: decode_cached(&path)?, seconds: posters::seconds_in(&meta) })
            }
        }
    }

    fn ensure_poster(&self, video: &Path) -> Result<(PathBuf, Option<(Decoded, Meta)>), ThumbError> {
        let len = fs::metadata(video)?.len();
        let cache = self.inner.root.join(format!("{}.jpg", posters::key(video, len)));
        self.ensure_with(video, &cache, posters::render)
    }

    fn ensure_with(
        &self,
        source: &Path,
        cache: &Path,
        render: impl FnOnce(&Path) -> Result<(Decoded, Meta), ThumbError>,
    ) -> Result<(PathBuf, Option<(Decoded, Meta)>), ThumbError> {
        let inner = &*self.inner;
        let cache = cache.to_path_buf();
        if self.current(source, &cache) {
            return Ok((cache, None));
        }
        let generation = inner.generation.load(Ordering::SeqCst);

        // One job per cache path; at most MAX_CONCURRENT_JOBS at a time.
        {
            let mut st = inner.state.lock().unwrap();
            while st.pending.contains(&cache) {
                st = inner.cv.wait(st).unwrap();
                if self.current(source, &cache) {
                    return Ok((cache, None));
                }
            }
            st.pending.insert(cache.clone());
            while st.active_jobs >= MAX_CONCURRENT_JOBS {
                st = inner.cv.wait(st).unwrap();
            }
            st.active_jobs += 1;
            st.writing.insert(cache.clone());
        }

        let result = (|| {
            if generation != inner.generation.load(Ordering::SeqCst) {
                return Err(ThumbError::Cancelled);
            }
            if self.current(source, &cache) {
                return Ok((cache.clone(), None));
            }
            fs::create_dir_all(&inner.root)?;
            let (raster, fields) = render(source)?;
            let jpeg = encode_jpeg(&raster)?;
            let stem = cache.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let tmp = inner.root.join(format!(".{stem}.tmp"));
            fs::write(&tmp, &jpeg)?;
            fs::rename(&tmp, &cache)?;
            if generation != inner.generation.load(Ordering::SeqCst) {
                let _ = fs::remove_file(&cache);
                return Err(ThumbError::Cancelled);
            }
            let mut meta = Meta::new();
            meta.insert("sourcePath".into(), source.to_string_lossy().into());
            meta.extend(fields.clone());
            fs::write(sidecar(&cache), serde_json::Value::Object(meta).to_string())?;
            Ok((cache.clone(), Some((raster, fields))))
        })();

        {
            let mut st = inner.state.lock().unwrap();
            st.active_jobs -= 1;
            st.pending.remove(&cache);
            st.writing.remove(&cache);
            inner.cv.notify_all();
        }
        if result.is_ok() {
            self.schedule_maintenance();
        }
        result
    }

    /// Trims the cache (debounced by [`MAINTENANCE_DELAY`], on a short-lived thread).
    pub fn schedule_maintenance(&self) {
        let mut st = self.inner.state.lock().unwrap();
        st.maintenance_epoch += 1;
        if st.maintenance_thread {
            return;
        }
        st.maintenance_thread = true;
        drop(st);
        let this = self.clone();
        std::thread::spawn(move || loop {
            let epoch = this.inner.state.lock().unwrap().maintenance_epoch;
            std::thread::sleep(MAINTENANCE_DELAY);
            let mut st = this.inner.state.lock().unwrap();
            if st.maintenance_epoch == epoch {
                st.maintenance_thread = false;
                drop(st);
                this.maintain();
                return;
            }
        });
    }

    /// Removes entries whose original vanished or whose files are inconsistent,
    /// then evicts least-recently-used previews until the cache fits the limit.
    pub fn maintain(&self) -> CacheInfo {
        let limit = self.limit_bytes();
        let mut entries = self.scan();
        let mut size: u64 = entries.iter().map(|e| e.size).sum();
        let mut count = entries.len();
        if size > limit {
            entries.sort_by_key(|e| e.last_access);
            for e in entries {
                if size <= limit {
                    break;
                }
                let _ = fs::remove_file(&e.image);
                let _ = fs::remove_file(sidecar(&e.image));
                size -= e.size;
                count -= 1;
            }
        }
        CacheInfo { size_bytes: size, item_count: count, limit_bytes: limit }
    }

    /// Size and count without modifying anything (valid entries are not verified).
    pub fn info(&self) -> CacheInfo {
        let mut size = 0u64;
        let mut count = 0usize;
        if let Ok(rd) = fs::read_dir(&self.inner.root) {
            for e in rd.flatten() {
                let name = e.file_name();
                let name = name.to_string_lossy();
                let Ok(m) = e.metadata() else { continue };
                if name.ends_with(".jpg") {
                    count += 1;
                    size += m.len();
                } else if name.ends_with(".jpg.json") {
                    size += m.len();
                }
            }
        }
        CacheInfo { size_bytes: size, item_count: count, limit_bytes: self.limit_bytes() }
    }

    /// Deletes the whole cache folder (in-flight jobs finish first and nothing
    /// queued afterwards is written).
    pub fn clear(&self) -> CacheInfo {
        let inner = &*self.inner;
        inner.generation.fetch_add(1, Ordering::SeqCst);
        {
            let mut st = inner.state.lock().unwrap();
            st.maintenance_epoch += 1;
            while !st.pending.is_empty() {
                st = inner.cv.wait(st).unwrap();
            }
        }
        let _ = fs::remove_dir_all(&inner.root);
        CacheInfo { size_bytes: 0, item_count: 0, limit_bytes: self.limit_bytes() }
    }

    fn scan(&self) -> Vec<Entry> {
        let root = &self.inner.root;
        let Ok(rd) = fs::read_dir(root) else { return Vec::new() };
        let names: Vec<String> = rd.flatten().filter_map(|e| e.file_name().into_string().ok()).collect();
        let writing = self.inner.state.lock().unwrap().writing.clone();
        let is_writing = |name: &str| writing.contains(&root.join(name));
        let images: HashSet<&str> = names.iter().map(String::as_str).filter(|n| n.ends_with(".jpg")).collect();

        // Orphan sidecars.
        for n in &names {
            if let Some(stem) = n.strip_suffix(".json").filter(|s| s.ends_with(".jpg")) {
                if !images.contains(stem) && !is_writing(stem) {
                    let _ = fs::remove_file(root.join(n));
                }
            }
            // Leftover temp files of crashed writes (an hour old).
            if n.starts_with('.') && n.ends_with(".tmp") {
                let old = fs::metadata(root.join(n))
                    .map(|m| mtime(&m).elapsed().map(|a| a > Duration::from_secs(3600)).unwrap_or(false))
                    .unwrap_or(false);
                if old {
                    let _ = fs::remove_file(root.join(n));
                }
            }
        }

        let mut out = Vec::new();
        for name in images {
            if is_writing(name) {
                continue;
            }
            let image = root.join(name);
            let meta_path = sidecar(&image);
            let entry = (|| {
                let im = fs::metadata(&image).ok()?;
                let text = fs::read_to_string(&meta_path).ok()?;
                let v: serde_json::Value = serde_json::from_str(&text).ok()?;
                let src = v.get("sourcePath")?.as_str()?;
                fs::metadata(src).ok()?;
                let mm = fs::metadata(&meta_path).ok()?;
                let atime = im.accessed().unwrap_or(SystemTime::UNIX_EPOCH);
                Some(Entry { image: image.clone(), size: im.len() + mm.len(), last_access: atime })
            })();
            match entry {
                Some(e) => out.push(e),
                None => {
                    let _ = fs::remove_file(&image);
                    let _ = fs::remove_file(&meta_path);
                }
            }
        }
        out
    }
}

struct Entry {
    image: PathBuf,
    size: u64,
    last_access: SystemTime,
}

fn sidecar(image: &Path) -> PathBuf {
    let mut s = image.as_os_str().to_owned();
    s.push(".json");
    PathBuf::from(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage};

    fn write_png(path: &Path, w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 3]) {
        let img = RgbImage::from_fn(w, h, |x, y| Rgb(f(x, y)));
        img.save(path).unwrap();
    }

    #[test]
    fn jxl_screenshots_have_previews_even_when_smaller_than_a_tile() {
        let dir = tempfile::tempdir().unwrap();
        let cache = ThumbnailCache::new(dir.path().join("cache"), 50.0);
        for (name, bytes, size) in [
            ("small.JXL", &include_bytes!("../../images/tests/fixtures/container-4x3.jxl")[..], (4, 3)),
            ("large.jxl", &include_bytes!("../../images/tests/fixtures/shot-640x360.jxl")[..], (320, 180)),
        ] {
            let src = dir.path().join(name);
            fs::write(&src, bytes).unwrap();
            let preview = cache.thumbnail(&src).unwrap();
            assert_eq!((preview.width, preview.height), size);
            assert_eq!(&preview.bgra[..4], &[0, 0, 255, 255]);
            assert!(cache.cached_path(&src).is_some());
            let hit = cache.thumbnail(&src).unwrap();
            assert_eq!((hit.width, hit.height), size);
        }
    }

    #[test]
    fn generates_cover_preview_and_hits_cache() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("shot.png");
        write_png(&src, 960, 360, |x, _| {
            if x < 150 {
                [255, 0, 0]
            } else if x < 810 {
                [0, 255, 0]
            } else {
                [0, 0, 255]
            }
        });
        let cache = ThumbnailCache::new(dir.path().join("cache"), 50.0);
        let d = cache.thumbnail(&src).unwrap();
        assert_eq!((d.width, d.height), (320, 180));
        assert_eq!(d.bgra.len(), 320 * 180 * 4);
        let p = &d.bgra[(90 * 320 + 160) * 4..][..4];
        assert!(p[1] > 240 && p[0] < 16 && p[2] < 16 && p[3] == 255, "{p:?}");
        let edge = &d.bgra[(90 * 320 + 2) * 4..][..4];
        assert!(edge[1] > 200, "left edge is still inside the green band: {edge:?}");

        let path = cache.cached_path(&src).expect("cached");
        assert!(path.to_string_lossy().ends_with(&format!("{}.jpg", cache_key(&src))));
        assert!(sidecar(&path).exists());
        let meta: serde_json::Value = serde_json::from_str(&fs::read_to_string(sidecar(&path)).unwrap()).unwrap();
        assert_eq!(meta["sourcePath"], src.to_string_lossy().as_ref());
        let again = cache.thumbnail(&src).unwrap();
        assert_eq!((again.width, again.height), (320, 180));
        let q = &again.bgra[(90 * 320 + 160) * 4..][..4];
        assert!(q[1] > 230 && q[0] < 30 && q[2] < 30, "{q:?}");
        let info = cache.info();
        assert_eq!(info.item_count, 1);
        assert!(info.size_bytes > 0);
    }
}
