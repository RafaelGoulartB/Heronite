//! Heroic Games Launcher keeps its files where this app keeps its own, in
//! the same formats: the games added by hand there
//! (`sideload_apps/library.json`) are copied and start here, and its records
//! of the Epic, GOG and Amazon games it installed are added to this app's.

mod store_cache;

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use anyhow::Result;
use heronite_data::install_health::{is_path_storage_unavailable, MountCache, Mounts};
use heronite_data::install_origins::{self, same_install_path, Origin};
use heronite_data::launchers::Launcher;
use heronite_data::models::{LocalGameMeta, LocalMetaFile, TimestampFile};
use heronite_data::store_libraries::{self, Source};
use heronite_data::{json_store, DataPaths};
use serde_json::{json, Value};

use crate::{Found, Report};

pub use store_cache::store_games_in_collection;

const FLATPAK_ID: &str = "com.heroicgameslauncher.hgl";

/// What Heroic has that this app can take.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Library {
    /// Heroic's config folder.
    pub root: PathBuf,
    /// Its games added by hand (`sideload_apps/library.json` entries).
    pub sideload: Vec<Value>,
    /// Installed store games (Epic's DLC too), by store.
    pub installs: Vec<Installs>,
}

/// One store's install records.
#[derive(Debug, Clone, PartialEq)]
pub struct Installs {
    pub kind: Store,
    /// Entries whose folder exists.
    pub entries: Vec<(String, Value)>,
}

fn is_dlc(record: &Value) -> bool {
    record.get("is_dlc").and_then(Value::as_bool) == Some(true)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Store {
    /// legendary's `installed.json`: an object by app name.
    Epic,
    /// `gog_store/installed.json`: `{"installed": [ {appName, ...} ]}`.
    Gog,
    /// nile's `installed.json`: `[ {id, path, ...} ]`.
    Amazon,
}

impl Store {
    fn library(self) -> Source {
        match self {
            Store::Epic => Source::Epic,
            Store::Gog => Source::Gog,
            Store::Amazon => Source::Amazon,
        }
    }

    /// The Collection runner name of this store.
    pub fn runner(self) -> &'static str {
        self.library().runner()
    }

    /// Parses a Collection runner name back to a Heroic store.
    pub fn from_runner(runner: &str) -> Option<Self> {
        match runner {
            "legendary" => Some(Store::Epic),
            "gog" => Some(Store::Gog),
            "nile" => Some(Store::Amazon),
            _ => None,
        }
    }

    fn source(self, heroic: &Path) -> PathBuf {
        match self {
            Store::Epic => heroic.join("legendaryConfig/legendary/installed.json"),
            Store::Gog => heroic.join("gog_store/installed.json"),
            Store::Amazon => heroic.join("nile_config/nile/installed.json"),
        }
    }

    fn target(self, paths: &DataPaths) -> PathBuf {
        match self {
            Store::Epic => paths.legendary_config_dir().join("installed.json"),
            Store::Gog => paths.gog_installed(),
            Store::Amazon => paths.nile_config_dir().join("nile/installed.json"),
        }
    }

    fn read(self, file: &Path) -> Vec<(String, Value)> {
        let key = self.path_key();
        let folder_exists = |e: &Value| e.get(key).and_then(Value::as_str).is_some_and(|p| !p.is_empty() && Path::new(p).is_dir());
        self.records(file).into_iter().filter(|(_, e)| folder_exists(e)).collect()
    }
}

fn list_by(list: Option<&Value>, id: &str) -> Vec<(String, Value)> {
    list.and_then(Value::as_array)
        .map(|l| {
            l.iter()
                .filter_map(|e| {
                    let key = match e.get(id)? {
                        Value::String(s) if !s.is_empty() => s.clone(),
                        Value::Number(n) => n.to_string(),
                        _ => return None,
                    };
                    Some((key, e.clone()))
                })
                .collect()
        })
        .unwrap_or_default()
}

