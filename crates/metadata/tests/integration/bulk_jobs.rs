use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::common::{fixture, png, Req, Resp, Server};
use heronite_data::art::{steam_library_cover, STEAM_CAPSULE_KEY};
use heronite_data::json_store;
use heronite_data::models::{CollectionGameMetadata, MetadataFile};
use heronite_data::paths::DataPaths;
use heronite_data::software::{sync_library, Launch, SoftwareFile};
use heronite_data::Library;
use heronite_metadata::*;
use parking_lot::Mutex;
use serde_json::{json, Value};

const ITEMS: &str = "/steamapi/IStoreBrowseService/GetItems/v1/";
const TAG_LIST: &str = "/steamapi/IStoreService/GetTagList/v1/";

fn steam_body(req: &Req) -> Resp {
    let id = req.query("appids").unwrap_or_default();
    let all: Value = serde_json::from_str(&fixture("steam_appdetails_400.json")).unwrap();
    Resp::json(json!({ id: all["400"].clone() }))
}

fn mock(delay: Duration) -> Server {
    Server::start(move |req| {
        std::thread::sleep(delay);
        if req.target.contains("Ghost") || req.body.contains("Ghost") {
            return match req.path() {
                "/igdb/v4/games" => Resp::json(json!([])),
                _ => Resp::status(404),
            };
        }
        match req.path() {
            "/twitch/oauth2/token" => Resp::json(json!({"access_token": "tok", "expires_in": 3600, "token_type": "bearer"})),
            "/igdb/v4/games" if req.body.starts_with("search") => Resp::raw_json(fixture("igdb_search_portal2.json")),
            "/igdb/v4/games" => Resp::raw_json(fixture("igdb_game_steam_620.json")),
            "/steam/api/appdetails" => steam_body(req),
            "/lutris/api/games" => Resp::raw_json(fixture("lutris_search_portal.json")),
            "/lutris/api/games/portal" => Resp::raw_json(fixture("lutris_detail_portal.json")),
            p if p.starts_with("/img/") => Resp::image(png()),
            ITEMS => Resp::raw_json(fixture("steam_getitems_tags.json")),
            TAG_LIST => Resp::raw_json(fixture("steam_taglist_en.json")),
            _ => Resp::status(404),
        }
    })
}

fn make_root(dir: &Path, base: &str) -> DataPaths {
    let paths = DataPaths::at(dir);
    let w = |p: std::path::PathBuf, v: Value| {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        json_store::write(&p, &v).unwrap();
    };
    let entry =
        |app: &str, title: &str| json!({"runner": "sideload", "app_name": app, "title": title, "is_installed": false, "install": {}});
    let mut portal = entry("steam_620", "Portal 2");
    portal["art_square"] = json!(format!("{base}/img/portal.png"));
    let mut plain = entry("plain", "Plain Game");
    plain["art_square"] = json!(format!("{base}/img/plain.png"));
    w(
        paths.sideload_library(),
        json!({"games": [portal, plain, entry("g3", "Third Game"), entry("g4", "Fourth Game"), entry("bridge", "The Bridge")]}),
    );
    let overlay = |app: &str, title: &str, steam: Option<&str>| json!({"appName": app, "runner": "sideload", "title": title, "steamAppId": steam, "playniteId": "", "source": "manual", "launchKind": "executable"});
    w(
        paths.local_meta(),
        json!({"games": {
            "steam_620": overlay("steam_620", "Portal 2", Some("620")),
            "plain": overlay("plain", "Plain Game", None),
            "g3": overlay("g3", "Third Game", None),
            "g4": overlay("g4", "Fourth Game", None),
            "bridge": overlay("bridge", "The Bridge", None),
        }}),
    );
    w(
        paths.collection_settings(),
        json!({"metadata": {"igdbClientId": "id", "igdbClientSecret": "secret", "downloadImages": false,
                            "autoFillMissing": true, "steamTags": false, "fieldPriority": {}}}),
    );
    paths
}

