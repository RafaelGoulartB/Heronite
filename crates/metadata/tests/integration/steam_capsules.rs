use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crate::common::{Req, Resp, Server};
use heronite_data::art::{steam_header_image, steam_library_cover, steam_library_hero, STEAM_CAPSULE_KEY};
use heronite_data::json_store;
use heronite_data::models::{CollectionGameMetadata, MetadataFile};
use heronite_data::paths::DataPaths;
use heronite_metadata::{MetadataApplyArgs, MetadataService};
use serde_json::{json, Value};

const ITEMS: &str = "/steamapi/IStoreBrowseService/GetItems/v1/";
const CAPSULE: &str = "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/3405690/3e62e74/library_capsule_2x.jpg";
const HEADER: &str = "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/3405690/2d96aa1/header.jpg";
const OTHER_HERO: &str = "https://lutris.example/hero.jpg";
const HERO: &str = "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/3405690/18dc125/library_hero_2x.jpg";

fn asked_ids(req: &Req) -> Vec<u64> {
    let input: Value = serde_json::from_str(&req.query("input_json").unwrap()).unwrap();
    assert_eq!(input["data_request"]["include_assets"], true);
    input["ids"].as_array().unwrap().iter().map(|i| i["appid"].as_u64().unwrap()).collect()
}

fn server() -> Server {
    server_while(|| true)
}

/// [`server`], Steam's CDN too busy unless `up`.
fn server_while(up: impl Fn() -> bool + Send + Sync + 'static) -> Server {
    Server::start(move |req| match req.path() {
        p if p.starts_with("/steamcdn/") && !up() => Resp::status(503),
        ITEMS => Resp::json(json!({"response": {"store_items": [
            {"id": 3405690, "appid": 3405690, "success": 1, "assets": {
                "asset_url_format": "steam/apps/3405690/${FILENAME}?t=1789751159",
                "library_capsule_2x": "3e62e74/library_capsule_2x.jpg",
                "library_hero_2x": "18dc125/library_hero_2x.jpg",
                "header": "2d96aa1/header.jpg"}},
            {"id": 12750, "appid": 0, "success": 15},
            {"id": 500, "appid": 500, "success": 1, "assets": {"asset_url_format": "steam/apps/500/${FILENAME}"}}
        ]}})),
        "/steam/api/appdetails" => {
            let id = req.query("appids").unwrap();
            Resp::json(json!({ id: {"success": true, "data": {"type": "game", "name": "A Game", "short_description": "Text"}} }))
        }
        "/lutris/api/games" if req.query("search").as_deref() == Some("steam 500") => {
            Resp::json(json!({"results": [{"name": "steam_500", "slug": "s500"}]}))
        }
        "/lutris/api/games/s500" => Resp::json(json!({"name": "steam_500", "slug": "s500", "background_url": OTHER_HERO})),
        // A delisted app whose pictures are still there.
        p if p.starts_with("/steamcdn/steam/apps/12750/") => Resp::image(vec![0; 64]),
        _ => Resp::status(404),
    })
}

/// Steam games `(app_name, Steam app id, metadata record)`.
fn root(dir: &std::path::Path, games: &[(&str, &str, Option<CollectionGameMetadata>)]) -> DataPaths {
    let paths = DataPaths::at(dir);
    let w = |p: std::path::PathBuf, v: Value| {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        json_store::write(&p, &v).unwrap();
    };
    let entries: Vec<Value> = games
        .iter()
        .map(|(app, _, _)| json!({"runner": "sideload", "app_name": app, "title": app, "is_installed": false, "install": {}}))
        .collect();
    w(paths.sideload_library(), json!({ "games": entries }));
    let overlay: serde_json::Map<String, Value> = games
        .iter()
        .map(|(app, id, _)| {
            let meta =
                json!({"appName": app, "runner": "sideload", "title": app, "steamAppId": id, "source": "steam", "launchKind": "steam-uri"});
            (app.to_string(), meta)
        })
        .collect();
    w(paths.local_meta(), json!({ "games": overlay }));
    w(paths.collection_settings(), json!({"metadata": {"autoFillMissing": true, "steamTags": false, "fieldPriority": {}}}));
    json_store::update::<MetadataFile, _>(&paths.metadata(), |f| {
        for (app, _, md) in games {
            if let Some(md) = md {
                f.games.insert(format!("sideload:{app}"), md.clone());
            }
        }
        Ok(())
    })
    .unwrap();
    paths
}

