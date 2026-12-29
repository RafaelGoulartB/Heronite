use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::PathBuf;

use serde_json::{json, Map, Value};

use crate::library_host::ArtOutcome;
use crate::manifest::shown;
use crate::permissions::HandleId;

pub const MAX_GAMES: usize = 100;
pub const MAX_PICTURE_BYTES: u64 = 8 * 1024 * 1024;
pub const KINDS: [&str; 5] = ["cover", "coverSquare", "coverWide", "hero", "logo"];
const MAX_LABEL: usize = 120;
pub const DEFAULT_LABEL: &str = "Imported pictures";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestedPicture {
    pub kind: &'static str,
    /// `None` removes the picture previously set by this extension.
    pub source: Option<(HandleId, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestedGame {
    pub key: String,
    pub pictures: Vec<RequestedPicture>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub games: Vec<RequestedGame>,
    pub label: String,
}

pub fn request_of(args: &Value) -> Result<Request, String> {
    let shape = "games.setArt takes { games: [{ key, cover?, coverSquare?, coverWide?, hero?, logo? }, ...], label? }";
    let args = args.as_object().ok_or(shape)?;
    let label = match args.get("label") {
        None | Some(Value::Null) => DEFAULT_LABEL.to_owned(),
        Some(Value::String(s)) => heronite_package::id::check_text("label", s, MAX_LABEL, false).map(|()| s.clone())?,
        Some(_) => return Err("label is not a string".into()),
    };
    let list = args.get("games").and_then(Value::as_array).ok_or(shape)?;
    if list.len() > MAX_GAMES {
        return Err(format!("games.setArt takes at most {MAX_GAMES} games in one call"));
    }
    let mut keys = HashSet::new();
    let mut games = Vec::with_capacity(list.len());
    for game in list {
        let game = game_of(game.as_object().ok_or(shape)?)?;
        if !keys.insert(game.key.clone()) {
            return Err(format!("game \"{}\" is given twice", shown(&game.key)));
        }
        games.push(game);
    }
    Ok(Request { games, label })
}

fn game_of(game: &Map<String, Value>) -> Result<RequestedGame, String> {
    let key = match game.get("key") {
        Some(Value::String(k)) if !k.trim().is_empty() => k.clone(),
        _ => return Err("each game needs its \"key\"".into()),
    };
    let named = |e: String| format!("game \"{}\": {e}", shown(&key));
    if let Some(other) = game.keys().find(|k| *k != "key" && !KINDS.contains(&k.as_str())) {
        return Err(named(format!("\"{}\" is not a kind of picture ({})", shown(other), KINDS.join(", "))));
    }
    let mut pictures = Vec::new();
    for kind in KINDS {
        let source = match game.get(kind) {
            None => continue,
            Some(Value::Null) => None,
            Some(Value::Object(file)) => Some(source_of(file).map_err(|e| named(format!("{kind}: {e}")))?),
            Some(_) => return Err(named(format!("{kind} is {{ handle, rel }} (a file of a folder you were granted) or null"))),
        };
        pictures.push(RequestedPicture { kind, source });
    }
    if pictures.is_empty() {
        return Err(named(format!("it gives no picture ({})", KINDS.join(", "))));
    }
    Ok(RequestedGame { key, pictures })
}

fn source_of(file: &Map<String, Value>) -> Result<(HandleId, String), String> {
    if let Some(other) = file.keys().find(|k| *k != "handle" && *k != "rel") {
        return Err(format!("\"{}\" is not part of a picture's {{ handle, rel }}", shown(other)));
    }
    let handle = match file.get("handle") {
        Some(Value::String(h)) if !h.trim().is_empty() => HandleId(h.clone()),
        _ => return Err("handle is missing: a picture is a file of a folder or file you were granted".into()),
    };
    let rel = match file.get("rel") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(r)) => r.clone(),
        Some(_) => return Err("rel is not a string".into()),
    };
    crate::fs_broker::parse_relative_components(&rel).map_err(|e| e.to_string())?;
    Ok((handle, rel))
}

pub fn answer(outcomes: &[ArtOutcome]) -> Value {
    json!({ "games": outcomes })
}

