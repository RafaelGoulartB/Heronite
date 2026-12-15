//! End-to-end flows against a local mock of every remote service, writing to
//! a temporary Heroic config. Responses are the recorded fixtures.

use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use crate::common::{fixture, png, Req, Resp, Server};
use heronite_data::json_store;
use heronite_data::models::{CollectionGameMetadata, MetadataFile};
use heronite_data::paths::DataPaths;
use heronite_metadata::*;
use serde_json::{json, Value};

/// Minimal Heroic config with one sideloaded Steam game, its overlay entry,
/// IGDB credentials and an unrelated metadata record carrying a field this
/// crate does not model.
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
             "extra": {"genres": ["Puzzle"], "releaseDate": "2011-04-19"}},
            {"runner": "sideload", "app_name": "plain", "title": "Plain Game", "is_installed": false, "install": {}}
        ]}),
    );
    w(
        paths.local_meta(),
        json!({"games": {
            "steam_620": {"appName": "steam_620", "runner": "sideload", "steamAppId": "620", "title": "Portal 2",
                          "playniteId": "", "source": "steam", "launchKind": "steam-uri"},
            "plain": {"appName": "plain", "runner": "sideload", "title": "Plain Game", "playniteId": "", "source": "manual", "launchKind": "executable"}
        }}),
    );
    w(
        paths.collection_settings(),
        json!({"metadata": {"igdbClientId": "id", "igdbClientSecret": "secret", "coverAspect": "steam",
                            "downloadImages": false, "autoFillMissing": true, "steamTags": false, "fieldPriority": {}}, "futureSetting": 1}),
    );
    w(
        paths.metadata(),
        json!({"games": {"sideload:other": {"appName": "other", "runner": "sideload", "title": "Other",
                "developers": [], "publishers": [], "genres": [], "themes": [], "gameModes": [], "platforms": [],
                "features": [], "websites": [], "fieldSources": {}, "futureField": {"a": 1}}}}),
    );
    paths
}

fn steam_body(req: &Req) -> Resp {
    let id = req.query("appids").unwrap_or_default();
    let all: Value = serde_json::from_str(&fixture("steam_appdetails_400.json")).unwrap();
    Resp::json(json!({ id: all["400"].clone() }))
}

struct Counters {
    tokens: AtomicUsize,
}

fn mock() -> (Server, Arc<Counters>) {
    let counters = Arc::new(Counters { tokens: AtomicUsize::new(0) });
    let c = counters.clone();
    let server = Server::start(move |req| {
        let path = req.path();
        match path {
            "/twitch/oauth2/token" => {
                c.tokens.fetch_add(1, Ordering::SeqCst);
                assert_eq!(req.query("client_id").as_deref(), Some("id"));
                assert_eq!(req.query("grant_type").as_deref(), Some("client_credentials"));
                Resp::json(json!({"access_token": "tok", "expires_in": 3600, "token_type": "bearer"}))
            }
            "/igdb/v4/games" => {
                assert_eq!(req.header("authorization"), Some("Bearer tok"));
                assert_eq!(req.header("client-id"), Some("id"));
                if req.body.starts_with("search") && req.body.contains("fields name,slug,first_release_date") {
                    Resp::raw_json(fixture("igdb_search_portal2.json"))
                } else {
                    Resp::raw_json(fixture("igdb_game_steam_620.json"))
                }
            }
            "/steam/api/appdetails" => steam_body(req),
            "/lutris/api/games" => Resp::raw_json(fixture("lutris_search_portal.json")),
            "/lutris/api/games/portal" => Resp::raw_json(fixture("lutris_detail_portal.json")),
            _ => Resp::status(404),
        }
    });
    (server, counters)
}

fn args(app: &str, title: &str) -> MetadataApplyArgs {
    MetadataApplyArgs { app_name: app.into(), runner: "sideload".into(), title: title.into(), ..Default::default() }
}

