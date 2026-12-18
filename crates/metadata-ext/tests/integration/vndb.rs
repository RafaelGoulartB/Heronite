use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock};

use crate::support::{endpoints, example, fixture, Req, Resp, Server};
use heronite_data::json_store;
use heronite_data::paths::DataPaths;
use heronite_metadata::record;
use heronite_metadata::service::{is_offline, is_sent_to_review};
use heronite_metadata::sources::{SourceHealth, SourceStatus};
use heronite_metadata::*;
use heronite_metadata_ext::ExtensionsExt;
use serde_json::{json, Value};

const API: &str = "/api.vndb.org/kana/vn";

const GAMES: [(&str, &str, Option<&str>); 8] = [
    ("sg", "Steins;Gate", None),
    ("sgja", "シュタインズ・ゲート", None),
    ("clannad", "CLANNAD", None),
    ("saya", "The Song of Saya", None),
    ("steam_sg", "Steins;Gate", Some("412830")),
    ("fsn", "Fate/stay night", None),
    ("portal", "Portal", None),
    ("ms", "Midnight Seminar", None),
];

fn metadata_fixture(name: &str) -> String {
    fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../metadata/tests/fixtures").join(name)).unwrap()
}

fn written(id: &str) -> Option<Value> {
    let shot = |url: &str, w: u32, h: u32, sexual: f64, votes: u32| json!({"url": format!("https://t.vndb.org/sf/{url}.jpg"), "dims": [w, h], "sexual": sexual, "violence": 0, "votecount": votes});
    let tag = |name: &str, rating: f64, spoiler: u8, lie: bool, category: &str| json!({"name": name, "rating": rating, "spoiler": spoiler, "lie": lie, "category": category});
    Some(match id {
        "v1" => json!({
            "id": "v1", "title": "Codes", "released": "2012-03", "rating": 71.4,
            "description": "[b]Bold[/b] and [i]it[/i]. [spoiler]She dies.[/spoiler]Read [url=https://x.y/]more[/url].\n\n\n\n[From [url=/v17]VNDB[/url]]",
            "tags": [
                tag("Mystery", 2.5, 0, false, "cont"), tag("Twist", 2.9, 2, false, "cont"), tag("Fake", 2.9, 0, true, "cont"),
                tag("Sexual", 2.9, 0, false, "ero"), tag("ADV", 2.9, 0, false, "tech"), tag("Weak", 1.5, 0, false, "cont"),
                tag("Drama", 2.8, 0, false, "cont"),
            ],
            "screenshots": [shot("tall", 600, 900, 0.0, 9), shot("hot", 1280, 720, 1.8, 30), shot("ok", 1280, 720, 0.2, 12)],
        }),
        "v2" => json!({"id": "v2", "title": "Hot", "released": "TBA", "screenshots": [shot("hot2", 1280, 720, 1.8, 30)]}),
        "v3" => json!({"id": "v3", "title": "Tall", "released": "2012",
                       "image": {"url": "https://t.vndb.org/cv/03/3.jpg", "sexual": 0, "violence": 0, "votecount": 0},
                       "screenshots": [shot("tall3", 600, 900, 0.0, 9)]}),
        "v17" => json!({"id": "v17", "title": "Ever17 -the out of infinity-"}),
        _ => return None,
    })
}

static RECORDED: LazyLock<Vec<Value>> = LazyLock::new(|| {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut out: Vec<Value> = Vec::new();
    let mut files: Vec<PathBuf> = fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).collect();
    files.sort();
    for path in files.iter().filter(|p| p.file_name().unwrap().to_string_lossy().starts_with("vndb_")) {
        let body: Value = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
        for entry in body["results"].as_array().unwrap() {
            let fuller = entry.get("description").is_some();
            match out.iter().position(|e| e["id"] == entry["id"]) {
                Some(i) if fuller && out[i].get("description").is_none() => out[i] = entry.clone(),
                Some(_) => {}
                None => out.push(entry.clone()),
            }
        }
    }
    out
});

fn body(req: &Req) -> Value {
    serde_json::from_str(&req.body).unwrap_or(Value::Null)
}

