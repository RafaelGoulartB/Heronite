//! #527: SteamGridDB takes a game's pictures only from the game of its title, and like the
//! sources of details it can be searched, pinned and unlinked in the Metadata dialog.

use std::fs;
use std::path::Path;

use crate::common::{Req, Resp, Server};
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
