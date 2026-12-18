use std::fs;
use std::path::Path;

use crate::common::{fixture, Req, Resp, Server};
use heronite_data::json_store;
use heronite_data::library::Library;
use heronite_data::paths::DataPaths;
use heronite_metadata::record;
use heronite_metadata::sources::OptionValue;
use heronite_metadata::*;
use indexmap::IndexMap;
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
            {"runner": "sideload", "app_name": "manual", "title": "Portal 2", "is_installed": true, "install": {"executable": "/games/portal2/p2.exe"}},
            {"runner": "sideload", "app_name": "other", "title": "Portal 2 Remake", "is_installed": true, "install": {"executable": "/games/p/p.exe"}},
            {"runner": "sideload", "app_name": "emulated", "title": "Portal 2", "is_installed": true, "install": {}},
            {"runner": "sideload", "app_name": "steam_620", "title": "Portal 2", "is_installed": false, "install": {}}
        ]}),
    );
    w(
        paths.local_meta(),
        json!({"games": {
            "manual": {"appName": "manual", "runner": "sideload", "title": "Portal 2", "playniteId": "", "source": "manual", "launchKind": "executable"},
            "other": {"appName": "other", "runner": "sideload", "title": "Portal 2 Remake", "playniteId": "", "source": "manual", "launchKind": "executable"},
            "emulated": {"appName": "emulated", "runner": "sideload", "title": "Portal 2", "playniteId": "", "source": "emulator", "launchKind": "emulator"},
            "steam_620": {"appName": "steam_620", "runner": "sideload", "steamAppId": "620", "title": "Portal 2", "playniteId": "", "source": "steam", "launchKind": "steam-uri"}
        }}),
    );
    w(paths.collection_settings(), json!({"metadata": {"steamTags": false}}));
    paths
}

fn steam_body(req: &Req) -> Resp {
    let id = req.query("appids").unwrap_or_default();
    let all: Value = serde_json::from_str(&fixture("steam_appdetails_400.json")).unwrap();
    let mut app = all["400"].clone();
    if id == "620" {
        app["data"]["name"] = json!("Portal 2");
        app["data"]["release_date"]["date"] = json!("18 Apr, 2011");
    }
    Resp::json(json!({ id: app }))
}

fn mock_over(over: impl Fn(&Req) -> Option<Resp> + Send + Sync + 'static) -> Server {
    Server::start(move |req| {
        if let Some(r) = over(req) {
            return r;
        }
        match req.path() {
            p if p.starts_with("/community/actions/SearchApps/") => Resp::raw_json(fixture("steam_searchapps_portal.json")),
            "/steam/api/storesearch/" => Resp::raw_json(fixture("steam_storesearch_portal.json")),
            "/steam/api/appdetails" => steam_body(req),
            "/twitch/oauth2/token" => Resp::json(json!({"access_token": "tok", "expires_in": 3600, "token_type": "bearer"})),
            "/igdb/v4/games" if req.body.starts_with("search") => Resp::raw_json(fixture("igdb_search_portal2.json")),
            "/igdb/v4/games" => Resp::raw_json(fixture("igdb_game_steam_620.json")),
            "/lutris/api/games" => Resp::raw_json(fixture("lutris_search_portal.json")),
            "/lutris/api/games/portal" => Resp::raw_json(fixture("lutris_detail_portal.json")),
            _ => Resp::status(404),
        }
    })
}

fn mock() -> Server {
    mock_over(|_| None)
}

fn setup_with(server: Server) -> (tempfile::TempDir, DataPaths, Server, MetadataService) {
    let dir = tempfile::tempdir().unwrap();
    let paths = make_root(dir.path());
    let svc = MetadataService::with_endpoints(paths.clone(), server.endpoints());
    svc.set_source_option("steam", "byName", OptionValue::Switch(true)).unwrap();
    (dir, paths, server, svc)
}

fn setup() -> (tempfile::TempDir, DataPaths, Server, MetadataService) {
    setup_with(mock())
}

fn steam_id_of(svc: &MetadataService, app: &str) -> Option<String> {
    svc.get_game_metadata("sideload", app).unwrap().and_then(|md| md.steam_app_id)
}

fn args(app: &str, pin: Option<Option<&str>>) -> MetadataApplyArgs {
    let title = if app == "other" { "Portal 2 Remake" } else { "Portal 2" };
    MetadataApplyArgs {
        app_name: app.into(),
        runner: "sideload".into(),
        title: title.into(),
        source: Some("auto".into()),
        overwrite_existing: Some(true),
        pins: pin.map(|p| IndexMap::from([("steam".to_owned(), p.map(str::to_owned))])),
        ..Default::default()
    }
}

fn item(app: &str, title: &str) -> BulkItem {
    BulkItem { app_name: app.into(), runner: "sideload".into(), title: title.into(), steam_app_id: None }
}

