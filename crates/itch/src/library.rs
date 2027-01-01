use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, MutexGuard};

use anyhow::{anyhow, Context, Result};
use heronite_data::models::{ITCH_APP, OTHER_INSTALLS};
use heronite_data::store_libraries::Source;
use heronite_data::{json_store, DataPaths};
use heronite_epic::cache_store::CacheStore;
use heronite_epic::session::SessionExpired;
use heronite_epic::util::{file_size, remove_special_characters};
use heronite_i18n::tr;
use heronite_launch::settings::GlobalSettings;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::butler::{self, Butler, Daemon};
use crate::db::{self, Account, Cave, Owned};
use crate::{files, itch_app};

const CACHE: &str = "itch_library";
const KEY: &str = "library";
/// The switch in `config.json` for the games of the account's collections it does not own; off without it.
pub const KEY_COLLECTION_GAMES: &str = "heroniteItchCollectionGames";

/// `store_cache/itch_collections.json`.
#[derive(Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Collections {
    profile_id: i64,
    collections: Vec<Collection>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Collection {
    id: i64,
    title: String,
    /// butler's time of the reading `games` comes from.
    read_at: String,
    games: Vec<i64>,
}

fn store(paths: &DataPaths) -> CacheStore<'_> {
    CacheStore::new(paths, CACHE, None)
}

/// One at a time: checking the account's key saves its profile again, which would bring back one a sign-out or another sign-in just
/// removed.
pub(crate) fn account_lock() -> MutexGuard<'static, ()> {
    static ACCOUNT: Mutex<()> = Mutex::new(());
    ACCOUNT.lock().unwrap_or_else(|e| e.into_inner())
}

/// Starts butler with the account's key checked: a key itch.io refuses is an expired sign-in.
pub(crate) fn signed_in(paths: &DataPaths, butler: &Butler) -> Result<(Daemon, Account)> {
    let _one = account_lock();
    let account = db::account(paths).ok_or_else(|| anyhow!(SessionExpired).context(tr!("You are not signed in to itch.io")))?;
    let mut daemon = butler.start(paths)?;
    if let Err(err) = daemon.call("Profile.UseSavedLogin", json!({ "profileId": account.profile_id })) {
        return Err(err.context(SessionExpired).context(tr!("itch.io refused the API key: sign in again")));
    }
    Ok((daemon, account))
}

/// Whether the library also has the games of the account's collections it does not own.
pub fn collection_games_shown(paths: &DataPaths) -> bool {
    GlobalSettings::load(paths).flag_or(KEY_COLLECTION_GAMES, false)
}

/// Asks itch.io for the games the account owns and its collections, then
/// rebuilds the library file.
pub fn refresh(paths: &DataPaths, butler: &Butler) -> Result<usize> {
    if !Source::Itch.enabled(paths) {
        return Ok(0);
    }
    let (mut daemon, account) = signed_in(paths, butler)?;
    daemon.call("Fetch.ProfileOwnedKeys", json!({ "profileId": account.profile_id, "fresh": true, "limit": 1 }))?;
    if !Source::Itch.enabled(paths) {
        return Ok(0);
    }
    // Without them the library still has the owned games, and the collections as they were last read.
    if let Err(err) = refresh_collections(paths, &mut |method, params| daemon.call(method, params), account.profile_id) {
        log::warn!("itch: reading the collections: {err:#}");
    }
    drop(daemon);
    write_library(paths)
}

fn refresh_collections(paths: &DataPaths, call: &mut dyn FnMut(&str, Value) -> Result<Value>, profile_id: i64) -> Result<()> {
    // One at a time: one started before the account signed out and in again would save its older reading last.
    static READING: Mutex<()> = Mutex::new(());
    let _one = READING.lock().unwrap_or_else(|e| e.into_inner());
    match fetch_collections(paths, call, profile_id)? {
        Some(collections) => save_collections(paths, profile_id, collections),
        None => Ok(()),
    }
}