fn record(app: &str) -> CollectionGameMetadata {
    serde_json::from_value(json!({"appName": app, "runner": "sideload", "title": app})).unwrap()
}

fn capsule_of(paths: &DataPaths, app: &str) -> Option<Value> {
    let file: MetadataFile = json_store::read(&paths.metadata()).unwrap();
    file.games.get(&format!("sideload:{app}"))?.extra.get(STEAM_CAPSULE_KEY).cloned()
}

/// The cover and the background of the record.
fn pictures_of(paths: &DataPaths, app: &str) -> (Option<String>, Option<String>) {
    let file: MetadataFile = json_store::read(&paths.metadata()).unwrap();
    let md = file.games.get(&format!("sideload:{app}")).unwrap();
    (md.cover_url.clone(), md.hero_url.clone())
}

#[test]
fn steam_games_get_the_store_s_pictures_once() {
    let dir = tempfile::tempdir().unwrap();
    // As 2.4.0 left it: the cover asked, the background at the plain path.
    let mut from_2_4 = record("steam_3405690");
    from_2_4.extra.insert(STEAM_CAPSULE_KEY.into(), json!({"appId": "3405690", "url": CAPSULE}));
    from_2_4.hero_url = Some(steam_library_hero("3405690"));
    from_2_4.cover_url = Some(steam_library_cover("3405690"));
    let mut own_hero = record("steam_12750");
    own_hero.hero_url = Some(steam_library_hero("12750"));
    let mut no_hero = record("steam_500");
    no_hero.hero_url = Some(steam_library_hero("500"));
    no_hero.field_sources.insert("hero".into(), "steam".into());
    let mut locked = record("steam_501");
    locked.hero_url = Some(steam_library_hero("500"));
    locked.cover_url = Some(steam_library_cover("500"));
    locked.field_sources.insert("cover".into(), "manual".into());
    locked.extra.insert("lockedFields".into(), json!(["hero"]));
    let mut relinked = record("steam_620");
    relinked.extra.insert(STEAM_CAPSULE_KEY.into(), json!({"appId": "7", "url": "https://old", "hero": ""}));
    let no_hero_before = serde_json::to_value(&no_hero).unwrap();
    let paths = root(
        dir.path(),
        &[
            ("steam_3405690", "3405690", Some(from_2_4)),
            ("steam_12750", "12750", Some(own_hero)),
            ("steam_500", "500", Some(no_hero)),
            ("steam_501", "500", Some(locked)),
            ("steam_620", "620", Some(relinked)),
            ("steam_400", "400", None),
        ],
    );
    let s = server();
    let svc = MetadataService::with_endpoints(paths.clone(), s.endpoints());

    assert_eq!(svc.fill_steam_capsules_while(&|| false).unwrap(), 2);
    let log = s.log.lock().clone();
    let mut asked = asked_ids(&log[0]);
    asked.sort();
    assert_eq!(asked, [500, 620, 12750, 3405690], "a game without a record waits for its metadata; a relinked one is asked again");
    assert_eq!(capsule_of(&paths, "steam_3405690"), Some(json!({"appId": "3405690", "url": CAPSULE, "hero": HERO})));
    assert_eq!(capsule_of(&paths, "steam_12750"), Some(json!({"appId": "12750", "url": "", "hero": ""})), "no longer listed");
    assert_eq!(capsule_of(&paths, "steam_620").unwrap()["appId"], "7", "Steam did not answer for it");
    assert_eq!(capsule_of(&paths, "steam_400"), None);
    let corrected = (Some(CAPSULE.to_owned()), Some(HERO.to_owned()));
    assert_eq!(pictures_of(&paths, "steam_3405690"), corrected, "the plain paths are 404 for this app");
    assert_eq!(pictures_of(&paths, "steam_12750"), (None, Some(steam_library_hero("12750"))));
    assert_eq!(pictures_of(&paths, "steam_500"), (None, Some(OTHER_HERO.into())), "it has no background: another source's");
    let mut only_the_hero = no_hero_before;
    only_the_hero["heroUrl"] = json!(OTHER_HERO);
    only_the_hero["fieldSources"] = json!({"hero": "lutris"});
    only_the_hero[STEAM_CAPSULE_KEY] = json!({"appId": "500", "url": "", "hero": ""});
    let file: MetadataFile = json_store::read(&paths.metadata()).unwrap();
    assert_eq!(serde_json::to_value(&file.games["sideload:steam_500"]).unwrap(), only_the_hero, "nothing else of the record");
    let chosen = (Some(steam_library_cover("500")), Some(steam_library_hero("500")));
    assert_eq!(pictures_of(&paths, "steam_501"), chosen, "set by hand and locked");

    s.log.lock().clear();
    svc.fill_steam_capsules_while(&|| false).unwrap();
    let again = s.log.lock().clone();
    assert_eq!(again.len(), 1);
    assert_eq!(asked_ids(&again[0]), [620], "what Steam answered is not asked again");
}

