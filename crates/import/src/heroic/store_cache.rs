//! The store games Heroic installed, in this app's store libraries: the
//! Collection lists Epic, GOG and Amazon games from
//! `store_cache/{legendary,gog,nile}_library.json` (Heroic's `CacheStore`
//! files: a list counts only with its `__timestamp.<key>`), which only a
//! store refresh here writes.

use std::path::{Path, PathBuf};

use heronite_data::install_origins::{self, same_install_path, Origin};
use heronite_data::{json_store, DataPaths};
use heronite_epic::util::{file_size, js_date_now, remove_special_characters};
use serde_json::{json, Map, Value};

use super::{copy_new, is_dlc, Library, Store};

impl Store {
    fn cache(self, paths: &DataPaths) -> PathBuf {
        match self {
            Store::Epic => paths.legendary_library(),
            Store::Gog => paths.gog_library(),
            Store::Amazon => paths.nile_library(),
        }
    }

    fn list_key(self) -> &'static str {
        if self == Store::Gog {
            "games"
        } else {
            "library"
        }
    }

    fn heroic_cache(self, heroic: &Path) -> PathBuf {
        let name = match self {
            Store::Epic => "legendary_library",
            Store::Gog => "gog_library",
            Store::Amazon => "nile_library",
        };
        heroic.join("store_cache").join(format!("{name}.json"))
    }

    fn install(self, record: &Value) -> Value {
        let text = |k: &str| record.get(k).and_then(Value::as_str).unwrap_or_default();
        match self {
            // `LegendaryLibraryManager.loadFile`: `install_size` is a size text, "0" when unknown.
            Store::Epic => {
                let size = record
                    .get("install_size")
                    .and_then(|s| s.as_f64().or_else(|| s.as_str().and_then(|s| s.parse().ok())))
                    .filter(|s| *s != 0.)
                    .map(file_size)
                    .unwrap_or_else(|| "0".into());
                let mut install = Map::new();
                for key in ["executable", "install_path", "version", "platform"] {
                    if let Some(v) = record.get(key).filter(|v| !v.is_null()) {
                        install.insert(key.into(), v.clone());
                    }
                }
                install.insert("install_size".into(), json!(size));
                install.insert("is_dlc".into(), json!(is_dlc(record)));
                Value::Object(install)
            }
            // gogdl's record as its twin `heronite_gog::installed::Installed::game_install`
            // makes it: its texts may be numbers (`lenient::string`).
            Store::Gog => {
                let lenient = |k: &str| match record.get(k) {
                    Some(Value::String(s)) => s.clone(),
                    Some(v @ (Value::Number(_) | Value::Bool(_))) => v.to_string(),
                    _ => String::new(),
                };
                json!({
                    "executable": text("executable"),
                    "platform": lenient("platform"),
                    "is_dlc": false,
                    "install_path": lenient("install_path"),
                    "install_size": lenient("install_size"),
                    "version": lenient("version"),
                })
            }
            // As the Amazon library makes it from nile's record (`size` in bytes).
            Store::Amazon => {
                let size = record.get("size").and_then(|s| s.as_f64()).filter(|s| *s >= 0.).unwrap_or(0.);
                json!({
                    "install_path": text("path"),
                    "install_size": file_size(size),
                    "version": text("version"),
                    "platform": "Windows",
                    "is_dlc": false,
                })
            }
        }
    }
}

fn app_name_of(game: &Value) -> Option<&str> {
    game.get("app_name").and_then(Value::as_str)
}

fn stamped<'a>(doc: &'a Value, key: &str) -> Option<&'a Vec<Value>> {
    let stamp = doc.get("__timestamp").and_then(|t| t.get(key)).and_then(Value::as_str);
    stamp.filter(|s| !s.is_empty()).and(doc.get(key)?.as_array())
}

pub(super) fn sync(paths: &DataPaths, lib: &Library) -> Vec<(Store, String)> {
    let mut shown = Vec::new();
    for installs in &lib.installs {
        let store = installs.kind;
        let key = store.path_key();
        let here = store.records(&store.target(paths));
        let folder = |e: &Value| e.get(key).and_then(Value::as_str).filter(|p| !p.is_empty()).map(str::to_owned);
        let matched: Vec<(String, Value)> = installs
            .entries
            .iter()
            .filter_map(|(id, theirs)| {
                let their_path = folder(theirs)?;
                let (_, mine) =
                    here.iter().find(|(i, mine)| i == id && folder(mine).is_some_and(|p| same_install_path(&p, &their_path)))?;
                Some((id.clone(), mine.clone()))
            })
            .collect();
        if matched.is_empty() {
            continue;
        }
        if store == Store::Epic {
            copy_metadata(paths, &lib.root, &matched);
        }
        match sync_store(paths, &lib.root, store, &matched) {
            Ok(apps) => shown.extend(apps.into_iter().map(|app| (store, app))),
            Err(e) => log::warn!("Adding Heroic's {} games to this app's library: {e:#}", store.runner()),
        }
    }
    shown
}