impl Library {
    /// The games the Collection gets: the ones added by hand and the
    /// installed store games (not their DLC).
    pub fn count(&self) -> usize {
        self.sideload.len() + self.installs.iter().map(|i| i.entries.iter().filter(|(_, e)| !is_dlc(e)).count()).sum::<usize>()
    }
}

fn candidates(home: &Path) -> Vec<(PathBuf, bool)> {
    if cfg!(windows) {
        vec![(roaming(home).join("heroic"), false)]
    } else {
        vec![
            (crate::xdg(home, "XDG_CONFIG_HOME", ".config").join("heroic"), false),
            (home.join(".var/app").join(FLATPAK_ID).join("config/heroic"), true),
        ]
    }
}

fn roaming(home: &Path) -> PathBuf {
    let own = std::env::var_os("USERPROFILE").is_some_and(|h| Path::new(&h) == home);
    std::env::var_os("APPDATA").filter(|_| own).map(PathBuf::from).unwrap_or_else(|| home.join("AppData").join("Roaming"))
}

/// Heroic's folder, unless it is this app's own.
pub fn detect(home: &Path, data: &DataPaths) -> Result<Option<Found>> {
    let candidates = candidates(home);
    let disabled = store_libraries::disabled(data);
    let same = |a: &Path, b: &Path| std::fs::canonicalize(a).ok().is_some_and(|a| std::fs::canonicalize(b).is_ok_and(|b| a == b));
    let mut found = candidates
        .into_iter()
        .filter(|(r, _)| (r.join("config.json").is_file() || r.join("store").is_dir()) && !same(r, &data.root))
        .map(|(root, flatpak)| (read_library(root, &disabled), flatpak));
    let Some(mut best) = found.next() else {
        return Ok(None);
    };
    for other in found {
        if other.0.count() > best.0.count() {
            best = other;
        }
    }
    let (heroic, flatpak) = best;
    Ok(Some(Found {
        launcher: Launcher::Heroic,
        location: heroic.root.clone(),
        flatpak,
        games: Vec::new(),
        galaxy: None,
        heroic: Some(heroic),
        in_use: false,
    }))
}

fn read_library(root: PathBuf, disabled: &BTreeSet<String>) -> Library {
    let sideload = json_store::read_value(&root.join("sideload_apps/library.json"))
        .ok()
        .and_then(|d| d.get("games").and_then(Value::as_array).cloned())
        .unwrap_or_default()
        .into_iter()
        .filter(|g| g.get("app_name").and_then(Value::as_str).is_some_and(|a| !a.is_empty()))
        .collect();
    let installs = [Store::Epic, Store::Gog, Store::Amazon]
        .into_iter()
        .filter(|kind| !disabled.contains(kind.library().id()))
        .map(|kind| Installs { kind, entries: kind.read(&kind.source(&root)) })
        .filter(|i| !i.entries.is_empty())
        .collect();
    Library { root, sideload, installs }
}