fn item(app: &str, title: &str, steam: Option<&str>) -> BulkItem {
    BulkItem { app_name: app.into(), runner: "sideload".into(), title: title.into(), steam_app_id: steam.map(Into::into) }
}

fn portal() -> BulkItem {
    item("steam_620", "Portal 2", Some("620"))
}

fn plain() -> BulkItem {
    item("plain", "Plain Game", None)
}

fn ghost() -> BulkItem {
    item("ghost", "Ghost Game", None)
}

fn mixed_portal() -> CollectionGameMetadata {
    let mut md: CollectionGameMetadata = serde_json::from_value(json!({"appName": "steam_620", "runner": "sideload"})).unwrap();
    md.title = Some("Portal 2".into());
    md.steam_app_id = Some("620".into());
    md.description = Some("hand text".into());
    md.field_sources.insert("description".into(), "manual".into());
    md.genres = vec!["Old".into()];
    md.field_sources.insert("genres".into(), "steam".into());
    md.fetched_at = Some("2020-01-01T00:00:00.000Z".into());
    md
}

fn put(paths: &DataPaths, md: &CollectionGameMetadata) {
    json_store::update::<MetadataFile, _>(&paths.metadata(), |f| {
        f.games.insert(format!("{}:{}", md.runner, md.app_name), md.clone());
        Ok(())
    })
    .unwrap();
}

fn get(svc: &MetadataService, app: &str) -> Option<CollectionGameMetadata> {
    svc.get_game_metadata("sideload", app).unwrap()
}

fn changed(r: &GameResult) -> Vec<&str> {
    r.changes.iter().map(|c| c.field.as_str()).collect()
}

struct Setup {
    _dir: tempfile::TempDir,
    paths: DataPaths,
    _server: Server,
    svc: Arc<MetadataService>,
}

fn setup_with(delay: Duration) -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let server = mock(delay);
    let paths = make_root(dir.path(), &server.base);
    let svc = Arc::new(MetadataService::with_endpoints(paths.clone(), server.endpoints()));
    svc.set_source_option("steam", "byName", heronite_metadata::sources::OptionValue::Switch(false)).unwrap();
    Setup { _dir: dir, paths, _server: server, svc }
}

fn setup() -> Setup {
    setup_with(Duration::ZERO)
}

fn run(svc: &MetadataService, args: BulkArgs) -> BulkProgress {
    svc.run_bulk_metadata(&args, &|_| {})
}

#[test]
fn each_mode_on_empty_source_filled_and_hand_edited_fields() {
    let s = setup();
    let mode = |m: UpdateMode| {
        put(&s.paths, &mixed_portal());
        let done = run(&s.svc, BulkArgs::update(vec![portal()], m, None, None));
        assert_eq!(done.results.len(), 1);
        (done.results[0].clone(), get(&s.svc, "steam_620").unwrap())
    };

    let (r, md) = mode(UpdateMode::Fill);
    assert_eq!(r.outcome, GameOutcome::Updated);
    assert_eq!((md.description.as_deref(), md.field_sources["description"].as_str()), (Some("hand text"), "manual"));
    assert_eq!((md.genres.as_slice(), md.field_sources["genres"].as_str()), (["Old".to_string()].as_slice(), "steam"));
    assert_eq!(md.field_sources["releaseDate"], "igdb");
    let fields = changed(&r);
    assert!(fields.contains(&"releaseDate") && !fields.contains(&"description") && !fields.contains(&"genres"), "{fields:?}");
    assert!(r.changes.iter().all(|c| !c.source.is_empty()));

    let (r, md) = mode(UpdateMode::Refresh);
    assert_eq!(md.description.as_deref(), Some("hand text"));
    assert_ne!(md.genres, ["Old"]);
    assert_eq!(md.field_sources["genres"], "igdb");
    assert!(changed(&r).contains(&"genres") && !changed(&r).contains(&"description"));

    let (r, md) = mode(UpdateMode::Replace);
    assert_ne!(md.description.as_deref(), Some("hand text"));
    assert_eq!(md.field_sources["description"], "igdb");
    assert!(changed(&r).contains(&"description"));
    let change = r.changes.iter().find(|c| c.field == "description").unwrap();
    assert_eq!(change.source, "igdb");
}