/// Reads the account's collections; the ones that did not change are kept as saved. `None` when the account signed out meanwhile.
fn fetch_collections(
    paths: &DataPaths,
    call: &mut dyn FnMut(&str, Value) -> Result<Value>,
    profile_id: i64,
) -> Result<Option<Vec<Collection>>> {
    let conn;
    let list = {
        // butler saves the profile again with its collections: not one that signed out meanwhile.
        let _one = account_lock();
        if !is_signed_in(paths, profile_id) {
            return Ok(None);
        }
        call("Fetch.ProfileCollections", json!({ "profileId": profile_id, "fresh": true, "limit": 1 }))?;
        conn = db::open(paths)?.context("butler has no database")?;
        db::collections(&conn, profile_id)?
    };
    let mut saved: HashMap<i64, Collection> = saved_collections(paths, profile_id).into_iter().map(|c| (c.id, c)).collect();
    let mut collections = Vec::new();
    for (id, title) in list {
        let old = saved.remove(&id);
        let mut read = |fresh: bool| {
            call("Fetch.Collection.Games", json!({ "profileId": profile_id, "collectionId": id, "fresh": fresh, "limit": 1 }))
        };
        let games = (|| -> Result<Option<Collection>> {
            // butler knows from the list which ones changed.
            let stale = read(false)?.get("stale").and_then(Value::as_bool) == Some(true);
            let read_at = db::collection_read_at(&conn, id)?;
            if !stale && old.as_ref().is_some_and(|c| Some(&c.read_at) == read_at.as_ref()) {
                return Ok(None);
            }
            read(true)?;
            let read_at = db::collection_read_at(&conn, id)?.context("butler did not save the collection")?;
            Ok(Some(Collection { id, title: String::new(), read_at, games: db::collection_games(&conn, id)? }))
        })();
        let collection = match games {
            Ok(new) => new.or(old),
            Err(err) if butler::is_offline(&err) => return Err(err),
            // One that cannot be read keeps the games it had, and the others are still read.
            Err(err) => {
                log::warn!("itch: reading the games of collection {id}: {err:#}");
                old
            }
        };
        collections.extend(collection.map(|c| Collection { title, ..c }));
    }
    Ok(Some(collections))
}

/// The account's collections as last read.
fn saved_collections(paths: &DataPaths, profile_id: i64) -> Vec<Collection> {
    let saved: Collections = json_store::read(&paths.itch_collections()).unwrap_or_default();
    if saved.profile_id == profile_id {
        saved.collections
    } else {
        Vec::new()
    }
}

fn save_collections(paths: &DataPaths, profile_id: i64, collections: Vec<Collection>) -> Result<()> {
    let _one = account_lock();
    if is_signed_in(paths, profile_id) {
        json_store::write(&paths.itch_collections(), &Collections { profile_id, collections })?;
    }
    Ok(())
}

/// Forgets the saved collections, unless they are those of the account `but`.
pub(crate) fn forget_collections(paths: &DataPaths, but: Option<i64>) {
    let file = paths.itch_collections();
    let saved: Collections = json_store::read(&file).unwrap_or_default();
    if !file.exists() || but == Some(saved.profile_id) {
        return;
    }
    if let Err(err) = std::fs::remove_file(&file) {
        log::warn!("itch: deleting {}: {err}", file.display());
    }
}

fn is_signed_in(paths: &DataPaths, profile_id: i64) -> bool {
    db::account(paths).is_some_and(|a| a.profile_id == profile_id)
}

/// Rebuilds the library from butler's database and games linked from the itch app, without the network.
pub fn write_library(paths: &DataPaths) -> Result<usize> {
    // One at a time: the last one to start, which saw the last change, is also the last one to save.
    static WRITING: Mutex<()> = Mutex::new(());
    let _one = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    let games = build(paths)?;
    store(paths).set_games(Source::Itch, KEY, games)
}