fn steam_state(preview: &MetadataPreview) -> SourceAnswer {
    preview.sources.iter().find(|s| s.source == "steam").map(|s| s.answer.clone()).unwrap()
}

fn appdetails(server: &Server) -> usize {
    server.count(|r| r.path() == "/steam/api/appdetails")
}

#[test]
fn a_failed_steam_refresh_keeps_the_saved_metascore_instead_of_using_stale_details() {
    use heronite_data::reviews::{COMMUNITY_RATINGS, METACRITIC_SCORE};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    let failing = Arc::new(AtomicBool::new(false));
    let state = failing.clone();
    let server = mock_over(move |req| (state.load(Ordering::SeqCst) && req.path() == "/steam/api/appdetails").then(|| Resp::status(503)));
    let (_dir, paths, _server, svc) = setup_with(server);
    let mut args = args("steam_620", None);
    args.language = Some("en".into());
    args.only_sources = Some(vec!["steam".into()]);
    args.only_fields = Some(vec![COMMUNITY_RATINGS.into()]);
    args.download_images = Some(false);
    let saved = svc.apply_game_metadata(&args).unwrap();
    assert_eq!(saved.community_ratings[METACRITIC_SCORE].score.map(|s| s.get()), Some(90.0));

    let cache_path = paths.steam_details("620", "english");
    let mut cached = json_store::read_value(&cache_path).unwrap();
    cached["fetchedAt"] = json!(1);
    failing.store(true, Ordering::SeqCst);
    for stale_score in [Value::Null, json!(70)] {
        let empty = stale_score.is_null();
        cached["metacritic"] = stale_score;
        json_store::write(&cache_path, &cached).unwrap();
        // An empty stale cache may report no data. Either way, the saved
        // score must survive the failed refresh.
        let result = svc.apply_game_metadata(&args);
        if !empty {
            assert!(result.is_ok());
        }
        let stored = svc.get_game_metadata("sideload", "steam_620").unwrap().unwrap();
        assert_eq!(stored.community_ratings[METACRITIC_SCORE].score.map(|s| s.get()), Some(90.0));
    }
}

#[test]
fn with_the_search_by_name_on_a_game_is_found_on_steam_by_its_exact_name_and_never_by_a_like_one() {
    let (_dir, paths, server, svc) = setup();
    let preview = svc.preview_game_metadata(&args("manual", None)).unwrap();
    let SourceAnswer::Found { hit, pinned, .. } = steam_state(&preview) else { panic!("{:?}", steam_state(&preview)) };
    assert_eq!((hit.id.as_deref(), hit.matched_by, pinned), (Some("620"), Some(MatchedBy::ExactTitle), false));
    assert!(appdetails(&server) > 0);

    let alike = svc.preview_game_metadata(&args("other", None)).unwrap();
    assert_eq!(steam_state(&alike), SourceAnswer::NotFound);
    assert!(alike.candidates.iter().all(|c| c.source != "steam"));

    let emulated = svc.preview_game_metadata(&args("emulated", None)).unwrap();
    assert_eq!(steam_state(&emulated), SourceAnswer::NotAsked { why: NotAsked::NotForThisGame });

    let saved = svc.apply_game_metadata(&args("manual", None)).unwrap();
    assert_eq!(saved.steam_app_id.as_deref(), Some("620"));
    assert!(!record::source_match(&saved, "steam").unwrap().pinned);
    let overlay = json_store::read_value(&paths.local_meta()).unwrap();
    assert!(overlay["games"]["manual"].get("steamAppId").is_none());
    let game = Library::load(&paths).unwrap();
    let game = game.get("sideload_manual").unwrap();
    assert_eq!((game.steam_app_id.as_deref(), game.steam_launch_id.as_deref()), (None, None));
    assert_eq!(game.launch_kind.as_deref(), Some("executable"));

    let fill = svc.run_bulk_metadata(&BulkArgs::fill_missing(vec![item("other", "Portal 2 Remake")]), &|_| {});
    assert_eq!(steam_id_of(&svc, "other"), None, "{fill:?}");
}