/// #669: "Replace everything" empties what came from a source that is off, that the user
/// unlinked or that found another game. It keeps a hand edit no source replaces, and what a
/// source gave that finds the same game without it, does not find it or waits for its key.
/// "Refresh" keeps all of it.
#[test]
fn replace_empties_only_what_came_from_a_source_that_is_off_or_of_another_game() {
    let s = setup();
    s.svc.set_source_enabled("igdb", false).unwrap();
    s.svc.set_source_enabled("launchbox", false).unwrap();
    let fields = ["themes", "publishers", "gameModes", "series", "logo"];
    let job = |mode: UpdateMode, sources: [&str; 5], edit: &dyn Fn(&mut CollectionGameMetadata)| {
        let mut md = mixed_portal();
        md.themes = vec!["Mine".into()];
        md.publishers = Vec::new();
        md.game_modes = vec!["Co-op".into()];
        md.series = Some("The Bridge Curse".into());
        md.logo_url = Some("https://example.invalid/the-bridge-curse-2.png".into());
        md.field_sources.extend(fields.iter().zip(sources).map(|(f, s)| (f.to_string(), s.to_string())));
        edit(&mut md);
        put(&s.paths, &md);
        let done = run(&s.svc, BulkArgs::update(vec![portal()], mode, None, None));
        let r = &done.results[0];
        assert!(r.changes.iter().all(|c| c.emptied == c.source.is_empty()));
        let emptied: Vec<String> = r.changes.iter().filter(|c| c.emptied).map(|c| c.field.clone()).collect();
        (emptied, get(&s.svc, "steam_620").unwrap())
    };

    let off = ["manual", "", "gamedb", "igdb", "launchbox"];
    let (emptied, md) = job(UpdateMode::Replace, off, &|_| {});
    assert_eq!(emptied, ["gameModes", "series", "logo"]);
    assert!(md.game_modes.is_empty() && md.series.is_none() && md.logo_url.is_none());
    assert!(["gameModes", "series", "logo"].iter().all(|f| !md.field_sources.contains_key(*f)));
    assert_eq!((md.themes.as_slice(), md.field_sources["themes"].as_str()), (["Mine".to_string()].as_slice(), "manual"));
    assert_eq!((md.field_sources["description"].as_str(), md.publishers.is_empty()), ("steam", false), "what a source has is still taken");

    let (emptied, md) = job(UpdateMode::Refresh, off, &|_| {});
    assert_eq!((emptied.len(), md.series.as_deref(), md.logo_url.is_some()), (0, Some("The Bridge Curse"), true));

    // Steam finds the same game without a series, Lutris does not find it, SteamGridDB waits for
    // its key, and nothing is known of an extension that was removed.
    let silent = ["removed-ext", "", "lutris", "steam", "steamgriddb"];
    let (emptied, md) = job(UpdateMode::Replace, silent, &|_| {});
    assert_eq!(emptied, [""; 0]);
    assert_eq!((md.series.as_deref(), md.field_sources["series"].as_str()), (Some("The Bridge Curse"), "steam"));
    assert_eq!(job(UpdateMode::Replace, silent, &|md| record::unlink(md, "lutris")).0, ["gameModes"], "unlinked by the user");

    s.svc.set_source_enabled("launchbox", true).unwrap();
    let launchbox = ["manual", "", "steam", "steam", "launchbox"];
    assert_eq!(job(UpdateMode::Replace, launchbox, &|_| {}).0, ["logo"], "its option for PC games is off");
}