/// With reading off, a rebuild updates known entries but cannot remove a
/// missing one. Drop only the exact link we just removed if it is still there.
pub(crate) fn after_unlink(paths: &DataPaths, app: &str, folder: &std::path::Path) -> Result<()> {
    write_library(paths)?;
    if !Source::Itch.enabled(paths) {
        json_store::update_value_if_changed(&paths.itch_library(), |doc| {
            if let Some(Value::Array(list)) = doc.get_mut(KEY) {
                list.retain(|g| g["app_name"] != app || g["install"]["install_path"].as_str() != folder.to_str());
            }
            Ok(())
        })?;
    }
    Ok(())
}

fn build(paths: &DataPaths) -> Result<Vec<Value>> {
    build_with(paths, itch_app::Listed::of(paths))
}

pub(crate) fn build_with(paths: &DataPaths, app: Option<itch_app::Listed>) -> Result<Vec<Value>> {
    let conn = db::open(paths)?;
    let mut installs = conn.as_ref().map(db::caves).transpose()?.unwrap_or_default();
    if let Some(app) = &app {
        app.leave_butlers(&mut installs);
    }
    let mut linked = HashMap::new();
    for (game, cave) in itch_app::installs(paths, &installs)? {
        linked.entry(game.id).or_insert(game);
        installs.push(cave);
    }
    // Each game's installs, the one Play starts and its other ones.
    let mut caves: HashMap<i64, Cave> = HashMap::new();
    let mut others: HashMap<i64, Vec<Cave>> = HashMap::new();
    for cave in files::main_first(installs, &files::Picks::read(paths)) {
        match caves.entry(cave.game_id) {
            Entry::Vacant(e) => {
                e.insert(cave);
            }
            Entry::Occupied(_) => others.entry(cave.game_id).or_default().push(cave),
        }
    }
    // butler on Linux keeps no program for a Windows-only game (the itch app
    // runs none): it is asked for the Windows one, to run under Wine.
    if !cfg!(windows) && caves.values().any(|c| c.program.is_none()) {
        if let Some(butler) = Butler::locate(paths) {
            for cave in caves.values_mut().filter(|c| c.program.is_none() && c.folder.is_dir()) {
                match butler.configure(&cave.folder, "windows") {
                    Ok(verdict) => cave.program = db::program_in(&verdict, &cave.folder).filter(|p| p.windows),
                    Err(err) => log::warn!("itch: looking for the program in {}: {err:#}", cave.folder.display()),
                }
            }
        }
    }
    // The account's games and, signed in or out, the installed ones.
    let account = db::account(paths);
    let (mut games, acquired) = match (&conn, &account) {
        (Some(conn), Some(account)) => (db::owned(conn, account.user_id)?, db::acquired(conn, account.user_id)?),
        _ => (Vec::new(), HashMap::new()),
    };
    let mut known: HashSet<_> = games.iter().map(|g| g.id).collect();
    if let Some(conn) = &conn {
        games.extend(db::installed(conn)?.into_iter().filter(|g| known.insert(g.id)));
    }
    let mut collections: HashMap<i64, Vec<String>> = HashMap::new();
    for collection in account.as_ref().map(|a| saved_collections(paths, a.profile_id)).unwrap_or_default() {
        for game in collection.games {
            collections.entry(game).or_default().push(collection.title.clone());
        }
    }
    if let Some(conn) = conn.filter(|_| !collections.is_empty() && collection_games_shown(paths)) {
        let others: Vec<i64> = collections.keys().copied().filter(|id| !known.contains(id)).collect();
        games.extend(db::games_and_tools(&conn, &others)?.into_iter().filter(|g| known.insert(g.id)));
    }
    // The current account's metadata wins over an older receipt, even if a
    // game's title or URL has changed since it was installed.
    games.extend(linked.values().filter(|g| !known.contains(&g.id)).cloned());
    games.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()).then(a.id.cmp(&b.id)));
    Ok(games
        .iter()
        .filter(|g| g.windows || (g.linux && !cfg!(windows)) || caves.contains_key(&g.id))
        .map(|g| {
            let mut info = to_game_info(g, caves.get(&g.id));
            if let Some(at) = acquired.get(&g.id).and_then(|at| instant(at)) {
                info["acquired"] = json!(at);
            }
            let others = others.get(&g.id);
            if let Some(mark) = app.as_ref().zip(caves.get(&g.id)).and_then(|(a, main)| a.mark(main, others.map_or(&[], Vec::as_slice))) {
                info["install"][ITCH_APP] = json!(mark);
            }
            if let Some(others) = others {
                info[OTHER_INSTALLS] = others.iter().map(|c| c.folder.to_string_lossy()).collect();
            }
            if let Some(names) = collections.get(&g.id) {
                info["extra"]["itchCollections"] = json!(names);
            }
            if linked.contains_key(&g.id) {
                info["extra"]["itchApp"] = json!(true);
            }
            info
        })
        .collect())
}

