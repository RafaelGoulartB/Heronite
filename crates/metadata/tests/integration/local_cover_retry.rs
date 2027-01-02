//! Automatic cover retry cache, using only the existing localhost test server.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;

use super::common::{Req, Resp, Server};
use heronite_data::models::{GameInfo, LocalGameMeta};
use heronite_data::{json_store, DataPaths};
use heronite_metadata::{covers, MetadataService};
use serde_json::{json, Value};

const SLUG: &str = "local_fixture";
const TITLE: &str = "Fixture Eight";
const PROXY_MISS: u8 = 0;
const RATE_LIMITED: u8 = 1;
const TEMPORARY: u8 = 2;
const BAD_SHAPE: u8 = 3;
const FOUND: u8 = 4;
const BAD_BOTTLES: u8 = 5;
const BOTTLES_FOUND: u8 = 6;

fn response(req: &Req, mode: u8) -> Resp {
    match req.path() {
        p if p.starts_with("/community/actions/SearchApps/") => match mode {
            RATE_LIMITED => Resp::status(429).with_header("Retry-After", "120"),
            FOUND => Resp::json(json!([{"appid":"42","name":TITLE}])),
            _ => Resp::json(json!([])),
        },
        "/steam/api/storesearch/" => match mode {
            BAD_SHAPE => Resp::json(json!({"error":true})),
            _ => Resp::json(json!({"total":0,"items":[]})),
        },
        p if p.starts_with("/bottles/api/search/") => match mode {
            TEMPORARY => Resp::status(503).with_header("Retry-After", "60"),
            BAD_BOTTLES => Resp::html("<h1>Error</h1>"),
            BOTTLES_FOUND => Resp::json("https://example.invalid/cover.png"),
            _ => {
                // bottlesdevs/steamgrid-proxy uses this answer for both
                // no match and some failures upstream: never cache as missing.
                let mut r = Resp::status(404);
                r.body = b"404".to_vec();
                r
            }
        },
        p if p.starts_with("/sgdb/api/v2/search/autocomplete/") => Resp::json(json!({"success":true,"data":[]})),
        _ => Resp::status(404),
    }
}

fn data(dir: &tempfile::TempDir) -> DataPaths {
    let paths = DataPaths::at(dir.path());
    json_store::write(
        &paths.sideload_library(),
        &json!({"games":[{
            "runner":"sideload","app_name":SLUG,"title":TITLE,"install":{}
        }]}),
    )
    .unwrap();
    json_store::write(
        &paths.local_meta(),
        &json!({"games":{(SLUG):{
            "appName":SLUG,"runner":"sideload","source":"manual","launchKind":"executable","title":TITLE
        }}}),
    )
    .unwrap();
    paths
}

fn retry_path(paths: &DataPaths) -> std::path::PathBuf {
    paths.store_cache("local_cover_retries")
}

fn cache(paths: &DataPaths) -> Value {
    json_store::read_value(&retry_path(paths)).unwrap_or(Value::Null)
}

fn deadline(paths: &DataPaths, stamp: i64) {
    let mut saved = cache(paths);
    for provider in ["steam", "bottles"] {
        if let Some(d) = saved[SLUG]["retry"].get_mut(provider) {
            d["retry_at_ms"] = json!(stamp);
        }
    }
    json_store::write(&retry_path(paths), &saved).unwrap();
}