#[test]
fn unlinking_means_not_on_steam_and_sticks_for_every_later_update() {
    let (_dir, _paths, _server, svc) = setup();
    svc.apply_game_metadata(&args("manual", None)).unwrap();
    assert_eq!(steam_id_of(&svc, "manual").as_deref(), Some("620"));

    let unlink = args("manual", Some(None));
    let preview = svc.preview_game_metadata(&unlink).unwrap();
    assert_eq!(steam_state(&preview), SourceAnswer::NotAsked { why: NotAsked::NotLinked });
    let saved = svc.apply_preview(&preview, &unlink).unwrap();
    assert_eq!(saved.steam_app_id, None);
    assert!(record::source_match(&saved, "steam").is_none() && record::is_not_on(&saved, "steam"));
    assert!(saved.description.is_some(), "the fields stay");

    let after = svc.preview_game_metadata(&args("manual", None)).unwrap();
    assert_eq!(steam_state(&after), SourceAnswer::NotAsked { why: NotAsked::NotLinked });
    let _ = svc.apply_game_metadata(&args("manual", None));
    let fill = svc.run_bulk_metadata(&BulkArgs::fill_missing(vec![item("manual", "Portal 2")]), &|_| {});
    let refresh = svc.run_bulk_metadata(&BulkArgs::update(vec![item("manual", "Portal 2")], UpdateMode::Refresh, None, None), &|_| {});
    assert_eq!(steam_id_of(&svc, "manual"), None, "{fill:?} {refresh:?}");

    let link = args("manual", Some(Some("400")));
    let preview = svc.preview_game_metadata(&link).unwrap();
    assert!(matches!(steam_state(&preview), SourceAnswer::Found { pinned: true, .. }));
    let saved = svc.apply_preview(&preview, &link).unwrap();
    assert_eq!(saved.steam_app_id.as_deref(), Some("400"));
    assert!(!record::is_not_on(&saved, "steam"));
}

fn searches(server: &Server) -> usize {
    server.count(|r| r.path().contains("SearchApps") || r.path().contains("storesearch"))
}

#[test]
fn an_id_igdb_reports_does_not_bring_back_a_link_that_was_taken_away() {
    let (_dir, paths, _server, svc) = setup();
    json_store::write(&paths.collection_settings(), &json!({"metadata": {"igdbClientId": "id", "igdbClientSecret": "secret"}})).unwrap();
    let link = args("manual", Some(Some("400")));
    let preview = svc.preview_game_metadata(&link).unwrap();
    svc.apply_preview(&preview, &link).unwrap();
    let unlink = args("manual", Some(None));
    let preview = svc.preview_game_metadata(&unlink).unwrap();
    assert!(
        preview.candidates.iter().any(|c| c.source == "igdb" && c.metadata.steam_app_id.as_deref() == Some("620")),
        "IGDB reports a Steam id"
    );
    let saved = svc.apply_preview(&preview, &unlink).unwrap();
    assert_eq!(saved.steam_app_id, None);

    let _ = svc.apply_game_metadata(&args("manual", None));
    assert_eq!(steam_id_of(&svc, "manual"), None);
    svc.run_bulk_metadata(&BulkArgs::update(vec![item("manual", "Portal 2")], UpdateMode::Refresh, None, None), &|_| {});
    assert_eq!(steam_id_of(&svc, "manual"), None);
    let preview = svc.preview_game_metadata(&args("manual", None)).unwrap();
    assert!(preview.proposed.steam_app_id.is_none());
    let saved = svc.apply_preview(&preview, &args("manual", None)).unwrap();
    assert!(saved.steam_app_id.is_none() && record::is_not_on(&saved, "steam"));
    assert!(saved.igdb_id.is_some(), "IGDB's own match is kept");

    let relink = args("manual", Some(Some("400")));
    let preview = svc.preview_game_metadata(&relink).unwrap();
    assert_eq!(svc.apply_preview(&preview, &relink).unwrap().steam_app_id.as_deref(), Some("400"));
}

#[test]
fn the_search_by_name_is_remembered_and_a_found_game_is_not_searched_again() {
    let (_dir, paths, server, svc) = setup();
    let first = svc.preview_game_metadata(&args("manual", None)).unwrap();
    assert!(matches!(steam_state(&first), SourceAnswer::Found { .. }));
    let after_first = searches(&server);
    assert!(after_first > 0);
    let miss = svc.preview_game_metadata(&args("other", None)).unwrap();
    assert_eq!(steam_state(&miss), SourceAnswer::NotFound);
    let after_miss = searches(&server);
    svc.preview_game_metadata(&args("manual", None)).unwrap();
    let again = svc.preview_game_metadata(&args("other", None)).unwrap();
    assert_eq!(steam_state(&again), SourceAnswer::NotFound);
    assert_eq!(searches(&server), after_miss, "the second dialog asked no search");
    assert!(titles_cache(&paths).exists());

    svc.apply_game_metadata(&args("manual", None)).unwrap();
    std::fs::remove_dir_all(paths.source_cache_dir("steam")).unwrap();
    let before = searches(&server);
    let kept = svc.preview_game_metadata(&args("manual", None)).unwrap();
    let SourceAnswer::Found { hit, pinned, .. } = steam_state(&kept) else { panic!("{:?}", steam_state(&kept)) };
    assert_eq!((hit.id.as_deref(), pinned), (Some("620"), false));
    assert_eq!(searches(&server), before, "no search for a game found before");
    let saved = svc.apply_game_metadata(&args("manual", None)).unwrap();
    assert_eq!(record::source_match(&saved, "steam").unwrap().matched_by, Some(MatchedBy::ExactTitle), "still a match by name, not pinned");
}

fn titles_cache(paths: &DataPaths) -> std::path::PathBuf {
    paths.source_cache_dir("steam").join("titles")
}
