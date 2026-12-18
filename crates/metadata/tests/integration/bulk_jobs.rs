use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::common::{fixture, png, Req, Resp, Server};
use heronite_data::json_store;
use heronite_data::models::{CollectionGameMetadata, MetadataFile};
use heronite_data::paths::DataPaths;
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
    w(paths.sideload_library(), json!({"games": [portal, plain, entry("g3", "Third Game"), entry("g4", "Fourth Game")]}));
    let overlay = |app: &str, title: &str, steam: Option<&str>| json!({"appName": app, "runner": "sideload", "title": title, "steamAppId": steam, "playniteId": "", "source": "manual", "launchKind": "executable"});
    w(
        paths.local_meta(),
        json!({"games": {
            "steam_620": overlay("steam_620", "Portal 2", Some("620")),
            "plain": overlay("plain", "Plain Game", None),
            "g3": overlay("g3", "Third Game", None),
            "g4": overlay("g4", "Fourth Game", None),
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
fn review_only_refresh_can_run_before_details_and_does_not_block_idle_fill() {
    let server = Server::start(|req| match req.path() {
        "/steam/api/appdetails" => steam_body(req),
        "/steamapi/IUserReviewsService/GetAppReviews/v1/" => {
            Resp::json(json!({"response":{"query_summary":{"total_positive":8,"total_reviews":10,"review_score_desc":"Very Positive"}}}))
        }
        _ => Resp::status(404),
    });
    let dir = tempfile::tempdir().unwrap();
    let paths = make_root(dir.path(), &server.base);
    let mut overlay = json_store::read_value(&paths.local_meta()).unwrap();
    overlay["games"].as_object_mut().unwrap().retain(|key, _| key == "steam_620");
    json_store::write(&paths.local_meta(), &overlay).unwrap();
    let svc = MetadataService::with_endpoints(paths, server.endpoints());
    let fields = Some(vec![heronite_data::reviews::COMMUNITY_RATINGS.to_owned()]);
    let done = run(&svc, BulkArgs::update(vec![portal()], UpdateMode::Refresh, fields, Some(vec!["steam".into()])));
    assert_eq!(done.updated, 1);
    let scored = get(&svc, "steam_620").unwrap();
    assert!(scored.community_ratings.contains_key(heronite_data::reviews::STEAM_REVIEWS_ALL_TIME));
    assert!(scored.description.is_none());
    assert!(scored.fetched_at.is_none());
    assert_eq!(svc.refresh_missing_collection_metadata().unwrap(), 1);
    assert!(get(&svc, "steam_620").unwrap().description.is_some());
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
