use std::fs;
use std::path::Path;

use crate::common::{fallback, fixture, Req, Resp, Server};
use heronite_data::json_store;
use heronite_data::models::{CollectionGameMetadata, MetadataFile};
use heronite_data::paths::DataPaths;
use heronite_metadata::record;
use heronite_metadata::service::{Resolution, Resolved};
use heronite_metadata::*;
use indexmap::IndexMap;
use serde_json::{json, Value};

fn igdb_row(id: i64, name: &str, year: i32) -> Value {
    let ts = chrono::NaiveDate::from_ymd_opt(year, 1, 2).unwrap().and_hms_opt(0, 0, 0).unwrap().and_utc().timestamp();
    json!({"id": id, "name": name, "slug": name.to_lowercase().replace(' ', "-"), "first_release_date": ts,
           "summary": format!("About {name}."), "genres": [{"name": "Action"}], "cover": {"image_id": format!("co{id}")},
           "platforms": [{"name": "PC (Microsoft Windows)"}]})
}

fn quoted(body: &str) -> String {
    body.split('"').nth(1).unwrap_or_default().to_owned()
}

fn steam_body(req: &Req) -> Resp {
    let id = req.query("appids").unwrap_or_default();
    let all: Value = serde_json::from_str(&fixture("steam_appdetails_400.json")).unwrap();
    Resp::json(json!({ id: all["400"].clone() }))
}

fn mock() -> Server {
    Server::start(|req| match req.path() {
        "/twitch/oauth2/token" => Resp::json(json!({"access_token": "tok", "expires_in": 3600})),
        "/igdb/v4/games" => {
            let body = req.body.as_str();
            if body.contains("where external_games.uid") {
                return if body.contains("\"620\"") { Resp::raw_json(fixture("igdb_game_steam_620.json")) } else { Resp::json(json!([])) };
            }
            if let Some(id) = body.split("where id = ").nth(1) {
                let id: i64 = id.trim_end_matches(|c: char| !c.is_ascii_digit()).split(';').next().unwrap().trim().parse().unwrap_or(0);
                return Resp::json(match id {
                    72 => serde_json::from_str::<Value>(&fixture("igdb_game_steam_620.json")).unwrap(),
                    500 => json!([igdb_row(500, "Hollow Knight: Silksong", 2025)]),
                    501 => json!([igdb_row(501, "Hollow Knight", 2017)]),
                    4242 => json!([igdb_row(4242, "Hollow Knight: Voidheart Edition", 2018)]),
                    600 => json!([igdb_row(600, "Doom Eternal", 2020)]),
                    _ => json!([]),
                });
            }
            Resp::json(match quoted(body).as_str() {
                "Portal 2" if body.contains("platforms.name;") => {
                    serde_json::from_str::<Value>(&fixture("igdb_search_portal2.json")).unwrap()
                }
                "Hollow Knight" => json!([igdb_row(500, "Hollow Knight: Silksong", 2025)]),
                "Doom" => json!([igdb_row(600, "Doom Eternal", 2020)]),
                "Witcher 3" => json!([igdb_row(700, "The Witcher 3: Wild Hunt", 2015)]),
                _ => json!([]),
            })
        }
        "/steam/api/appdetails" => steam_body(req),
        "/steam/api/storesearch/" => Resp::raw_json(fixture("steam_storesearch_portal.json")),
        "/lutris/api/games" => Resp::json(match req.query("search").as_deref() {
            Some("Doom") => json!({"results": [{"name": "Doom 64", "slug": "doom-64", "year": 1997}]}),
            Some("Witcher 3") => json!({"results": [{"name": "The Witcher 3: Wild Hunt", "slug": "the-witcher-3", "year": 2015}]}),
            Some("Portal 2") => serde_json::from_str::<Value>(&fixture("lutris_search_portal.json")).unwrap(),
            _ => json!({"results": []}),
        }),
        "/lutris/api/games/doom-64" => {
            Resp::json(json!({"name": "Doom 64", "slug": "doom-64", "year": 1997, "genres": [{"name": "Shooter"}]}))
        }
        "/lutris/api/games/the-witcher-3" => {
            Resp::json(json!({"name": "The Witcher 3: Wild Hunt", "slug": "the-witcher-3", "year": 2015, "genres": [{"name": "RPG"}]}))
        }
        "/lutris/api/games/portal" => Resp::raw_json(fixture("lutris_detail_portal.json")),
        _ => Resp::status(404),
    })
}