/// The Steam store's portrait of a game goes with the covers Steam gave: the tile would show it
/// while the results say the cover is gone.
#[test]
fn replace_takes_the_steam_portrait_away_as_it_does_the_covers_from_steam() {
    let s = setup();
    s.svc.set_source_enabled("store", false).unwrap();
    for source in ["igdb", "lutris"] {
        s.svc.set_source_field_enabled(source, "cover", false).unwrap();
    }
    let portrait = json!({ "appId": "620", "url": "https://shared.example/library_capsule_2x.jpg" });
    let job = |mode: UpdateMode, edit: &dyn Fn(&mut CollectionGameMetadata)| {
        let mut md = mixed_portal();
        md.cover_url = Some(steam_library_cover("620"));
        md.field_sources.insert("cover".into(), "steam".into());
        md.extra.insert(STEAM_CAPSULE_KEY.into(), portrait.clone());
        edit(&mut md);
        put(&s.paths, &md);
        let done = run(&s.svc, BulkArgs::update(vec![portal()], mode, None, None));
        let emptied = done.results[0].changes.iter().any(|c| c.field == "cover" && c.emptied);
        (emptied, get(&s.svc, "steam_620").unwrap().extra.get(STEAM_CAPSULE_KEY).cloned())
    };
    let kept = (false, Some(portrait.clone()));
    assert_eq!(job(UpdateMode::Replace, &|_| {}), kept, "Steam is on");

    s.svc.set_source_enabled("steam", false).unwrap();
    assert_eq!(job(UpdateMode::Refresh, &|_| {}), kept);
    assert_eq!(job(UpdateMode::Replace, &|md| record::set_locked(md, "cover", true)), kept);
    assert_eq!(job(UpdateMode::Replace, &|_| {}), (true, None));
    s.svc.undo_bulk_metadata().unwrap().unwrap();
    assert_eq!(get(&s.svc, "steam_620").unwrap().extra.get(STEAM_CAPSULE_KEY), Some(&portrait));

    s.svc.set_source_enabled("steam", true).unwrap();
    s.svc.set_source_field_enabled("steam", "cover", false).unwrap();
    assert_eq!(job(UpdateMode::Replace, &|_| {}), (true, None), "Steam's covers alone are off");
    assert_eq!(s.svc.fill_steam_capsules_while(&|| false).unwrap(), 0);
    let entry = get(&s.svc, "steam_620").unwrap().extra.get(STEAM_CAPSULE_KEY).cloned();
    assert_eq!(entry.as_ref().and_then(|e| e.get("url")), None, "the cover is not asked for again");
}

/// A tool listed with the games may share the name of a game (Vortex).
#[test]
fn software_tools_are_in_no_bulk_job() {
    let s = setup();
    let mut tool = String::new();
    SoftwareFile::update(&s.paths, |f| {
        tool = f.add("Vortex", Launch { target: "vortex".into(), ..Default::default() });
        f.in_library = true;
    })
    .unwrap();
    sync_library(&s.paths, |_| None).unwrap();
    for app in ["plain", tool.as_str()] {
        let mut md: CollectionGameMetadata = serde_json::from_value(json!({"appName": app, "runner": "sideload"})).unwrap();
        md.description = Some("text".into());
        put(&s.paths, &md);
    }

    let lib = Library::load(&s.paths).unwrap();
    assert!(lib.games.iter().any(|g| g.app_name == tool));
    let mut items: Vec<String> = lib.games.iter().filter_map(|g| BulkItem::of(g)).map(|i| i.app_name).collect();
    items.sort();
    assert_eq!(items, ["bridge", "g3", "g4", "plain", "steam_620"]);
    let lack: Vec<String> = s.svc.family_lack(CoverFamily::Square, None).unwrap().games.into_iter().map(|i| i.app_name).collect();
    assert_eq!(lack, ["plain"]);
}

