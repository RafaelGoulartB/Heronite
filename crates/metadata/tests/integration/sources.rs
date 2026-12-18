use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crate::common::{fixture, Req, Resp, Server};
use heronite_data::json_store;
use heronite_data::paths::DataPaths;
use heronite_metadata::*;
use serde_json::{json, Value};

fn make_root(dir: &Path) -> DataPaths {
    let paths = DataPaths::at(dir);
    let w = |p: std::path::PathBuf, v: Value| {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        json_store::write(&p, &v).unwrap();
    };
    w(
        paths.sideload_library(),
        json!({"games": [
            {"runner": "sideload", "app_name": "steam_620", "title": "Portal 2", "developer": "Valve Corp",
             "art_square": "https://store/sq.jpg", "art_cover": "https://store/cv.jpg", "is_installed": false, "install": {},
             "extra": {"genres": ["Puzzle"], "releaseDate": "2011-04-19"}}
        ]}),
    );
    w(
        paths.local_meta(),
        json!({"games": {
            "steam_620": {"appName": "steam_620", "runner": "sideload", "steamAppId": "620", "title": "Portal 2",
                          "playniteId": "", "source": "steam", "launchKind": "steam-uri"}
        }}),
    );
    w(paths.collection_settings(), json!({"metadata": {"igdbClientId": "id", "igdbClientSecret": "secret"}}));
    paths
}

fn steam_body(req: &Req) -> Resp {
    let id = req.query("appids").unwrap_or_default();
    let all: Value = serde_json::from_str(&fixture("steam_appdetails_400.json")).unwrap();
    Resp::json(json!({ id: all["400"].clone() }))
}

fn mock(refuse: Arc<AtomicBool>) -> Server {
    Server::start(move |req| match req.path() {
        "/twitch/oauth2/token" if refuse.load(Ordering::SeqCst) => Resp::status(400),
        "/twitch/oauth2/token" => Resp::json(json!({"access_token": "tok", "expires_in": 3600, "token_type": "bearer"})),
        "/igdb/v4/games" if req.body.starts_with("search") => Resp::raw_json(fixture("igdb_search_portal2.json")),
        "/igdb/v4/games" => Resp::raw_json(fixture("igdb_game_steam_620.json")),
        "/steam/api/appdetails" => steam_body(req),
        "/lutris/api/games" => Resp::raw_json(fixture("lutris_search_portal.json")),
        "/lutris/api/games/portal" => Resp::raw_json(fixture("lutris_detail_portal.json")),
        p if p.starts_with("/sgdb/api/v2/search/autocomplete/") => {
            Resp::json(json!({"success": true, "data": [{"id": 77, "name": "Portal 2"}]}))
        }
        "/sgdb/api/v2/grids/game/77" => {
            Resp::json(json!({"success": true, "data": [{"url": "https://cdn2.steamgriddb.com/grid/a.png", "width": 600, "height": 900}]}))
        }
        "/ddg/" => Resp::html(r#"<script>nrje('/d.js?q=x&vqd="4-77"&p=1')</script>"#),
        "/ddg/i.js" => Resp::raw_json(fixture("ddg_images_portal2_cover.json")),
        _ => Resp::status(404),
    })
}

fn setup() -> (tempfile::TempDir, DataPaths, Server, MetadataService) {
    let dir = tempfile::tempdir().unwrap();
    let paths = make_root(dir.path());
    let server = mock(Arc::new(AtomicBool::new(false)));
    let svc = MetadataService::with_endpoints(paths.clone(), server.endpoints());
    (dir, paths, server, svc)
}

fn args() -> MetadataApplyArgs {
    MetadataApplyArgs { app_name: "steam_620".into(), runner: "sideload".into(), title: "Portal 2".into(), ..Default::default() }
}

fn sources_of(preview: &MetadataPreview) -> Vec<&str> {
    preview.candidates.iter().map(|c| c.source.as_str()).collect()
}

#[test]
fn a_source_that_is_off_is_not_asked() {
    let (_dir, paths, server, svc) = setup();
    let igdb_calls = |s: &Server| s.count(|r| r.path().starts_with("/igdb/") || r.path().starts_with("/twitch/"));
    assert_eq!(sources_of(&svc.preview_game_metadata(&args()).unwrap()), ["igdb", "steam", "store", "lutris"]);
    let before = igdb_calls(&server);
    let lutris = server.count(|r| r.path().starts_with("/lutris/"));
    assert!(before > 0 && lutris > 0);

    svc.set_source_enabled("igdb", false).unwrap();
    svc.set_source_enabled("lutris", false).unwrap();
    let preview = svc.preview_game_metadata(&args()).unwrap();
    assert_eq!(sources_of(&preview), ["steam", "store"]);
    assert_eq!(preview.proposed.field_sources["description"], "steam");
    assert!(!preview.proposed.field_sources.values().any(|s| s == "igdb" || s == "lutris"));
    assert_eq!(server.count(|r| r.path().starts_with("/lutris/")), lutris, "only the first preview asked Lutris");

    assert_eq!(svc.refresh_missing_collection_metadata().unwrap(), 1);
    let saved = svc.get_game_metadata("sideload", "steam_620").unwrap().unwrap();
    assert!(saved.igdb_id.is_none() && saved.field_sources["genres"] == "steam");
    assert_eq!(igdb_calls(&server), before, "IGDB was not asked again");

    let file = json_store::read_value(&paths.collection_settings()).unwrap();
    assert_eq!(file["metadata"]["sources"]["igdb"], json!({"enabled": false}));
    svc.set_source_enabled("igdb", true).unwrap();
    svc.set_source_enabled("lutris", true).unwrap();
    let file = json_store::read_value(&paths.collection_settings()).unwrap();
    assert!(file["metadata"].get("sources").is_none());
    assert_eq!(sources_of(&svc.preview_game_metadata(&args()).unwrap()), ["igdb", "steam", "store", "lutris"]);
}
