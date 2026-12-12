//! Source bytes: local files, and HTTP images through Heronite's shared disk
//! cache (`<images-cache>/<hex sha256 of the exact URL string>`, raw bytes).

use crate::decode::sniff;
use crate::error::{ImageError, Result};
use crate::Opts;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

/// File name Heroic uses in `images-cache` for `url`.
pub fn url_digest(url: &str) -> String {
    let mut h = Sha256::new();
    h.update(url.as_bytes());
    hex(&h.finalize())
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    const T: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(T[(b >> 4) as usize] as char);
        s.push(T[(b & 15) as usize] as char);
    }
    s
}

/// Path of the shared-cache entry for `url` under `cache_root`.
pub fn cache_path(cache_root: &Path, url: &str) -> PathBuf {
    cache_root.join(url_digest(url))
}

pub(crate) fn read_file(path: &Path) -> Result<Vec<u8>> {
    std::fs::read(path).map_err(|e| ImageError::Io(format!("{}: {e}", path.display())))
}

/// Bytes for a URL: shared cache hit, else download + atomic cache write.
pub(crate) fn url_bytes(url: &str, opts: &Opts) -> Result<Vec<u8>> {
    let path = cache_path(&opts.images_cache_dir, url);
    if let Some(b) = read_valid_cache(&path).filter(|b| usable(b, opts)) {
        return Ok(b);
    }
    if !opts.allow_network {
        return Err(ImageError::Http(format!("not cached and network disabled: {url}")));
    }
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(ImageError::Http(format!("unsupported url scheme: {url}")));
    }
    // One download per URL at a time (several variants may want the same URL).
    let lock = url_lock(&path);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(b) = read_valid_cache(&path).filter(|b| usable(b, opts)) {
        return Ok(b); // another thread finished while we waited
    }
    let bytes = download(url, opts)?;
    write_atomic(&path, &bytes)?;
    Ok(bytes)
}

/// Physical art may have a valid signature but a truncated body. Validate
/// before the first cache write as well as before replacing a corrupt file.
/// If another request won the race, the caller reads that copy instead.
pub(crate) fn cache_physical<T>(
    url: &str,
    observed: Option<&str>,
    opts: &Opts,
    validate: impl FnOnce(&[u8]) -> Result<T>,
) -> Result<Option<T>> {
    if !opts.allow_network || !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(ImageError::Http("cannot fetch physical image URL".into()));
    }
    let path = cache_path(&opts.images_cache_dir, url);
    let lock = url_lock(&path);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let original = crate::ImageRef::File(path.clone());
    if crate::thumbs::source_identity(&original).as_deref() != observed {
        return Ok(None);
    }
    let bytes = download(url, opts)?;
    let image = validate(&bytes)?;
    if crate::thumbs::source_identity(&original).as_deref() != observed {
        return Ok(None);
    }
    write_atomic(&path, &bytes)?;
    Ok(Some(image))
}

/// Reads a cache entry; an entry that is not an image (HTML error page, empty
/// or truncated file) is deleted so it can be re-downloaded.
fn read_valid_cache(path: &Path) -> Option<Vec<u8>> {
    let bytes = std::fs::read(path).ok()?;
    // A video is kept only when it was asked for as one (`usable`).
    if sniff(&bytes) || crate::animation::is_video(&bytes) {
        // The mtime is the clock of `evict_downloads`.
        if let Ok(f) = std::fs::File::open(path) {
            crate::thumbs::touch_if_old(&f);
        }
        Some(bytes)
    } else {
        log::debug!("removing invalid cache entry {}", path.display());
        let _ = std::fs::remove_file(path);
        None
    }
}

fn url_lock(path: &Path) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
    let mut m = LOCKS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    if m.len() > 4096 {
        m.retain(|_, v| Arc::strong_count(v) > 1);
    }
    m.entry(path.to_path_buf()).or_default().clone()
}

fn agent(opts: &Opts) -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::Agent::config_builder()
            .timeout_connect(Some(opts.connect_timeout))
            .timeout_global(Some(opts.http_timeout))
            .max_redirects(8)
            .user_agent("heronite-images/0.1")
            .build()
            .into()
    })
}