#[test]
fn preview_then_apply_merges_all_providers_and_round_trips() {
    let dir = tempfile::tempdir().unwrap();
    let paths = make_root(dir.path());
    let (server, counters) = mock();
    let svc = MetadataService::with_endpoints(paths.clone(), server.endpoints());

    let preview = svc.preview_game_metadata(&args("steam_620", "Portal 2")).unwrap();
    assert!(preview.igdb_configured);
    let sources: Vec<_> = preview.candidates.iter().map(|c| c.source.as_str()).collect();
    // Playnite has no source configured.
    assert_eq!(sources, ["igdb", "steam", "store", "lutris"]);
    let igdb = &preview.candidates[0];
    assert_eq!(igdb.match_name.as_deref(), Some("Portal 2"));
    assert_eq!(igdb.match_year, Some(2011));
    assert!(preview.current.is_none());
    assert_eq!(preview.proposed.field_sources["description"], "igdb");
    assert_eq!(preview.proposed.field_sources["features"], "steam");
    // Nothing written by a preview.
    assert!(json_store::read::<MetadataFile>(&paths.metadata()).unwrap().games.get("sideload:steam_620").is_none());

    let saved = svc.apply_game_metadata(&args("steam_620", "Portal 2")).unwrap();
    assert_eq!(saved.igdb_id.map(|n| n.get()), Some(72.0));
    assert_eq!(saved.steam_app_id.as_deref(), Some("620"));
    assert_eq!(saved.lutris_slug.as_deref(), Some("portal"));
    assert_eq!(saved.field_sources["genres"], "igdb");
    assert_eq!(saved.field_sources["cover"], "igdb");
    assert!(saved.cover_url.as_deref().unwrap().contains("t_cover_big_2x"));
    assert!(saved.fetched_at.is_some() && saved.fetch_error.is_none());
    // One token for every IGDB query of both runs.
    assert_eq!(counters.tokens.load(Ordering::SeqCst), 1);

    // File: Heronite's schema, foreign records untouched, tab-indented.
    let text = fs::read_to_string(paths.metadata()).unwrap();
    assert!(text.starts_with("{\n\t\"games\": {"));
    let raw: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(raw["games"]["sideload:other"]["futureField"], json!({"a": 1}));
    let typed: MetadataFile = json_store::read(&paths.metadata()).unwrap();
    let again: CollectionGameMetadata = typed.games["sideload:steam_620"].clone();
    assert_eq!(serde_json::to_value(&again).unwrap(), raw["games"]["sideload:steam_620"]);
    assert!(raw["games"]["sideload:steam_620"].get("fetchError").is_none());

    // Steam details were cached in Heronite's file format as a side effect.
    let cached = fs::read_to_string(paths.steam_details("620", "english")).unwrap();
    assert!(cached.starts_with(r#"{"steamAppId":"620","language":"english","name":"Portal""#));
    let n = server.count(|r| r.path() == "/steam/api/appdetails");
    svc.apply_game_metadata(&args("steam_620", "Portal 2")).unwrap();
    assert_eq!(server.count(|r| r.path() == "/steam/api/appdetails"), n, "second run served from the 30 day cache");
}

#[test]
fn manual_edits_survive_refetch_and_picks_override() {
    let dir = tempfile::tempdir().unwrap();
    let paths = make_root(dir.path());
    let (server, _) = mock();
    let svc = MetadataService::with_endpoints(paths.clone(), server.endpoints());
    svc.apply_game_metadata(&args("steam_620", "Portal 2")).unwrap();

    svc.update_game_details(&DetailsPatch {
        app_name: "steam_620".into(),
        runner: "sideload".into(),
        description: Some("My own text".into()),
        genres: Some(vec!["Puzzle".into(), "Mine".into()]),
        notes: Some("remember".into()),
        ..Default::default()
    })
    .unwrap();

    // Overwrite everything but keep manual (the bulk/auto default).
    let mut a = args("steam_620", "Portal 2");
    a.overwrite_existing = Some(true);
    a.preserve_manual = Some(true);
    let md = svc.apply_game_metadata(&a).unwrap();
    assert_eq!(md.description.as_deref(), Some("My own text"));
    assert_eq!(md.genres, ["Puzzle", "Mine"]);
    assert_eq!(md.notes.as_deref(), Some("remember"));
    assert_eq!(md.field_sources["description"], "manual");
    assert_eq!(md.field_sources["releaseDate"], "igdb");

    // Explicit pick takes the source even over a manual value.
    let mut a = args("steam_620", "Portal 2");
    a.overwrite_existing = Some(false);
    a.field_picks = Some([("description".to_string(), "steam".to_string())].into_iter().collect());
    let md = svc.apply_game_metadata(&a).unwrap();
    assert_eq!(md.field_sources["description"], "steam");
    assert_ne!(md.description.as_deref(), Some("My own text"));
    assert_eq!(md.genres, ["Puzzle", "Mine"], "no overwrite: untouched fields stay");
}

#[test]
fn picking_another_igdb_game_replaces_the_stored_match() {
    let dir = tempfile::tempdir().unwrap();
    let paths = make_root(dir.path());
    // Id 4242 is another game; every other lookup answers with Portal 2.
    let server = Server::start(|req| match req.path() {
        "/twitch/oauth2/token" => Resp::json(json!({"access_token": "tok", "expires_in": 3600})),
        "/igdb/v4/games" if req.body.contains("where id = 4242;") => {
            let mut rows: Value = serde_json::from_str(&fixture("igdb_game_steam_620.json")).unwrap();
            rows[0]["id"] = json!(4242);
            rows[0]["slug"] = json!("other-game");
            Resp::json(rows)
        }
        "/igdb/v4/games" => Resp::raw_json(fixture("igdb_game_steam_620.json")),
        _ => Resp::status(404),
    });
    let svc = MetadataService::with_endpoints(paths, server.endpoints());
    let saved = svc.apply_game_metadata(&args("steam_620", "Portal 2")).unwrap();
    assert_eq!(saved.igdb_id.map(|n| n.get()), Some(72.0));

    let mut pick = args("steam_620", "Portal 2");
    pick.igdb_id = Some(4242);
    pick.overwrite_existing = Some(true);
    pick.preserve_manual = Some(false);
    let preview = svc.preview_game_metadata(&pick).unwrap();
    assert_eq!(preview.current.as_ref().and_then(|c| c.igdb_id).map(|n| n.get()), Some(72.0));
    assert_eq!(preview.proposed.igdb_id.map(|n| n.get()), Some(4242.0));
    assert_eq!(preview.proposed.igdb_slug.as_deref(), Some("other-game"));

    let applied = svc.apply_game_metadata(&pick).unwrap();
    assert_eq!(applied.igdb_id.map(|n| n.get()), Some(4242.0));
    let stored = svc.get_game_metadata("sideload", "steam_620").unwrap().unwrap();
    assert_eq!((stored.igdb_id.map(|n| n.get()), stored.igdb_slug.as_deref()), (Some(4242.0), Some("other-game")));

    // A later automatic refresh follows the match the user chose.
    let mut auto = args("steam_620", "Portal 2");
    auto.overwrite_existing = Some(true);
    let refreshed = svc.apply_game_metadata(&auto).unwrap();
    assert_eq!(refreshed.igdb_id.map(|n| n.get()), Some(4242.0));
}

#[test]
fn apply_preview_saves_the_shown_preview_without_fetching_again() {
    let dir = tempfile::tempdir().unwrap();
    let paths = make_root(dir.path());
    let (server, _) = mock();
    let svc = MetadataService::with_endpoints(paths.clone(), server.endpoints());
    let mut a = args("steam_620", "Portal 2");
    a.overwrite_existing = Some(true);
    a.preserve_manual = Some(false);
    let preview = svc.preview_game_metadata(&a).unwrap();
    let requests = server.log.lock().len();

    // The user takes Steam's description over IGDB's.
    a.field_picks = Some([("description".to_string(), "steam".to_string())].into_iter().collect());
    let saved = svc.apply_preview(&preview, &a).unwrap();
    assert_eq!(server.log.lock().len(), requests, "no provider is asked again");
    assert_eq!(saved.field_sources["description"], "steam");
    assert_eq!(saved.field_sources["genres"], "igdb");
    assert_eq!(saved.igdb_id.map(|n| n.get()), Some(72.0));
    assert!(saved.fetched_at.is_some() && saved.fetch_error.is_none());
    assert_eq!(svc.get_game_metadata("sideload", "steam_620").unwrap().unwrap().field_sources["description"], "steam");
}

#[test]
fn apply_preview_refuses_a_preview_with_nothing_online_and_writes_nothing() {
    let offline_dir = tempfile::tempdir().unwrap();
    let (dead, _) = dead_endpoints();
    let svc = MetadataService::with_endpoints(make_root(offline_dir.path()), dead);
    let offline = svc.preview_game_metadata(&args("steam_620", "Portal 2")).unwrap();
    let err = svc.apply_preview(&offline, &args("steam_620", "Portal 2")).unwrap_err();
    assert!(heronite_metadata::service::is_offline(&err));

    // Reachable servers that know nothing: an error too, not a saved failure.
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(|_| Resp::status(500));
    let svc = MetadataService::with_endpoints(make_root(dir.path()), server.endpoints());
    let empty = svc.preview_game_metadata(&args("ghost", "Ghost Game")).unwrap();
    assert!(!empty.offline && empty.candidates.is_empty());
    let err = svc.apply_preview(&empty, &args("ghost", "Ghost Game")).unwrap_err();
    assert_eq!(err.to_string(), "No metadata sources returned data");
    assert!(svc.get_game_metadata("sideload", "ghost").unwrap().is_none());
    assert!(svc.get_game_metadata("sideload", "steam_620").unwrap().is_none());
}

#[test]
fn a_title_edited_after_a_fetch_needs_the_collection_title_too() {
    use heronite_data::library::Library;
    use heronite_data::sideload::{save_game, SideloadPlatform, SideloadSpec};

    let dir = tempfile::tempdir().unwrap();
    let paths = make_root(dir.path());
    let (server, _) = mock();
    let svc = MetadataService::with_endpoints(paths.clone(), server.endpoints());
    svc.apply_game_metadata(&args("steam_620", "Portal 2")).unwrap();
    let shown = |paths: &DataPaths| Library::load(paths).unwrap().get("sideload_steam_620").unwrap().title.clone();
    assert_eq!(shown(&paths), "Portal 2");

    // What "Edit game" saves: the sideload entry...
    let spec = SideloadSpec {
        app_name: "steam_620".into(),
        title: "Portal Two".into(),
        executable: "/games/portal2".into(),
        platform: SideloadPlatform::Linux,
        art_cover: String::new(),
        art_square: String::new(),
        browser_url: String::new(),
        custom_user_agent: String::new(),
        launch_full_screen: false,
        run_as: None,
        install: false,
        install_folder: String::new(),
        command: String::new(),
    };
    save_game(&paths, &spec).unwrap();
    assert_eq!(shown(&paths), "Portal 2", "the fetched title still wins on its own");

    // ...and the Collection title.
    let patch =
        DetailsPatch { app_name: "steam_620".into(), runner: "sideload".into(), title: Some("Portal Two".into()), ..Default::default() };
    heronite_metadata::edit::update_collection_game_details(&paths, &patch).unwrap();
    assert_eq!(shown(&paths), "Portal Two");

    // A later automatic fetch keeps the user's title.
    let mut again = args("steam_620", "Portal Two");
    again.overwrite_existing = Some(true);
    svc.apply_game_metadata(&again).unwrap();
    assert_eq!(shown(&paths), "Portal Two");
}

#[test]
fn igdb_401_refreshes_the_token_once() {
    let dir = tempfile::tempdir().unwrap();
    let paths = make_root(dir.path());
    let tokens = Arc::new(AtomicUsize::new(0));
    let t = tokens.clone();
    let server = Server::start(move |req| match req.path() {
        "/twitch/oauth2/token" => {
            let n = t.fetch_add(1, Ordering::SeqCst);
            Resp::json(json!({"access_token": format!("tok{n}"), "expires_in": 3600}))
        }
        "/igdb/v4/games" => {
            if req.header("authorization") == Some("Bearer tok0") {
                Resp::status(401)
            } else {
                Resp::raw_json(fixture("igdb_search_portal2.json"))
            }
        }
        _ => Resp::status(404),
    });
    let svc = MetadataService::with_endpoints(paths, server.endpoints());
    let hits = svc.search_game_metadata("Portal 2");
    assert!(hits.iter().any(|h| h.id == "72" && h.name == "Portal 2" && h.year == Some(2011) && h.extra.as_deref() == Some("portal-2")));
    assert_eq!(tokens.load(Ordering::SeqCst), 2);
    assert!(svc.test_igdb_credentials().ok);
}

#[test]
fn no_provider_answers_stores_a_fetch_error_and_idle_fill_retries_later() {
    let dir = tempfile::tempdir().unwrap();
    let paths = make_root(dir.path());
    // Everything fails (also the store lookup: "plain" is the only candidate source and has no data worth... it does)
    let server = Server::start(|_| Resp::status(500));
    let svc = MetadataService::with_endpoints(paths.clone(), server.endpoints());
    // A Steam that fails (5xx) is one that could not answer, not "not on Steam": the search by
    // name, which would say so for these games, is off here (`steam_link` tests it).
    svc.set_source_option("steam", "byName", heronite_metadata::sources::OptionValue::Switch(false)).unwrap();
    // 'steam_620' resolves from the store (Heroic GameInfo) so make a game that is not in any library.
    let md = svc.apply_game_metadata(&args("ghost", "Ghost Game")).unwrap();
    assert_eq!(md.fetch_error.as_deref(), Some("No metadata sources returned data"));
    assert!(md.fetched_at.is_some());
    let stored = svc.get_game_metadata("sideload", "ghost").unwrap().unwrap();
    assert_eq!(stored.fetch_error, md.fetch_error);

    // Idle fill: both overlay games lack metadata; the store provider answers for them.
    let filled = svc.refresh_missing_collection_metadata().unwrap();
    assert_eq!(filled, 2);
    let stored = svc.get_game_metadata("sideload", "steam_620").unwrap().unwrap();
    assert_eq!(stored.title.as_deref(), Some("Portal 2"));
    assert_eq!(stored.developers, ["Valve Corp"]);
    assert_eq!(stored.field_sources["cover"], "store");
    // Second pass: nothing is missing (a recent fetchError would not be retried within a week either).
    assert_eq!(svc.refresh_missing_collection_metadata().unwrap(), 0);

    // autoFillMissing off disables it.
    let mut settings = json_store::read_value(&paths.collection_settings()).unwrap();
    settings["metadata"]["autoFillMissing"] = json!(false);
    json_store::write(&paths.collection_settings(), &settings).unwrap();
    json_store::update_value(&paths.metadata(), |d| {
        d["games"].as_object_mut().unwrap().shift_remove("sideload:plain");
        Ok(())
    })
    .unwrap();
    assert_eq!(svc.refresh_missing_collection_metadata().unwrap(), 0);
}

/// A game Playnite knows in part gets one idle fill of the details it lacks,
/// which never touches Playnite's; one it knows whole is not looked up.
#[test]
fn a_game_playnite_knows_in_part_gets_one_fill_of_what_it_lacks() {
    use heronite_metadata::providers::PlayniteGame;
    use heronite_metadata::service::{needs_playnite_fill, PLAYNITE_FILLED};
    let dir = tempfile::tempdir().unwrap();
    let paths = make_root(dir.path());
    let (server, _) = mock();
    let svc = MetadataService::with_endpoints(paths.clone(), server.endpoints());
    let library = dir.path().join("pn");
    fs::create_dir_all(library.join("files/g1")).unwrap();
    fs::write(library.join("files/g1/cover.jpg"), b"\xff\xd8\xff cover").unwrap();
    let partial = PlayniteGame {
        id: "g1".into(),
        name: "Portal 2".into(),
        description: Some("From Playnite.".into()),
        cover_image: Some("g1\\cover.jpg".into()),
        ..Default::default()
    };
    let whole = PlayniteGame {
        id: "g2".into(),
        name: "Plain Game".into(),
        release_date: Some("2001-02-03".into()),
        developers: vec!["Dev".into()],
        genres: vec!["Action".into()],
        ..partial.clone()
    };
    svc.seed_playnite_games(&[("steam_620", "sideload", &partial, &library), ("plain", "sideload", &whole, &library)]).unwrap();
    let seeded = svc.get_game_metadata("sideload", "steam_620").unwrap().unwrap();
    assert!(needs_playnite_fill(&seeded));
    let plain = svc.get_game_metadata("sideload", "plain").unwrap().unwrap();
    assert!(!needs_playnite_fill(&plain));

    // Only the game Playnite knows in part is looked up.
    assert_eq!(svc.refresh_missing_collection_metadata().unwrap(), 1);
    let md = svc.get_game_metadata("sideload", "steam_620").unwrap().unwrap();
    assert_eq!((md.description.as_deref(), md.field_sources["description"].as_str()), (Some("From Playnite."), "playnite"));
    assert_eq!((md.cover_url.clone(), md.field_sources["cover"].as_str()), (seeded.cover_url.clone(), "playnite"));
    assert!(!md.developers.is_empty() && !md.genres.is_empty() && md.release_date.is_some(), "the empty fields are filled: {md:?}");
    assert_ne!(md.field_sources["genres"], "playnite");
    assert_eq!(md.extra[PLAYNITE_FILLED], json!(true));
    let plain_now = svc.get_game_metadata("sideload", "plain").unwrap().unwrap();
    assert_eq!(serde_json::to_value(plain_now).unwrap(), serde_json::to_value(&plain).unwrap(), "not looked up");

    // Its one pass ran: nothing is asked again.
    let asked = server.count(|_| true);
    assert_eq!(svc.refresh_missing_collection_metadata().unwrap(), 0);
    assert_eq!(server.count(|_| true), asked);
}

#[test]
fn the_idle_fill_leaves_the_entries_that_only_hold_a_status() {
    use heronite_data::status::{promote_played, PlayedGame, SetStatusExtras};
    let dir = tempfile::tempdir().unwrap();
    let paths = make_root(dir.path());
    // A played Epic game that had no overlay entry gets one for its status.
    let extras = SetStatusExtras { runner: Some("legendary".into()), title: Some("Control".into()), playnite_id: None };
    assert_eq!(promote_played(&paths, &[PlayedGame { app_name: "ctl".into(), minutes: 60, extras }]).unwrap(), 1);

    let (server, _) = mock();
    let svc = MetadataService::with_endpoints(paths, server.endpoints());
    // The two games of the fixture are filled, the status-only entry is not looked up.
    assert_eq!(svc.refresh_missing_collection_metadata().unwrap(), 2);
    assert!(svc.get_game_metadata("legendary", "ctl").unwrap().is_none());
    assert_eq!(svc.refresh_missing_collection_metadata().unwrap(), 0);
}

/// Endpoints of a host that takes connections and drops them: every request
/// fails without an answer, like a machine with no network. Counts them.
fn dead_endpoints() -> (Endpoints, Arc<AtomicUsize>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let accepted = Arc::new(AtomicUsize::new(0));
    let count = accepted.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            count.fetch_add(1, Ordering::SeqCst);
            drop(stream);
        }
    });
    let endpoints = Endpoints {
        twitch_token: format!("{base}/twitch/oauth2/token"),
        igdb: format!("{base}/igdb/v4"),
        steam_store: format!("{base}/steam"),
        lutris: format!("{base}/lutris"),
        ..Endpoints::default()
    };
    (endpoints, accepted)
}