fn metadata_file(legendary: &Path, app: &str) -> PathBuf {
    legendary.join("metadata").join(format!("{app}.json"))
}

fn copy_metadata(paths: &DataPaths, heroic: &Path, matched: &[(String, Value)]) {
    let theirs = heroic.join("legendaryConfig/legendary");
    for (app, _) in matched {
        if let Err(e) = copy_new(&metadata_file(&theirs, app), &metadata_file(&paths.legendary_config_dir(), app)) {
            log::warn!("Copying Heroic's Epic metadata of {app}: {e:#}");
        }
    }
}

fn sync_store(paths: &DataPaths, heroic: &Path, store: Store, matched: &[(String, Value)]) -> anyhow::Result<Vec<String>> {
    let (file, key) = (store.cache(paths), store.list_key());
    let mut theirs: Option<Vec<Value>> = None;
    json_store::update_value_if_changed(&file, |doc| {
        // An in-flight Heroic import must not recreate a library just removed.
        if !store.library().enabled(paths) {
            return Ok(Vec::new());
        }
        // The document as read, when it gets an empty list below: restored
        // when no game changes, so nothing is written.
        let unlisted = (!doc.get(key).is_some_and(Value::is_array)).then(|| doc.clone());
        if !doc.is_object() {
            *doc = json!({});
        }
        // An unstamped list does not show: the games in it are not shown yet.
        let was_stamped = stamped(doc, key).is_some();
        let obj = doc.as_object_mut().expect("object");
        let list = obj.entry(key).or_insert_with(|| json!([]));
        if !list.is_array() {
            *list = json!([]);
        }
        let list = list.as_array_mut().expect("array");
        let mut changed: Vec<(String, bool)> = Vec::new();
        for (app, record) in matched {
            let install = store.install(record);
            let folder = install.get("install_path").and_then(Value::as_str).unwrap_or_default();
            match list.iter_mut().find(|g| app_name_of(g) == Some(app)) {
                Some(game) => {
                    let installed = game.get("is_installed").and_then(Value::as_bool) == Some(true)
                        && game.pointer("/install/install_path").and_then(Value::as_str).is_some_and(|p| same_install_path(p, folder));
                    if !installed {
                        set_installed(game, install);
                    } else if was_stamped {
                        continue;
                    }
                    changed.push((app.clone(), listed_dlc(game) || is_dlc(record)));
                }
                None => {
                    let theirs = theirs.get_or_insert_with(|| heroic_list(store, heroic));
                    let Some(mut game) = new_entry(paths, heroic, store, app, record, theirs) else { continue };
                    set_installed(&mut game, install);
                    changed.push((app.clone(), listed_dlc(&game) || is_dlc(record)));
                    list.push(game);
                }
            }
        }
        if changed.is_empty() {
            if let Some(unlisted) = unlisted {
                *doc = unlisted;
            }
        } else {
            let stamps = obj.entry("__timestamp").or_insert_with(|| json!({}));
            if !stamps.is_object() {
                *stamps = json!({});
            }
            stamps.as_object_mut().expect("object").insert(key.into(), json!(js_date_now()));
        }
        Ok(changed.into_iter().filter(|(_, dlc)| !dlc).map(|(app, _)| app).collect())
    })
}

fn listed_dlc(game: &Value) -> bool {
    game.pointer("/install/is_dlc").and_then(Value::as_bool) == Some(true)
}

fn set_installed(game: &mut Value, mut install: Value) {
    if listed_dlc(game) {
        install["is_dlc"] = json!(true);
    }
    if !game.is_object() {
        *game = json!({});
    }
    let obj = game.as_object_mut().expect("object");
    obj.insert("is_installed".into(), json!(true));
    obj.insert("install".into(), install);
}

fn heroic_list(store: Store, heroic: &Path) -> Vec<Value> {
    let doc = json_store::read_value(&store.heroic_cache(heroic)).ok();
    doc.and_then(|d| d.get(store.list_key())?.as_array().cloned()).unwrap_or_default()
}