/// #669: IGDB was guessed to have "The Bridge" as "The Bridge Curse 2: The Extrication", and
/// every update asked for that game by its id. "Replace everything" finds the game again.
#[test]
fn replace_finds_a_game_guessed_by_another_name_again() {
    #[derive(PartialEq)]
    enum Link {
        Guessed,
        Chosen,
        Unknown,
    }
    const WRONG: &str = "The Bridge Curse 2: The Extrication";
    let row = |id: i64, name: &str| json!({"id": id, "name": name, "slug": name, "first_release_date": 1_293_926_400, "summary": name});
    let after = |mode: UpdateMode, found: Option<Value>, link: Link| {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(move |req: &Req| match req.path() {
            "/twitch/oauth2/token" => Resp::json(json!({"access_token": "tok", "expires_in": 3600})),
            "/igdb/v4/games" if req.body.contains("where id = 99;") => Resp::json(json!([row(99, WRONG)])),
            "/igdb/v4/games" if req.body.starts_with("search") => found.clone().map_or(Resp::status(429), Resp::json),
            "/igdb/v4/games" => Resp::json(json!([])),
            _ => Resp::status(404),
        });
        let paths = make_root(dir.path(), &server.base);
        let svc = MetadataService::with_endpoints(paths.clone(), server.endpoints());
        let mut md: CollectionGameMetadata = serde_json::from_value(json!({"appName": "bridge", "runner": "sideload"})).unwrap();
        let guess = record::SourceMatch {
            id: "99".into(),
            title: Some(WRONG.into()),
            matched_by: Some(MatchedBy::FuzzyTitle),
            pinned: link == Link::Chosen,
            ..Default::default()
        };
        if link != Link::Unknown {
            record::set_source_match(&mut md, "igdb", guess, None);
            md.title = Some(WRONG.into());
            md.steam_app_id = Some("1957990".into());
        }
        md.websites = vec!["https://example.invalid/curse".into()];
        md.description = Some("The wrong game".into());
        md.series = Some("The Bridge Curse".into());
        md.field_sources = [("description", "igdb"), ("series", "igdb")].map(|(f, s)| (f.to_string(), s.to_string())).into_iter().collect();
        put(&paths, &md);
        let game = item("bridge", "The Bridge", None);
        let done = run(&svc, BulkArgs::update(vec![game], mode, None, None));
        let now = get(&svc, "bridge").unwrap();
        svc.undo_bulk_metadata().unwrap();
        assert_eq!(
            serde_json::to_value(get(&svc, "bridge").unwrap()).unwrap(),
            serde_json::to_value(&md).unwrap(),
            "undo puts it all back"
        );
        (done.results[0].outcome.clone(), now)
    };
    let igdb = |md: &CollectionGameMetadata| record::source_match(md, "igdb").map(|m| m.id);
    let text = |md: &CollectionGameMetadata| (md.description.clone(), md.series.clone());
    let kept = (Some(WRONG.to_string()), Some("The Bridge Curse".to_string()));

    let (_, md) = after(UpdateMode::Replace, Some(json!([row(1, "The Bridge")])), Link::Guessed);
    assert_eq!((igdb(&md).as_deref(), text(&md)), (Some("1"), (Some("The Bridge".into()), None)));
    assert_eq!((md.title.as_deref(), md.steam_app_id, md.websites.len()), (Some("The Bridge"), None, 0));

    // The search finds the wrong one again, which the title rule refuses now: its link goes too.
    let (outcome, md) = after(UpdateMode::Replace, Some(json!([row(99, WRONG)])), Link::Guessed);
    assert_eq!((outcome, igdb(&md), text(&md)), (GameOutcome::Updated, None, (None, None)));
    assert_eq!(text(&after(UpdateMode::Replace, Some(json!([row(99, WRONG)])), Link::Unknown).1), (None, None));

    // A busy IGDB (429) and "not found" say nothing, a game the user chose is theirs, and
    // "Refresh" does not look again.
    for silent in [None, Some(json!([]))] {
        let (_, md) = after(UpdateMode::Replace, silent, Link::Guessed);
        assert_eq!((igdb(&md).as_deref(), md.description.as_deref()), (Some("99"), Some("The wrong game")));
        assert_eq!(md.series, kept.1);
    }
    let (_, md) = after(UpdateMode::Replace, Some(json!([row(1, "The Bridge")])), Link::Chosen);
    assert_eq!((igdb(&md).as_deref(), text(&md)), (Some("99"), kept.clone()));
    let (_, md) = after(UpdateMode::Refresh, Some(json!([row(1, "The Bridge")])), Link::Guessed);
    assert_eq!((igdb(&md).as_deref(), text(&md)), (Some("99"), kept));
}