fn download(url: &str, opts: &Opts) -> Result<Vec<u8>> {
    // A picture an extension named: public addresses only, each redirect
    // checked (`public`).
    if crate::public::is_extension_url(url) {
        let bytes = crate::public::fetch(url, opts.max_download_bytes, opts.http_timeout).map_err(ImageError::Http)?;
        if !usable(&bytes, opts) {
            return Err(ImageError::NotAnImage(format!("{}: not a supported image ({} bytes)", strip(url), bytes.len())));
        }
        return Ok(bytes);
    }
    let mut resp = agent(opts).get(url).call().map_err(|e| ImageError::Http(format!("{url}: {e}")))?; // 4xx/5xx are errors
    let status = resp.status();
    if !status.is_success() {
        return Err(ImageError::Http(format!("{url}: status {status}")));
    }
    let ctype = resp.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_ascii_lowercase();
    if ctype.starts_with("text/") {
        return Err(ImageError::NotAnImage(format!("{url}: content-type {ctype}")));
    }
    let bytes =
        resp.body_mut().with_config().limit(opts.max_download_bytes).read_to_vec().map_err(|e| ImageError::Http(format!("{url}: {e}")))?;
    if !usable(&bytes, opts) {
        return Err(ImageError::NotAnImage(format!("{url}: body is not a supported image ({} bytes)", bytes.len())));
    }
    Ok(bytes)
}

/// A picture, or a video when `opts` can draw its first frame
/// ([`Opts::video_still`]: SteamGridDB's animated art previews are WebM).
fn usable(bytes: &[u8], opts: &Opts) -> bool {
    sniff(bytes) || (opts.video_still.is_some() && crate::animation::is_video(bytes))
}

/// `url` without its query and fragment, for messages.
fn strip(url: &str) -> &str {
    url.split(['?', '#']).next().unwrap_or(url)
}

/// Write `bytes` to `path` via temp file + rename in the same directory.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    static N: AtomicU64 = AtomicU64::new(0);
    let dir = path.parent().ok_or_else(|| ImageError::Io("no parent dir".into()))?;
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(
        ".tmp-{}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed),
        path.file_name().and_then(|s| s.to_str()).unwrap_or("x").chars().take(16).collect::<String>()
    ));
    let res = (|| -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.flush()?;
        // Closed before the rename, so no handle of ours is open on it; a
        // file held by someone else (an antivirus scan) is what `rename` retries.
        drop(f);
        rename(&tmp, path)
    })();
    if let Err(e) = res {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}