/// The pictures `source` gives for the game of Steam app `id`: cover, background, wide cover.
fn given(svc: &MetadataService, source: &str, id: &str) -> [Option<String>; 3] {
    let app = format!("steam_{id}");
    let args = MetadataApplyArgs {
        app_name: app.clone(),
        runner: "sideload".into(),
        title: app,
        steam_app_id: Some(id.into()),
        ..Default::default()
    };
    let preview = svc.preview_game_metadata(&args).unwrap();
    let md = preview.candidates.into_iter().find(|c| c.source == source).unwrap().metadata;
    [md.cover_url, md.hero_url, md.cover_wide_url]
}

/// #726: a background Steam does not have must not win over another source's.
#[test]
fn the_steam_sources_give_the_pictures_the_store_lists() {
    let dir = tempfile::tempdir().unwrap();
    let paths = root(dir.path(), &[("steam_3405690", "3405690", None), ("steam_500", "500", None), ("steam_12750", "12750", None)]);
    // What the library entry of a Steam game has.
    json_store::update_value(&paths.sideload_library(), |doc| {
        for game in doc["games"].as_array_mut().unwrap() {
            let id = game["app_name"].as_str().unwrap().trim_start_matches("steam_").to_owned();
            game["art_square"] = json!(steam_library_cover(&id));
            game["art_cover"] = json!(steam_header_image(&id));
        }
        Ok(())
    })
    .unwrap();
    let s = server();
    let svc = MetadataService::with_endpoints(paths, s.endpoints());
    let some = |urls: [&str; 3]| urls.map(|u| Some(u.to_owned()));

    assert_eq!(given(&svc, "steam", "3405690"), some([CAPSULE, HERO, HEADER]));
    assert_eq!(given(&svc, "store", "3405690"), [Some(CAPSULE.into()), Some(HEADER.into()), None]);
    assert_eq!(given(&svc, "steam", "500"), [None, None, None]);
    let delisted = [steam_library_cover("12750"), steam_library_hero("12750"), steam_header_image("12750")].map(Some);
    assert_eq!(given(&svc, "steam", "12750"), delisted, "the store does not say, the CDN has them");
}