#[test]
fn offline_saves_nothing_and_the_idle_fill_stops_at_the_first_game() {
    let dir = tempfile::tempdir().unwrap();
    let paths = make_root(dir.path());
    let (dead, accepted) = dead_endpoints();
    let svc = MetadataService::with_endpoints(paths.clone(), dead);

    // The store still answers, but the preview says it is not a real fetch.
    let preview = svc.preview_game_metadata(&args("steam_620", "Portal 2")).unwrap();
    assert!(preview.offline);
    assert_eq!(preview.candidates.iter().map(|c| c.source.as_str()).collect::<Vec<_>>(), ["store"]);
    let per_game = accepted.load(Ordering::SeqCst);
    assert!(per_game > 0);

    let err = svc.apply_game_metadata(&args("steam_620", "Portal 2")).unwrap_err();
    assert!(heronite_metadata::service::is_offline(&err), "{err:#}");
    assert!(svc.get_game_metadata("sideload", "steam_620").unwrap().is_none(), "store-only data must not count as fetched");

    // Two games are missing; only the first one is tried.
    let before = accepted.load(Ordering::SeqCst);
    assert_eq!(svc.refresh_missing_collection_metadata().unwrap(), 0);
    assert_eq!(accepted.load(Ordering::SeqCst) - before, per_game);
    assert!(svc.all_metadata().unwrap().keys().all(|k| k == "sideload:other"));

    // Back online everything is filled, nothing was marked as tried.
    let (server, _) = mock();
    let online = MetadataService::with_endpoints(paths, server.endpoints());
    assert_eq!(online.refresh_missing_collection_metadata().unwrap(), 2);
    let stored = online.get_game_metadata("sideload", "steam_620").unwrap().unwrap();
    assert_eq!(stored.field_sources["description"], "igdb");
}

