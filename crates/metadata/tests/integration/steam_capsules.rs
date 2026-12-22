use std::fs;

use crate::common::{Req, Resp, Server};
use heronite_data::art::STEAM_CAPSULE_KEY;
use heronite_data::json_store;
use heronite_data::models::{CollectionGameMetadata, MetadataFile};
use heronite_data::paths::DataPaths;
use heronite_metadata::MetadataService;
use serde_json::{json, Value};

const ITEMS: &str = "/steamapi/IStoreBrowseService/GetItems/v1/";
const CAPSULE: &str = "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/3405690/3e62e74/library_capsule_2x.jpg";

fn asked_ids(req: &Req) -> Vec<u64> {
    let input: Value = serde_json::from_str(&req.query("input_json").unwrap()).unwrap();
    assert_eq!(input["data_request"]["include_assets"], true);
    input["ids"].as_array().unwrap().iter().map(|i| i["appid"].as_u64().unwrap()).collect()
}

fn server() -> Server {
    Server::start(|req| match req.path() {
        ITEMS => Resp::json(json!({"response": {"store_items": [
            {"id": 3405690, "appid": 3405690, "success": 1, "assets": {
                "asset_url_format": "steam/apps/3405690/${FILENAME}?t=1789751159",
                "library_capsule_2x": "3e62e74/library_capsule_2x.jpg"}},
            {"id": 12750, "appid": 0, "success": 15}
        ]}})),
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

#[test]
fn steam_games_get_the_store_s_portrait_once() {
    let dir = tempfile::tempdir().unwrap();
    let mut relinked = record("steam_620");
    relinked.extra.insert(STEAM_CAPSULE_KEY.into(), json!({"appId": "7", "url": "https://old"}));
    let paths = root(
        dir.path(),
        &[
            ("steam_3405690", "3405690", Some(record("steam_3405690"))),
            ("steam_12750", "12750", Some(record("steam_12750"))),
            ("steam_620", "620", Some(relinked)),
            ("steam_400", "400", None),
        ],
    );
    let s = server();
    let svc = MetadataService::with_endpoints(paths.clone(), s.endpoints());

    assert_eq!(svc.fill_steam_capsules_while(&|| false).unwrap(), 1);
    let log = s.log.lock().clone();
    assert_eq!(log.len(), 1);
    let mut asked = asked_ids(&log[0]);
    asked.sort();
    assert_eq!(asked, [620, 12750, 3405690], "a game without a record waits for its metadata; a relinked one is asked again");
    assert_eq!(capsule_of(&paths, "steam_3405690"), Some(json!({"appId": "3405690", "url": CAPSULE})));
    assert_eq!(capsule_of(&paths, "steam_12750"), Some(json!({"appId": "12750", "url": ""})), "no longer listed");
    assert_eq!(capsule_of(&paths, "steam_620"), Some(json!({"appId": "7", "url": "https://old"})), "Steam did not answer for it");
    assert_eq!(capsule_of(&paths, "steam_400"), None);

    svc.fill_steam_capsules_while(&|| false).unwrap();
    let again = s.log.lock().clone();
    assert_eq!(again.len(), 2);
    assert_eq!(asked_ids(&again[1]), [620], "what Steam answered is not asked again");
}
