//! #527: SteamGridDB takes a game's pictures only from the game of its title, and like the
//! sources of details it can be searched, pinned and unlinked in the Metadata dialog.

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::Mutex;

use super::common::{Req, Resp, Server};
use heronite_data::json_store;
use heronite_data::paths::DataPaths;
use heronite_metadata::record;
use heronite_metadata::*;
use indexmap::IndexMap;
use serde_json::{json, Value};

const SGDB: &str = "steamgriddb";

fn sgdb(req: &Req) -> Resp {
    let path = req.path().trim_start_matches("/sgdb/api/v2");
    if req.header("Authorization") != Some("Bearer key") {
        return Resp::status(401);
    }
    match path {
        // A game SteamGridDB does not know: its search finds other games only.
        p if p.starts_with("/search/autocomplete/") => {
            Resp::json(json!({"success": true, "data": [{"id": 5, "name": "Celeste"}, {"id": 9, "name": "Unravel Two"}]}))
        }
        "/games/id/9" => Resp::json(json!({"success": true, "data": {"id": 9, "name": "Unravel Two", "release_date": 1_528_416_000}})),
        "/grids/game/9" => Resp::json(json!({"success": true, "data": [{"url": "https://cdn2.steamgriddb.com/grid/9.png"}]})),
        "/heroes/game/9" | "/logos/game/9" => Resp::json(json!({"success": true, "data": []})),
        _ => Resp::raw_json(r#"{"success":false,"errors":["Game not found"]}"#.into()),
    }
}

fn mock() -> Server {
    Server::start(|req| match req.path() {
        p if p.starts_with("/sgdb/") => sgdb(req),
        _ => Resp::status(404),
    })
}

fn make_root(dir: &Path) -> DataPaths {
    let paths = DataPaths::at(dir);
    let w = |p: std::path::PathBuf, v: Value| {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        json_store::write(&p, &v).unwrap();
    };
    w(paths.sideload_library(), json!({"games": [{"runner": "sideload", "app_name": "uni", "title": "UNI", "install": {}}]}));
    w(
        paths.local_meta(),
        json!({"games": {"uni": {"appName": "uni", "runner": "sideload", "title": "UNI", "playniteId": "", "source": "manual",
                                 "launchKind": "executable"}}}),
    );
    w(paths.global_config(), json!({"defaultSettings": {"steamGridDbApiKey": "key"}}));
    w(paths.collection_settings(), json!({"metadata": {"downloadImages": false, "steamTags": false, "fieldPriority": {}}}));
    paths
}

fn args() -> MetadataApplyArgs {
    MetadataApplyArgs {
        app_name: "uni".into(),
        runner: "sideload".into(),
        title: "UNI".into(),
        source: Some("auto".into()),
        overwrite_existing: Some(true),
        preserve_manual: Some(false),
        // SteamGridDB fills the wide and square covers by default.
        only_fields: Some(vec!["coverWide".into()]),
        ..Default::default()
    }
}

fn answer(preview: &MetadataPreview) -> SourceAnswer {
    preview.sources.iter().find(|s| s.source == SGDB).map(|s| s.answer.clone()).unwrap()
}

fn pictures_asked(server: &Server) -> usize {
    server.count(|r| r.path().contains("/game/"))
}

#[test]
fn steamgriddb_takes_no_other_games_pictures_and_can_be_searched_pinned_and_unlinked() {
    let dir = tempfile::tempdir().unwrap();
    let paths = make_root(dir.path());
    let server = mock();
    let svc = MetadataService::with_endpoints(paths.clone(), server.endpoints());
    assert!(svc.sources().get(SGDB).is_some_and(|d| d.searchable));

    // Its search finds no game named like "UNI": not found, and not the first hit's pictures.
    let preview = svc.preview_game_metadata(&args()).unwrap();
    assert_eq!(answer(&preview), SourceAnswer::NotFound);
    assert!(preview.candidates.iter().all(|c| c.source != SGDB));
    assert_eq!(pictures_asked(&server), 0);

    // The Metadata dialog's search lists what SteamGridDB finds, to pick from.
    let only = [SGDB.to_owned()];
    let found = svc.search_sources("UNI", Some(&only));
    assert_eq!(found.asked, only);
    let hits: Vec<(Option<&str>, Option<&str>)> =
        found.choices.iter().flat_map(|c| &c.hits).map(|h| (h.id.as_deref(), h.title.as_deref())).collect();
    assert_eq!(hits, [(Some("5"), Some("Celeste")), (Some("9"), Some("Unravel Two"))]);

    // Picked (pinned): its pictures, as the game the user chose.
    let pinned = MetadataApplyArgs { pins: Some(IndexMap::from([(SGDB.to_owned(), Some("9".to_owned()))])), ..args() };
    let preview = svc.preview_game_metadata(&pinned).unwrap();
    let c = preview.candidates.iter().find(|c| c.source == SGDB).unwrap();
    assert_eq!((c.match_id.as_deref(), c.matched_by, c.match_year), (Some("9"), Some(MatchedBy::SourceId), Some(2018)));
    let md = svc.apply_preview(&preview, &pinned).unwrap();
    assert_eq!(md.cover_wide_url.as_deref(), Some("https://cdn2.steamgriddb.com/grid/9.png"));
    let m = record::source_match(&md, SGDB).unwrap();
    assert_eq!((m.id.as_str(), m.pinned), ("9", true));

    // Unlinked: never asked again for the game, until a game is picked again.
    let unlinking = MetadataApplyArgs { unlinks: Some(vec![SGDB.into()]), ..args() };
    let preview = svc.preview_game_metadata(&unlinking).unwrap();
    let md = svc.apply_preview(&preview, &unlinking).unwrap();
    assert!(record::is_not_on(&md, SGDB) && record::source_match(&md, SGDB).is_none());
    let asked = server.count(|r| r.path().starts_with("/sgdb/"));
    let preview = svc.preview_game_metadata(&args()).unwrap();
    assert_eq!(answer(&preview), SourceAnswer::NotAsked { why: NotAsked::NotLinked });
    svc.apply_game_metadata(&args()).unwrap();
    assert_eq!(server.count(|r| r.path().starts_with("/sgdb/")), asked);
}

/// A SteamGridDB with [`TOTAL`] tall covers of the game "UNI"; `down(page, times)` says whether it
/// is too busy for that page, asked `times` times before.
fn popular(down: impl Fn(usize, usize) -> bool + Send + Sync + 'static) -> Server {
    let asked: Mutex<HashMap<usize, usize>> = Mutex::default();
    Server::start(move |req| match req.path() {
        "/sgdb/api/v2/search/autocomplete/UNI" => Resp::json(json!({"success": true, "data": [{"id": 7, "name": "UNI"}]})),
        "/sgdb/api/v2/grids/game/7" => {
            assert_eq!((req.query("humor").as_deref(), req.query("nsfw").as_deref()), (Some("any"), Some("false")));
            assert_eq!(req.query("types").as_deref(), Some("static,animated"));
            let page: usize = req.query("page").map_or(0, |p| p.parse().unwrap());
            let mut asked = asked.lock().unwrap();
            let times = asked.entry(page).or_default();
            *times += 1;
            if down(page, *times - 1) {
                return if page == BUSY { Resp::status(429).with_header("Retry-After", "60") } else { Resp::status(503) };
            }
            let data: Vec<Value> = (page * 50..TOTAL.min((page + 1) * 50))
                .map(|i| json!({"url": format!("https://cdn2.steamgriddb.com/grid/{i}.png"), "width": 600, "height": 900}))
                .collect();
            Resp::json(json!({"success": true, "page": page, "total": TOTAL, "limit": 50, "data": data}))
        }
        _ => Resp::status(404),
    })
}

const TOTAL: usize = 640;
/// The page SteamGridDB asks to wait a minute for.
const BUSY: usize = 12;

fn covers_of(server: &Server) -> (usize, bool) {
    let dir = tempfile::tempdir().unwrap();
    let svc = MetadataService::with_endpoints(make_root(dir.path()), server.endpoints());
    let found = svc.search_game_images(&args(), "UNI", ArtKind::Cover, false).unwrap();
    (found.steamgrid.len(), found.steamgrid_partial)
}

/// #549: a popular game has more than 500 covers of one shape, and each can be picked.
#[test]
fn the_picture_search_lists_every_cover_steamgriddb_has() {
    // Busy once for two of the pages: they are asked again.
    let server = popular(|page, times| [0, 7].contains(&page) && times == 0);
    assert_eq!(covers_of(&server), (TOTAL, false));
}

#[test]
fn covers_steamgriddb_does_not_send_are_said_to_be_missing() {
    // Each waits before it asks again: all at once.
    std::thread::scope(|s| {
        s.spawn(|| {
            let one_page = popular(|page, _| page == 4);
            assert_eq!(covers_of(&one_page), (TOTAL - 50, true));
        });
        s.spawn(|| {
            let gone = popular(|page, _| page > 5);
            assert_eq!(covers_of(&gone), (300, true));
            assert!(gone.count(|r| r.query("page").as_deref() == Some("11")) == 0, "a server that stopped answering is not waited for");
        });
        s.spawn(|| {
            let busy = popular(|page, _| page == BUSY);
            assert_eq!(covers_of(&busy), (600, true));
            assert_eq!(busy.count(|r| r.query("page").as_deref() == Some("12")), 1, "not asked again before the minute it wants");
        });
        // Not even the first page, and the web search is down too: still said.
        s.spawn(|| assert_eq!(covers_of(&popular(|_, _| true)), (0, true)));
    });
}

#[test]
fn emulated_pictures_use_the_link_or_pin_without_title_fallback() {
    let dir = tempfile::tempdir().unwrap();
    let paths = make_root(dir.path());
    json_store::write(
        &paths.local_meta(),
        &json!({"games":{"uni":{
            "appName":"uni","runner":"sideload","title":"Dropzone","source":"emulator","launchKind":"emulator"
        }}}),
    )
    .unwrap();
    let server = Server::start(|req| match req.path() {
        "/sgdb/api/v2/search/autocomplete/Dropzone" => Resp::json(json!({"success":true,"data":[{"id":9,"name":"Dropzone"}]})),
        "/sgdb/api/v2/games/steam/42" => Resp::json(json!({"success":true,"data":{"id":9,"name":"Port"}})),
        _ => sgdb(req),
    });
    let svc = MetadataService::with_endpoints(paths, server.endpoints());
    let mut a = MetadataApplyArgs { title: "Dropzone".into(), only_sources: Some(vec![SGDB.into()]), ..args() };
    let unlinked = svc.preview_game_metadata(&a).unwrap();
    assert!(unlinked.proposed.cover_wide_url.is_none());
    assert_eq!(answer(&unlinked), SourceAnswer::NotAsked { why: NotAsked::NotLinked });
    assert_eq!(server.count(|_| true), 0);
    a.steam_app_id = Some("43".into());
    assert!(svc.preview_game_metadata(&a).unwrap().proposed.cover_wide_url.is_none());
    assert_eq!(server.count(|_| true), 1);
    a.steam_app_id = Some("42".into());
    let linked = svc.preview_game_metadata(&a).unwrap();
    assert_eq!(linked.candidates[0].matched_by, Some(MatchedBy::SteamId));
    assert!(linked.proposed.cover_wide_url.is_some());
    assert_eq!(server.count(|r| r.path().contains("autocomplete")), 0);
    a.steam_app_id = None;
    assert_eq!(svc.search_sources("Dropzone", Some(&[SGDB.into()])).choices[0].hits.len(), 1);
    a.pins = Some(IndexMap::from([(SGDB.into(), Some("9".into()))]));
    let md = svc.apply_game_metadata(&a).unwrap();
    assert!(record::source_match(&md, SGDB).unwrap().pinned);
    assert!(md.cover_wide_url.is_some());
}
