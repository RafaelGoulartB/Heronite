//! Local copies of provider images in `local_library/metadata-art/`: port of
//! `metadata/images.ts`.

use std::fs;
use std::path::{Path, PathBuf};

use heronite_data::models::CollectionGameMetadata;
use heronite_data::paths::DataPaths;
use heronite_images::public;

use crate::http::Http;
use crate::types::ArtKind;
use crate::util::{folder_name, local_art_url, sniff_image_ext, ALLOWED_EXT};

const MAX_IMAGE_BYTES: u64 = 2 * 1024 * 1024;

/// `removeMetadataArt`.
pub fn remove_metadata_art(paths: &DataPaths, runner: &str, app_name: &str) {
    let dir = paths.metadata_art_dir().join(folder_name(runner, app_name));
    if !dir.exists() {
        return;
    }
    if let Err(e) = fs::remove_dir_all(&dir) {
        log::warn!("Could not remove metadata art {}: {e}", dir.display());
    }
}

/// Removes the copy of the game's `kind` picture kept in `metadata-art/`
/// (whatever its extension), so a picture the user cleared is gone. A bulk
/// job's Undo keeps its own hard link to it.
pub fn remove_metadata_art_of(paths: &DataPaths, runner: &str, app_name: &str, kind: ArtKind) {
    let dir = paths.metadata_art_dir().join(folder_name(runner, app_name));
    let Ok(entries) = fs::read_dir(&dir) else { return };
    for path in entries.flatten().map(|e| e.path()) {
        if path.file_stem().and_then(|s| s.to_str()) == Some(kind.file_stem()) {
            if let Err(e) = fs::remove_file(&path) {
                log::warn!("Could not remove metadata art {}: {e}", path.display());
            }
        }
    }
}

fn dest_file(paths: &DataPaths, runner: &str, app_name: &str, kind: ArtKind, ext: &str) -> std::io::Result<PathBuf> {
    let dir = paths.metadata_art_dir().join(folder_name(runner, app_name));
    fs::create_dir_all(&dir)?;
    Ok(dir.join(format!("{}.{ext}", kind.file_stem())))
}

pub fn is_remote_image(url: Option<&str>) -> bool {
    url.is_some_and(|u| {
        let l = u.get(..8).unwrap_or(u).to_ascii_lowercase();
        l.starts_with("http://") || l.starts_with("https://")
    })
}

/// `isLocalFile`.
pub fn is_local_file(url: Option<&str>) -> bool {
    url.is_some_and(|u| !u.is_empty() && !u.starts_with("http") && !u.starts_with("localart:"))
}

fn write_atomic(dest: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = dest.with_extension(format!("{}.part", dest.extension().and_then(|e| e.to_str()).unwrap_or("img")));
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, dest)
}

fn gamedb_source_key(kind: ArtKind) -> Option<&'static str> {
    match kind {
        ArtKind::Cover => Some("gamedbCoverSource"),
        ArtKind::Hero => Some("gamedbHeroSource"),
        _ => None,
    }
}

/// The actual CDN address of a GameDB picture. Localart URLs do not encode
/// the CDN size; record it on successful downloads so a
/// quality refresh can skip copies that are already upgraded (including
/// source pictures whose original resolution was small).
pub fn gamedb_art_source(md: &CollectionGameMetadata, kind: ArtKind) -> Option<&str> {
    let key = gamedb_source_key(kind)?;
    (md.field_sources.get(kind.as_str())?.as_str() == crate::gamedb::ID).then_some(())?;
    let url = kind.of_record(md)?;
    if url.starts_with("localart://metadata-art/") {
        md.extra.get(key)?.as_str().filter(|u| crate::gamedb::image_id_from_url(u).is_some())
    } else {
        crate::gamedb::image_id_from_url(url).map(|_| url)
    }
}