/// A date of butler's database ("2019-03-07 12:34:56.789+00:00") as an RFC
/// 3339 instant; one in another form is kept when it starts with its day.
fn instant(raw: &str) -> Option<String> {
    let raw = raw.trim();
    match chrono::DateTime::parse_from_rfc3339(&raw.replacen(' ', "T", 1)) {
        Ok(at) => Some(at.to_utc().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)),
        Err(_) => chrono::NaiveDate::parse_from_str(raw.get(..10)?, "%Y-%m-%d").ok().map(|_| raw.to_string()),
    }
}

/// One owned game (and its install) as a `GameInfo`.
pub(crate) fn to_game_info(game: &Owned, cave: Option<&Cave>) -> Value {
    let title = if game.title.is_empty() { "???" } else { game.title.as_str() };
    let linux_build = game.linux && !cfg!(windows);
    let (is_installed, install, linux) = match cave {
        Some(c) => {
            // Without a program found, the game settings can name one.
            let known = c.program.is_some() || c.tagged_windows.is_some();
            let linux = if known { !c.windows() } else { linux_build && !game.windows };
            let mut install = json!({
                "install_path": c.folder.to_string_lossy(),
                "platform": if linux { "linux" } else { "Windows" },
                "is_dlc": false,
            });
            if c.size > 0 || !itch_app::linked(&c.id) {
                install["install_size"] = json!(file_size(c.size as f64));
            }
            if let Some(p) = &c.program {
                install["executable"] = json!(p.path.to_string_lossy());
            }
            (true, install, linux)
        }
        None => (false, json!({}), linux_build),
    };
    // butler names a new install's folder after the last part of the game's
    // page address: "Stop, delete files" deletes that one.
    let slug = game.url.trim_end_matches('/').rsplit('/').next().filter(|s| !s.is_empty() && !s.contains(':'));
    let folder = cave
        .and_then(|c| c.folder.file_name().map(|f| f.to_string_lossy().into_owned()))
        .or_else(|| slug.map(str::to_string))
        .unwrap_or_else(|| remove_special_characters(title));
    json!({
        "runner": "itch",
        "app_name": game.id.to_string(),
        "title": title,
        // itch.io has one picture of a game, 315 × 250.
        "art_cover": game.cover,
        "art_square": game.cover,
        "description": game.short_text,
        "is_installed": is_installed,
        "install": install,
        "folder_name": if folder.is_empty() { game.id.to_string() } else { folder },
        "is_linux_native": linux,
        "is_mac_native": false,
        "cloud_save_enabled": false,
        "canRunOffline": true,
        "extra": {
            "about": { "description": game.short_text },
            "storeUrl": game.url,
        },
    })
}