const GAMES: [(&str, &str, Option<&str>); 5] = [
    ("steam_620", "Portal 2", Some("620")),
    ("hk", "Hollow Knight", None),
    ("doom", "Doom", None),
    ("w3", "Witcher 3", None),
    ("ghost", "Ghost Game", None),
];

fn make_root(dir: &Path) -> DataPaths {
    let paths = DataPaths::at(dir);
    let w = |p: std::path::PathBuf, v: Value| {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        json_store::write(&p, &v).unwrap();
    };
    w(
        paths.sideload_library(),
        json!({"games": [{"runner": "sideload", "app_name": "steam_620", "title": "Portal 2", "is_installed": false, "install": {}}]}),
    );
    let overlay: serde_json::Map<String, Value> = GAMES
        .iter()
        .map(|(app, title, steam)| {
            (
                app.to_string(),
                json!({"appName": app, "runner": "sideload", "title": title, "steamAppId": steam,
                                     "playniteId": "", "source": "manual", "launchKind": "executable"}),
            )
        })
        .collect();
    w(paths.local_meta(), json!({ "games": overlay }));
    w(
        paths.collection_settings(),
        json!({"metadata": {"igdbClientId": "id", "igdbClientSecret": "secret", "downloadImages": false,
                            "autoFillMissing": true, "steamTags": false, "fieldPriority": {}}}),
    );
    paths
}

fn item(app: &str) -> BulkItem {
    let (app, title, steam) = GAMES.iter().find(|g| g.0 == app).unwrap();
    BulkItem { app_name: app.to_string(), runner: "sideload".into(), title: title.to_string(), steam_app_id: steam.map(Into::into) }
}

struct Setup {
    _dir: tempfile::TempDir,
    paths: DataPaths,
    server: Server,
    svc: MetadataService,
}

fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let server = mock();
    let paths = make_root(dir.path());
    let svc = MetadataService::with_endpoints(paths.clone(), server.endpoints());
    svc.add_source(fallback()).unwrap();
    Setup { _dir: dir, paths, server, svc }
}

fn get(svc: &MetadataService, app: &str) -> Option<CollectionGameMetadata> {
    svc.get_game_metadata("sideload", app).unwrap()
}

fn put(paths: &DataPaths, md: &CollectionGameMetadata) {
    json_store::update::<MetadataFile, _>(&paths.metadata(), |f| {
        f.games.insert(format!("{}:{}", md.runner, md.app_name), md.clone());
        Ok(())
    })
    .unwrap();
}

fn run(svc: &MetadataService, args: BulkArgs) -> BulkProgress {
    svc.run_bulk_metadata(&args, &|_| {})
}

fn outcomes(p: &BulkProgress) -> Vec<(String, GameOutcome)> {
    p.results.iter().map(|r| (r.app_name.clone(), r.outcome.clone())).collect()
}

fn queued(svc: &MetadataService) -> Vec<String> {
    svc.review_queue().into_iter().map(|i| i.app_name).collect()
}

fn igdb_search(server: &Server, title: &str) -> usize {
    server.count(|r| r.path() == "/igdb/v4/games" && r.body.starts_with(&format!("search \"{title}\"")))
}