fn new_entry(paths: &DataPaths, heroic: &Path, store: Store, app: &str, record: &Value, theirs: &[Value]) -> Option<Value> {
    if let Some(game) = theirs.iter().find(|g| app_name_of(g) == Some(app)) {
        return Some(game.clone());
    }
    let folder = record.get(store.path_key()).and_then(Value::as_str).unwrap_or_default();
    let folder_name = Path::new(folder).file_name().map(|n| n.to_string_lossy().into_owned()).filter(|n| !n.is_empty());
    match store {
        Store::Epic => {
            let metadata = [paths.legendary_config_dir(), heroic.join("legendaryConfig/legendary")]
                .iter()
                .find_map(|dir| json_store::read_value(&metadata_file(dir, app)).ok().filter(|m| m.get("metadata").is_some()));
            if let Some(metadata) = metadata {
                return heronite_epic::library::game_info(app, &metadata, Some(record));
            }
            let title = record.get("title").and_then(Value::as_str).filter(|t| !t.is_empty()).unwrap_or(app);
            Some(json!({
                "runner": "legendary",
                "app_name": app,
                "title": title,
                "folder_name": folder_name.unwrap_or_else(|| app.to_string()),
                "canRunOffline": record.get("can_run_offline").and_then(Value::as_bool).unwrap_or(false),
                "is_linux_native": false,
                "is_mac_native": record.get("platform").and_then(Value::as_str) == Some("Mac"),
            }))
        }
        Store::Gog => {
            let platform = record.get("platform").and_then(Value::as_str).unwrap_or_default();
            let title = gog_title(Path::new(folder), app).or(folder_name.clone()).unwrap_or_else(|| app.to_string());
            Some(json!({
                "runner": "gog",
                "app_name": app,
                "title": title,
                "folder_name": folder_name.unwrap_or_else(|| app.to_string()),
                "canRunOffline": true,
                "is_linux_native": platform.eq_ignore_ascii_case("linux"),
                "is_mac_native": platform.eq_ignore_ascii_case("osx"),
            }))
        }
        Store::Amazon => nile_entitlement(heroic, app).or_else(|| {
            Some(json!({
                "runner": "nile",
                "app_name": app,
                "title": folder_name.clone().unwrap_or_else(|| app.to_string()),
                "folder_name": folder_name.unwrap_or_else(|| app.to_string()),
                "canRunOffline": true,
                "is_linux_native": false,
                "is_mac_native": false,
            }))
        }),
    }
}

fn gog_title(folder: &Path, app: &str) -> Option<String> {
    let info = json_store::read_value(&folder.join(format!("goggame-{app}.info"))).ok();
    let name = info.as_ref().and_then(|i| i.get("name")).and_then(Value::as_str).map(str::trim).filter(|n| !n.is_empty());
    name.map(str::to_owned).or_else(|| {
        let text = std::fs::read_to_string(folder.join("gameinfo")).ok()?;
        text.lines().next().map(str::trim).filter(|n| !n.is_empty()).map(str::to_owned)
    })
}

fn nile_entitlement(heroic: &Path, app: &str) -> Option<Value> {
    let doc = json_store::read_value(&heroic.join("nile_config/nile/library.json")).ok()?;
    let entry = doc.as_array()?.iter().find(|e| e.pointer("/product/id").and_then(Value::as_str) == Some(app))?;
    let text = |pointer: &str| entry.pointer(pointer).and_then(Value::as_str).unwrap_or_default().to_string();
    let details = |key: &str| text(&format!("/product/productDetail/details/{key}"));
    let first = |options: [String; 2]| options.into_iter().find(|s| !s.is_empty()).unwrap_or_default();
    let title = Some(text("/product/title")).filter(|t| !t.is_empty()).unwrap_or_else(|| "???".into());
    let icon = text("/product/productDetail/iconUrl");
    let folder = remove_special_characters(&title);
    let description = details("shortDescription");
    let genres: Vec<Value> = entry
        .pointer("/product/productDetail/details/genres")
        .and_then(Value::as_array)
        .map(|g| g.iter().filter(|v| v.is_string()).cloned().collect())
        .unwrap_or_default();
    Some(json!({
        "runner": "nile",
        "app_name": app,
        "title": title,
        "art_cover": first([details("backgroundUrl2"), icon.clone()]),
        "art_square": icon,
        "art_logo": details("logoUrl"),
        "art_background": first([details("backgroundUrl1"), details("backgroundUrl2")]),
        "developer": details("developer"),
        "description": description,
        "folder_name": if folder.is_empty() { app.to_string() } else { folder },
        "is_linux_native": false,
        "is_mac_native": false,
        "cloud_save_enabled": false,
        "canRunOffline": true,
        "extra": {
            "about": {"description": description},
            "genres": genres,
            "releaseDate": details("releaseDate"),
            "screenshots": entry.pointer("/product/productDetail/details/screenshots").filter(|s| s.is_array()).cloned().unwrap_or_else(|| json!([])),
        },
    }))
}

