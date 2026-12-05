//! "Unlink" for every source that can be searched (IGDB, Lutris, an
//! extension's): the game is saved as not on it, its ids go, it is not
//! asked again until one of its games is pinned; and the fields and
//! pictures the user empties, against a local mock of the remote services.

use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use crate::common::{Resp, Server};
use heronite_data::json_store;
use heronite_data::models::{CollectionGameMetadata, MetadataFile};
use heronite_data::paths::DataPaths;
use heronite_metadata::merge::CLEAR;
use heronite_metadata::record;
use heronite_metadata::*;
use indexmap::IndexMap;
use serde_json::{json, Value};

const EXT: &str = "mydb";

/// An IGDB `games` row released in 2011.
fn igdb_row(id: i64, name: &str) -> Value {
    json!({"id": id, "name": name, "slug": name.to_lowercase().replace(' ', "-"), "first_release_date": 1_293_926_400,
           "summary": format!("About {name}."), "genres": [{"name": "Puzzle"}], "cover": {"image_id": format!("co{id}")},
           "age_ratings": [{"organization": {"name": "ESRB"}, "rating_category": {"rating": "T"}}],
           "platforms": [{"name": "PC (Microsoft Windows)"}]})
}

/// IGDB has "Portal 2" (72) and, by its id, "Portal 2: Remake" (73); Lutris
/// has "Portal 2".
fn mock() -> Server {
    Server::start(|req| match req.path() {
        "/twitch/oauth2/token" => Resp::json(json!({"access_token": "tok", "expires_in": 3600})),
        "/igdb/v4/games" if req.body.contains("where id = 73;") => Resp::json(json!([igdb_row(73, "Portal 2: Remake")])),
        "/igdb/v4/games" if req.body.contains("where id = 72;") || req.body.starts_with("search \"Portal 2\"") => {
            Resp::json(json!([igdb_row(72, "Portal 2")]))
        }
        "/igdb/v4/games" => Resp::json(json!([])),
        "/lutris/api/games" if req.query("search").as_deref() == Some("Portal 2") => {
            Resp::json(json!({"results": [{"name": "Portal 2", "slug": "portal-2", "year": 2011}]}))
        }
        "/lutris/api/games/portal-2" => Resp::json(json!({"name": "Portal 2", "slug": "portal-2", "year": 2011})),
        _ => Resp::status(404),
    })
}

/// A details source as an extension declares one, asked for every game:
/// it finds "Portal 2" as `x1` by its title and any id it is given.
struct Ext {
    descriptor: SourceDescriptor,
    lookups: AtomicUsize,
}

fn ext() -> Arc<Ext> {
    let descriptor = serde_json::from_value(json!({
        "id": EXT, "name": "MyDB", "kind": "details", "network": true, "searchable": true,
        "provides": ["description", "series"], "extension": {"version": "1.0.0", "author": "tests"}
    }))
    .expect("a test descriptor");
    Arc::new(Ext { descriptor, lookups: AtomicUsize::new(0) })
}

impl Ext {
    fn found(&self, id: &str, by: MatchedBy) -> Lookup<MetadataCandidate> {
        self.lookups.fetch_add(1, Ordering::SeqCst);
        let md = CollectionGameMetadata {
            title: Some("Portal 2".into()),
            release_date: Some("2011-04-19".into()),
            series: Some(format!("Series {id}")),
            ..Default::default()
        };
        Lookup::Found(MetadataCandidate::new(EXT, md, Some(by)).with_id(Some(id.into())))
    }
}

impl MetadataSource for Ext {
    fn descriptor(&self) -> &SourceDescriptor {
        &self.descriptor
    }

    fn lookup(&self, _: &SourceContext<'_>, _: &SourceGame) -> Lookup<MetadataCandidate> {
        self.found("x1", MatchedBy::ExactTitle)
    }

    fn lookup_id(&self, _: &SourceContext<'_>, _: &SourceGame, id: &str) -> Lookup<MetadataCandidate> {
        self.found(id, MatchedBy::SourceId)
    }
}

/// A game added by hand ("Portal 2", no Steam id), IGDB keys, nothing
/// fetched.
fn make_root(dir: &Path) -> DataPaths {
    let paths = DataPaths::at(dir);
    let w = |p: std::path::PathBuf, v: Value| {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        json_store::write(&p, &v).unwrap();
    };
    w(
        paths.sideload_library(),
        json!({"games": [{"runner": "sideload", "app_name": "p2", "title": "Portal 2", "is_installed": false, "install": {}}]}),
    );
    w(
        paths.local_meta(),
        json!({"games": {"p2": {"appName": "p2", "runner": "sideload", "title": "Portal 2", "playniteId": "", "source": "manual",
                                "launchKind": "executable"}}}),
    );
    w(
        paths.collection_settings(),
        json!({"metadata": {"igdbClientId": "id", "igdbClientSecret": "secret", "downloadImages": false, "steamTags": false,
                            "fieldPriority": {}}}),
    );
    paths
}

struct Setup {
    _dir: tempfile::TempDir,
    paths: DataPaths,
    server: Server,
    svc: MetadataService,
    ext: Arc<Ext>,
}

fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let server = mock();
    let paths = make_root(dir.path());
    let svc = MetadataService::with_endpoints(paths.clone(), server.endpoints());
    let ext = ext();
    svc.add_source(ext.clone()).unwrap();
    Setup { _dir: dir, paths, server, svc, ext }
}

fn args() -> MetadataApplyArgs {
    MetadataApplyArgs {
        app_name: "p2".into(),
        runner: "sideload".into(),
        title: "Portal 2".into(),
        source: Some("auto".into()),
        overwrite_existing: Some(true),
        preserve_manual: Some(false),
        ..Default::default()
    }
}

fn unlinking(sources: &[&str]) -> MetadataApplyArgs {
    MetadataApplyArgs { unlinks: Some(sources.iter().map(|s| s.to_string()).collect()), ..args() }
}

fn pinning(source: &str, id: &str) -> MetadataApplyArgs {
    MetadataApplyArgs { pins: Some(IndexMap::from([(source.to_owned(), Some(id.to_owned()))])), ..args() }
}

fn get(svc: &MetadataService) -> CollectionGameMetadata {
    svc.get_game_metadata("sideload", "p2").unwrap().unwrap()
}

fn put(paths: &DataPaths, md: &CollectionGameMetadata) {
    json_store::update::<MetadataFile, _>(&paths.metadata(), |f| {
        f.games.insert("sideload:p2".into(), md.clone());
        Ok(())
    })
    .unwrap();
}

/// What the preview says of `source`.
fn answer(preview: &MetadataPreview, source: &str) -> SourceAnswer {
    preview.sources.iter().find(|s| s.source == source).map(|s| s.answer.clone()).unwrap()
}

fn not_linked() -> SourceAnswer {
    SourceAnswer::NotAsked { why: NotAsked::NotLinked }
}

fn igdb_asked(server: &Server) -> usize {
    server.count(|r| r.path() == "/igdb/v4/games")
}

fn apply(svc: &MetadataService, args: &MetadataApplyArgs) -> CollectionGameMetadata {
    let preview = svc.preview_game_metadata(args).unwrap();
    svc.apply_preview(&preview, args).unwrap()
}

#[test]
fn any_searchable_source_can_be_unlinked_and_is_left_out_until_pinned_again() {
    let s = setup();
    let md = apply(&s.svc, &args());
    assert_eq!((md.igdb_id.map(|n| n.get()), md.lutris_slug.as_deref()), (Some(72.0), Some("portal-2")));
    assert_eq!(record::source_match(&md, EXT).unwrap().id, "x1");

    // Unlinked in the dialog: the preview leaves IGDB and the extension out, without asking them.
    let (igdb, ext) = (igdb_asked(&s.server), s.ext.lookups.load(Ordering::SeqCst));
    let preview = s.svc.preview_game_metadata(&unlinking(&["igdb", EXT])).unwrap();
    assert_eq!((answer(&preview, "igdb"), answer(&preview, EXT)), (not_linked(), not_linked()));
    assert_eq!(preview.candidates.iter().map(|c| c.source.as_str()).collect::<Vec<_>>(), ["store", "lutris"]);
    assert_eq!((igdb_asked(&s.server), s.ext.lookups.load(Ordering::SeqCst)), (igdb, ext));

    // Applied: the game is not on them, and their ids and matches are gone; Lutris stays.
    let md = s.svc.apply_preview(&preview, &unlinking(&["igdb", EXT])).unwrap();
    assert_eq!(record::not_on(&md), ["igdb", EXT]);
    assert_eq!((md.igdb_id, md.igdb_slug.as_deref(), md.lutris_slug.as_deref()), (None, None, Some("portal-2")));
    assert!(record::source_match(&md, "igdb").is_none() && record::source_match(&md, EXT).is_none());
    assert_eq!(record::source_matches(&md).keys().collect::<Vec<_>>(), ["lutris"]);

    // Later lookups, automatic ones too, leave them out and bring none of their ids back.
    let preview = s.svc.preview_game_metadata(&args()).unwrap();
    assert_eq!((answer(&preview, "igdb"), answer(&preview, EXT)), (not_linked(), not_linked()));
    let md = s.svc.apply_game_metadata(&args()).unwrap();
    assert_eq!((record::not_on(&md), md.igdb_id), (vec!["igdb".to_string(), EXT.to_string()], None));
    assert_eq!((igdb_asked(&s.server), s.ext.lookups.load(Ordering::SeqCst)), (igdb, ext));

    // Lutris, without a fetch (nothing else answers in the dialog).
    let md = s.svc.unlink_sources("sideload", "p2", &["lutris".to_owned()]).unwrap().unwrap();
    assert_eq!((record::not_on(&md).len(), md.lutris_slug.as_deref()), (3, None));
    assert!(record::source_matches(&md).is_empty());
    let lutris = s.server.count(|r| r.path().starts_with("/lutris"));
    assert_eq!(answer(&s.svc.preview_game_metadata(&args()).unwrap(), "lutris"), not_linked());
    assert_eq!(s.server.count(|r| r.path().starts_with("/lutris")), lutris);

    // A game of the source picked again links it again: asked for that game, saved as pinned.
    let md = apply(&s.svc, &pinning("igdb", "73"));
    assert!(!record::is_not_on(&md, "igdb") && record::is_not_on(&md, EXT));
    let m = record::source_match(&md, "igdb").unwrap();
    assert_eq!((md.igdb_id.map(|n| n.get()), m.id.as_str(), m.pinned), (Some(73.0), "73", true));
    let md = apply(&s.svc, &pinning(EXT, "x9"));
    assert!(!record::is_not_on(&md, EXT));
    assert_eq!((md.series.as_deref(), record::source_match(&md, EXT).unwrap().pinned), (Some("Series x9"), true));
    assert_eq!(record::not_on(&md), ["lutris"]);

    // A pin in the same request wins over its unlink.
    let both = MetadataApplyArgs { unlinks: Some(vec![EXT.into()]), ..pinning(EXT, "x2") };
    assert!(!both.unlinking(EXT));
    assert!(!record::is_not_on(&apply(&s.svc, &both), EXT));
}