// RUNNING is shared inside a process; exercise the cases sequentially.
#[test]
fn automatic_retries_are_bounded_and_explicit_searches_still_work() {
    emulated_covers_require_a_link();
    let dir = tempfile::tempdir().unwrap();
    let paths = data(&dir);
    let mode = Arc::new(AtomicU8::new(PROXY_MISS));
    let server = Server::start({
        let mode = mode.clone();
        move |req| response(req, mode.load(Ordering::SeqCst))
    });
    let calls = || server.count(|_| true);
    let counts = || {
        [
            server.count(|r| r.path().starts_with("/community/actions/SearchApps/")),
            server.count(|r| r.path() == "/steam/api/storesearch/"),
            server.count(|r| r.path().starts_with("/bottles/api/search/")),
        ]
    };
    let refresh = || MetadataService::with_endpoints(paths.clone(), server.endpoints()).refresh_missing_local_covers().unwrap();
    let reset = || json_store::write(&retry_path(&paths), &json!({})).unwrap();

    // Valid empty Steam responses and ambiguous proxy 404: only Steam
    // is suppressed, even across re-creation of the service.
    assert_eq!(refresh(), 0);
    assert_eq!(counts(), [1, 1, 1]);
    assert_eq!(cache(&paths)[SLUG]["retry"]["steam"]["reason"], json!("Missing"));
    assert!(cache(&paths)[SLUG]["retry"].get("bottles").is_none());
    let before = std::fs::read(retry_path(&paths)).unwrap();
    assert_eq!(refresh(), 0);
    assert_eq!(counts(), [1, 1, 2]);
    eprintln!("Steam Community/Store and Bottles requests: first=[1, 1, 1], cumulative={:?}", counts());
    assert_eq!(std::fs::read(retry_path(&paths)).unwrap(), before);

    // Find art's direct API is never gated by the automatic cache.
    let svc = MetadataService::with_endpoints(paths.clone(), server.endpoints());
    let meta = LocalGameMeta { app_name: SLUG.into(), runner: "sideload".into(), title: TITLE.into(), ..Default::default() };
    let game = GameInfo { app_name: SLUG.into(), runner: "sideload".into(), title: TITLE.into(), ..Default::default() };
    mode.store(FOUND, Ordering::SeqCst);
    let found = covers::fetch_covers_for_game(&svc.http, None, &meta, &game);
    assert!(found.art_square.is_some());
    assert_eq!(calls(), 5);
    assert_eq!(std::fs::read(retry_path(&paths)).unwrap(), before);

    // Expiry re-enables automatic lookup and saves the resulting cover.
    deadline(&paths, 1);
    assert_eq!(refresh(), 1);
    assert_eq!(calls(), 6);
    assert!(cache(&paths).get(SLUG).is_none());
    let library = json_store::read_value(&paths.sideload_library()).unwrap();
    assert!(library["games"][0]["art_square"].as_str().is_some());

    // Changed identity, unreasonable future deadline, malformed JSON.
    let _ = data(&dir);
    mode.store(PROXY_MISS, Ordering::SeqCst);
    assert_eq!(refresh(), 0);
    let mut overlay = json_store::read_value(&paths.local_meta()).unwrap();
    overlay["games"][SLUG]["storeGameId"] = json!("changed-store-id");
    json_store::write(&paths.local_meta(), &overlay).unwrap();
    let n = calls();
    assert_eq!(refresh(), 0);
    assert_eq!(calls(), n + 3);
    overlay["games"][SLUG]["title"] = json!("Renamed Fixture");
    json_store::write(&paths.local_meta(), &overlay).unwrap();
    let n = calls();
    assert_eq!(refresh(), 0);
    assert_eq!(calls(), n + 3);
    deadline(&paths, i64::MAX);
    let n = calls();
    assert_eq!(refresh(), 0);
    assert_eq!(calls(), n + 3);
    std::fs::write(retry_path(&paths), "not-json").unwrap();
    let n = calls();
    assert_eq!(refresh(), 0);
    assert_eq!(calls(), n + 3);

    // A known Steam ID bypasses the cached title match.
    overlay["games"][SLUG]["steamAppId"] = json!("42");
    json_store::write(&paths.local_meta(), &overlay).unwrap();
    assert_eq!(refresh(), 1);
    assert_eq!(calls(), n + 3);
    assert!(cache(&paths).get(SLUG).is_none());

    // Enabling SteamGridDB bypasses and clears the no-key cache.
    let _ = data(&dir);
    assert_eq!(refresh(), 0);
    json_store::write(&paths.global_config(), &json!({"defaultSettings":{"steamGridDbApiKey":"test-only"}})).unwrap();
    assert_eq!(covers::steamgrid_key_if_on(&paths).as_deref(), Some("test-only"));
    let sgdb = server.count(|r| r.path().starts_with("/sgdb/"));
    let n = calls();
    assert_eq!(refresh(), 0);
    assert!(server.count(|r| r.path().starts_with("/sgdb/")) > sgdb);
    assert_eq!(calls(), n + 4);
    assert!(cache(&paths).get(SLUG).is_none());
    json_store::write(&paths.global_config(), &json!({"defaultSettings":{"steamGridDbApiKey":""}})).unwrap();

    // Busy is separate from confirmed absence. The unaffected provider
    // continues, and the server's bounded Retry-After is used.
    for (state, provider, ms, extra) in [(RATE_LIMITED, "steam", 120_000, 1), (TEMPORARY, "bottles", 60_000, 0)] {
        reset();
        mode.store(state, Ordering::SeqCst);
        let start = chrono::Utc::now().timestamp_millis();
        assert_eq!(refresh(), 0);
        let saved = cache(&paths);
        assert_eq!(saved[SLUG]["retry"][provider]["reason"], json!("Busy"));
        let until = saved[SLUG]["retry"][provider]["retry_at_ms"].as_i64().unwrap();
        assert!(until >= start + ms && until <= chrono::Utc::now().timestamp_millis() + ms);
        let n = calls();
        assert_eq!(refresh(), 0);
        assert_eq!(calls(), n + extra);
        deadline(&paths, 1);
        mode.store(FOUND, Ordering::SeqCst);
        assert_eq!(refresh(), 1);
        assert_eq!(calls(), n + extra + 1);
        let _ = data(&dir);
    }

    // Malformed Steam body is never a confirmed miss.
    reset();
    mode.store(BAD_SHAPE, Ordering::SeqCst);
    assert_eq!(refresh(), 0);
    assert!(cache(&paths).get(SLUG).is_none());
    let n = calls();
    assert_eq!(refresh(), 0);
    assert_eq!(calls(), n + 3);

    // Malformed/404 Bottles responses never prevent a later proxy hit,
    // even when Steam's valid empty result is still cached.
    mode.store(BAD_BOTTLES, Ordering::SeqCst);
    assert_eq!(refresh(), 0);
    let n = calls();
    mode.store(PROXY_MISS, Ordering::SeqCst);
    assert_eq!(refresh(), 0);
    assert_eq!(calls(), n + 1);
    mode.store(BOTTLES_FOUND, Ordering::SeqCst);
    assert_eq!(refresh(), 1);
    assert_eq!(calls(), n + 2);
    assert!(cache(&paths).get(SLUG).is_none());

    // A transport failure is not a completed Steam lookup.
    let _ = data(&dir);
    mode.store(PROXY_MISS, Ordering::SeqCst);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let dead = listener.local_addr().unwrap();
    drop(listener);
    let mut endpoints = server.endpoints();
    endpoints.steam_community = format!("http://{dead}");
    let disconnected = MetadataService::with_endpoints(paths.clone(), endpoints);
    assert_eq!(disconnected.refresh_missing_local_covers().unwrap(), 0);
    assert!(cache(&paths).get(SLUG).is_none());
    let n = calls();
    assert_eq!(refresh(), 0);
    assert_eq!(calls(), n + 3);

    // The cache is an optimization, not a prerequisite for retrieval.
    let blocked = tempfile::tempdir().unwrap();
    let blocked_paths = data(&blocked);
    std::fs::create_dir_all(retry_path(&blocked_paths)).unwrap();
    let blocked_svc = MetadataService::with_endpoints(blocked_paths, server.endpoints());
    let n = calls();
    assert_eq!(blocked_svc.refresh_missing_local_covers().unwrap(), 0);
    assert_eq!(blocked_svc.refresh_missing_local_covers().unwrap(), 0);
    assert_eq!(calls(), n + 6);
}