fn vndb_answer(req: &Req) -> Resp {
    let b = body(req);
    let filter = (b["filters"][0].as_str().unwrap_or(""), b["filters"][2].as_str().unwrap_or(""));
    let file = match filter {
        ("search", "Steins;Gate") => "vndb_lookup_steins_gate.json",
        ("search", "シュタインズ・ゲート") => "vndb_lookup_ja_steins_gate.json",
        ("search", "CLANNAD") => "vndb_lookup_clannad.json",
        ("search", "Fate/stay night") => "vndb_lookup_fate_stay_night.json",
        ("search", "The Song of Saya") => "vndb_lookup_song_of_saya.json",
        ("search", "Fate") => "vndb_search_fate.json",
        ("search", "Midnight Seminar") => "vndb_id_v9.json",
        ("id", id) => {
            let entry = written(id).or_else(|| RECORDED.iter().find(|e| e["id"] == id).cloned());
            return Resp::json(json!({"results": entry.into_iter().collect::<Vec<_>>(), "more": false}));
        }
        _ => return Resp::json(json!({"results": [], "more": false})),
    };
    Resp::raw_json(fixture(file))
}

#[derive(Default)]
struct Vndb {
    throttle: AtomicUsize,
    down: AtomicBool,
}

fn mock(vndb: Arc<Vndb>) -> Server {
    Server::start(move |req| match req.path() {
        API => {
            if vndb.down.load(Ordering::SeqCst) {
                return Resp::status(503);
            }
            if vndb.throttle.load(Ordering::SeqCst) > 0 {
                vndb.throttle.fetch_sub(1, Ordering::SeqCst);
                return Resp::status(429).with_header("Retry-After", "0");
            }
            vndb_answer(req)
        }
        "/steam/api/appdetails" => {
            let id = req.query("appids").unwrap_or_default();
            let all: Value = serde_json::from_str(&metadata_fixture("steam_appdetails_400.json")).unwrap();
            Resp::json(json!({ id: all["400"].clone() }))
        }
        "/lutris/api/games" => Resp::json(match req.query("search").as_deref() {
            Some("Portal") => serde_json::from_str::<Value>(&metadata_fixture("lutris_search_portal.json")).unwrap(),
            Some("Fate/stay night") => json!({"results": [{"name": "Fate/stay night", "slug": "fsn", "year": 2004}]}),
            Some("Midnight Seminar") => json!({"results": [{"name": "Midnight Seminar", "slug": "midnight-seminar", "year": 2000}]}),
            _ => json!({"results": []}),
        }),
        "/lutris/api/games/portal" => Resp::raw_json(metadata_fixture("lutris_detail_portal.json")),
        "/lutris/api/games/fsn" => Resp::json(
            json!({"name": "Fate/stay night", "slug": "fsn", "year": 2004, "genres": [{"name": "Visual Novel"}], "coverart": "https://lutris/fsn.jpg"}),
        ),
        "/lutris/api/games/midnight-seminar" => {
            Resp::json(json!({"name": "Midnight Seminar", "slug": "midnight-seminar", "year": 2000, "coverart": "https://lutris/ms.jpg"}))
        }
        _ => Resp::status(404),
    })
}

fn write(path: &Path, v: Value) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    json_store::write(path, &v).unwrap();
}

fn make_root(dir: &Path) -> DataPaths {
    let paths = DataPaths::at(dir);
    let overlay: serde_json::Map<String, Value> = GAMES
        .iter()
        .map(|(app, title, steam)| {
            let entry = json!({"appName": app, "runner": "sideload", "title": title, "steamAppId": steam,
                               "playniteId": "", "source": "manual", "launchKind": "executable"});
            (app.to_string(), entry)
        })
        .collect();
    write(&paths.local_meta(), json!({ "games": overlay }));
    write(&paths.collection_settings(), json!({"metadata": {}}));
    paths
}

fn fast_copy(parent: &Path) -> PathBuf {
    let dir = parent.join("vndb");
    fs::create_dir_all(&dir).unwrap();
    let manifest = fs::read_to_string(example("vndb").join("source.toml")).unwrap();
    assert!(manifest.contains("rate = \"36/min\""));
    fs::write(dir.join("source.toml"), manifest.replace("rate = \"36/min\"", "rate = \"10/s\"")).unwrap();
    fs::copy(example("vndb").join("source.js"), dir.join("source.js")).unwrap();
    dir
}

struct Setup {
    _dir: tempfile::TempDir,
    paths: DataPaths,
    server: Server,
    svc: MetadataService,
    vndb: Arc<Vndb>,
}

fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let paths = make_root(&dir.path().join("data"));
    let vndb = Arc::new(Vndb::default());
    let server = mock(vndb.clone());
    let svc = MetadataService::with_endpoints(paths.clone(), endpoints(&server, &["api.vndb.org"]));
    svc.install_extension(&fast_copy(dir.path()), false).unwrap();
    svc.set_source_option("steam", "byName", heronite_metadata::sources::OptionValue::Switch(false)).unwrap();
    Setup { _dir: dir, paths, server, svc, vndb }
}