/// How many store games brought from Heroic (its install records here,
/// `install_origins` [`Origin::Heroic`]) the Collection lists as installed
/// now: each needs its entry in this app's (stamped) library file of the
/// store, installed there (for GOG: with its record in
/// `gog_store/installed.json`), and not a DLC.
pub fn store_games_in_collection(paths: &DataPaths) -> usize {
    let origins = install_origins::by_origin(paths, Origin::Heroic);
    if origins.is_empty() {
        return 0;
    }
    let mut libraries: [Option<Vec<Value>>; 3] = [None, None, None];
    let mut records: [Option<Vec<(String, Value)>>; 3] = [None, None, None];
    let index = |s: Store| match s {
        Store::Epic => 0,
        Store::Gog => 1,
        Store::Amazon => 2,
    };
    origins
        .iter()
        .filter(|(runner, app, _)| {
            let Some(store) = Store::from_runner(runner) else { return false };
            let i = index(store);
            let games = libraries[i].get_or_insert_with(|| {
                let doc = json_store::read_value(&store.cache(paths)).ok();
                doc.and_then(|d| stamped(&d, store.list_key()).cloned()).unwrap_or_default()
            });
            let Some(game) = games.iter().find(|g| app_name_of(g) == Some(app)) else { return false };
            let record = records[i].get_or_insert_with(|| store.records(&store.target(paths))).iter().find(|(id, _)| id == app);
            let installed = match store {
                Store::Gog => record.is_some(),
                _ => game.get("is_installed").and_then(Value::as_bool) == Some(true),
            };
            installed && !listed_dlc(game) && !record.is_some_and(|(_, r)| is_dlc(r))
        })
        .count()
}

// The tests use Linux's folders and paths.
#[cfg(all(test, unix))]
mod tests {
    use std::collections::BTreeSet;

    use heronite_data::launchers::Launcher;

    use super::*;
    use crate::heroic::{detect, sync as heroic_sync};
    use crate::Report;