// Share the sequential test above because refresh has one process-wide running flag.
fn emulated_covers_require_a_link() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path());
    let server = Server::start(|req| match req.path() {
        p if p.starts_with("/community/actions/SearchApps/Batman") => Resp::json(json!([{"appid":"502820","name":"Batman Arkham VR"}])),
        p if p.starts_with("/community/actions/SearchApps/Superman") => Resp::json(json!([{"appid":"1104270","name":"SuperManual"}])),
        p if p.starts_with("/community/actions/SearchApps/Dropzone") => Resp::json(json!([{"appid":"42","name":"Dropzone"}])),
        p if p.starts_with("/bottles/") => Resp::json("https://example.invalid/razor-freestyle-scooter.png"),
        _ => response(req, PROXY_MISS),
    });
    let svc = MetadataService::with_endpoints(paths.clone(), server.endpoints());
    let mut games = Vec::new();
    let mut overlay = json!({});
    for (app, title, source, kind, steam) in [
        ("gb", "Superman", "emulator", "emulator", None),
        ("nes", "Dropzone", "emulator", "executable", None),
        ("ps", "Razor Wing", "manual", "emulator", None),
        ("blank", "", "emulator", "emulator", Some(" ")),
        ("bad", "Dropzone", "emulator", "emulator", Some("0")),
        ("manual", "Custom", "emulator", "emulator", Some("42")),
        ("bat", "Batman", "emulator", "emulator", None),
        ("aof2", "Art of Fighting 2", "emulator", "emulator", None),
        ("port", "Linked port", "emulator", "emulator", Some("42")),
    ] {
        let mut game = json!({"runner":"sideload","app_name":app,"title":title,"install":{}});
        if app == "manual" {
            game["art_square"] = json!("my-cover.png");
        }
        if app == "aof2" {
            game["art_cover"] = json!("existing-arcade-cover.png");
        }
        games.push(game);
        overlay[app] = json!({"appName":app,"runner":"sideload","title":title,"source":source,"launchKind":kind,"steamAppId":steam});
    }
    // A known arcade hero does not identify a missing cover on another service.
    overlay["bat"]["platformId"] = json!("arcade");
    let metadata = json!({"games":{"sideload:bat":{
        "runner":"sideload","appName":"bat","heroUrl":"https://example.invalid/arcade.jpg",
        "fieldSources":{"hero":"launchbox"},"sourceMatches":{"launchbox":{"id":"10686","matchedBy":"fuzzyTitle"}}
    }}});
    json_store::write(&paths.metadata(), &metadata).unwrap();
    json_store::write(&paths.local_meta(), &json!({"games":overlay})).unwrap();
    json_store::write(&paths.sideload_library(), &json!({"games":games})).unwrap();
    // While LaunchBox can be asked.
    let refresh = || covers::refresh_missing_local_covers(&paths, &svc.http, false).unwrap();
    assert_eq!(refresh(), 1);
    let saved = json_store::read_value(&paths.sideload_library()).unwrap();
    let port = games.len() - 1;
    assert_eq!(json_store::read_value(&paths.metadata()).unwrap(), metadata);
    assert_eq!(&saved["games"].as_array().unwrap()[..port], &games[..port]);
    assert_eq!(saved["games"][port]["art_cover"], covers::steam_covers("42").art_cover.unwrap());
    json_store::write(&paths.global_config(), &json!({"defaultSettings":{"steamGridDbApiKey":"key"}})).unwrap();
    assert_eq!(refresh(), 0);
    assert_eq!(server.count(|_| true), 0);
    assert!(!retry_path(&paths).exists());

    // It is not downloaded here: the exact titles get their covers, the others still none.
    assert_eq!(svc.refresh_missing_local_covers().unwrap(), 2);
    let saved = json_store::read_value(&paths.sideload_library()).unwrap();
    let covered: Vec<&str> = saved["games"].as_array().unwrap()[..port]
        .iter()
        .filter(|g| g["art_cover"].as_str().is_some_and(|c| c.contains("/42/")))
        .filter_map(|g| g["app_name"].as_str())
        .collect();
    assert_eq!(covered, ["nes", "bad"]);
    assert_eq!(server.count(|r| r.path().starts_with("/bottles/")), 0);
}