pub(crate) fn record_gamedb_art_source(md: &mut CollectionGameMetadata, kind: ArtKind, source: Option<&str>) {
    let Some(key) = gamedb_source_key(kind) else { return };
    let is_gamedb = md.field_sources.get(kind.as_str()).is_some_and(|s| s == crate::gamedb::ID);
    if is_gamedb && kind.of_record(md).is_some_and(|u| u.starts_with("localart://metadata-art/")) {
        if let Some(source) = source.filter(|u| crate::gamedb::image_id_from_url(u).is_some()) {
            md.extra.insert(key.into(), serde_json::Value::String(source.into()));
            return;
        }
        // An already-kept picture may pass through a metadata merge as its
        // localart URL. Its source has not changed.
        if source == kind.of_record(md) {
            return;
        }
    }
    md.extra.shift_remove(key);
}

/// `materializeMetadataImage`: turns a candidate image into what is stored in
/// `metadata.json`.
///
/// - `localart://` URLs are kept;
/// - a local file path is copied to `metadata-art/<runner_app>/<kind>.<ext>`
///   ([`ArtKind::file_stem`]: `cover`, `hero`, `cover-square`, `cover-wide`)
///   and becomes a `localart://metadata-art/...` URL (`None` if missing or not
///   an image);
/// - a remote URL is downloaded the same way when `download` is set (max
///   2 MB), and kept as the URL when not or when the download fails.
pub fn materialize_metadata_image(
    paths: &DataPaths,
    http: &Http,
    runner: &str,
    app_name: &str,
    kind: ArtKind,
    source: Option<&str>,
    download: bool,
) -> Option<String> {
    let source = source.map(str::trim).filter(|s| !s.is_empty())?;
    if source.starts_with("localart:") {
        return Some(source.to_owned());
    }
    let folder = folder_name(runner, app_name);

    if is_local_file(Some(source)) {
        let src = Path::new(source);
        if !src.exists() {
            return None;
        }
        let ext = src.extension().and_then(|e| e.to_str()).map(str::to_lowercase).unwrap_or_else(|| "jpg".into());
        if !ALLOWED_EXT.contains(&ext.as_str()) {
            return None;
        }
        let ext = if ext == "jpeg" { "jpg".to_owned() } else { ext };
        let dest = dest_file(paths, runner, app_name, kind, &ext).ok()?;
        // Through a new file, never into the old one: a bulk job's Undo keeps
        // the old picture as a hard link to it.
        write_atomic(&dest, &fs::read(src).ok()?).ok()?;
        return Some(local_art_url("metadata-art", &[&folder, &format!("{}.{ext}", kind.file_stem())]));
    }

    if !download || !is_remote_image(Some(source)) {
        return Some(source.to_owned());
    }

    let fetched = (|| -> anyhow::Result<Option<String>> {
        // A picture an extension named: public addresses only, each redirect
        // checked again.
        let body = if public::is_extension_url(source) {
            public::fetch(source, MAX_IMAGE_BYTES, std::time::Duration::from_secs(20)).map_err(anyhow::Error::msg)?
        } else {
            let resp = http.get(source).timeout_secs(20).max_bytes(MAX_IMAGE_BYTES).send()?;
            if resp.status != 200 {
                anyhow::bail!("HTTP {}", resp.status);
            }
            resp.body
        };
        // What the bytes are, not what the address says: an AVIF or GIF served
        // under `.jpg` is saved as one.
        let ext = sniff_image_ext(&body, true).unwrap_or("jpg");
        if !ALLOWED_EXT.contains(&ext) || body.len() < 32 {
            return Ok(None);
        }
        let dest = dest_file(paths, runner, app_name, kind, ext)?;
        write_atomic(&dest, &body)?;
        Ok(Some(local_art_url("metadata-art", &[&folder, &format!("{}.{ext}", kind.file_stem())])))
    })();
    match fetched {
        Ok(Some(url)) => Some(url),
        Ok(None) => Some(source.to_owned()),
        Err(e) => {
            let shown = source.split(['?', '#']).next().unwrap_or(source);
            log::warn!("Metadata image download skipped for {shown}: {e}");
            Some(source.to_owned())
        }
    }
}

/// An original may be larger than a thumbnail, but neither the transfer
/// nor decoded image dimensions are unbounded.
const MAX_GAMEDB_ORIGINAL_BYTES: u64 = 8 * 1024 * 1024;