/// #669: "Replace everything" keeps what a busy Steam (429) gave, and a game with no change says
/// so when a source could not be reached.
#[test]
fn replace_keeps_what_a_source_that_fails_gave() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(|req: &Req| match req.path() {
        "/steam/api/appdetails" => Resp::status(429),
        p if p.starts_with("/img/") => Resp::image(png()),
        _ => Resp::status(404),
    });
    let paths = make_root(dir.path(), &server.base);
    let endpoints = http::Endpoints { lutris: "http://127.0.0.1:1".into(), ..server.endpoints() };
    let svc = MetadataService::with_endpoints(paths.clone(), endpoints);
    svc.set_source_enabled("igdb", false).unwrap();
    put(&paths, &mixed_portal());

    let job = || run(&svc, BulkArgs::update(vec![portal()], UpdateMode::Replace, None, None)).results[0].outcome.clone();
    job();
    assert_eq!(job(), GameOutcome::NoChange(NoChangeReason::SourceMissed));
    let md = get(&svc, "steam_620").unwrap();
    assert_eq!((md.genres.as_slice(), md.field_sources["genres"].as_str()), (["Old".to_string()].as_slice(), "steam"));
    assert_eq!(md.description.as_deref(), Some("hand text"));
}

/// A server that refuses one title, or every one for a while, does not hold back the idle fill:
/// the games still get what the other sources have, the store's own record here.
#[test]
fn a_busy_source_does_not_stop_the_idle_fill() {
    for (status, title) in [(429, "/lutris"), (500, "Plain")] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(move |req: &Req| match req.path() {
            "/lutris/api/games" if req.target.contains(title) => Resp::status(status),
            "/lutris/api/games" => Resp::json(json!({"results": []})),
            _ => Resp::status(404),
        });
        let paths = make_root(dir.path(), &server.base);
        let svc = MetadataService::with_endpoints(paths, server.endpoints());
        svc.set_source_enabled("igdb", false).unwrap();
        svc.set_source_enabled("steam", false).unwrap();
        svc.refresh_missing_collection_metadata().unwrap();
        for app in ["steam_620", "plain", "g3", "g4", "bridge"] {
            assert!(get(&svc, app).is_some_and(|md| md.fetched_at.is_some()), "{app} with {status}");
        }
    }
}

#[test]
fn undo_after_replace_and_after_a_later_hand_edit() {
    let s = setup();
    put(&s.paths, &mixed_portal());
    run(&s.svc, BulkArgs::update(vec![portal()], UpdateMode::Replace, None, None));
    assert_ne!(get(&s.svc, "steam_620").unwrap().description.as_deref(), Some("hand text"));
    s.svc.undo_bulk_metadata().unwrap().unwrap();
    let md = get(&s.svc, "steam_620").unwrap();
    assert_eq!((md.description.as_deref(), md.field_sources["description"].as_str()), (Some("hand text"), "manual"));
    assert_eq!(serde_json::to_value(&md).unwrap(), serde_json::to_value(mixed_portal()).unwrap());

    run(&s.svc, BulkArgs::update(vec![portal(), plain()], UpdateMode::Replace, None, None));
    let job_platforms = get(&s.svc, "steam_620").unwrap().platforms;
    assert!(!job_platforms.is_empty());
    s.svc
        .update_game_details(&DetailsPatch {
            app_name: "steam_620".into(),
            runner: "sideload".into(),
            genres: Some(vec!["Mine".into()]),
            notes: Some("later".into()),
            ..Default::default()
        })
        .unwrap();
    s.svc
        .update_game_details(&DetailsPatch {
            app_name: "plain".into(),
            runner: "sideload".into(),
            notes: Some("n".into()),
            ..Default::default()
        })
        .unwrap();
    let report = s.svc.undo_bulk_metadata().unwrap().unwrap();
    assert!(report.kept >= 1);
    let md = get(&s.svc, "steam_620").unwrap();
    assert_eq!((md.genres.as_slice(), md.field_sources["genres"].as_str()), (["Mine".to_string()].as_slice(), "manual"));
    assert_eq!(md.notes.as_deref(), Some("later"));
    assert_eq!(md.description.as_deref(), Some("hand text"));
    assert!(md.platforms.is_empty() && !md.field_sources.contains_key("platforms"));
    let plain_md = get(&s.svc, "plain").unwrap();
    assert_eq!(plain_md.notes.as_deref(), Some("n"));
    assert!(plain_md.description.is_none() && plain_md.fetched_at.is_none() && plain_md.field_sources.is_empty());
}

