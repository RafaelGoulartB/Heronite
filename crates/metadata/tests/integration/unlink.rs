use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use crate::common::{Resp, Server};
use heronite_data::json_store;
use heronite_data::models::CollectionGameMetadata;
use heronite_data::paths::DataPaths;
use heronite_metadata::record;
use heronite_metadata::*;
use indexmap::IndexMap;
use serde_json::{json, Value};

const EXT: &str = "mydb";

fn igdb_row(id: i64, name: &str) -> Value {
    json!({"id": id, "name": name, "slug": name.to_lowercase().replace(' ', "-"), "first_release_date": 1_293_926_400,
           "summary": format!("About {name}."), "genres": [{"name": "Puzzle"}], "cover": {"image_id": format!("co{id}")},
           "age_ratings": [{"organization": {"name": "ESRB"}, "rating_category": {"rating": "T"}}],
           "platforms": [{"name": "PC (Microsoft Windows)"}]})
}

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
    _paths: DataPaths,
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
    Setup { _dir: dir, _paths: paths, server, svc, ext }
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

    let (igdb, ext) = (igdb_asked(&s.server), s.ext.lookups.load(Ordering::SeqCst));
    let preview = s.svc.preview_game_metadata(&unlinking(&["igdb", EXT])).unwrap();
    assert_eq!((answer(&preview, "igdb"), answer(&preview, EXT)), (not_linked(), not_linked()));
    assert_eq!(preview.candidates.iter().map(|c| c.source.as_str()).collect::<Vec<_>>(), ["store", "lutris"]);
    assert_eq!((igdb_asked(&s.server), s.ext.lookups.load(Ordering::SeqCst)), (igdb, ext));

    let md = s.svc.apply_preview(&preview, &unlinking(&["igdb", EXT])).unwrap();
    assert_eq!(record::not_on(&md), ["igdb", EXT]);
    assert_eq!((md.igdb_id, md.igdb_slug.as_deref(), md.lutris_slug.as_deref()), (None, None, Some("portal-2")));
    assert!(record::source_match(&md, "igdb").is_none() && record::source_match(&md, EXT).is_none());
    assert_eq!(record::source_matches(&md).keys().collect::<Vec<_>>(), ["lutris"]);

    let preview = s.svc.preview_game_metadata(&args()).unwrap();
    assert_eq!((answer(&preview, "igdb"), answer(&preview, EXT)), (not_linked(), not_linked()));
    let md = s.svc.apply_game_metadata(&args()).unwrap();
    assert_eq!((record::not_on(&md), md.igdb_id), (vec!["igdb".to_string(), EXT.to_string()], None));
    assert_eq!((igdb_asked(&s.server), s.ext.lookups.load(Ordering::SeqCst)), (igdb, ext));

    let md = s.svc.unlink_sources("sideload", "p2", &["lutris".to_owned()]).unwrap().unwrap();
    assert_eq!((record::not_on(&md).len(), md.lutris_slug.as_deref()), (3, None));
    assert!(record::source_matches(&md).is_empty());
    let lutris = s.server.count(|r| r.path().starts_with("/lutris"));
    assert_eq!(answer(&s.svc.preview_game_metadata(&args()).unwrap(), "lutris"), not_linked());
    assert_eq!(s.server.count(|r| r.path().starts_with("/lutris")), lutris);

    let md = apply(&s.svc, &pinning("igdb", "73"));
    assert!(!record::is_not_on(&md, "igdb") && record::is_not_on(&md, EXT));
    let m = record::source_match(&md, "igdb").unwrap();
    assert_eq!((md.igdb_id.map(|n| n.get()), m.id.as_str(), m.pinned), (Some(73.0), "73", true));
    let md = apply(&s.svc, &pinning(EXT, "x9"));
    assert!(!record::is_not_on(&md, EXT));
    assert_eq!((md.series.as_deref(), record::source_match(&md, EXT).unwrap().pinned), (Some("Series x9"), true));
    assert_eq!(record::not_on(&md), ["lutris"]);

    let both = MetadataApplyArgs { unlinks: Some(vec![EXT.into()]), ..pinning(EXT, "x2") };
    assert!(!both.unlinking(EXT));
    assert!(!record::is_not_on(&apply(&s.svc, &both), EXT));
}