    fn w(p: &Path, s: &str) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, s).unwrap();
    }

    fn in_collection(paths: &DataPaths) -> usize {
        crate::collection::counts(paths).get(&Launcher::Heroic).copied().unwrap_or(0) + store_games_in_collection(paths)
    }

    struct Setup {
        _dir: tempfile::TempDir,
        home: PathBuf,
        heroic: PathBuf,
        games: PathBuf,
        paths: DataPaths,
    }

    impl Setup {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let home = dir.path().join("home");
            let heroic = home.join(".config/heroic");
            w(&heroic.join("config.json"), "{}");
            let games = dir.path().join("games");
            let paths = DataPaths::at(dir.path().join("data"));
            Setup { home, heroic, games, paths, _dir: dir }
        }

        fn folder(&self, name: &str) -> String {
            std::fs::create_dir_all(self.games.join(name)).unwrap();
            self.games.join(name).to_string_lossy().into_owned()
        }

        fn heroic_file(&self, rel: &str, v: Value) {
            w(&self.heroic.join(rel), &v.to_string());
        }

        fn library(&self) -> Library {
            detect(&self.home, &self.paths).unwrap().unwrap().heroic.unwrap()
        }

        fn sync(&self) -> Report {
            heroic_sync(&self.paths, &self.library(), &BTreeSet::new()).unwrap()
        }

        fn collection(&self) -> heronite_data::Library {
            heronite_data::Library::load(&self.paths).unwrap()
        }
    }

    fn epic_metadata(title: &str, tall: &str) -> Value {
        json!({"app_name": "x", "metadata": {
            "title": title, "namespace": "ns", "developer": "Remedy",
            "keyImages": [{"type": "DieselGameBoxTall", "url": tall}, {"type": "DieselGameBox", "url": "https://img/wide.jpg"}],
            "releaseInfo": [{"platform": ["Windows"]}],
            "customAttributes": {"CanRunOffline": {"value": "true"}, "FolderName": {"value": "Control"}}}})
    }

    #[test]
    fn a_disabled_store_is_skipped_even_if_the_preview_already_found_it() {
        let s = Setup::new();
        s.heroic_file(
            "legendaryConfig/legendary/installed.json",
            json!({
                "ctl": {"app_name": "ctl", "title": "Control", "install_path": s.folder("Control"), "platform": "Windows"}
            }),
        );
        s.heroic_file(
            "sideload_apps/library.json",
            json!({
                "games": [{"app_name":"manual", "runner":"sideload", "title":"Manual", "install":{"executable":"play"}}]
            }),
        );
        let before = s.library();
        assert_eq!(before.count(), 2);
        let epic = heronite_data::store_libraries::Source::Epic;
        epic.set_enabled(&s.paths, false).unwrap();
        assert_eq!(s.library().count(), 1);
        assert_eq!(heroic_sync(&s.paths, &before, &BTreeSet::new()).unwrap().added, 1);
        assert!(!s.paths.legendary_library().exists());
        assert!(!s.paths.legendary_config_dir().join("installed.json").exists());
        assert_eq!(in_collection(&s.paths), 1);
        epic.set_enabled(&s.paths, true).unwrap();
        assert_eq!(s.sync().added, 1);
    }

    #[test]
    fn games_of_stores_not_logged_in_here_show_from_heroics_libraries() {
        let s = Setup::new();
        let (control, witcher, fallout) = (s.folder("Control"), s.folder("Witcher 3"), s.folder("Fallout 3"));
        s.heroic_file(
            "legendaryConfig/legendary/installed.json",
            json!({"ctl": {"app_name": "ctl", "title": "Control", "install_path": control, "executable": "Control.exe",
                "platform": "Windows", "version": "1.0", "install_size": 2147483648u64, "is_dlc": false, "can_run_offline": true}}),
        );
        s.heroic_file("legendaryConfig/legendary/metadata/ctl.json", epic_metadata("Control", "https://img/ctl-tall.jpg"));
        s.heroic_file(
            "store_cache/legendary_library.json",
            json!({"library": [{"runner": "legendary", "app_name": "ctl", "title": "Control Ultimate", "art_square": "https://img/ctl.jpg",
                "is_installed": true, "install": {}}], "__timestamp": {"library": "x"}}),
        );
        s.heroic_file(
            "gog_store/installed.json",
            json!({"installed": [{"appName": "w3", "install_path": witcher, "platform": "windows", "install_size": "50 GiB", "version": "4.04"}]}),
        );
        s.heroic_file(
            "store_cache/gog_library.json",
            json!({"games": [{"runner": "gog", "app_name": "w3", "title": "The Witcher 3", "art_square": "https://img/w3.jpg", "install": {}}]}),
        );
        s.heroic_file("nile_config/nile/installed.json", json!([{"id": "amzn1.fo3", "path": fallout, "version": "v2", "size": 1024}]));
        s.heroic_file(
            "store_cache/nile_library.json",
            json!({"library": [{"runner": "nile", "app_name": "amzn1.fo3", "title": "Fallout 3", "art_square": "https://img/fo3.jpg", "install": {}}]}),
        );

        assert_eq!(s.sync(), Report { added: 3, updated: 0 });
        let collection = s.collection();
        for (key, label, title, cover) in [
            ("legendary_ctl", "Epic", "Control Ultimate", "https://img/ctl.jpg"),
            ("gog_w3", "GOG", "The Witcher 3", "https://img/w3.jpg"),
            ("nile_amzn1.fo3", "Amazon", "Fallout 3", "https://img/fo3.jpg"),
        ] {
            let game = collection.get(key).unwrap_or_else(|| panic!("{key} in the Collection"));
            assert!(game.installed, "{key}");
            assert_eq!((game.source_label, game.title.as_str()), (label, title));
            assert_eq!(game.game.art_square.as_deref(), Some(cover));
        }
        let ctl = collection.get("legendary_ctl").unwrap();
        assert_eq!(ctl.game.install.install_path.as_deref(), Some(control.as_str()));
        assert_eq!(ctl.game.install.install_size.as_deref(), Some("2 GiB"));
        assert_eq!(collection.get("nile_amzn1.fo3").unwrap().game.install.install_size.as_deref(), Some("1 KiB"));
        assert_eq!(collection.get("gog_w3").unwrap().game.install.install_path.as_deref(), Some(witcher.as_str()));
        assert!(metadata_file(&s.paths.legendary_config_dir(), "ctl").is_file(), "legendary's metadata came too");
        assert_eq!(store_games_in_collection(&s.paths), 3);
        assert_eq!(in_collection(&s.paths), 3);

        let before = std::fs::metadata(s.paths.legendary_library()).unwrap().modified().unwrap();
        assert_eq!(s.sync(), Report::default());
        assert_eq!(std::fs::metadata(s.paths.legendary_library()).unwrap().modified().unwrap(), before);
    }
}