#[test]
fn bulk_job_reports_progress_skips_fetched_and_can_be_cancelled() {
    let dir = tempfile::tempdir().unwrap();
    let paths = make_root(dir.path());
    let (server, _) = mock();
    let svc = Arc::new(MetadataService::with_endpoints(paths.clone(), server.endpoints()));
    svc.apply_game_metadata(&args("plain", "Plain Game")).unwrap();

    let games = vec![
        BulkItem { app_name: "plain".into(), runner: "sideload".into(), title: "Plain Game".into(), steam_app_id: None },
        BulkItem { app_name: "steam_620".into(), runner: "sideload".into(), title: "Portal 2".into(), steam_app_id: Some("620".into()) },
    ];
    let events = Arc::new(parking_lot::Mutex::new(Vec::<BulkProgress>::new()));
    let ev = events.clone();
    let done = svc.run_bulk_metadata(&BulkArgs { games: games.clone(), ..Default::default() }, &move |p| ev.lock().push(p.clone()));
    assert_eq!(done.state, BulkState::Done);
    assert_eq!((done.total, done.processed, done.updated, done.skipped, done.failed, done.percent), (2, 2, 1, 1, 0, 100));
    let events = events.lock();
    assert_eq!(events.first().unwrap().state, BulkState::Running);
    assert_eq!(events.last().unwrap().state, BulkState::Done);
    let titles: Vec<_> = events.iter().filter_map(|e| e.current_title.clone()).collect();
    assert_eq!(titles, ["Plain Game", "Portal 2"]);
    assert_eq!(events.last().unwrap().percent, 100);
    drop(events);

    // Background job via start_bulk_metadata + cancel.
    let (tx, rx) = std::sync::mpsc::channel();
    let svc2 = svc.clone();
    let first =
        svc.start_bulk_metadata(BulkArgs { games: games.clone(), overwrite_existing: Some(true), ..Default::default() }, move |p| {
            let _ = tx.send(p.clone());
        });
    assert_eq!(first.state, BulkState::Running);
    // Cancel as soon as the job reports its first game.
    let mut last = BulkProgress::default();
    while let Ok(p) = rx.recv_timeout(std::time::Duration::from_secs(20)) {
        if p.current_title.is_some() && p.state == BulkState::Running && p.processed == 0 {
            svc2.cancel_bulk_metadata(&|_| {});
        }
        let end = p.state == BulkState::Done;
        last = p;
        if end {
            break;
        }
    }
    assert_eq!(last.state, BulkState::Done);
    assert!(last.processed <= 2);
    // A new job can start afterwards.
    let again = svc.run_bulk_metadata(&BulkArgs::default(), &|_| {});
    assert_eq!((again.state, again.percent), (BulkState::Done, 100));
}