/// Confined file handle constructed only by [`crate::fs_broker::ConfinedFsBroker::picture_file`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PictureFile {
    path: PathBuf,
    shown: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub bytes: Vec<u8>,
    pub ext: &'static str,
    pub width: u32,
    pub height: u32,
}

impl PictureFile {
    pub(crate) fn new(path: PathBuf, shown: String) -> Self {
        Self { path, shown }
    }

    pub fn shown(&self) -> &str {
        &self.shown
    }

    /// Reads and validates a regular PNG/JPEG/WebP/GIF file without following symlinks.
    pub fn read(&self) -> Result<Picture, String> {
        let file = crate::fs_broker::open_picture(&self.path).map_err(|e| match e.raw_os_error() {
            Some(code) if is_link_error(code) => format!("{} is a symbolic link, which Heronite does not follow", self.shown),
            _ if e.kind() == std::io::ErrorKind::NotFound => format!("there is no file {}", self.shown),
            _ => format!("{} could not be read: {e}", self.shown),
        })?;
        let meta = file.metadata().map_err(|e| format!("{} could not be read: {e}", self.shown))?;
        if !meta.is_file() {
            return Err(format!("{} is not a file", self.shown));
        }
        let too_large = || format!("{} is larger than {} MiB", self.shown, MAX_PICTURE_BYTES / (1024 * 1024));
        if meta.len() > MAX_PICTURE_BYTES {
            return Err(too_large());
        }
        let mut bytes = Vec::with_capacity(meta.len() as usize);
        file.take(MAX_PICTURE_BYTES + 1).read_to_end(&mut bytes).map_err(|e| format!("{} could not be read: {e}", self.shown))?;
        if bytes.len() as u64 > MAX_PICTURE_BYTES {
            return Err(too_large());
        }
        let not_a_picture = || format!("{} is not a PNG, JPEG, WebP or GIF picture", self.shown);
        let ext = crate::store_download::picture_type(&bytes).ok_or_else(not_a_picture)?;
        let (width, height) = heronite_images::source_size(&bytes).map_err(|_| not_a_picture())?;
        if !heronite_images::fits_source_pixels(width, height) {
            return Err(format!(
                "{} is {width}×{height} pixels, more than the {} million Heronite shows",
                self.shown,
                heronite_images::MAX_SOURCE_PIXELS / 1_000_000
            ));
        }
        Ok(Picture { bytes, ext, width, height })
    }

    pub fn exists(&self) -> bool {
        fs::symlink_metadata(&self.path).is_ok_and(|m| m.is_file())
    }
}