/// `std::fs::rename`, retried for up to a second on Windows while another
/// process (an antivirus scan, another writer) holds `to` open; like
/// `heronite_platform::fs::rename_replacing`.
fn rename(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
        let mut wait = std::time::Duration::from_millis(2);
        loop {
            match std::fs::rename(from, to) {
                // ERROR_ACCESS_DENIED and ERROR_SHARING_VIOLATION.
                Err(e) if matches!(e.raw_os_error(), Some(5 | 32)) && std::time::Instant::now() < deadline => {
                    std::thread::sleep(wait);
                    wait = (wait * 2).min(std::time::Duration::from_millis(50));
                }
                other => return other,
            }
        }
    }
    #[cfg(not(windows))]
    {
        std::fs::rename(from, to)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    #[test]
    fn digest_matches_node_sha256() {
        // sha256("hello") per `createHash('sha256').update('hello').digest('hex')`
        assert_eq!(url_digest("hello"), "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824");
    }

    fn png_bytes() -> Vec<u8> {
        let mut out = Vec::new();
        image::DynamicImage::new_rgb8(2, 2).write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
        out
    }

    /// Tiny one-thread HTTP server: path -> (status, content-type, body).
    fn serve(routes: Vec<(&'static str, u16, &'static str, Vec<u8>)>) -> (String, std::thread::JoinHandle<()>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let h = std::thread::spawn(move || {
            for _ in 0..routes.len() {
                let (mut s, _) = l.accept().unwrap();
                let mut buf = [0u8; 2048];
                let n = s.read(&mut buf).unwrap();
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = req.split_whitespace().nth(1).unwrap().to_string();
                let r = routes.iter().find(|r| r.0 == path).unwrap();
                let head =
                    format!("HTTP/1.1 {} X\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", r.1, r.2, r.3.len());
                s.write_all(head.as_bytes()).unwrap();
                s.write_all(&r.3).unwrap();
            }
        });
        (format!("http://{addr}"), h)
    }

    #[test]
    fn download_caches_ok_and_rejects_404_and_html() {
        let png = png_bytes();
        let (base, h) = serve(vec![
            ("/ok.png", 200, "image/png", png.clone()),
            ("/missing", 404, "text/html", b"<html>nope</html>".to_vec()),
            ("/fake", 200, "image/png", b"<html>captive portal</html>".to_vec()),
        ]);
        let dir = tempfile::tempdir().unwrap();
        let opts = Opts::new(dir.path().join("images-cache"), None);

        let ok = format!("{base}/ok.png");
        assert_eq!(url_bytes(&ok, &opts).unwrap(), png);
        assert_eq!(std::fs::read(cache_path(&opts.images_cache_dir, &ok)).unwrap(), png);

        for bad in ["/missing", "/fake"] {
            let u = format!("{base}{bad}");
            assert!(url_bytes(&u, &opts).is_err(), "{bad}");
            assert!(!cache_path(&opts.images_cache_dir, &u).exists(), "{bad} must not be cached");
        }
        h.join().unwrap();
        // no temp files left behind
        let leftovers: Vec<_> = std::fs::read_dir(&opts.images_cache_dir).unwrap().flatten().collect();
        assert_eq!(leftovers.len(), 1);

        // second read is a pure cache hit (server is gone)
        assert_eq!(url_bytes(&ok, &opts).unwrap(), png);
    }

    #[test]
    fn physical_logo_repairs_corrupt_cached_url_after_validating_the_replacement() {
        use crate::{compose_physical_logo, Decoded, ImageRef};
        let image = image::RgbaImage::from_fn(40, 34, |x, y| image::Rgba([10, 20, 90, if x > 1 && y > 1 { 255 } else { 0 }]));
        let mut png = Vec::new();
        image.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let (base, server) = serve(vec![("/disc", 200, "image/png", png.clone()), ("/bad", 200, "image/png", png[..20].to_vec())]);
        let dir = tempfile::tempdir().unwrap();
        let mut opts = Opts::new(dir.path().to_owned(), None);
        let logo = Decoded { width: 40, height: 20, bgra: vec![255; 40 * 20 * 4] };
        for (route, valid) in [("disc", true), ("bad", false)] {
            let url = format!("{base}/{route}");
            let cached = cache_path(&opts.images_cache_dir, &url);
            let media = [ImageRef::Url(url)];
            // A PNG signature alone passes sniffing and fails actual decode.
            std::fs::write(&cached, &png[..8]).unwrap();
            opts.allow_network = false;
            assert!(compose_physical_logo(&logo, &media, 120, 42, &opts).is_err());
            opts.allow_network = true;
            assert_eq!(compose_physical_logo(&logo, &media, 120, 42, &opts).is_ok(), valid);
            let bytes = std::fs::read(cached).unwrap();
            assert_eq!(bytes, if valid { &png[..] } else { &png[..8] });
        }
        server.join().unwrap();
    }

    #[test]
    fn physical_webp_download_is_validated_and_reused_offline() {
        use crate::{compose_physical_logo, Decoded, ImageRef};
        let image = image::RgbaImage::from_fn(60, 40, |x, y| image::Rgba([40, 20, 80, if x > 1 && y > 1 { 255 } else { 0 }]));
        let mut webp = Vec::new();
        image.write_to(&mut std::io::Cursor::new(&mut webp), image::ImageFormat::WebP).unwrap();
        let (base, server) = serve(vec![("/front.webp", 200, "image/webp", webp.clone())]);
        let dir = tempfile::tempdir().unwrap();
        let mut opts = Opts::new(dir.path().to_owned(), None);
        let logo = Decoded { width: 40, height: 20, bgra: vec![255; 40 * 20 * 4] };
        let url = format!("{base}/front.webp");
        let media = [ImageRef::Url(url.clone())];
        let initial = compose_physical_logo(&logo, &media, 120, 42, &opts).unwrap();
        server.join().unwrap();
        assert_eq!(std::fs::read(cache_path(dir.path(), &url)).unwrap(), webp);
        opts.allow_network = false;
        assert_eq!(compose_physical_logo(&logo, &media, 120, 42, &opts).unwrap(), initial);
    }

    #[test]
    fn malformed_or_unsuitable_downloads_never_enter_the_physical_cache() {
        use crate::{compose_physical_logo, Decoded, ImageRef};
        let png = png_bytes();
        let mut blank = Vec::new();
        image::RgbaImage::new(8, 8).write_to(&mut std::io::Cursor::new(&mut blank), image::ImageFormat::Png).unwrap();
        let (base, server) = serve(vec![
            ("/truncated", 200, "image/png", png[..20].to_vec()),
            ("/opaque", 200, "image/png", png),
            ("/blank", 200, "image/png", blank),
        ]);
        let dir = tempfile::tempdir().unwrap();
        let opts = Opts::new(dir.path().to_owned(), None);
        let logo = Decoded { width: 40, height: 20, bgra: vec![255; 40 * 20 * 4] };
        for route in ["truncated", "opaque", "blank"] {
            let url = format!("{base}/{route}");
            let cached = cache_path(&opts.images_cache_dir, &url);
            assert!(compose_physical_logo(&logo, &[ImageRef::Url(url)], 120, 42, &opts).is_err());
            assert!(!cached.exists(), "{route}");
        }
        server.join().unwrap();
    }

    #[test]
    fn rejected_physical_logo_does_not_hide_an_ordinary_image_with_the_same_url() {
        use crate::{compose_physical_logo, load_fit, Decoded, ImageRef};
        let png = png_bytes();
        let (base, server) = serve(vec![("/poster.png", 200, "image/png", png.clone())]);
        let dir = tempfile::tempdir().unwrap();
        let mut opts = Opts::new(dir.path().to_owned(), Some(dir.path().join("thumbs")));
        let url = format!("{base}/poster.png");
        let cached = cache_path(dir.path(), &url);
        let media = [ImageRef::Url(url)];
        let logo = Decoded { width: 40, height: 20, bgra: vec![255; 40 * 20 * 4] };
        assert!(compose_physical_logo(&logo, &media, 120, 42, &opts).is_err());
        server.join().unwrap();
        assert!(!cached.exists());
        // Simulate a normal cached download and keep the cutout failure
        // marker in place. The plain image must remain usable offline.
        std::fs::write(cached, png).unwrap();
        opts.allow_network = false;
        assert!(load_fit(&media, 80, 80, &opts).is_ok());
    }

    #[test]
    fn cancelled_physical_job_stops_after_the_in_flight_download() {
        use std::sync::atomic::AtomicBool;
        let first = TcpListener::bind("127.0.0.1:0").unwrap();
        let second = TcpListener::bind("127.0.0.1:0").unwrap();
        let media = [
            crate::ImageRef::Url(format!("http://{}/first", first.local_addr().unwrap())),
            crate::ImageRef::Url(format!("http://{}/second", second.local_addr().unwrap())),
        ];
        let active = Arc::new(AtomicBool::new(true));
        let cancel = active.clone();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = first.accept().unwrap();
            let _ = socket.read(&mut [0; 2048]);
            cancel.store(false, Ordering::Release);
            socket.write_all(b"HTTP/1.1 404 X\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        });
        let dir = tempfile::tempdir().unwrap();
        let opts = Opts::new(dir.path().to_owned(), None);
        let logo = crate::Decoded { width: 2, height: 2, bgra: vec![255; 16] };
        assert!(crate::compose_physical_logo_while(&logo, &media, 16, 16, &opts, &|| active.load(Ordering::Acquire)).is_err());
        server.join().unwrap();
        second.set_nonblocking(true).unwrap();
        assert_eq!(second.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
    }

    #[test]
    fn an_extensions_picture_never_comes_from_this_computer() {
        let png = png_bytes();
        let (base, h) = serve(vec![("/ok.png", 200, "image/png", png.clone())]);
        let dir = tempfile::tempdir().unwrap();
        let opts = Opts::new(dir.path().join("images-cache"), None);
        let marked = crate::public::marked(&format!("{base}/ok.png"));
        let e = url_bytes(&marked, &opts).unwrap_err();
        assert!(e.to_string().contains("local network"), "{e}");
        // The same address from a built-in source still loads.
        assert_eq!(url_bytes(&format!("{base}/ok.png"), &opts).unwrap(), png);
        h.join().unwrap();
    }

    #[test]
    fn invalid_cache_entry_is_dropped_and_network_off_fails() {
        let dir = tempfile::tempdir().unwrap();
        let mut opts = Opts::new(dir.path().to_path_buf(), None);
        opts.allow_network = false;
        let url = "https://example.invalid/a.jpg";
        std::fs::write(cache_path(dir.path(), url), b"<html>").unwrap();
        assert!(url_bytes(url, &opts).is_err());
        assert!(!cache_path(dir.path(), url).exists());
    }
}