#[test]
fn an_update_that_only_adds_languages_says_so_and_can_be_undone() {
    let s = setup();
    let update = || {
        let done = run(&s.svc, BulkArgs::update(vec![portal()], UpdateMode::Refresh, None, None));
        (done.can_undo, done.results[0].clone())
    };
    update();
    let mut md = get(&s.svc, "steam_620").unwrap();
    assert!(md.supported_languages.take().is_some());
    put(&s.paths, &md);

    let (can_undo, r) = update();
    assert_eq!(r.outcome, GameOutcome::Updated);
    assert_eq!(r.changes, [FieldChange { field: "supportedLanguages".into(), source: "steam".into(), emptied: false }]);
    assert!(can_undo);
    s.svc.undo_bulk_metadata().unwrap().unwrap();
    assert!(get(&s.svc, "steam_620").unwrap().supported_languages.is_none());

    update();
    assert_eq!(update().1.outcome, GameOutcome::NoChange(NoChangeReason::NothingNew));
}

#[test]
fn filling_adds_missing_languages_and_keeps_those_there_are() {
    use heronite_data::models::{SupportedLanguage, SupportedLanguages};
    let s = setup();
    let mine = SupportedLanguages { known: vec![SupportedLanguage { id: "welsh".into(), full_audio: false }], incomplete: false };
    let job = |mode: UpdateMode, steam_id: &str, languages: Option<&SupportedLanguages>| {
        let mut md = mixed_portal();
        md.steam_app_id = Some(steam_id.into());
        md.supported_languages = languages.cloned();
        put(&s.paths, &md);
        let done = run(&s.svc, BulkArgs::update(vec![portal()], mode, Some(vec!["releaseDate".into()]), None));
        let told = changed(&done.results[0]).contains(&"supportedLanguages");
        (get(&s.svc, "steam_620").unwrap().supported_languages.unwrap(), told)
    };
    assert_eq!(job(UpdateMode::Fill, "620", Some(&mine)), (mine.clone(), false));
    let (read, told) = job(UpdateMode::Fill, "620", None);
    assert!(read != mine && told);
    assert_eq!(job(UpdateMode::Fill, "7", Some(&mine)), (read.clone(), true), "of another Steam game");
    assert_eq!(job(UpdateMode::Refresh, "620", Some(&mine)), (read, true));
}

