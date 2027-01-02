use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::common::{Req, Resp, Server};
use heronite_data::json_store;
use heronite_data::paths::DataPaths;
use heronite_metadata::*;
use parking_lot::Mutex;
use serde_json::{json, Value};

pub(super) const ARCHIVE: &str = "/launchbox/Metadata.zip";

fn fixture(name: &str) -> Vec<u8> {
    fs::read(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/launchbox").join(name)).unwrap()
}

fn zip_of(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, bytes) in files {
        zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

pub(super) fn archive() -> Vec<u8> {
    zip_of(&[("Metadata.xml", &fixture("Metadata.xml")), ("Files.xml", &fixture("Files.xml"))])
}

struct Published {
    body: Vec<u8>,
    etag: String,
}

const METROID_NA: &str = "r2_4f09af04-78b8-43e9-97a9-a8d9c4bb0b85.jpg";

fn jpeg(w: u16, h: u16) -> Vec<u8> {
    let mut b = vec![0xff, 0xd8, 0xff, 0xe1];
    b.extend(20_000u16.to_be_bytes());
    b.extend(vec![0u8; 19_998]);
    b.extend([0xff, 0xc0, 0x00, 0x11, 0x08]);
    b.extend(h.to_be_bytes());
    b.extend(w.to_be_bytes());
    b.extend([3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);
    b.extend(vec![0u8; 300_000]);
    b
}

fn sgdb(req: &Req, base: &str) -> Resp {
    let path = req.path().trim_start_matches("/sgdb/api/v2");
    if path.starts_with("/search/autocomplete/") {
        return Resp::json(json!({"success": true, "data": [{"id": 5, "name": "Super Metroid"}]}));
    }
    let picture =
        |name: &str, w: u32, h: u32| json!({"success": true, "data": [{"url": format!("{base}/img/{name}"), "width": w, "height": h}]});
    match path {
        "/grids/game/5" => {
            let dims = req.query("dimensions").unwrap_or_default();
            if dims.contains("512x512") {
                Resp::json(picture("sgdb-square.png", 512, 512))
            } else if dims.contains("460x215") {
                Resp::json(picture("sgdb-wide.png", 920, 430))
            } else {
                Resp::json(picture("sgdb-tall.png", 600, 900))
            }
        }
        "/heroes/game/5" => Resp::json(picture("sgdb-hero.png", 1920, 620)),
        "/games/id/5" => Resp::json(json!({"success": true, "data": {"id": 5, "name": "Super Metroid"}})),
        _ => Resp::raw_json(r#"{"success":false,"errors":["Game not found"]}"#.into()),
    }
}

fn mock(published: Arc<Mutex<Published>>, sizes: Arc<Mutex<HashMap<String, (u16, u16)>>>) -> Server {
    let base: Arc<OnceLock<String>> = Arc::new(OnceLock::new());
    let b = base.clone();
    let server = Server::start(move |req: &Req| match req.path() {
        "/lbimages/gone.jpg" => Resp::status(404),
        "/lbimages/busy.jpg" => Resp::status(503),
        p if p.starts_with("/lbimages/") => {
            let file = p.trim_start_matches("/lbimages/");
            let (w, h) = sizes.lock().get(file).copied().unwrap_or((1000, 1400));
            Resp::image(jpeg(w, h))
        }
        p if p.starts_with("/sgdb/") => sgdb(req, b.get().map_or("", String::as_str)),
        ARCHIVE => {
            let p = published.lock();
            if req.header("If-None-Match") == Some(p.etag.as_str()) {
                return Resp::status(304);
            }
            let range =
                req.header("Range").and_then(|r| r.strip_prefix("bytes=")).and_then(|r| r.trim_end_matches('-').parse::<usize>().ok());
            let same = req.header("If-Range").is_none_or(|e| e == p.etag);
            match range {
                Some(from) if same && from >= p.body.len() => Resp::status(416),
                Some(from) if same => {
                    let mut r = Resp::image(p.body[from..].to_vec()).with_header("ETag", &p.etag);
                    r.status = 206;
                    r
                }
                _ => Resp::image(p.body.clone()).with_header("ETag", &p.etag),
            }
        }
        "/lutris/api/games" => {
            let q = req.query("search").unwrap_or_default();
            let slug = q.to_lowercase().replace(' ', "-");
            let year = if slug == "super-metroid" { 1994 } else { 2017 };
            Resp::json(json!({"count": 1, "results": [{"id": 1, "name": q, "slug": slug, "year": year}]}))
        }
        p if p.starts_with("/lutris/api/games/") => {
            let slug = p.trim_start_matches("/lutris/api/games/");
            let (name, year) = if slug == "super-metroid" { ("Super Metroid", 1994) } else { ("Hollow Knight", 2017) };
            Resp::json(json!({"name": name, "slug": slug, "year": year, "description": "What Lutris says.",
                              "genres": [{"name": "Platform"}], "platforms": [], "coverart": "https://lutris.net/c.jpg"}))
        }
        _ => Resp::status(404),
    });
    base.set(server.base.clone()).unwrap();
    server
}

struct Setup {
    _dir: tempfile::TempDir,
    paths: DataPaths,
    svc: MetadataService,
    server: Server,
    published: Arc<Mutex<Published>>,
    _sizes: Arc<Mutex<HashMap<String, (u16, u16)>>>,
}

fn write(path: &Path, v: Value) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    json_store::write(path, &v).unwrap();
}

fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path());
    write(
        &paths.local_meta(),
        json!({"games": {
            "sm": {"appName": "sm", "runner": "sideload", "title": "Super Metroid", "playniteId": "", "source": "emulator",
                   "launchKind": "emulator", "emulatorName": "Snes9x",
                   "roms": [{"path": "{InstallDir}\\Super Metroid (Japan, USA) (En,Ja).sfc"}],
                   "windowsInstallDirectory": "D:\\Roms\\SNES"},
            "hk": {"appName": "hk", "runner": "sideload", "title": "Hollow Knight", "playniteId": "", "source": "manual",
                   "launchKind": "executable"}
        }}),
    );
    write(&paths.collection_settings(), json!({"metadata": {}}));
    let published = Arc::new(Mutex::new(Published { body: archive(), etag: "\"v1\"".into() }));
    let sizes = Arc::new(Mutex::new(HashMap::from([(METROID_NA.to_string(), (4209, 2937))])));
    let server = mock(published.clone(), sizes.clone());
    let svc = MetadataService::with_endpoints(paths.clone(), server.endpoints());
    Setup { _dir: dir, paths, svc, server, published, _sizes: sizes }
}

fn args(app: &str, title: &str) -> MetadataApplyArgs {
    MetadataApplyArgs { app_name: app.into(), runner: "sideload".into(), title: title.into(), ..Default::default() }
}

fn archive_requests(server: &Server) -> usize {
    server.count(|r| r.path() == ARCHIVE)
}

fn state(preview: &MetadataPreview) -> SourceAnswer {
    preview.sources.iter().find(|s| s.source == "launchbox").map(|s| s.answer.clone()).unwrap()
}

fn index_dir(paths: &DataPaths) -> PathBuf {
    paths.source_cache_dir("launchbox")
}

#[test]
fn the_download_makes_it_ready_and_an_emulated_game_finds_its_dump() {
    let s = setup();
    s.svc.download_source("launchbox").unwrap();
    assert_eq!(archive_requests(&s.server), 1);
    let state_now = s.svc.source_download_state("launchbox").unwrap();
    assert!(state_now.ready && state_now.size_on_disk > 0 && state_now.refreshed_at.is_some());
    assert!(!index_dir(&s.paths).join("Metadata.zip.part").exists(), "the archive is not kept");
    assert_eq!(s.svc.source_status(&s.svc.metadata_settings(), "launchbox"), Some(sources::SourceStatus::On));
    assert!(s.svc.source_download_progress("launchbox").is_none(), "no download runs");

    let preview = s.svc.preview_game_metadata(&args("sm", "Super Metroid")).unwrap();
    let SourceAnswer::Found { hit, used, .. } = state(&preview) else { panic!("{:?}", state(&preview)) };
    assert_eq!((hit.id.as_deref(), hit.matched_by, used), (Some("299"), Some(MatchedBy::ExactTitle), true));
    assert_eq!(hit.platform.as_deref(), Some("Super Nintendo Entertainment System"), "Found as shows the platform");
    let saved = s.svc.apply_game_metadata(&args("sm", "Super Metroid")).unwrap();
    assert_eq!(saved.field_sources.get("cover").map(String::as_str), Some("launchbox"));
    assert_eq!(saved.critic_score.map(|n| n.get()), Some(94.0));
    assert!(saved.cover_url.is_some());
    assert_eq!(record::source_match(&saved, "launchbox").map(|m| m.id), Some("299".to_string()));

    let found = s.svc.search_sources("Super Metroid", Some(&["launchbox".to_string()]));
    let platforms: Vec<String> = found.choices.iter().flat_map(|c| c.hits.iter()).filter_map(|h| h.platform.clone()).collect();
    assert!(
        platforms.contains(&"PC (Microsoft Windows)".to_string()) && platforms.contains(&"Super Nintendo Entertainment System".to_string())
    );

    let preview = s.svc.preview_game_metadata(&args("hk", "Hollow Knight")).unwrap();
    assert_eq!(state(&preview), SourceAnswer::NotAsked { why: NotAsked::NotForThisGame });
    s.svc.set_source_option("launchbox", "pcGames", sources::OptionValue::Switch(true)).unwrap();
    let preview = s.svc.preview_game_metadata(&args("hk", "Hollow Knight")).unwrap();
    assert!(matches!(state(&preview), SourceAnswer::Found { hit, .. } if hit.id.as_deref() == Some("123770")));
}

fn set_refreshed(paths: &DataPaths, days_ago: u64) {
    let path = index_dir(paths).join("state.json");
    let mut v: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let at = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() - days_ago * 86_400;
    v["refreshedAt"] = json!(at);
    fs::write(path, serde_json::to_vec(&v).unwrap()).unwrap();
}

#[test]
fn a_cancelled_download_changes_nothing() {
    let s = setup();
    let calls = Arc::new(AtomicUsize::new(0));
    let svc = Arc::new(s.svc);
    let watcher = {
        let svc = svc.clone();
        let calls = calls.clone();
        std::thread::spawn(move || {
            for _ in 0..2000 {
                if svc.source_download_progress("launchbox").is_some() {
                    svc.cancel_source_download("launchbox");
                    calls.fetch_add(1, Ordering::SeqCst);
                    return;
                }
                std::thread::sleep(Duration::from_micros(50));
            }
        })
    };
    let result = svc.download_source("launchbox");
    watcher.join().unwrap();
    if calls.load(Ordering::SeqCst) > 0 {
        if let Err(e) = &result {
            assert!(sources::download::is_cancelled(e), "{e:#}");
            assert!(!svc.source_download_state("launchbox").unwrap().ready);
        }
    }
    assert!(svc.source_download_progress("launchbox").is_none());
}

fn stored_state(paths: &DataPaths) -> Value {
    serde_json::from_slice(&fs::read(index_dir(paths).join("state.json")).unwrap()).unwrap()
}

fn set_failed(paths: &DataPaths, days_ago: u64) {
    let path = index_dir(paths).join("state.json");
    let mut v = stored_state(paths);
    v["failedAt"] = json!(SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() - days_ago * 86_400);
    fs::write(path, serde_json::to_vec(&v).unwrap()).unwrap();
}

#[test]
fn a_failed_refresh_waits_before_the_next_try() {
    let s = setup();
    s.svc.download_source("launchbox").unwrap();
    set_refreshed(&s.paths, 8);
    *s.published.lock() = Published { body: b"<html>busy</html>".to_vec(), etag: "\"v2\"".into() };
    assert_eq!(s.svc.due_source_downloads(), ["launchbox"]);
    s.svc.download_source("launchbox").unwrap_err();
    assert_eq!(archive_requests(&s.server), 2);
    assert_eq!(stored_state(&s.paths)["failures"], 1);
    let db = s.svc.source_download_state("launchbox").unwrap();
    let day = Duration::from_secs(86_400);
    assert!(db.ready && db.retry_at.is_some_and(|at| at > SystemTime::now() + day - Duration::from_secs(60)), "{db:?}");
    for _ in 0..3 {
        assert!(s.svc.due_source_downloads().is_empty());
    }
    assert_eq!(archive_requests(&s.server), 2, "not asked again at the next idle passes");
    let preview = s.svc.preview_game_metadata(&args("sm", "Super Metroid")).unwrap();
    assert!(matches!(state(&preview), SourceAnswer::Found { .. }), "the old index answers");

    set_failed(&s.paths, 1);
    assert_eq!(s.svc.due_source_downloads(), ["launchbox"]);
    s.svc.download_source("launchbox").unwrap_err();
    assert_eq!((archive_requests(&s.server), stored_state(&s.paths)["failures"].as_u64()), (3, Some(2)));
    set_failed(&s.paths, 1);
    assert!(s.svc.due_source_downloads().is_empty());
    assert_eq!(archive_requests(&s.server), 3, "the second wait is two days");
    *s.published.lock() = Published { body: archive(), etag: "\"v3\"".into() };
    set_failed(&s.paths, 2);
    assert_eq!(s.svc.due_source_downloads(), ["launchbox"]);
    s.svc.download_source("launchbox").unwrap();
    assert!(s.svc.due_source_downloads().is_empty());
    let v = stored_state(&s.paths);
    assert!(v.get("failures").is_none() && v.get("failedAt").is_none() && v["etag"] == "\"v3\"");
    assert_eq!(s.svc.source_download_state("launchbox").unwrap().retry_at, None);
}

mod rom_titles;

/// What fills the picture `source` gives by default: Lutris the tall cover, SteamGridDB the wide one.
fn art_of(source: &str, md: &heronite_data::models::CollectionGameMetadata) -> Option<String> {
    if source == "lutris" {
        md.cover_url.clone()
    } else {
        md.cover_wide_url.clone()
    }
}

fn art_args(source: &str, title: &str) -> MetadataApplyArgs {
    let only_fields = (source != "lutris").then(|| vec!["coverWide".to_owned()]);
    MetadataApplyArgs { only_sources: Some(vec![source.into()]), only_fields, download_images: Some(false), ..args("sm", title) }
}

#[test]
fn an_emulated_title_match_can_offer_art_but_needs_a_choice_to_apply_it() {
    let s = setup();
    s.svc.download_source("launchbox").unwrap();
    write(&s.paths.global_config(), json!({"defaultSettings": {"steamGridDbApiKey": "key"}}));
    for (source, field, id) in [("lutris", "cover", "super-metroid"), ("steamgriddb", "coverWide", "5")] {
        let mut a = art_args(source, "Super Metroid");
        let proposed = |a: &MetadataApplyArgs| art_of(source, &s.svc.preview_game_metadata(a).unwrap().proposed);
        let p = s.svc.preview_game_metadata(&a).unwrap();
        let offered = p.candidates.iter().find(|c| c.source == source).unwrap();
        assert!(art_of(source, &offered.metadata).is_some(), "{source}");
        assert_eq!(art_of(source, &p.proposed), None, "{source}");
        // The saved guess, fetched again by its id, is still a guess.
        assert_eq!(art_of(source, &s.svc.apply_game_metadata(&a).unwrap()), None, "{source}");
        assert_eq!(proposed(&a), None, "{source}");
        a.field_picks = Some([(field.to_owned(), source.to_owned())].into_iter().collect());
        assert!(proposed(&a).is_some(), "{source}");
        a.field_picks = None;
        a.pins = Some([(source.to_owned(), Some(id.to_owned()))].into_iter().collect());
        assert!(art_of(source, &s.svc.apply_game_metadata(&a).unwrap()).is_some(), "{source}");
    }
}

#[test]
fn without_launchbox_an_emulated_game_takes_the_art_of_its_exact_title() {
    let s = setup();
    write(&s.paths.global_config(), json!({"defaultSettings": {"steamGridDbApiKey": "key"}}));
    let found = |title: &str| {
        ["lutris", "steamgriddb"].map(|source| {
            let p = s.svc.preview_game_metadata(&art_args(source, title)).unwrap();
            art_of(source, &p.proposed).is_some()
        })
    };
    assert_eq!(found("Super Metroid"), [true, true], "not downloaded");
    s.svc.download_source("launchbox").unwrap();
    assert_eq!(found("Super Metroid"), [false, false], "LaunchBox is asked");
    write(&s.paths.collection_settings(), json!({"metadata": {"sources": {"launchbox": {"enabled": false}}}}));
    assert_eq!(found("Super Metroid"), [true, true], "switched off");
    // SteamGridDB finds "Super Metroid" for it: a name only alike is not enough.
    assert!(!found("Super Metroid Redux")[1]);
}

#[test]
fn regional_rom_names_keep_their_launchbox_game_and_chosen_box_region() {
    let s = setup();
    let cases = [
        ("arcade", "Arcade", "28716", "Aero Fighters 3", "Sonic Wings 3"),
        ("nintendo_gameboy", "Nintendo Game Boy", "21803", "Baby T-Rex", "We're Back"),
    ];
    let mut xml = String::from("<LaunchBox>");
    let mut games = json!({});
    for (platform, database, id, alias, title) in cases {
        games[platform] = json!({"appName":platform,"runner":"sideload","title":alias,"source":"emulator","platformId":platform});
        xml.push_str(&format!(
            "<Game><Name>{title}</Name><DatabaseID>{id}</DatabaseID><Platform>{database}</Platform></Game>
             <GameAlternateName><AlternateName>{alias}</AlternateName><DatabaseID>{id}</DatabaseID></GameAlternateName>"
        ));
        for region in ["Europe", "Japan"] {
            xml.push_str(&format!(
                "<GameImage><DatabaseID>{id}</DatabaseID><FileName>{id}-{region}.jpg</FileName>
                 <Type>Box - Front</Type><Region>{region}</Region></GameImage>"
            ));
        }
    }
    xml.push_str("</LaunchBox>");
    write(&s.paths.local_meta(), json!({"games":games}));
    s.published.lock().body = zip_of(&[("Metadata.xml", xml.as_bytes())]);
    s.svc.download_source("launchbox").unwrap();
    s.svc.set_source_option("launchbox", "boxRegion", sources::OptionValue::Text("Japan".into())).unwrap();
    for (platform, _, id, alias, _) in cases {
        let mut a = args(platform, alias);
        a.only_sources = Some(vec!["launchbox".into()]);
        a.download_images = Some(false);
        let saved = s.svc.apply_game_metadata(&a).unwrap();
        assert_eq!(record::source_match(&saved, "launchbox").unwrap().id, id);
        assert_eq!(saved.field_sources["cover"], "launchbox");
        assert!(saved.cover_url.unwrap().ends_with(&format!("/{id}-Japan.jpg")));
    }
}