#[test]
fn a_job_saves_the_sure_queues_the_unsure_and_marks_the_missing() {
    let s = setup();
    let games: Vec<BulkItem> = GAMES.iter().map(|g| item(g.0)).collect();
    let revision = s.svc.review_revision();
    let done = run(&s.svc, BulkArgs::fill_missing(games));
    let ok = |a: &str| (a.to_string(), GameOutcome::Updated);
    assert_eq!(
        outcomes(&done),
        [
            ok("steam_620"),
            ("hk".into(), GameOutcome::ToReview(ReviewReason::LoneGuess)),
            ("doom".into(), GameOutcome::ToReview(ReviewReason::SourcesDisagree)),
            ok("w3"),
            ("ghost".into(), GameOutcome::NotFound),
        ]
    );
    let t = done.tally();
    assert_eq!((t.updated, t.to_review, t.not_found), (2, 2, 1));
    assert_eq!((done.updated, done.skipped, done.failed), (2, 2, 1), "the older counters: queued games were not saved");
    assert!(s.svc.review_revision() > revision);

    assert!(get(&s.svc, "hk").is_none() && get(&s.svc, "doom").is_none());
    assert_eq!(queued(&s.svc), ["hk", "doom"]);
    let hk = s.svc.review_entry("sideload:hk").unwrap();
    assert_eq!((hk.title.as_str(), hk.reason), ("Hollow Knight", ReviewReason::LoneGuess));
    let hit = &hk.hits[0];
    assert_eq!((hit.source.as_str(), hit.id.as_deref(), hit.title.as_deref()), ("igdb", Some("500"), Some("Hollow Knight: Silksong")));
    assert_eq!(
        (hit.year, hit.platform.as_deref(), hit.matched_by),
        (Some(2025), Some("PC (Microsoft Windows)"), Some(MatchedBy::FuzzyTitle))
    );
    assert!(hit.thumb_url.as_deref().is_some_and(|u| u.starts_with("https://images.igdb.com/")));
    let doom = s.svc.review_entry("sideload:doom").unwrap().choices();
    assert_eq!(doom.iter().map(|c| c.title.clone().unwrap()).collect::<Vec<_>>(), ["Doom Eternal", "Doom 64"]);
    assert_eq!(doom[1].picks(), [MatchPick { source: "lutris".into(), id: "doom-64".into() }]);
    let raw = json_store::read_value(&s.paths.metadata_review()).unwrap();
    assert_eq!(raw["games"]["sideload:hk"]["reason"], "loneGuess");
    assert_eq!(raw["games"]["sideload:doom"]["hits"][1]["matchedBy"], "fuzzyTitle");

    let w3 = get(&s.svc, "w3").unwrap();
    assert_eq!((w3.description.as_deref(), w3.lutris_slug.as_deref()), (Some("About The Witcher 3: Wild Hunt."), Some("the-witcher-3")));
    let m = record::source_match(&w3, "igdb").unwrap();
    assert_eq!((m.id.as_str(), m.year, m.matched_by, m.pinned), ("700", Some(2015), Some(MatchedBy::FuzzyTitle), false));
    let portal = get(&s.svc, "steam_620").unwrap();
    assert_eq!(record::source_match(&portal, "igdb").unwrap().matched_by, Some(MatchedBy::SteamId));

    let report = s.svc.undo_bulk_metadata().unwrap().unwrap();
    assert_eq!((report.games, report.reviews), (3, 2));
    assert!(queued(&s.svc).is_empty());
    assert!(get(&s.svc, "w3").is_none());
}

fn record_for(app: &str) -> CollectionGameMetadata {
    serde_json::from_value(json!({"appName": app, "runner": "sideload"})).unwrap()
}

fn args(app: &str, title: &str) -> MetadataApplyArgs {
    MetadataApplyArgs { app_name: app.into(), runner: "sideload".into(), title: title.into(), ..Default::default() }
}

#[test]
fn in_no_source_stops_the_automatic_paths_until_the_title_changes() {
    let s = setup();
    assert_eq!(s.svc.refresh_missing_collection_metadata().unwrap(), 2);
    assert_eq!(queued(&s.svc), ["hk", "doom"]);
    assert!(get(&s.svc, "ghost").unwrap().fetch_error.is_some());
    let searches = igdb_search(&s.server, "Hollow Knight");
    assert_eq!(s.svc.refresh_missing_collection_metadata().unwrap(), 0);
    assert_eq!(igdb_search(&s.server, "Hollow Knight"), searches);

    assert!(matches!(s.svc.resolve_review(&item("hk"), &Resolution::Skip).unwrap(), Resolved::Skipped));
    assert_eq!(queued(&s.svc), ["hk", "doom"]);

    assert!(matches!(s.svc.resolve_review(&item("hk"), &Resolution::InNoSource).unwrap(), Resolved::InNoSource));
    assert_eq!(queued(&s.svc), ["doom"]);
    let all: Vec<BulkItem> = GAMES.iter().map(|g| item(g.0)).collect();
    let a = s.svc.attention(&all).unwrap();
    assert_eq!(a.in_no_source.iter().collect::<Vec<_>>(), ["sideload:hk"]);
    assert!(!a.without_match().contains("sideload:hk"));
    assert_eq!(a.to_review.iter().collect::<Vec<_>>(), ["sideload:doom"]);

    let done = run(&s.svc, BulkArgs::update(vec![item("hk")], UpdateMode::Replace, None, None));
    assert_eq!(done.results[0].outcome, GameOutcome::Skipped(SkipReason::InNoSource));
    let raw = json_store::read_value(&s.paths.metadata()).unwrap();
    assert_eq!(raw["games"]["sideload:hk"]["noMatch"]["title"], "Hollow Knight");
    json_store::update_value(&s.paths.metadata(), |v| {
        v["games"]["sideload:ghost"]["fetchedAt"] = json!("2020-01-01T00:00:00.000Z");
        Ok(())
    })
    .unwrap();
    s.svc.refresh_missing_collection_metadata().unwrap();
    assert_eq!(igdb_search(&s.server, "Hollow Knight"), searches);

    json_store::update_value(&s.paths.local_meta(), |v| {
        v["games"]["hk"]["title"] = json!("Hollow Knight Voidheart");
        Ok(())
    })
    .unwrap();
    s.svc.refresh_missing_collection_metadata().unwrap();
    assert_eq!(igdb_search(&s.server, "Hollow Knight Voidheart"), 1);
}