// ELOOP (Linux 40, macOS/FreeBSD 62) and EMLINK (FreeBSD 31) returned by O_NOFOLLOW on symlinks.
fn is_link_error(code: i32) -> bool {
    cfg!(unix) && (code == 40 || (cfg!(any(target_os = "macos", target_os = "freebsd")) && (code == 62 || code == 31)))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn game(entry: Value) -> Result<RequestedGame, String> {
        let r = request_of(&json!({ "games": [entry] }))?;
        Ok(r.games[0].clone())
    }

    fn file(handle: &str, rel: &str) -> Option<(HandleId, String)> {
        Some((HandleId(handle.into()), rel.into()))
    }

    #[test]
    fn a_game_s_pictures_are_read_in_the_order_of_the_kinds() {
        let g = game(json!({
            "key": "g",
            "logo": { "handle": "h1", "rel": "logos/a.png" },
            "cover": { "handle": "h1", "rel": "covers/a.png" },
            "hero": null,
        }))
        .unwrap();
        assert_eq!(
            g,
            RequestedGame {
                key: "g".into(),
                pictures: vec![
                    RequestedPicture { kind: "cover", source: file("h1", "covers/a.png") },
                    RequestedPicture { kind: "hero", source: None },
                    RequestedPicture { kind: "logo", source: file("h1", "logos/a.png") },
                ],
            }
        );
    }

    #[test]
    fn every_kind_heronite_keeps_can_be_given() {
        let all: Map<String, Value> =
            KINDS.iter().map(|k| ((*k).to_owned(), json!({ "handle": "h", "rel": format!("{k}.png") }))).collect();
        let mut entry = all.clone();
        entry.insert("key".into(), json!("g"));
        assert_eq!(game(Value::Object(entry)).unwrap().pictures.len(), 5);
    }

    #[test]
    fn a_handle_of_one_file_needs_no_rel() {
        assert_eq!(game(json!({ "key": "g", "cover": { "handle": "h" } })).unwrap().pictures[0].source, file("h", ""));
    }

    #[test]
    fn a_game_needs_its_key() {
        assert_eq!(game(json!({ "cover": null })).unwrap_err(), "each game needs its \"key\"");
    }

    #[test]
    fn a_game_that_gives_no_picture_is_refused() {
        assert_eq!(game(json!({ "key": "g" })).unwrap_err(), "game \"g\": it gives no picture (cover, coverSquare, coverWide, hero, logo)");
    }

    #[test]
    fn an_unknown_kind_is_refused() {
        assert_eq!(
            game(json!({ "key": "g", "banner": { "handle": "h", "rel": "b.png" } })).unwrap_err(),
            "game \"g\": \"banner\" is not a kind of picture (cover, coverSquare, coverWide, hero, logo)"
        );
    }

    #[test]
    fn a_picture_needs_a_handle() {
        let e = game(json!({ "key": "g", "cover": { "rel": "a.png" } })).unwrap_err();
        assert!(e.starts_with("game \"g\": cover: handle is missing"), "{e}");
    }

    #[test]
    fn a_picture_is_a_file_of_a_grant_never_a_path_or_an_address() {
        for given in [json!("/home/me/a.png"), json!("https://example.org/a.png"), json!(3)] {
            let e = game(json!({ "key": "g", "cover": given })).unwrap_err();
            assert!(e.starts_with("game \"g\": cover is { handle, rel }"), "{e}");
        }
        let e = game(json!({ "key": "g", "cover": { "handle": "h", "rel": "a.png", "url": "https://example.org/a.png" } })).unwrap_err();
        assert_eq!(e, "game \"g\": cover: \"url\" is not part of a picture's { handle, rel }");
    }

    #[test]
    fn a_rel_is_checked_as_the_files_calls_check_it() {
        let rel = |r: &str| game(json!({ "key": "g", "hero": { "handle": "h", "rel": r } })).unwrap_err();
        assert_eq!(rel("../a.png"), "game \"g\": hero: permission: parent traversal ('..') is not allowed");
        assert_eq!(rel("/etc/a.png"), "game \"g\": hero: permission: absolute paths are not allowed");
        assert!(rel("C:/a.png").contains("drive-qualified"));
        assert!(game(json!({ "key": "g", "hero": { "handle": "h", "rel": 5 } })).unwrap_err().ends_with("rel is not a string"));
    }

    #[test]
    fn a_call_takes_at_most_100_games_each_named_once() {
        let games: Vec<Value> = (0..=MAX_GAMES).map(|i| json!({ "key": format!("g{i}"), "cover": null })).collect();
        assert_eq!(request_of(&json!({ "games": games })).unwrap_err(), "games.setArt takes at most 100 games in one call");
        let twice = json!({ "games": [{ "key": "g", "cover": null }, { "key": "g", "logo": null }] });
        assert_eq!(request_of(&twice).unwrap_err(), "game \"g\" is given twice");
    }

    #[test]
    fn the_games_are_a_list() {
        assert!(request_of(&json!({ "key": "g", "cover": null })).unwrap_err().starts_with("games.setArt takes { games"));
    }

    #[test]
    fn a_label_is_checked_as_a_surface_text() {
        assert_eq!(request_of(&json!({ "games": [] })).unwrap().label, DEFAULT_LABEL);
        assert!(request_of(&json!({ "games": [], "label": "a\u{202e}b" })).unwrap_err().contains("invisible formatting characters"));
    }

    #[test]
    fn the_answer_lists_each_game() {
        let outcome = ArtOutcome {
            key: "g".into(),
            set: vec!["cover".into()],
            removed: vec!["logo".into()],
            skipped: vec![crate::library_host::SkippedPicture { kind: "hero".into(), why: "it is not a picture".into() }],
        };
        assert_eq!(
            answer(&[outcome]),
            json!({ "games": [{ "key": "g", "set": ["cover"], "removed": ["logo"], "skipped": [{ "kind": "hero", "why": "it is not a picture" }] }] })
        );
    }

    pub(crate) fn png(w: u32, h: u32) -> Vec<u8> {
        let mut out = Vec::new();
        image::RgbaImage::from_pixel(w, h, image::Rgba([200, 0, 200, 255]))
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    fn picture_at(dir: &std::path::Path, name: &str, bytes: &[u8]) -> PictureFile {
        let path = dir.join(name);
        fs::write(&path, bytes).unwrap();
        PictureFile::new(path, name.into())
    }

    #[test]
    fn a_picture_is_read_with_its_type_and_size() {
        let dir = tempfile::tempdir().unwrap();
        let p = picture_at(dir.path(), "a.png", &png(6, 9)).read().unwrap();
        assert_eq!((p.ext, p.width, p.height), ("png", 6, 9));
    }

    #[test]
    fn a_file_that_is_not_a_picture_is_said_so() {
        let dir = tempfile::tempdir().unwrap();
        let e = picture_at(dir.path(), "a.png", b"plain text, not a picture").read().unwrap_err();
        assert_eq!(e, "a.png is not a PNG, JPEG, WebP or GIF picture");
        let mut header_only = png(6, 9);
        header_only.truncate(8);
        assert_eq!(picture_at(dir.path(), "b.png", &header_only).read().unwrap_err(), "b.png is not a PNG, JPEG, WebP or GIF picture");
    }

    #[test]
    fn a_file_larger_than_8_mib_is_said_so() {
        let dir = tempfile::tempdir().unwrap();
        let mut big = png(6, 9);
        big.resize(MAX_PICTURE_BYTES as usize + 1, 0);
        assert_eq!(picture_at(dir.path(), "big.png", &big).read().unwrap_err(), "big.png is larger than 8 MiB");
    }

    /// `png` saying it is `w`×`h` in its header (its pixels stay as they are).
    fn claiming(mut png: Vec<u8>, w: u32, h: u32) -> Vec<u8> {
        png[16..20].copy_from_slice(&w.to_be_bytes());
        png[20..24].copy_from_slice(&h.to_be_bytes());
        let mut crc = !0u32;
        for b in &png[12..29] {
            crc ^= u32::from(*b);
            for _ in 0..8 {
                crc = if crc & 1 == 1 { (crc >> 1) ^ 0xedb8_8320 } else { crc >> 1 };
            }
        }
        png[29..33].copy_from_slice(&(!crc).to_be_bytes());
        png
    }

    #[test]
    fn a_picture_with_more_pixels_than_heronite_shows_is_said_so() {
        let dir = tempfile::tempdir().unwrap();
        let bomb = claiming(png(4, 4), 20_000, 20_000);
        let e = picture_at(dir.path(), "bomb.png", &bomb).read().unwrap_err();
        assert_eq!(e, "bomb.png is 20000×20000 pixels, more than the 120 million Heronite shows");
        assert_eq!(picture_at(dir.path(), "ok.png", &claiming(png(4, 4), 4, 5)).read().unwrap().height, 5);
    }

    #[test]
    fn a_missing_file_is_said_so() {
        let dir = tempfile::tempdir().unwrap();
        let f = PictureFile::new(dir.path().join("gone.png"), "gone.png".into());
        assert!(!f.exists());
        assert_eq!(f.read().unwrap_err(), "there is no file gone.png");
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        let real = picture_at(dir.path(), "real.png", &png(2, 2));
        std::os::unix::fs::symlink(dir.path().join("real.png"), dir.path().join("link.png")).unwrap();
        assert!(real.read().is_ok());
        let e = PictureFile::new(dir.path().join("link.png"), "link.png".into()).read().unwrap_err();
        assert_eq!(e, "link.png is a symbolic link, which Heronite does not follow");
    }
}