/// Copies what this app does not have yet; play time of the copied games
/// moves up to Heroic's.
pub fn sync(paths: &DataPaths, lib: &Library, removed: &BTreeSet<String>) -> Result<Report> {
    // A preview of the games to import may predate a change in Stores and apps.
    let disabled = store_libraries::disabled(paths);
    let mut filtered;
    let lib = if lib.installs.iter().any(|i| disabled.contains(i.kind.library().id())) {
        filtered = lib.clone();
        filtered.installs.retain(|i| !disabled.contains(i.kind.library().id()));
        &filtered
    } else {
        lib
    };
    let mut report = Report::default();
    let here: HashSet<String> = json_store::read_value(&paths.sideload_library())
        .ok()
        .and_then(|d| d.get("games").and_then(Value::as_array).cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|g| g.get("app_name").and_then(Value::as_str).map(str::to_owned))
        .collect();
    let new: Vec<&Value> = lib
        .sideload
        .iter()
        .filter(|g| g.get("app_name").and_then(Value::as_str).is_some_and(|a| !here.contains(a) && !removed.contains(a)))
        .collect();
    if !new.is_empty() {
        let played: TimestampFile = json_store::read(&lib.root.join("store/timestamp.json")).unwrap_or_default();
        let statuses = heronite_data::status::load_statuses(paths).unwrap_or_else(|_| heronite_data::status::default_statuses());
        json_store::update::<LocalMetaFile, _>(&paths.local_meta(), |file| {
            for g in &new {
                let app = g["app_name"].as_str().unwrap_or_default().to_string();
                let minutes = played.get(&app).map(|t| t.total_played.get()).unwrap_or(0.0);
                let executable = g.pointer("/install/executable").and_then(Value::as_str).filter(|e| !e.is_empty());
                file.games.entry(app.clone()).or_insert_with(|| LocalGameMeta {
                    app_name: app.clone(),
                    runner: "sideload".into(),
                    playnite_id: format!("heroic_{app}"),
                    source: Launcher::Heroic.id().into(),
                    launch_kind: if executable.is_some() { "executable" } else { "unavailable" }.into(),
                    title: g.get("title").and_then(Value::as_str).unwrap_or(&app).to_string(),
                    remapped_executable: executable.map(str::to_owned),
                    completion_status_id: Some(heronite_data::status::inferred_status_id(minutes, &statuses)),
                    ..Default::default()
                });
            }
            Ok(())
        })?;
        json_store::update_value(&paths.sideload_library(), |doc| {
            if !doc.is_object() {
                *doc = json!({});
            }
            let games = doc.as_object_mut().expect("object").entry("games").or_insert_with(|| json!([]));
            if !games.is_array() {
                *games = json!([]);
            }
            games.as_array_mut().expect("array").extend(new.iter().map(|g| (*g).clone()));
            Ok(())
        })?;
        report.added += new.len();
    }
    let mut merged: HashSet<(Store, String)> = HashSet::new();
    for installs in &lib.installs {
        let ids = merge_installs(paths, installs)?;
        report.added += installs.entries.iter().filter(|(id, e)| ids.contains(id) && !is_dlc(e)).count();
        merged.extend(ids.into_iter().map(|id| (installs.kind, id)));
    }
    record_matching_origins(paths, lib);
    // Also the records an earlier import brought without their library
    // entries: those games show in the Collection only now.
    let shown = store_cache::sync(paths, lib);
    report.updated += shown.iter().filter(|g| !merged.contains(*g)).count();
    let settings = copy_settings(paths, lib, removed)?;
    if settings > 0 {
        log::info!("Brought the game settings (Wine prefix) of {settings} game(s) from Heroic");
    }
    let played: TimestampFile = json_store::read(&lib.root.join("store/timestamp.json")).unwrap_or_default();
    let entries: Vec<_> = lib
        .sideload
        .iter()
        .filter_map(|g| g.get("app_name").and_then(Value::as_str))
        .filter_map(|app| {
            let t = played.get(app)?;
            Some((app.to_string(), t.total_played.get().max(0.0).round() as u64, t.last_played.clone().filter(|l| !l.is_empty()), None))
        })
        .collect();
    let new: HashSet<&str> = new.iter().filter_map(|g| g.get("app_name").and_then(Value::as_str)).collect();
    report.updated += crate::collection::raise_playtime(paths, &entries)?.iter().filter(|app| !new.contains(app.as_str())).count();
    if report.added > 0 {
        log::info!("Brought {} game(s) and install record(s) from Heroic", report.added);
    }
    Ok(report)
}