#[test]
fn steam_hero_is_cached_where_heronite_reads_it() {
    let dir = tempfile::tempdir().unwrap();
    let paths = make_root(dir.path());
    let server = Server::start(|req| match req.path() {
        "/cdn/hero.jpg" => Resp { content_type: "image/jpeg", ..Resp::image(png()) },
        _ => Resp::status(404),
    });
    let svc = MetadataService::with_endpoints(paths.clone(), server.endpoints());
    let r = svc.cache_steam_hero("620").unwrap();
    assert!(!r.from_cache);
    assert_eq!(r.url, "localart://heroes/620.jpg");
    assert_eq!(Path::new(&r.path), paths.steam_hero("620"));
    assert!(paths.steam_hero("620").exists());
    assert!(svc.cache_steam_hero("620").unwrap().from_cache);
    assert!(svc.cache_steam_hero("999").is_none() || paths.steam_hero("999").exists());
    // The failed id is remembered: no second round of requests.
    let before = server.log.lock().len();
    svc.warm_steam_heroes(&["999".into(), "620".into()]);
    assert_eq!(server.log.lock().len(), before);
}

#[test]
fn art_from_url_downloads_with_thumb_fallback_and_updates_art_json() {
    let dir = tempfile::tempdir().unwrap();
    let paths = make_root(dir.path());
    let server = Server::start(|req| match req.path() {
        "/img/thumb.png" => Resp::image(png()),
        _ => Resp::status(403),
    });
    let svc = MetadataService::with_endpoints(paths.clone(), server.endpoints());
    let base = &server.base;
    let art = svc
        .set_art_from_url("sideload", "steam_620", ArtKind::Hero, &format!("{base}/img/full.png"), Some(&format!("{base}/img/thumb.png")))
        .unwrap();
    let url = art.hero_url.unwrap();
    assert!(url.starts_with("localart://art/sideload_steam_620/hero-") && url.ends_with(".png"));
    let raw = json_store::read_value(&paths.art()).unwrap();
    assert_eq!(raw["games"]["sideload:steam_620"], json!({"heroUrl": url}));
    assert_eq!(fs::read(paths.resolve_localart(&url, None).unwrap()).unwrap(), png());
    // Heronite's reader accepts the file.
    let lib = heronite_data::library::Library::load(&paths).unwrap();
    let game = lib.get("sideload_steam_620").unwrap();
    assert_eq!(game.art.as_ref().unwrap().hero_url.as_deref(), Some(url.as_str()));

    let err = svc.set_art_from_url("sideload", "steam_620", ArtKind::Cover, &format!("{base}/img/full.png"), None).unwrap_err();
    assert!(err.to_string().starts_with("Could not download image"));
    let reset = svc.reset_art("sideload", "steam_620", ArtKind::Hero).unwrap();
    assert!(reset.hero_url.is_none());
    assert!(json_store::read_value(&paths.art()).unwrap()["games"].get("sideload:steam_620").is_none());
}

#[test]
fn metadata_art_downloads_when_enabled() {
    let dir = tempfile::tempdir().unwrap();
    let paths = make_root(dir.path());
    let (server_base, _c) = mock();
    let img = Server::start(|_| Resp::image(png()));
    // The IGDB cover URL is replaced by one that points at the image server.
    let mut http_paths = server_base.endpoints();
    http_paths.igdb = format!("{}/igdb/v4", server_base.base);
    let svc = MetadataService::with_endpoints(paths.clone(), http_paths);
    let url = format!("{}/c.png", img.base);
    let out =
        heronite_metadata::images::materialize_metadata_image(&paths, &svc.http, "sideload", "steam_620", ArtKind::Cover, Some(&url), true)
            .unwrap();
    assert_eq!(out, "localart://metadata-art/sideload_steam_620/cover.png");
    assert!(paths.metadata_art_dir().join("sideload_steam_620/cover.png").exists());
}