#[test]
fn a_locked_field_stays_in_every_mode_in_the_idle_fill_and_in_a_fetch() {
    let s = setup();
    let portal = || {
        let mut md = record_for("steam_620");
        md.title = Some("Portal 2".into());
        md.description = Some("mine".into());
        md.field_sources.insert("description".into(), "igdb".into());
        record::set_locked(&mut md, "description", true);
        record::set_locked(&mut md, "genres", true);
        md
    };
    for mode in [UpdateMode::Fill, UpdateMode::Refresh, UpdateMode::Replace] {
        put(&s.paths, &portal());
        let done = run(&s.svc, BulkArgs::update(vec![item("steam_620")], mode, None, None));
        assert_eq!(done.results[0].outcome, GameOutcome::Updated, "{mode:?}");
        assert!(done.results[0].changes.iter().all(|c| c.field != "description" && c.field != "genres"), "{mode:?}");
        let md = get(&s.svc, "steam_620").unwrap();
        assert_eq!((md.description.as_deref(), md.genres.len()), (Some("mine"), 0), "{mode:?}");
        assert_eq!(record::locked_fields(&md), ["description", "genres"]);
        assert!(md.release_date.is_some(), "{mode:?}");
    }
    put(&s.paths, &portal());
    let fields = Some(vec!["description".to_string(), "genres".to_string()]);
    let done = run(&s.svc, BulkArgs::update(vec![item("steam_620")], UpdateMode::Replace, fields, None));
    assert_eq!(done.results[0].outcome, GameOutcome::NoChange(NoChangeReason::Locked));

    let mut failed = record_for("w3");
    failed.fetch_error = Some("No metadata sources returned data".into());
    failed.fetched_at = Some("2020-01-01T00:00:00.000Z".into());
    record::set_locked(&mut failed, "description", true);
    put(&s.paths, &failed);
    s.svc.refresh_missing_collection_metadata().unwrap();
    let w3 = get(&s.svc, "w3").unwrap();
    assert!(w3.description.is_none() && !w3.genres.is_empty() && w3.fetch_error.is_none());

    put(&s.paths, &portal());
    let mut a = args("steam_620", "Portal 2");
    a.overwrite_existing = Some(true);
    a.preserve_manual = Some(false);
    let preview = s.svc.preview_game_metadata(&a).unwrap();
    assert_eq!(preview.locks, ["description", "genres"]);
    assert_eq!(preview.proposed.description.as_deref(), Some("mine"));
    a.field_picks = Some(IndexMap::from([("description".to_string(), "steam".to_string())]));
    let kept = s.svc.apply_preview(&preview, &a).unwrap();
    assert_eq!(kept.description.as_deref(), Some("mine"), "a pick does not open a lock by itself");
    a.locks = Some(IndexMap::from([("description".to_string(), false)]));
    let picked = s.svc.apply_preview(&preview, &a).unwrap();
    assert_ne!(picked.description.as_deref(), Some("mine"));
    assert_eq!(picked.field_sources["description"], "steam");
    assert_eq!(record::locked_fields(&picked), ["genres"]);
    let unlocked = s.svc.set_field_locks("sideload", "steam_620", &IndexMap::from([("genres".to_string(), false)])).unwrap().unwrap();
    assert!(record::locked_fields(&unlocked).is_empty() && !unlocked.extra.contains_key(record::LOCKED_FIELDS));
}