fn fetch_gamedb_image(http: &Http, source: &str, limit: u64) -> Option<(Vec<u8>, &'static str, (u32, u32))> {
    let (routed, _) = http.route(source);
    let response = http.get(routed).timeout_secs(20).max_bytes(limit).send().ok()?;
    if response.status != 200 {
        return None;
    }
    let bytes = response.body;
    let ext = sniff_image_ext(&bytes, true)?;
    let size = crate::picture_size::picture_size(&bytes)?;
    heronite_images::validate_image(&bytes).ok()?;
    Some((bytes, ext, size))
}

fn save_gamedb_image(paths: &DataPaths, runner: &str, app_name: &str, kind: ArtKind, bytes: &[u8], ext: &str) -> Option<String> {
    let dest = dest_file(paths, runner, app_name, kind, ext).ok()?;
    write_atomic(&dest, bytes).ok()?;
    Some(local_art_url("metadata-art", &[&folder_name(runner, app_name), &format!("{}.{ext}", kind.file_stem())]))
}

/// Download the true original, falling back to the old CDN variant when
/// the original is absent, corrupt, or above the byte/decode bounds.
/// Return the actual source for provenance, not the attempted original.
pub(crate) fn materialize_gamedb_image(
    paths: &DataPaths,
    http: &Http,
    runner: &str,
    app_name: &str,
    kind: ArtKind,
    source: &str,
    download: bool,
) -> (String, String) {
    if !download {
        return (source.to_owned(), source.to_owned());
    }
    if let Some((bytes, ext, _)) = fetch_gamedb_image(http, source, MAX_GAMEDB_ORIGINAL_BYTES) {
        if let Some(local) = save_gamedb_image(paths, runner, app_name, kind, &bytes, ext) {
            return (local, source.to_owned());
        }
    }
    let variant = if kind == ArtKind::Cover { "cover_big_2x" } else { "720p" };
    let fallback = source.replace("/t_original/", &format!("/t_{variant}/"));
    let local = fetch_gamedb_image(http, &fallback, MAX_IMAGE_BYTES)
        .and_then(|(bytes, ext, _)| save_gamedb_image(paths, runner, app_name, kind, &bytes, ext));
    (local.unwrap_or_else(|| fallback.clone()), fallback)
}

/// Existing remote variants fit inside a box; an offline copy has exact dimensions.
pub(crate) enum PreviousResolution {
    Local(u32, u32),
    RemoteFit(u32, u32),
}