fn merge_installs(paths: &DataPaths, installs: &Installs) -> Result<HashSet<String>> {
    let target = installs.kind.target(paths);
    let have: HashSet<String> = installs.kind.read_ids(&target);
    let missing: Vec<&(String, Value)> = installs.entries.iter().filter(|(id, _)| !have.contains(id)).collect();
    if missing.is_empty() {
        return Ok(HashSet::new());
    }
    if let Some(dir) = target.parent() {
        std::fs::create_dir_all(dir)?;
    }
    json_store::update_value(&target, |doc| {
        match installs.kind {
            Store::Epic => {
                if !doc.is_object() {
                    *doc = json!({});
                }
                let map = doc.as_object_mut().expect("object");
                for (id, e) in &missing {
                    map.insert(id.clone(), e.clone());
                }
            }
            Store::Gog => {
                if !doc.is_object() {
                    *doc = json!({});
                }
                let list = doc.as_object_mut().expect("object").entry("installed").or_insert_with(|| json!([]));
                if !list.is_array() {
                    *list = json!([]);
                }
                list.as_array_mut().expect("array").extend(missing.iter().map(|(_, e)| e.clone()));
            }
            Store::Amazon => {
                if !doc.is_array() {
                    *doc = json!([]);
                }
                doc.as_array_mut().expect("array").extend(missing.iter().map(|(_, e)| e.clone()));
            }
        }
        Ok(())
    })?;
    let path_key = installs.kind.path_key();
    let runner = installs.kind.runner();
    for (id, entry) in &missing {
        if let Some(folder) = entry.get(path_key).and_then(Value::as_str).filter(|p| !p.is_empty()) {
            let _ = install_origins::record(paths, runner, id, Origin::Heroic, folder);
        }
    }
    Ok(missing.into_iter().map(|(id, _)| id.clone()).collect())
}

fn record_matching_origins(paths: &DataPaths, lib: &Library) {
    let existing = install_origins::load(paths);
    for installs in &lib.installs {
        let key = installs.kind.path_key();
        let runner = installs.kind.runner();
        let here = installs.kind.records(&installs.kind.target(paths));
        fn entry_path<'a>(e: &'a Value, key: &str) -> Option<&'a str> {
            e.get(key).and_then(Value::as_str).filter(|p| !p.is_empty())
        }
        for (id, theirs) in &installs.entries {
            if existing.contains_key(&heronite_data::models::game_key(runner, id)) {
                continue;
            }
            let Some(their_path) = entry_path(theirs, key) else { continue };
            if here.iter().any(|(i, mine)| i == id && entry_path(mine, key).is_some_and(|mp| same_install_path(mp, their_path))) {
                let _ = install_origins::record(paths, runner, id, Origin::Heroic, their_path);
            }
        }
    }
}

/// Store installs previously imported from Heroic that Heroic no longer lists
/// and whose folder is gone on a mounted volume (never returns installs on an
/// unmounted/offline drive).
pub fn gone_installs(paths: &DataPaths, lib: &Library, mounts: &Mounts) -> Vec<(Store, String)> {
    let cache = MountCache::load(paths);
    let heroic_raw = |store: Store| -> HashSet<String> { store.read_ids(&store.source(&lib.root)) };
    let mut raw_by_store: [Option<HashSet<String>>; 3] = [None, None, None];
    let store_idx = |s: Store| match s {
        Store::Epic => 0,
        Store::Gog => 1,
        Store::Amazon => 2,
    };

    let disabled = store_libraries::disabled(paths);
    let mut gone = Vec::new();
    for (runner, app, origin_path) in install_origins::by_origin(paths, Origin::Heroic) {
        let Some(store) = Store::from_runner(&runner) else { continue };
        if disabled.contains(store.library().id()) {
            continue;
        }
        let here = store.records(&store.target(paths));
        let key = store.path_key();
        let current_path = here
            .iter()
            .find(|(id, _)| id == &app)
            .and_then(|(_, e)| e.get(key).and_then(Value::as_str))
            .map(str::trim)
            .filter(|p| !p.is_empty());
        let Some(current_path) = current_path else {
            // Already gone from Heronite's installed file: clean up stale origin.
            install_origins::forget(paths, &runner, &app);
            continue;
        };
        if !same_install_path(current_path, &origin_path) {
            // Reinstalled or moved by Heronite itself: no longer Heroic's.
            install_origins::forget(paths, &runner, &app);
            continue;
        }
        let idx = store_idx(store);
        let in_heroic = raw_by_store[idx].get_or_insert_with(|| heroic_raw(store));
        if in_heroic.contains(&app) {
            continue;
        }
        let game_key = format!("{runner}_{app}");
        if is_path_storage_unavailable(Path::new(current_path), cache.get(&game_key), mounts) {
            continue;
        }
        // Heroic dropped the record and the drive is mounted: if the folder or
        // its essential marker is gone, confirm external uninstall.
        let dir = Path::new(current_path);
        let files_present = match store {
            Store::Gog => {
                dir.is_dir()
                    && (dir.join(format!("goggame-{app}.info")).is_file()
                        || dir.join("start.sh").is_file()
                        || dir.join("gameinfo").is_file())
            }
            Store::Amazon => dir.is_dir() && dir.join("fuel.json").is_file(),
            Store::Epic => dir.is_dir() && std::fs::read_dir(dir).is_ok_and(|mut rd| rd.next().is_some()),
        };
        if !files_present {
            gone.push((store, app));
        }
    }
    gone
}