fn args(app: &str) -> MetadataApplyArgs {
    let (_, title, steam) = GAMES.iter().find(|g| g.0 == app).unwrap();
    MetadataApplyArgs {
        app_name: app.into(),
        runner: "sideload".into(),
        title: title.to_string(),
        steam_app_id: steam.map(Into::into),
        ..Default::default()
    }
}

fn vndb_asked(server: &Server, what: &str) -> usize {
    server.count(|r| r.path() == API && body(r)["filters"][2].as_str() == Some(what))
}

fn vndb_state(preview: &MetadataPreview) -> SourceAnswer {
    preview.sources.iter().find(|s| s.source == "vndb").map(|s| s.answer.clone()).unwrap()
}

fn vndb_candidate(preview: &MetadataPreview) -> Option<&MetadataCandidate> {
    preview.candidates.iter().find(|c| c.source == "vndb")
}

fn set_metadata(paths: &DataPaths, mut v: Value) {
    v["sources"]["steam"]["options"]["byName"] = json!(false);
    write(&paths.collection_settings(), json!({ "metadata": v }));
}

#[test]
fn a_game_no_other_source_has_is_found_by_its_title() {
    let s = setup();
    let saved = s.svc.apply_game_metadata(&args("sg")).unwrap();
    assert_eq!(vndb_asked(&s.server, "Steins;Gate"), 1, "one search");
    assert_eq!(vndb_asked(&s.server, "v2002"), 1, "then the entry by its id");
    assert_eq!(saved.release_date.as_deref(), Some("2009-10-15"));
    assert_eq!(saved.developers, ["NITRO PLUS", "MAGES.", "MAGES. Inc."]);
    assert_eq!(saved.genres, ["Visual Novel"]);
    assert_eq!(saved.community_ratings["vndb.score"].score.map(|n| n.get()), Some(90.0), "VNDB's 10..=100 rating, rounded");
    let text = saved.description.as_deref().unwrap();
    assert!(text.starts_with("-Decide The Fate Of All Mankind- CAN YOU CHANGE"), "{text}");
    assert!(text.ends_with("[From Steam]") && !text.contains("[b]") && !text.contains("[url"), "{text}");
    assert_eq!(saved.themes.len(), 12);
    assert_eq!(saved.themes[0], "Chuunibyou Protagonist");
    assert!(!saved.themes.iter().any(|t| t == "Time Travel"), "a minor spoiler");
    assert!(!saved.themes.iter().any(|t| t == "One True End" || t == "ADV"), "technical tags");
    assert_eq!(saved.cover_url.as_deref(), Some("https://t.vndb.org/cv/19/77819.jpg#heronite-extension"));
    assert!(saved.hero_url.as_deref().is_some_and(|u| u.starts_with("https://t.vndb.org/sf/")));
    for field in ["description", "releaseDate", "developers", "genres", "themes", "communityRatings", "cover", "hero"] {
        assert_eq!(saved.field_sources[field], "vndb", "{field}");
    }
    assert!(saved.publishers.is_empty() && saved.platforms.is_empty() && saved.series.is_none() && saved.age_ratings.is_empty());
    let m = record::source_match(&saved, "vndb").unwrap();
    assert_eq!((m.id.as_str(), m.matched_by, m.pinned), ("v2002", Some(MatchedBy::ExactTitle), false));

    let req = s.server.log.lock().iter().find(|r| r.path() == API).cloned().unwrap();
    assert!(req.header("user-agent").is_some_and(|ua| ua.starts_with("Heronite/")), "{:?}", req.header("user-agent"));
    assert_eq!(req.method, "POST");
    assert_eq!((body(&req)["sort"].as_str(), body(&req)["results"].as_u64()), (Some("searchrank"), Some(20)));

    s.svc.apply_game_metadata(&args("sg")).unwrap();
    assert_eq!(vndb_asked(&s.server, "Steins;Gate"), 1);
    assert_eq!(vndb_asked(&s.server, "v2002"), 2);
    let again = s.svc.get_game_metadata("sideload", "sg").unwrap().unwrap();
    assert_eq!(record::source_match(&again, "vndb").unwrap().matched_by, Some(MatchedBy::ExactTitle), "how it was first found");
}