#[test]
fn fields_and_pictures_picked_empty_are_saved_empty() {
    let s = setup();
    let md = apply(&s.svc, &args());
    assert!(md.description.is_some() && !md.genres.is_empty() && !md.age_ratings.is_empty());
    // Pictures kept as files of their own.
    let art = s.paths.metadata_art_dir().join("sideload_p2");
    fs::create_dir_all(&art).unwrap();
    for file in ["cover.jpg", "hero.png", "logo.png"] {
        fs::write(art.join(file), b"img").unwrap();
    }
    let mut kept = get(&s.svc);
    kept.cover_url = Some("localart://metadata-art/sideload_p2/cover.jpg".into());
    kept.hero_url = Some("localart://metadata-art/sideload_p2/hero.png".into());
    kept.logo_url = Some("localart://metadata-art/sideload_p2/logo.png".into());
    put(&s.paths, &kept);

    let cleared = ["description", "genres", "ageRatings", "series", "cover"];
    let picks: IndexMap<String, String> = cleared.iter().map(|f| (f.to_string(), CLEAR.to_string())).collect();
    let args = MetadataApplyArgs { field_picks: Some(picks), ..args() };
    let md = apply(&s.svc, &args);
    assert_eq!((md.description.as_deref(), md.series.as_deref(), md.cover_url.as_deref()), (None, None, None));
    assert!(md.genres.is_empty() && md.age_ratings.is_empty());
    assert!(cleared.iter().all(|f| md.field_sources.get(*f).map(String::as_str) == Some("manual")));
    assert!(!art.join("cover.jpg").exists(), "the cleared picture's copy goes");
    assert!(art.join("hero.png").exists() && md.hero_url.is_some());

    // An automatic update that keeps the user's values leaves them empty.
    let auto = MetadataApplyArgs { overwrite_existing: Some(false), preserve_manual: None, ..self::args() };
    let md = s.svc.apply_game_metadata(&auto).unwrap();
    assert!(md.description.is_none() && md.age_ratings.is_empty() && md.cover_url.is_none());

    // Without a fetch (the Covers dialog's Remove, a dialog where no source answered).
    let md = s.svc.clear_fields("sideload", "p2", &["hero".into(), "logo".into(), "notAField".into()]).unwrap().unwrap();
    assert_eq!((md.hero_url.as_deref(), md.logo_url.as_deref()), (None, None));
    assert_eq!(md.field_sources.get("hero").map(String::as_str), Some("manual"));
    assert!(!md.field_sources.contains_key("notAField"));
    assert!(!art.join("hero.png").exists() && !art.join("logo.png").exists());
    assert!(s.svc.clear_fields("sideload", "missing", &["hero".into()]).unwrap().is_none(), "creates no record");

    // Locked fields and their cached pictures are never emptied by clear_fields.
    fs::write(art.join("hero.png"), b"locked").unwrap();
    let mut locked = get(&s.svc);
    locked.hero_url = Some("localart://metadata-art/sideload_p2/hero.png".into());
    locked.field_sources.insert("hero".into(), "igdb".into());
    record::set_locked(&mut locked, "hero", true);
    put(&s.paths, &locked);
    let md = s.svc.clear_fields("sideload", "p2", &["hero".into()]).unwrap().unwrap();
    assert_eq!(md.hero_url.as_deref(), Some("localart://metadata-art/sideload_p2/hero.png"));
    assert_eq!(md.field_sources.get("hero").map(String::as_str), Some("igdb"));
    assert!(art.join("hero.png").exists(), "a locked picture's copy stays");

    // Unlocking first allows clear_fields to empty the field and remove its cached picture.
    let mut unlock = IndexMap::new();
    unlock.insert("hero".into(), false);
    s.svc.set_field_locks("sideload", "p2", &unlock).unwrap();
    let md = s.svc.clear_fields("sideload", "p2", &["hero".into()]).unwrap().unwrap();
    assert_eq!(md.hero_url.as_deref(), None);
    assert_eq!(md.field_sources.get("hero").map(String::as_str), Some("manual"));
    assert!(!art.join("hero.png").exists());
}