#[test]
fn web_image_search_uses_ddg_then_falls_back_to_bing() {
    let dir = tempfile::tempdir().unwrap();
    let paths = make_root(dir.path());
    let ddg_blocked = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let blocked = ddg_blocked.clone();
    let server = Server::start(move |req| match req.path() {
        "/ddg/" => Resp::html(r#"<script>nrje('/d.js?q=x&vqd="4-77"&p=1')</script>"#),
        "/ddg/i.js" => {
            if blocked.load(Ordering::SeqCst) {
                return Resp::status(403);
            }
            assert_eq!(req.query("vqd").as_deref(), Some("4-77"));
            assert_eq!(req.query("q").as_deref(), Some("\"Portal 2\" cover"));
            assert_eq!(req.header("referer"), Some("https://duckduckgo.com/"));
            Resp::raw_json(fixture("ddg_images_portal2_cover.json"))
        }
        "/bing/images/search" => Resp::html(&fixture("bing_images_portal2.html")),
        "/google/search" => Resp::status(302),
        _ => Resp::status(404),
    });
    let svc = MetadataService::with_endpoints(paths, server.endpoints());
    let q = web_images_query("Portal 2");
    let images = svc.search_web_images(&q, false).unwrap();
    assert_eq!(images.len(), 6);
    assert_eq!(server.count(|r| r.path() == "/bing/images/search"), 0);

    ddg_blocked.store(true, Ordering::SeqCst);
    let images = svc.search_web_images(&q, true).unwrap();
    assert_eq!(images.len(), 5, "Bing fallback");
    assert!(svc.search_web_images("   ", false).unwrap().is_empty());
}

#[test]
fn art_image_search_adds_steamgriddb_apart_when_a_key_is_set() {
    let dir = tempfile::tempdir().unwrap();
    let paths = make_root(dir.path());
    let server = Server::start(move |req| match req.path() {
        "/sgdb/api/v2/search/autocomplete/007%20First%20Light" | "/sgdb/api/v2/search/autocomplete/007 First Light" => {
            assert_eq!(req.header("authorization"), Some("Bearer K"));
            Resp::json(json!({"success": true, "data": [{"id": 77, "name": "007 First Light"}]}))
        }
        "/sgdb/api/v2/grids/game/77" => {
            assert_eq!(req.query("dimensions").as_deref(), Some("600x900,342x482,660x930"));
            assert_eq!(req.query("nsfw").as_deref(), Some("false"), "adult pictures only when the settings keep them");
            assert_eq!(req.query("types").as_deref(), Some("static"), "covers: still ones only");
            assert_eq!(req.query("page"), None, "one page: no total said");
            Resp::json(json!({"success": true, "data": [
                {"url": "https://cdn2.steamgriddb.com/grid/a.png", "thumb": "https://cdn2.steamgriddb.com/thumb/a.png", "width": 600, "height": 900},
                {"url": "https://cdn2.steamgriddb.com/grid/b.png", "width": 342, "height": 482}
            ]}))
        }
        "/sgdb/api/v2/heroes/game/77" if req.query("types").as_deref() == Some("static,animated") => {
            Resp::json(json!({"success": true, "data": [
                {"url": "https://cdn2.steamgriddb.com/hero/h.png", "thumb": "https://cdn2.steamgriddb.com/thumb/h.png", "width": 1920, "height": 620}
            ]}))
        }
        "/ddg/" => Resp::html(r#"<script>nrje('/d.js?q=x&vqd="4-77"&p=1')</script>"#),
        "/ddg/i.js" => Resp::raw_json(fixture("ddg_images_portal2_cover.json")),
        _ => Resp::status(404),
    });
    let svc = MetadataService::with_endpoints(paths.clone(), server.endpoints());
    let q = web_images_query("007 First Light");

    // No key: the web only.
    let images = svc.search_art_images(&q, ArtKind::Cover, false).unwrap();
    assert!(images.steamgrid.is_empty());
    assert_eq!(images.web.len(), 6);
    assert_eq!(server.count(|r| r.path().starts_with("/sgdb/")), 0);

    fs::create_dir_all(paths.global_config().parent().unwrap()).unwrap();
    fs::write(paths.global_config(), r#"{"defaultSettings":{"steamGridDbApiKey":"K"},"version":"v0"}"#).unwrap();
    let images = svc.search_art_images(&q, ArtKind::Cover, false).unwrap();
    assert_eq!((images.steamgrid.len(), images.web.len()), (2, 6));
    let grid = &images.steamgrid;
    assert_eq!(grid[0].image_url, "https://cdn2.steamgriddb.com/grid/a.png");
    assert_eq!(grid[0].thumb_url, "https://cdn2.steamgriddb.com/thumb/a.png");
    assert_eq!((grid[0].width, grid[0].height), (600, 900));
    assert_eq!(grid[1].thumb_url, grid[1].image_url, "no thumb: the image itself");

    let heroes = svc.search_art_images(&q, ArtKind::Hero, false).unwrap();
    assert_eq!(heroes.steamgrid[0].image_url, "https://cdn2.steamgriddb.com/hero/h.png");

    // Transparent images: SteamGridDB has none.
    let before = server.count(|r| r.path().starts_with("/sgdb/"));
    let transparent = svc.search_art_images(&q, ArtKind::Cover, true).unwrap();
    assert_eq!((transparent.steamgrid.len(), transparent.web.len()), (0, 6));
    assert_eq!(server.count(|r| r.path().starts_with("/sgdb/")), before);
}

/// A SteamGridDB grid answer of `count` pictures numbered from `from`, of
/// `total` in pages of 50.
fn sgdb_grids(from: usize, count: usize, total: usize) -> Value {
    let data: Vec<Value> = (from..from + count)
        .map(|i| json!({"url": format!("https://cdn2.steamgriddb.com/grid/{i}.png"), "width": 600, "height": 900}))
        .collect();
    json!({"success": true, "page": from / 50, "total": total, "limit": 50, "data": data})
}

fn sgdb_key(paths: &DataPaths) {
    fs::create_dir_all(paths.global_config().parent().unwrap()).unwrap();
    fs::write(paths.global_config(), r#"{"defaultSettings":{"steamGridDbApiKey":"K"},"version":"v0"}"#).unwrap();
}

#[test]
fn art_image_search_lists_every_steamgriddb_page_and_adult_pictures_when_kept() {
    let dir = tempfile::tempdir().unwrap();
    let paths = make_root(dir.path());
    let server = Server::start(move |req| match req.path() {
        p if p.starts_with("/sgdb/api/v2/search/autocomplete/") => {
            Resp::json(json!({"success": true, "data": [{"id": 77, "name": "Portal 2"}]}))
        }
        "/sgdb/api/v2/grids/game/77" => match req.query("page").as_deref() {
            None => Resp::json(sgdb_grids(0, 50, 120)),
            Some("1") => Resp::json(sgdb_grids(50, 50, 120)),
            Some("2") => Resp::json(sgdb_grids(100, 20, 120)),
            _ => Resp::status(404),
        },
        _ => Resp::status(404),
    });
    let svc = MetadataService::with_endpoints(paths.clone(), server.endpoints());
    sgdb_key(&paths);
    let q = web_images_query("Portal 2");
    let grids = svc.search_art_images(&q, ArtKind::Cover, false).unwrap().steamgrid;
    assert_eq!(grids.len(), 120, "the three pages SteamGridDB has");
    let urls: Vec<&str> = grids.iter().map(|g| g.image_url.as_str()).collect();
    assert_eq!(
        (urls[0], urls[50], urls[119]),
        (
            "https://cdn2.steamgriddb.com/grid/0.png",
            "https://cdn2.steamgriddb.com/grid/50.png",
            "https://cdn2.steamgriddb.com/grid/119.png"
        )
    );
    let asked = |nsfw: &str| server.count(|r| r.path() == "/sgdb/api/v2/grids/game/77" && r.query("nsfw").as_deref() == Some(nsfw));
    assert_eq!((asked("false"), asked("any")), (3, 0));

    heronite_data::settings::update_metadata(&paths, |m| m.allow_adult_covers = true).unwrap();
    assert_eq!(svc.search_art_images(&q, ArtKind::Cover, false).unwrap().steamgrid.len(), 120);
    assert_eq!((asked("false"), asked("any")), (3, 3), "adult pictures asked for too");
}

#[test]
fn a_game_s_art_search_takes_its_steamgriddb_match_then_its_steam_id_then_the_title() {
    let dir = tempfile::tempdir().unwrap();
    let paths = make_root(dir.path());
    let grid = |id: i64| json!({"success": true, "data": [{"url": format!("https://cdn2.steamgriddb.com/grid/of-{id}.png"), "width": 600, "height": 900}]});
    let server = Server::start(move |req| match req.path() {
        // The title search finds another game (a soundtrack, a demo).
        p if p.starts_with("/sgdb/api/v2/search/autocomplete/") => {
            Resp::json(json!({"success": true, "data": [{"id": 1, "name": "Portal 2 Soundtrack"}]}))
        }
        "/sgdb/api/v2/games/steam/620" => Resp::json(json!({"success": true, "data": {"id": 2254, "name": "Portal 2"}})),
        p => match p.strip_prefix("/sgdb/api/v2/grids/game/").and_then(|id| id.parse().ok()) {
            Some(id) => Resp::json(grid(id)),
            None => Resp::status(404),
        },
    });
    let svc = MetadataService::with_endpoints(paths.clone(), server.endpoints());
    sgdb_key(&paths);
    let first = |images: ArtImages| images.steamgrid.first().map(|g| g.image_url.clone()).unwrap_or_default();
    let game = MetadataApplyArgs {
        app_name: "portal2".into(),
        runner: "sideload".into(),
        title: "Portal 2".into(),
        steam_app_id: Some("620".into()),
        ..Default::default()
    };
    let q = web_images_query("Portal 2");

    // By its Steam id.
    assert_eq!(first(svc.search_game_images(&game, &q, ArtKind::Cover, false).unwrap()), "https://cdn2.steamgriddb.com/grid/of-2254.png");
    assert_eq!(server.count(|r| r.path().starts_with("/sgdb/api/v2/search/")), 0);

    // Another title typed: another game, by its title.
    let other = web_images_query("Portal");
    assert_eq!(first(svc.search_game_images(&game, &other, ArtKind::Cover, false).unwrap()), "https://cdn2.steamgriddb.com/grid/of-1.png");

    // A SteamGridDB game the record only guessed by its title: the Steam id beats it.
    let matched = |by: MatchedBy| {
        let mut md = heronite_metadata::util::blank_metadata("portal2", "sideload");
        let m = SourceMatch { id: "5245".into(), matched_by: Some(by), ..Default::default() };
        record::set_source_match(&mut md, "steamgriddb", m, None);
        heronite_metadata::store::upsert_game_metadata(&paths, md).unwrap();
    };
    matched(MatchedBy::FuzzyTitle);
    assert_eq!(first(svc.search_game_images(&game, &q, ArtKind::Cover, false).unwrap()), "https://cdn2.steamgriddb.com/grid/of-2254.png");

    // The SteamGridDB game the record was surely matched with comes first.
    matched(MatchedBy::ExactTitle);
    let steam_asked = server.count(|r| r.path() == "/sgdb/api/v2/games/steam/620");
    assert_eq!(first(svc.search_game_images(&game, &q, ArtKind::Cover, false).unwrap()), "https://cdn2.steamgriddb.com/grid/of-5245.png");
    assert_eq!(server.count(|r| r.path() == "/sgdb/api/v2/games/steam/620"), steam_asked);

    // Without the game: the title search, as before.
    assert_eq!(first(svc.search_art_images(&q, ArtKind::Cover, false).unwrap()), "https://cdn2.steamgriddb.com/grid/of-1.png");
}

fn web_images_query(title: &str) -> String {
    heronite_metadata::web_images::cover_query(title)
}

#[test]
fn hltb_search_writes_wikigameinfo_in_the_cache_format() {
    let dir = tempfile::tempdir().unwrap();
    let paths = make_root(dir.path());
    let searches = Arc::new(AtomicUsize::new(0));
    let s = searches.clone();
    let server = Server::start(move |req| match req.path() {
        "/hltb/api/search/site/init" => Resp::json(json!({"token": "T0K"})),
        "/hltb/api/search/site" => {
            s.fetch_add(1, Ordering::SeqCst);
            assert_eq!(req.header("x-auth-token"), Some("T0K"));
            let body: Value = serde_json::from_str(&req.body).unwrap();
            assert_eq!(body["searchTerms"], json!(["Portal", "2"]));
            assert_eq!(body["searchType"], "games");
            Resp::raw_json(fixture("hltb_search_portal2.json"))
        }
        _ => Resp::status(404),
    });
    let svc = MetadataService::with_endpoints(paths.clone(), server.endpoints());
    // An unrelated cached entry that must survive.
    fs::create_dir_all(paths.wiki_game_info().parent().unwrap()).unwrap();
    json_store::write(
        &paths.wiki_game_info(),
        &json!({"Control": {"howlongtobeat": {"mainStory": 1.0, "mainExtra": 2.0, "completionist": 3.0}},
                "__timestamp": {"Control": "Tue Sep 22 2026 01:20:15 GMT-0300 (Brasilia Standard Time)"}}),
    )
    .unwrap();

    let got = svc.how_long_to_beat("Portal 2", None).unwrap();
    assert!(!got.from_cache);
    let entry = got.entry.unwrap();
    assert_eq!(entry.game_id, Some(7231));
    assert_eq!(entry.game_name.as_deref(), Some("Portal 2"));

    let raw = json_store::read_value(&paths.wiki_game_info()).unwrap();
    assert_eq!(raw["Portal 2"]["howlongtobeat"]["gameId"], 7231);
    assert!(raw["Portal 2"]["pcgamingwiki"].is_null());
    assert!(raw["__timestamp"]["Portal 2"].as_str().unwrap().contains("GMT"));
    assert_eq!(raw["Control"]["howlongtobeat"]["mainStory"], 1.0);
    // The data crate reads it, even with the special-character key rules.
    let wiki = heronite_data::hltb::WikiCache::load(&paths);
    let h = wiki.hltb("Portal 2", "").unwrap();
    assert!((h.main_story - 30885.0 / 3600.0).abs() < 1e-9);

    // Second call: cache.
    let again = svc.how_long_to_beat("Portal 2", None).unwrap();
    assert!(again.from_cache);
    assert_eq!(searches.load(Ordering::SeqCst), 1);
}

#[test]
fn covers_use_steam_cdn_or_title_search() {
    let dir = tempfile::tempdir().unwrap();
    let paths = make_root(dir.path());
    let server = Server::start(|req| match req.path() {
        "/community/actions/SearchApps/Plain%20Game" => {
            Resp::raw_json(fixture("steam_searchapps_portal.json").replace("Portal 2", "Plain Game").replace("\"620\"", "\"4242\""))
        }
        "/steam/api/storesearch/" => Resp::json(json!({"items": []})),
        _ => Resp::status(404),
    });
    let svc = MetadataService::with_endpoints(paths.clone(), server.endpoints());
    // `steam_620` has a Steam id and no art; `plain` is found by title.
    let n = svc.refresh_missing_local_covers().unwrap();
    assert_eq!(n, 1);
    let lib: Value = json_store::read_value(&paths.sideload_library()).unwrap();
    let games = lib["games"].as_array().unwrap();
    let portal = games.iter().find(|g| g["app_name"] == "steam_620").unwrap();
    // It already had covers: untouched.
    assert_eq!(portal["art_square"], "https://store/sq.jpg");
    let plain = games.iter().find(|g| g["app_name"] == "plain").unwrap();
    assert_eq!(plain["art_square"], "https://cdn.cloudflare.steamstatic.com/steam/apps/4242/library_600x900_2x.jpg");
    assert_eq!(plain["art_cover"], "https://cdn.cloudflare.steamstatic.com/steam/apps/4242/header.jpg");
    assert_eq!(plain["title"], "Plain Game");
}

/// A HowLongToBeat game page as `/game/{id}` serves it, made up for the test.
fn hltb_page(id: u64, name: &str, main: u32) -> String {
    let data = json!({"props": {"pageProps": {"game": {"data": {"game": [
        {"game_id": id, "game_name": name, "comp_main": main, "comp_plus": main * 2, "comp_100": main * 3}
    ]}}}}});
    format!(r#"<html><script id="__NEXT_DATA__" type="application/json">{data}</script></html>"#)
}

#[test]
fn hltb_change_match_refresh_and_failures() {
    let dir = tempfile::tempdir().unwrap();
    let paths = make_root(dir.path());
    let searches = Arc::new(AtomicUsize::new(0));
    let fail = Arc::new(AtomicUsize::new(0));
    let (s, f) = (searches.clone(), fail.clone());
    let server = Server::start(move |req| match req.path() {
        "/hltb/api/search/site/init" => Resp::json(json!({"token": "T0K"})),
        "/hltb/api/search/site" if f.load(Ordering::SeqCst) == 1 => Resp::status(503),
        "/hltb/api/search/site" => {
            s.fetch_add(1, Ordering::SeqCst);
            Resp::raw_json(fixture("hltb_search_portal2.json"))
        }
        "/hltb/game/27601" => Resp::html(&hltb_page(27601, "Portal 2: Sixense Perceptual Pack", 7200)),
        _ => Resp::status(404),
    });
    let svc = MetadataService::with_endpoints(paths.clone(), server.endpoints());

    // "Change match" lists games first, then DLCs.
    let hits = svc.search_how_long_to_beat("Portal 2").unwrap();
    assert_eq!(hits.iter().map(|h| h.game_id).collect::<Vec<_>>(), [7231, 27601, 7232]);
    assert_eq!(hits[0].release_world, Some(2011));

    // Picking one stores its times at once and keeps it.
    let picked = svc.set_how_long_to_beat_match("Portal 2", Some(&hits[1])).unwrap().unwrap();
    assert_eq!(picked.match_kind, Some(hltb::MatchKind::Manual));
    let raw = json_store::read_value(&paths.hltb_overrides()).unwrap();
    assert_eq!(raw["Portal 2"], json!({"gameId": 27601}));
    // A refresh asks for that game by its id, not by its name.
    let before = searches.load(Ordering::SeqCst);
    let got = svc.refresh_how_long_to_beat(&hltb::HltbQuery::new("Portal 2")).unwrap();
    let e = got.entry.unwrap();
    assert_eq!((e.game_id, e.main_story, e.match_kind), (Some(27601), 2.0, Some(hltb::MatchKind::Manual)));
    assert_eq!(searches.load(Ordering::SeqCst), before);

    // Back to automatic: the search picks the exact name again.
    svc.clear_how_long_to_beat_match("Portal 2").unwrap();
    let q = hltb::HltbQuery { year: Some(2011), ..hltb::HltbQuery::new("Portal 2") };
    let e = svc.how_long_to_beat_for(&q).unwrap().entry.unwrap();
    assert_eq!((e.game_id, e.match_kind), (Some(7231), Some(hltb::MatchKind::Exact)));

    // No close name: "not found" is cached and not asked again for a week.
    let n = searches.load(Ordering::SeqCst);
    assert!(svc.how_long_to_beat("Half-Life", None).unwrap().entry.is_none());
    assert_eq!(searches.load(Ordering::SeqCst), n + 1);
    let raw = json_store::read_value(&paths.wiki_game_info()).unwrap();
    assert!(raw["Half-Life"]["howlongtobeat"].is_null());
    let svc2 = MetadataService::with_endpoints(paths.clone(), server.endpoints());
    assert!(svc2.how_long_to_beat("Half-Life", None).unwrap().from_cache, "a new session does not ask again");
    assert_eq!(searches.load(Ordering::SeqCst), n + 1);

    // A server error writes nothing, and a refresh reports it.
    fail.store(1, Ordering::SeqCst);
    assert!(svc.how_long_to_beat("Hades", None).unwrap().entry.is_none());
    assert!(json_store::read_value(&paths.wiki_game_info()).unwrap().get("Hades").is_none());
    assert!(svc.refresh_how_long_to_beat(&q).is_err());
    let kept = heronite_data::hltb::WikiCache::load(&paths);
    assert_eq!(kept.hltb("Portal 2", "").unwrap().game_id, Some(7231), "a failed refresh keeps the times");
}

#[test]
fn candidates_say_how_they_were_found() {
    let dir = tempfile::tempdir().unwrap();
    let paths = make_root(dir.path());
    let (server, _) = mock();
    let svc = MetadataService::with_endpoints(paths, server.endpoints());
    let by = |c: &[MetadataCandidate]| c.iter().map(|c| (c.source.clone(), c.matched_by)).collect::<Vec<_>>();
    let pair = |s: &str, m: MatchedBy| (s.to_string(), Some(m));

    // The Steam id comes from the overlay; Lutris only has a title search,
    // whose best hit ("Portal") is not the title.
    let found = svc.gather_candidates(&args("steam_620", "Portal 2"));
    assert_eq!(
        by(&found),
        [
            pair("igdb", MatchedBy::SteamId),
            pair("steam", MatchedBy::SteamId),
            pair("store", MatchedBy::Game),
            pair("lutris", MatchedBy::FuzzyTitle)
        ]
    );

    let pinned = MetadataApplyArgs { igdb_id: Some(72), lutris_slug: Some("portal".into()), ..args("steam_620", "Portal 2") };
    let found = svc.gather_candidates(&pinned);
    assert_eq!(found[0].matched_by, Some(MatchedBy::SourceId));
    assert_eq!(found.iter().find(|c| c.source == "lutris").and_then(|c| c.matched_by), Some(MatchedBy::SourceId));

    // No Steam id: the Steam source is not asked.
    let found = svc.gather_candidates(&args("plain", "Plain Game"));
    assert!(found.iter().all(|c| c.source != "steam"));
}