#[test]
fn undo_puts_back_replaced_pictures_and_removes_new_ones() {
    let s = setup();
    let art = s.paths.metadata_art_dir();
    fs::create_dir_all(art.join("sideload_steam_620")).unwrap();
    let old = b"old picture, not a real png at all".to_vec();
    fs::write(art.join("sideload_steam_620/cover.png"), &old).unwrap();
    let mut md = mixed_portal();
    md.cover_url = Some("localart://metadata-art/sideload_steam_620/cover.png".into());
    md.field_sources.insert("cover".into(), "store".into());
    put(&s.paths, &md);
    let other = art.join("sideload_steam_620/notes.txt");
    fs::write(&other, b"not the job's").unwrap();

    let args = BulkArgs {
        download_images: Some(true),
        ..BulkArgs::update(vec![portal(), plain()], UpdateMode::Replace, Some(vec!["cover".into()]), Some(vec!["store".into()]))
    };
    let done = run(&s.svc, args);
    assert_eq!(fs::read(art.join("sideload_steam_620/cover.png")).unwrap(), png());
    assert_eq!(get(&s.svc, "plain").unwrap().cover_url.as_deref(), Some("localart://metadata-art/sideload_plain/cover.png"));
    assert_eq!(changed(&done.results[1]), ["cover"]);

    let report = s.svc.undo_bulk_metadata().unwrap().unwrap();
    assert_eq!((report.files_restored, report.files_removed), (1, 1));
    assert_eq!(fs::read(art.join("sideload_steam_620/cover.png")).unwrap(), old);
    assert!(other.exists(), "a file the job did not create stays");
    assert!(!art.join("sideload_plain").exists());
    assert!(!s.paths.metadata_undo_dir().exists());
}

fn recorder() -> (Arc<Mutex<Vec<BulkProgress>>>, impl Fn(&BulkProgress) + Send + Sync + 'static) {
    let events = Arc::new(Mutex::new(Vec::new()));
    let e = events.clone();
    (events, move |p: &BulkProgress| e.lock().push(p.clone()))
}

fn wait_idle(svc: &MetadataService) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while (svc.bulk_progress().is_running() || !svc.bulk_progress().queued.is_empty()) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    std::thread::sleep(Duration::from_millis(50));
}

fn last_done(events: &Mutex<Vec<BulkProgress>>) -> Option<BulkProgress> {
    events.lock().iter().rev().find(|p| p.state == BulkState::Done).cloned()
}

#[test]
fn stop_ends_the_running_job_and_clear_drops_the_waiting_ones() {
    let s = setup_with(Duration::from_millis(60));
    let games = vec![plain(), item("g3", "Third Game", None), item("g4", "Fourth Game", None)];
    let (a_events, a) = recorder();
    let (b_events, b) = recorder();
    s.svc.start_bulk_metadata(BulkArgs::fill_missing(games.clone()), a);
    s.svc.start_bulk_metadata(BulkArgs::fill_missing(vec![ghost()]), b);
    while s.svc.bulk_progress().current_title.is_none() {
        std::thread::sleep(Duration::from_millis(5));
    }
    let stopping = s.svc.cancel_bulk_metadata(&|_| {});
    assert_eq!(stopping.state, BulkState::Cancelling);
    wait_idle(&s.svc);
    let a_done = last_done(&a_events).unwrap();
    assert_eq!(a_done.results.len(), 3, "every game is listed");
    let stopped = a_done.results.iter().filter(|r| r.outcome == GameOutcome::Skipped(SkipReason::Stopped)).count();
    assert!(stopped >= 1, "{:?}", a_done.results);
    assert_eq!(a_done.tally().stopped, stopped);
    assert_eq!(a_done.processed, 3 - stopped);
    assert!(last_done(&b_events).is_some(), "the waiting job still ran");

    let (c_events, c) = recorder();
    let (d_events, d) = recorder();
    let (e_events, e) = recorder();
    s.svc.start_bulk_metadata(BulkArgs::fill_missing(vec![item("g3", "Third Game", None)]), c);
    s.svc.start_bulk_metadata(BulkArgs::fill_missing(vec![item("g4", "Fourth Game", None)]), d);
    s.svc.start_bulk_metadata(BulkArgs::fill_missing(vec![plain()]), e);
    assert_eq!(s.svc.bulk_progress().queued.len(), 2);
    let cleared = s.svc.clear_bulk_queue(&|_| {});
    assert!(cleared.queued.is_empty());
    wait_idle(&s.svc);
    assert!(last_done(&c_events).is_some());
    assert!(last_done(&d_events).is_none() && last_done(&e_events).is_none());
}