fn copy_settings(paths: &DataPaths, lib: &Library, removed: &BTreeSet<String>) -> Result<usize> {
    let mut apps: Vec<&str> = lib.sideload.iter().filter_map(|g| g.get("app_name").and_then(Value::as_str)).collect();
    for installs in &lib.installs {
        let key = installs.kind.path_key();
        let here = installs.kind.records(&installs.kind.target(paths));
        let folder = |e: &Value| e.get(key).and_then(Value::as_str).map(str::to_owned);
        apps.extend(
            installs
                .entries
                .iter()
                .filter(|(id, theirs)| here.iter().any(|(i, mine)| i == id && folder(mine).is_some() && folder(mine) == folder(theirs)))
                .map(|(id, _)| id.as_str()),
        );
    }
    let source = DataPaths::at(&lib.root);
    let defaults = std::cell::LazyCell::new(|| heronite_data::game_config::load_global(&source, ""));
    let mut copied = 0;
    for app in apps.into_iter().filter(|a| !removed.contains(*a)) {
        let dest = paths.game_config(app);
        if copy_new(&source.game_config(app), &dest)? {
            if let Err(err) = heronite_data::game_config::migrate_game_snapshot(&dest, app, &defaults) {
                log::warn!("Could not migrate {}: {err:#}", dest.display());
            }
            copied += 1;
        }
    }
    Ok(copied)
}

fn copy_new(from: &Path, to: &Path) -> Result<bool> {
    if !from.is_file() || to.exists() {
        return Ok(false);
    }
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // `create_new`: a file this app writes meanwhile is never replaced.
    let mut out = match std::fs::OpenOptions::new().write(true).create_new(true).open(to) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    if let Err(e) = std::io::copy(&mut std::fs::File::open(from)?, &mut out) {
        drop(out);
        let _ = std::fs::remove_file(to);
        return Err(e.into());
    }
    Ok(true)
}