/// With Steam's API down, an address is used only when the CDN has the picture.
#[test]
fn a_guessed_address_without_a_picture_is_not_used() {
    let dir = tempfile::tempdir().unwrap();
    let paths = root(dir.path(), &[("steam_7", "7", None), ("steam_8", "8", None), ("steam_9", "9", None)]);
    let s = Server::start(|req| match req.path() {
        ITEMS => Resp::status(503),
        "/steam/api/appdetails" => {
            let id = req.query("appids").unwrap();
            Resp::json(json!({ id: {"success": true, "data": {"type": "game", "name": "A Game", "short_description": "Text"}} }))
        }
        "/steamcdn/steam/apps/7/library_hero_2x.jpg" => Resp::image(vec![0; 64]),
        p if p.starts_with("/steamcdn/steam/apps/9/") => Resp::status(503),
        _ => Resp::status(404),
    });
    let svc = MetadataService::with_endpoints(paths, s.endpoints());
    assert_eq!(given(&svc, "steam", "7"), [None, Some(steam_library_hero("7")), None]);
    assert_eq!(given(&svc, "steam", "8"), [None, None, None]);
    assert_eq!(given(&svc, "steam", "9"), [None, None, None], "nobody could say");
    assert_eq!(s.count(|r| r.path() == ITEMS), 1, "not waited for once per game");
    assert_eq!(s.count(|r| r.path().starts_with("/steamcdn/steam/apps/9/")), 1, "nor once per picture");
}

/// 2.4.0 kept only the address of the cover; the store no longer lists the app, whose picture is still there.
#[test]
fn an_address_the_store_gave_before_is_kept_when_it_no_longer_says() {
    let dir = tempfile::tempdir().unwrap();
    let mut from_2_4 = record("steam_12750");
    from_2_4.extra.insert(STEAM_CAPSULE_KEY.into(), json!({"appId": "12750", "url": CAPSULE}));
    from_2_4.cover_url = Some(steam_library_cover("12750"));
    from_2_4.hero_url = Some(steam_library_hero("12750"));
    let paths = root(dir.path(), &[("steam_12750", "12750", Some(from_2_4))]);
    let s = server();
    let svc = MetadataService::with_endpoints(paths.clone(), s.endpoints());

    svc.fill_steam_capsules_while(&|| false).unwrap();
    assert_eq!(capsule_of(&paths, "steam_12750"), Some(json!({"appId": "12750", "url": CAPSULE, "hero": ""})));
    assert_eq!(pictures_of(&paths, "steam_12750"), (Some(CAPSULE.into()), Some(steam_library_hero("12750"))));
}

#[test]
fn a_picture_nobody_could_say_anything_of_is_asked_again() {
    let dir = tempfile::tempdir().unwrap();
    let guessed = |id: &str| {
        let mut md = record(&format!("steam_{id}"));
        md.hero_url = Some(steam_library_hero(id));
        md.field_sources.insert("hero".into(), "steam".into());
        md
    };
    let paths = root(dir.path(), &[("steam_12750", "12750", Some(guessed("12750"))), ("steam_500", "500", Some(guessed("500")))]);
    let up = Arc::new(AtomicBool::new(false));
    let s = server_while({
        let up = up.clone();
        move || up.load(Ordering::SeqCst)
    });
    let fill = || {
        let mut endpoints = s.endpoints();
        if !up.load(Ordering::SeqCst) {
            // Nobody listens there.
            endpoints.lutris = "http://127.0.0.1:1".into();
        }
        MetadataService::with_endpoints(paths.clone(), endpoints).fill_steam_capsules_while(&|| false).unwrap()
    };
    let heroes = || (pictures_of(&paths, "steam_12750").1.unwrap(), pictures_of(&paths, "steam_500").1.unwrap());

    assert_eq!(fill(), 0);
    assert_eq!(heroes(), (steam_library_hero("12750"), steam_library_hero("500")), "nothing is taken away");
    assert!(["steam_12750", "steam_500"].iter().all(|app| capsule_of(&paths, app).unwrap().get("hero").is_none()));

    up.store(true, Ordering::SeqCst);
    assert_eq!(fill(), 1);
    assert_eq!(heroes(), (steam_library_hero("12750"), OTHER_HERO.to_owned()));
    s.log.lock().clear();
    fill();
    assert_eq!(s.count(|_| true), 0, "all answered");
}