/// Upgrade only if the actual original can be decoded and is larger than
/// the existing offline copy. Never use an upscaled CDN variant to fake an
/// improvement, nor destroy an existing copy on download failure.
#[allow(clippy::too_many_arguments)]
pub(crate) fn refresh_metadata_image(
    paths: &DataPaths,
    http: &Http,
    runner: &str,
    app_name: &str,
    kind: ArtKind,
    source: &str,
    download: bool,
    previous: Option<PreviousResolution>,
) -> anyhow::Result<Option<String>> {
    let (bytes, ext, (w, h)) =
        fetch_gamedb_image(http, source, MAX_GAMEDB_ORIGINAL_BYTES).ok_or_else(|| anyhow::anyhow!("GameDB original unavailable"))?;
    let improved = match previous {
        Some(PreviousResolution::Local(old_w, old_h)) => w >= old_w && h >= old_h && (w > old_w || h > old_h),
        Some(PreviousResolution::RemoteFit(max_w, max_h)) => w > max_w || h > max_h,
        None => true, // missing/unreadable old file
    };
    if !improved {
        return Ok(None);
    }
    if download {
        save_gamedb_image(paths, runner, app_name, kind, &bytes, ext)
            .map(Some)
            .ok_or_else(|| anyhow::anyhow!("Could not save GameDB original"))
    } else {
        Ok(Some(source.to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_files_are_copied_and_remote_urls_kept() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("cfg"));
        let http = Http::default();
        let src = dir.path().join("a.JPEG");
        fs::write(&src, b"fake").unwrap();
        let url = materialize_metadata_image(&paths, &http, "sideload", "steam_1", ArtKind::Cover, src.to_str(), false).unwrap();
        assert_eq!(url, "localart://metadata-art/sideload_steam_1/cover.jpg");
        assert!(paths.metadata_art_dir().join("sideload_steam_1/cover.jpg").exists());
        // Missing / unsupported local files vanish.
        assert!(materialize_metadata_image(&paths, &http, "sideload", "x", ArtKind::Hero, Some("/nope.png"), false).is_none());
        let txt = dir.path().join("a.txt");
        fs::write(&txt, b"x").unwrap();
        assert!(materialize_metadata_image(&paths, &http, "sideload", "x", ArtKind::Hero, txt.to_str(), false).is_none());
        // Remote URL without download stays a URL; localart stays.
        assert_eq!(
            materialize_metadata_image(&paths, &http, "sideload", "x", ArtKind::Hero, Some(" https://a/b.jpg "), false).as_deref(),
            Some("https://a/b.jpg")
        );
        assert_eq!(
            materialize_metadata_image(&paths, &http, "sideload", "x", ArtKind::Hero, Some("localart://heroes/1.jpg"), true).as_deref(),
            Some("localart://heroes/1.jpg")
        );
        assert!(materialize_metadata_image(&paths, &http, "sideload", "x", ArtKind::Hero, None, true).is_none());
        // Each cover family has its own file next to the tall one.
        let sq = materialize_metadata_image(&paths, &http, "sideload", "steam_1", ArtKind::CoverSquare, src.to_str(), false).unwrap();
        assert_eq!(sq, "localart://metadata-art/sideload_steam_1/cover-square.jpg");
        let wide = materialize_metadata_image(&paths, &http, "sideload", "steam_1", ArtKind::CoverWide, src.to_str(), false).unwrap();
        assert_eq!(wide, "localart://metadata-art/sideload_steam_1/cover-wide.jpg");
        assert!(paths.metadata_art_dir().join("sideload_steam_1/cover.jpg").exists());
        // One kind's copy goes alone.
        remove_metadata_art_of(&paths, "sideload", "steam_1", ArtKind::Cover);
        assert!(!paths.metadata_art_dir().join("sideload_steam_1/cover.jpg").exists());
        assert!(paths.metadata_art_dir().join("sideload_steam_1/cover-square.jpg").exists());
        remove_metadata_art(&paths, "sideload", "steam_1");
        assert!(!paths.metadata_art_dir().join("sideload_steam_1").exists());
    }

    #[test]
    fn an_extensions_picture_is_never_copied_from_this_computer() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for mut s in listener.incoming().flatten() {
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf);
                let mut body = b"\x89PNG\r\n\x1a\n".to_vec();
                body.resize(64, 0);
                let head =
                    format!("HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = s.write_all(head.as_bytes());
                let _ = s.write_all(&body);
            }
        });
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("cfg"));
        let http = Http::default();
        let url = format!("{base}/c.png");
        // A built-in source's picture there is copied as before.
        let copied = materialize_metadata_image(&paths, &http, "sideload", "a", ArtKind::Cover, Some(&url), true).unwrap();
        assert!(copied.starts_with("localart://"), "{copied}");
        // An extension's is not fetched: it stays the address it was.
        let marked = public::marked(&url);
        let kept = materialize_metadata_image(&paths, &http, "sideload", "b", ArtKind::Cover, Some(&marked), true).unwrap();
        assert_eq!(kept, marked);
        assert!(!paths.metadata_art_dir().join("sideload_b").exists());
    }

    #[test]
    fn a_downloaded_picture_is_named_after_its_bytes() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for mut s in listener.incoming().flatten() {
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf);
                let body = include_bytes!("../../images/tests/fixtures/opaque-6x4.avif");
                let head =
                    format!("HTTP/1.1 200 OK\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = s.write_all(head.as_bytes());
                let _ = s.write_all(body);
            }
        });
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("cfg"));
        let url = format!("{base}/cover.jpg");
        let saved = materialize_metadata_image(&paths, &Http::default(), "sideload", "a", ArtKind::Cover, Some(&url), true).unwrap();
        assert_eq!(saved, "localart://metadata-art/sideload_a/cover.avif");
        assert!(paths.metadata_art_dir().join("sideload_a/cover.avif").exists());
    }
}