impl Store {
    fn path_key(self) -> &'static str {
        if self == Store::Amazon {
            "path"
        } else {
            "install_path"
        }
    }

    fn records(self, file: &Path) -> Vec<(String, Value)> {
        let Ok(doc) = json_store::read_value(file) else { return Vec::new() };
        match self {
            Store::Epic => doc.as_object().map(|o| o.iter().map(|(k, v)| (k.clone(), v.clone())).collect()).unwrap_or_default(),
            Store::Gog => list_by(doc.get("installed"), "appName"),
            Store::Amazon => list_by(Some(&doc), "id"),
        }
    }

    fn read_ids(self, file: &Path) -> HashSet<String> {
        self.records(file).into_iter().map(|(id, _)| id).collect()
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn w(p: &Path, s: &str) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, s).unwrap();
    }

    #[test]
    fn later_imports_inherit_heronite_defaults_without_editing_heroic() {
        use heronite_data::game_config::{default_game_settings, load_game, load_global, set_global_setting};
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        let heroic = DataPaths::at(dir.path().join("heroic"));
        let wrapper = json!([{"exe":"game-performance"}]);
        set_global_setting(&paths, "/h", "wrapperOptions", wrapper.clone()).unwrap();
        let old = default_game_settings(&load_global(&heroic, "/h"), true, "/h");
        let original = json!({"abc":old,"explicit":true,"version":"v0"}).to_string();
        w(&heroic.game_config("abc"), &original);
        let lib = Library { root: heroic.root.clone(), sideload: vec![json!({"app_name":"abc"})], ..Default::default() };
        assert_eq!(copy_settings(&paths, &lib, &BTreeSet::new()).unwrap(), 1);
        assert_eq!(load_game(&paths, "abc", "/h")["wrapperOptions"], wrapper);
        assert_eq!(std::fs::read_to_string(heroic.game_config("abc")).unwrap(), original);
    }

    #[test]
    fn copies_new_hand_added_games_and_install_records_once() {
        let h = tempfile::tempdir().unwrap();
        let home = h.path().join("home");
        let heroic = home.join(".config/heroic");
        let games = h.path().join("games");
        std::fs::create_dir_all(games.join("Control")).unwrap();
        std::fs::create_dir_all(games.join("Witcher")).unwrap();
        w(&heroic.join("config.json"), "{}");
        w(
            &heroic.join("sideload_apps/library.json"),
            r#"{"games":[{"runner":"sideload","app_name":"abc","title":"Doom","is_installed":true,"install":{"executable":"/g/doom.exe","platform":"Windows"}}]}"#,
        );
        w(&heroic.join("GamesConfig/abc.json"), r#"{"abc":{"wineVersion":{"name":"GE"}}}"#);
        w(
            &heroic.join("store/timestamp.json"),
            r#"{"abc":{"firstPlayed":"2025-01-01T00:00:00.000Z","lastPlayed":"2025-02-01T00:00:00.000Z","totalPlayed":42}}"#,
        );
        let control = games.join("Control").to_string_lossy().into_owned();
        w(
            &heroic.join("legendaryConfig/legendary/installed.json"),
            &format!(r#"{{"ctl":{{"app_name":"ctl","install_path":"{control}"}},"gone":{{"app_name":"gone","install_path":"/nowhere"}}}}"#),
        );
        let witcher = games.join("Witcher").to_string_lossy().into_owned();
        w(&heroic.join("gog_store/installed.json"), &format!(r#"{{"installed":[{{"appName":"w3","install_path":"{witcher}"}}]}}"#));

        let paths = DataPaths::at(h.path().join("data"));
        let found = detect(&home, &paths).unwrap().unwrap();
        assert_eq!(found.count(Default::default()), 3);
        let lib = found.heroic.as_ref().unwrap();
        assert_eq!(sync(&paths, lib, &BTreeSet::new()).unwrap(), Report { added: 3, updated: 0 });

        let collection = heronite_data::Library::load(&paths).unwrap();
        let doom = collection.get("sideload_abc").unwrap();
        assert_eq!(doom.source_label, "Heroic");
        assert_eq!(doom.playtime_minutes, 42);
        assert!(paths.game_config("abc").is_file());
        let epic = json_store::read_value(&paths.legendary_config_dir().join("installed.json")).unwrap();
        assert!(epic.get("ctl").is_some() && epic.get("gone").is_none());
        let gog = json_store::read_value(&paths.gog_installed()).unwrap();
        assert_eq!(gog["installed"][0]["appName"], "w3");

        assert_eq!(sync(&paths, lib, &BTreeSet::new()).unwrap(), Report::default());
    }
}