#[test]
fn japanese_and_romaji_titles_and_aliases_match_exactly_a_close_one_waits_for_review() {
    let s = setup();
    let preview = s.svc.preview_game_metadata(&args("sgja")).unwrap();
    let c = vndb_candidate(&preview).unwrap();
    assert_eq!(
        (c.match_id.as_deref(), c.matched_by, c.match_name.as_deref()),
        (Some("v2002"), Some(MatchedBy::ExactTitle), Some("STEINS;GATE"))
    );
    let preview = s.svc.preview_game_metadata(&args("clannad")).unwrap();
    assert_eq!(vndb_candidate(&preview).map(|c| (c.match_id.as_deref(), c.matched_by)), Some((Some("v4"), Some(MatchedBy::ExactTitle))));
    let saya = s.svc.preview_game_metadata(&args("saya")).unwrap();
    assert_eq!(vndb_candidate(&saya).and_then(|c| c.match_name.as_deref()), Some("Saya no Uta"));
    set_metadata(&s.paths, json!({"sources": {"vndb": {"options": {"titleOrder": "original"}}}}));
    let saya = s.svc.preview_game_metadata(&args("saya")).unwrap();
    let c = vndb_candidate(&saya).unwrap();
    assert_eq!((c.match_name.as_deref(), c.matched_by), (Some("沙耶の唄"), Some(MatchedBy::FuzzyTitle)), "only close to an alias: a guess");
    let err = s.svc.apply_game_metadata(&args("saya")).unwrap_err();
    assert!(is_sent_to_review(&err).is_some(), "{err:#}");
    assert!(s.svc.review_queue().iter().any(|q| q.app_name == "saya"));
    assert!(s.svc.get_game_metadata("sideload", "saya").unwrap().is_none_or(|md| md.title.as_deref() != Some("沙耶の唄")));
    let ctx = SourceContext::new(&s.paths, &s.svc.http);
    let game = SourceGame { app_name: "p".into(), runner: "sideload".into(), title: "Portal 2".into(), ..Default::default() };
    let vndb = s.svc.sources();
    let source = vndb.lookups().find(|l| l.descriptor().id == "vndb").unwrap();
    assert!(matches!(source.lookup(&ctx, &game), Lookup::NotFound));
}

#[test]
fn a_429_is_tried_once_more_and_one_that_lasts_is_unreachable_not_a_failure() {
    let s = setup();
    s.vndb.throttle.store(1, Ordering::SeqCst);
    let preview = s.svc.preview_game_metadata(&args("sg")).unwrap();
    assert!(vndb_candidate(&preview).is_some());
    assert_eq!(vndb_asked(&s.server, "Steins;Gate"), 2, "refused once, then answered");

    set_metadata(&s.paths, json!({"sources": {"lutris": {"enabled": false}}}));
    s.vndb.throttle.store(usize::MAX / 2, Ordering::SeqCst);
    let err = s.svc.apply_game_metadata(&args("clannad")).unwrap_err();
    assert!(is_offline(&err), "{err:#}");
    assert!(s.svc.get_game_metadata("sideload", "clannad").unwrap().is_none());
    assert_eq!(vndb_asked(&s.server, "CLANNAD"), 2, "the request and one more try");
    for _ in 0..6 {
        let preview = s.svc.preview_game_metadata(&args("clannad")).unwrap();
        assert_eq!(vndb_state(&preview), SourceAnswer::Unreachable);
    }
    assert_eq!(s.svc.sources().health("vndb"), SourceHealth::Ok);
    assert_eq!(s.svc.source_status(&s.svc.metadata_settings(), "vndb"), Some(SourceStatus::On));
    s.vndb.throttle.store(0, Ordering::SeqCst);
    s.vndb.down.store(true, Ordering::SeqCst);
    for _ in 0..6 {
        assert_eq!(vndb_state(&s.svc.preview_game_metadata(&args("clannad")).unwrap()), SourceAnswer::Unreachable);
    }
    assert_eq!(s.svc.sources().health("vndb"), SourceHealth::Ok);
    let test = s.svc.sources().test(&SourceContext::new(&s.paths, &s.svc.http), "vndb").unwrap();
    assert!(!test.ok && test.error.as_deref().is_some_and(|e| e.contains("VNDB answered 503")), "{test:?}");
    s.vndb.down.store(false, Ordering::SeqCst);
    let test = s.svc.sources().test(&SourceContext::new(&s.paths, &s.svc.http), "vndb").unwrap();
    assert!(test.ok, "{test:?}");
}