fn cached(paths: &DataPaths) -> Vec<Value> {
    match store(paths).get(KEY) {
        Some(Value::Array(list)) => list,
        _ if Source::Itch.enabled(paths) => build(paths).unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// Signing out keeps installed games. With reading off, use only the
/// existing catalogue, even when butler knows about other installs.
pub(crate) fn signed_out(paths: &DataPaths) -> Result<()> {
    if Source::Itch.enabled(paths) {
        return write_library(paths).map(|_| ());
    }
    json_store::update_value_if_changed(&paths.itch_library(), |doc| {
        if let Some(Value::Array(list)) = doc.get_mut(KEY) {
            list.retain(|game| game.get("is_installed").and_then(Value::as_bool) == Some(true));
        }
        Ok(())
    })
}

pub fn game_info(paths: &DataPaths, app_name: &str) -> Option<Value> {
    cached(paths).into_iter().find(|g| g.get("app_name").and_then(Value::as_str) == Some(app_name))
}

/// The installed games that are only the itch app's, when it is chosen in place of butler.
pub fn of_the_app(paths: &DataPaths) -> Vec<String> {
    let alone = |g: &Value| g["install"][ITCH_APP]["alone"] == true;
    cached(paths).iter().filter(|g| alone(g)).filter_map(|g| g["app_name"].as_str().map(str::to_string)).collect()
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    pub owned: usize,
    pub installed: usize,
}

pub fn stats(paths: &DataPaths) -> Stats {
    let games = cached(paths);
    Stats { owned: games.len(), installed: games.iter().filter(|g| g.get("is_installed").and_then(Value::as_bool) == Some(true)).count() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::tests::{cave, library, verdict};
    use heronite_data::json_store;

    /// Answers like butler, saving what it reads in `conn`: `site` is what itch.io has (`None`: the request fails).
    fn read_from(paths: &DataPaths, conn: &rusqlite::Connection, now: &str, site: &[(i64, Option<&[i64]>)]) -> Option<Vec<Collection>> {
        let mark = |kind: &str, id: i64| {
            conn.execute("INSERT OR REPLACE INTO fetch_infos VALUES (?1, CAST(?2 AS TEXT), ?3)", rusqlite::params![kind, id, now]).unwrap();
        };
        let mut call = |method: &str, params: Value| -> Result<Value> {
            if method == "Fetch.ProfileCollections" {
                mark("profile_collections", 7);
                site.iter().for_each(|(id, _)| mark("collection", *id));
                return Ok(json!({}));
            }
            let id = params["collectionId"].as_i64().unwrap();
            if params["fresh"] == false {
                return Ok(json!({ "stale": true }));
            }
            let games = site.iter().find(|(c, _)| *c == id).unwrap().1.context("itch.io API error (500)")?;
            mark("collection_games", id);
            for game in games {
                conn.execute("INSERT OR REPLACE INTO collection_games (collection_id, game_id) VALUES (?1, ?2)", [id, *game]).unwrap();
                mark("game", *game);
            }
            Ok(json!({}))
        };
        fetch_collections(paths, &mut call, 7).unwrap()
    }

    #[test]
    fn collections_name_the_games_and_add_the_others_only_when_asked() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let conn = library(&paths);
        conn.execute_batch(
            "INSERT INTO profiles (id, api_key, user_id) VALUES (7, 'key', 7);
             INSERT INTO games (id, title, classification, windows) VALUES
               (10, 'Owned', 'game', 'all'), (20, 'Wanted', 'game', 'all'), (30, 'A Soundtrack', 'soundtrack', 'all');
             INSERT INTO download_keys (id, game_id, owner_id) VALUES (1, 10, 7);
             INSERT INTO collections (id, title) VALUES (1, 'Favorites'), (2, 'Backlog');
             INSERT INTO profile_collections (collection_id, profile_id, position) VALUES (1, 7, 1), (2, 7, 0);",
        )
        .unwrap();
        let shown = || -> Vec<(String, Value)> {
            let games = build(&paths).unwrap();
            games.iter().map(|g| (g["title"].as_str().unwrap().to_string(), g["extra"]["itchCollections"].clone())).collect()
        };
        let read = |now: &str, site: &[(i64, Option<&[i64]>)]| {
            save_collections(&paths, 7, read_from(&paths, &conn, now, site).unwrap()).unwrap();
        };
        let game = |title: &str, collections: Value| (title.to_string(), collections);

        read("2026-01-01T00:00:01Z", &[(1, Some(&[10, 20, 30])), (2, Some(&[10, 20]))]);
        assert_eq!(shown(), [game("Owned", json!(["Backlog", "Favorites"]))]);
        heronite_data::game_config::set_global_setting(&paths, "/home/u", KEY_COLLECTION_GAMES, true.into()).unwrap();
        assert_eq!(shown(), [game("Owned", json!(["Backlog", "Favorites"])), game("Wanted", json!(["Backlog", "Favorites"]))]);

        // One fails and keeps its games; the other lost one, which butler still has a row of.
        read("2026-01-01T00:00:02Z", &[(1, None), (2, Some(&[10]))]);
        assert_eq!(shown(), [game("Owned", json!(["Backlog", "Favorites"])), game("Wanted", json!(["Favorites"]))]);

        read("2026-01-01T00:00:03Z", &[]);
        assert_eq!(shown(), [game("Owned", Value::Null)], "every collection was deleted, butler still has their rows");

        read("2026-01-01T00:00:04Z", &[(1, Some(&[20]))]);
        conn.execute("DELETE FROM profiles", []).unwrap();
        assert!(shown().is_empty(), "signed out");
        assert!(read_from(&paths, &conn, "2026-01-01T00:00:05Z", &[(1, Some(&[20]))]).is_none(), "butler would sign it in again");
    }

    #[test]
    fn disabled_library_uses_only_its_cache_and_keeps_just_installs_at_logout() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let conn = library(&paths);
        conn.execute_batch(
            "INSERT INTO profiles (id, api_key, user_id) VALUES (7, 'test', 7);
             INSERT INTO games (id, title, classification, windows, linux) VALUES (10, 'One', 'game', 'all', 'all');
             INSERT INTO download_keys (id, game_id, owner_id) VALUES (1, 10, 7);",
        )
        .unwrap();
        assert_eq!(stats(&paths).owned, 1);
        Source::Itch.set_enabled(&paths, false).unwrap();
        assert_eq!(stats(&paths).owned, 0);
        store(&paths).set(KEY, json!([{"app_name":"10"}, {"app_name":"20", "is_installed":true}])).unwrap();
        assert_eq!(stats(&paths).owned, 2);
        signed_out(&paths).unwrap();
        assert_eq!(cached(&paths), vec![json!({"app_name":"20", "is_installed":true})]);
    }

    #[test]
    fn owned_games_with_their_installs_become_the_library() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        assert_eq!(write_library(&paths).unwrap(), 0, "no database yet");
        let conn = library(&paths);
        let games = dir.path().join("Games");
        conn.execute("INSERT INTO install_locations (id, path) VALUES ('heronite', ?1)", [games.to_string_lossy()]).unwrap();
        conn.execute_batch(
            "INSERT INTO profiles (id, api_key, user_id) VALUES (7, 'key', 7);
             INSERT INTO games (id, title, url, cover_url, short_text, classification, windows, linux) VALUES
               (10, 'Celeste Classic', 'https://maddy.itch.io/celeste', 'https://img.itch.zone/c.png', 'Climb', 'game', 'all', 'all'),
               (20, 'Penguin: Story', '', '', '', 'game', 'amd64', NULL),
               (30, 'Linux Only', '', '', '', 'game', NULL, 'all'),
               (40, 'Web Only', '', '', '', 'game', NULL, NULL);
             INSERT INTO download_keys (id, game_id, owner_id, created_at) VALUES
               (1, 10, 7, '2024-01-01 00:00:00+00:00'), (2, 20, 7, NULL), (3, 30, 7, '2021-05-02'), (4, 40, 7, NULL),
               (5, 10, 7, '2019-03-07 12:34:56.789+00:00'), (6, 20, 99, '2018-01-01 00:00:00+00:00');",
        )
        .unwrap();
        cave(&conn, "c1", 20, ("penguin-story", ""), &verdict(&[("Penguin.exe", "windows", "amd64")]), "2026-01-01T00:00:00Z");

        cave(&conn, "c2", 30, ("linux-only", ""), &json!({"candidates": null}).to_string(), "2026-01-01T00:00:00Z");

        let expected: &[&str] = &["Celeste Classic", "Linux Only", "Penguin: Story"];
        assert_eq!(write_library(&paths).unwrap(), expected.len());
        let raw = json_store::read_value(&paths.itch_library()).unwrap();
        assert!(raw["__timestamp"]["library"].is_string(), "the Collection reads a library only with its timestamp");
        let list = raw["library"].as_array().unwrap();
        let titles: Vec<_> = list.iter().map(|g| g["title"].as_str().unwrap()).collect();
        assert_eq!(titles, expected);

        let celeste = &list[0];
        assert_eq!((celeste["runner"].as_str(), celeste["app_name"].as_str()), (Some("itch"), Some("10")));
        assert_eq!((celeste["is_installed"].as_bool(), &celeste["install"]), (Some(false), &json!({})));
        assert_eq!(celeste["art_cover"], "https://img.itch.zone/c.png");
        assert_eq!(celeste["extra"]["storeUrl"], "https://maddy.itch.io/celeste");
        assert_eq!(celeste["folder_name"], "celeste", "the folder butler makes");
        assert_eq!(celeste["is_linux_native"], !cfg!(windows));
        assert_eq!(celeste["acquired"], "2019-03-07T12:34:56Z", "its first key");

        let penguin = list.iter().find(|g| g["app_name"] == "20").unwrap();
        assert_eq!(penguin["is_installed"], true);
        assert_eq!(penguin["folder_name"], "penguin-story");
        assert_eq!(penguin["install"]["install_path"].as_str(), Some(games.join("penguin-story").to_string_lossy().as_ref()));
        assert_eq!(
            penguin["install"]["executable"].as_str(),
            Some(games.join("penguin-story").join("Penguin.exe").to_string_lossy().as_ref())
        );
        assert_eq!(
            (penguin["install"]["platform"].as_str(), penguin["install"]["install_size"].as_str()),
            (Some("Windows"), Some("2 KiB"))
        );
        assert_eq!(penguin["is_linux_native"], false);
        assert!(penguin.get("acquired").is_none(), "no date, and another account's key does not count");

        let linux_only = list.iter().find(|g| g["app_name"] == "30").unwrap();
        assert_eq!(linux_only["is_installed"], true);
        assert!(linux_only["install"].get("executable").is_none(), "the game settings can name one");
        assert_eq!(linux_only["install"]["platform"], if cfg!(windows) { "Windows" } else { "linux" });
        assert_eq!(linux_only["acquired"], "2021-05-02");

        assert_eq!(stats(&paths), Stats { owned: expected.len(), installed: 2 });
        assert_eq!(game_info(&paths, "20").unwrap()["title"], "Penguin: Story");
        assert!(game_info(&paths, "40").is_none());

        // A second file of an installed game: the last one is the one Play starts, until another is picked.
        cave(&conn, "c3", 20, ("penguin-story 2", ""), &verdict(&[("Old.exe", "windows", "amd64")]), "2026-02-01T00:00:00Z");
        let folders = || {
            let game = game_info(&paths, "20").unwrap();
            let folder = |v: &Value| v.as_str().unwrap().rsplit(['/', '\\']).next().unwrap().to_string();
            (folder(&game["install"]["install_path"]), folder(&game[OTHER_INSTALLS][0]))
        };
        write_library(&paths).unwrap();
        assert_eq!(folders(), ("penguin-story 2".into(), "penguin-story".into()));
        files::set_main(&paths, "20", "c1").unwrap();
        assert_eq!(folders(), ("penguin-story".into(), "penguin-story 2".into()));
        assert!(files::set_main(&paths, "20", "c2").is_err(), "an install of another game");
        assert!(game_info(&paths, "30").unwrap().get(OTHER_INSTALLS).is_none());

        conn.execute("DELETE FROM profiles", []).unwrap();
        crate::ops::tests::write_updates(&paths, &["20"]);
        crate::user::logout(&paths).unwrap();
        let titles: Vec<String> = cached(&paths).iter().map(|g| g["title"].as_str().unwrap().to_string()).collect();
        assert_eq!(titles, ["Linux Only", "Penguin: Story"]);
        assert!(crate::ops::cached_updates(&paths).is_empty());
    }
}
