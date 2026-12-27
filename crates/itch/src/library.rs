use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, MutexGuard};

use anyhow::{anyhow, Context, Result};
use heronite_data::models::OTHER_INSTALLS;
use heronite_data::{json_store, DataPaths};
use heronite_epic::cache_store::CacheStore;
use heronite_epic::session::SessionExpired;
use heronite_epic::util::{file_size, remove_special_characters};
use heronite_i18n::tr;
use serde_json::{json, Value};

use crate::butler::{Butler, Daemon};
use crate::db::{self, Account, Cave, Owned};
use crate::files;

const CACHE: &str = "itch_library";
const KEY: &str = "library";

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

/// Refreshes owned games and collections before rebuilding the library.
pub fn refresh(paths: &DataPaths, butler: &Butler) -> Result<usize> {
    let (mut daemon, account) = signed_in(paths, butler)?;
    let mut call = |method: &str, params| daemon.call(method, params);
    // Butler fetches all owned-key pages into SQLite even when the RPC
    // only returns one item. The library reads the saved rows below.
    call("Fetch.ProfileOwnedKeys", json!({ "profileId": account.profile_id, "fresh": true, "limit": 1 }))?;
    let snapshot = fetch_collections(&mut call, account.profile_id);
    drop(daemon);
    // A failed collection sync leaves its previous complete snapshot intact.
    // Owned games and installed files are still reconciled from Butler.
    if !db::account(paths).is_some_and(|current| current.profile_id == account.profile_id && current.user_id == account.user_id) {
        return write_library(paths);
    }
    if let Ok(collections) = &snapshot {
        json_store::write(&paths.itch_collections(), &json!({ "userId": account.user_id, "collections": collections }))?;
    }
    let count = write_library(paths)?;
    snapshot.map(|_| count)
}

fn fetch_collections(call: &mut impl FnMut(&str, Value) -> Result<Value>, profile_id: i64) -> Result<Vec<Value>> {
    let collections = fetch_all_pages_with(call, "Fetch.ProfileCollections", profile_id, None)?;
    let mut snapshot = Vec::new();
    for collection in collections {
        let id = collection.get("id").and_then(Value::as_i64).context("Butler returned an itch.io collection without an ID")?;
        let title = collection.get("title").and_then(Value::as_str).unwrap_or_default().trim();
        let games = fetch_all_pages_with(call, "Fetch.Collection.Games", profile_id, Some(id))
            .with_context(|| format!("Fetching games in itch.io collection {id}. A scoped credential needs collection:view permission."))?;
        // Butler caps its own upstream fetch at 2,000 entries. The
        // count in the collection listing can tell us when it truncated.
        let expected = collection.get("gamesCount").or_else(|| collection.get("games_count")).and_then(Value::as_u64);
        anyhow::ensure!(
            games.len() < 2_000 || !expected.is_some_and(|count| count > games.len() as u64),
            "Butler truncated itch.io collection {id}"
        );
        let games: Vec<_> = games.into_iter().filter_map(|entry| entry.get("game").map(|game| json!({"game": game}))).collect();
        snapshot.push(json!({ "title": title, "games": games }));
    }
    Ok(snapshot)
}

fn cached_collections(paths: &DataPaths, user_id: i64) -> Vec<Value> {
    let cache = json_store::read_value(&paths.itch_collections()).unwrap_or(Value::Null);
    if cache.get("userId").and_then(Value::as_i64) != Some(user_id) {
        return Vec::new();
    }
    cache.get("collections").and_then(Value::as_array).cloned().unwrap_or_default()
}

/// Refreshes the listing once, then walks the saved cursor pages.
fn fetch_all_pages_with(
    call: &mut impl FnMut(&str, Value) -> Result<Value>,
    method: &str,
    profile_id: i64,
    collection_id: Option<i64>,
) -> Result<Vec<Value>> {
    const PAGE_LIMIT: usize = 100;
    const ITEM_LIMIT: usize = 100;
    collect_pages(|params| call(method, params), profile_id, collection_id, ITEM_LIMIT, PAGE_LIMIT)
}

fn collect_pages(
    mut call: impl FnMut(Value) -> Result<Value>,
    profile_id: i64,
    collection_id: Option<i64>,
    item_limit: usize,
    page_limit: usize,
) -> Result<Vec<Value>> {
    let mut items = Vec::new();
    let mut cursor: Option<Value> = None;
    let mut seen_cursors = HashSet::new();
    for _ in 0..page_limit {
        let mut params = json!({ "profileId": profile_id, "limit": item_limit });
        if let Some(id) = collection_id {
            params["collectionId"] = json!(id);
        }
        if let Some(value) = &cursor {
            params["cursor"] = value.clone();
        }
        params["fresh"] = json!(cursor.is_none());
        let page = call(params)?;
        anyhow::ensure!(page.get("stale").and_then(Value::as_bool) != Some(true), "Butler returned a stale collection page");
        match page.get("items") {
            Some(Value::Array(entries)) => items.extend(entries.iter().cloned()),
            Some(Value::Null) => {}
            _ => anyhow::bail!("butler returned an invalid listing"),
        }
        cursor = page.get("nextCursor").filter(|v| !v.is_null()).cloned();
        let Some(next) = &cursor else { return Ok(items) };
        anyhow::ensure!(seen_cursors.insert(next.to_string()), "Butler repeated a collection page cursor");
    }
    anyhow::bail!("butler did not finish paging after {page_limit} pages")
}

/// Rebuilds `store_cache/itch_library.json` from butler's database, without the network.
pub fn write_library(paths: &DataPaths) -> Result<usize> {
    let games = build(paths)?;
    let count = games.len();
    store(paths).set(KEY, Value::Array(games))?;
    Ok(count)
}

fn build(paths: &DataPaths) -> Result<Vec<Value>> {
    let Some(conn) = db::open(paths)? else { return Ok(Vec::new()) };
    // Each game's installs, the one Play starts and the folders of its other ones.
    let mut caves: HashMap<i64, Cave> = HashMap::new();
    let mut others: HashMap<i64, Vec<String>> = HashMap::new();
    for cave in files::main_first(db::caves(&conn)?, &files::Picks::read(paths)) {
        match caves.entry(cave.game_id) {
            Entry::Vacant(e) => {
                e.insert(cave);
            }
            Entry::Occupied(_) => others.entry(cave.game_id).or_default().push(cave.folder.to_string_lossy().into_owned()),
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
    let mut games = match &account {
        Some(account) => db::owned(&conn, account.user_id)?,
        None => Vec::new(),
    };
    let owned: HashSet<_> = games.iter().map(|game| game.id).collect();
    let acquired = match &account {
        Some(account) => db::acquired(&conn, account.user_id)?,
        None => HashMap::new(),
    };
    for game in db::installed(&conn)? {
        if !games.iter().any(|g| g.id == game.id) {
            games.push(game);
        }
    }
    // Collection membership describes discovery. Only the owned-key
    // records above contribute purchase metadata.
    let mut known: HashSet<_> = games.iter().map(|game| game.id).collect();
    let collections = account.as_ref().map(|a| cached_collections(paths, a.user_id)).unwrap_or_default();
    let mut members: HashMap<i64, Vec<String>> = HashMap::new();
    for collection in collections {
        let Some(title) = collection.get("title").and_then(Value::as_str).filter(|title| !title.is_empty()) else { continue };
        let Some(entries) = collection.get("games").and_then(Value::as_array) else { continue };
        for entry in entries {
            let Some(game) = entry.get("game").and_then(collection_game) else { continue };
            let names = members.entry(game.id).or_default();
            if !names.iter().any(|name| name.eq_ignore_ascii_case(title)) {
                names.push(title.to_owned());
            }
            if known.insert(game.id) {
                games.push(game);
            }
        }
    }

    games.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()).then(a.id.cmp(&b.id)));
    Ok(games
        .iter()
        .filter(|g| g.windows || (g.linux && !cfg!(windows)) || caves.contains_key(&g.id))
        .map(|g| {
            let mut info = to_game_info(g, caves.get(&g.id));
            if let Some(at) = acquired.get(&g.id).and_then(|at| instant(at)) {
                info["acquired"] = json!(at);
            }
            if let Some(folders) = others.get(&g.id) {
                info[OTHER_INSTALLS] = json!(folders);
            }
            if let Some(collections) = members.get(&g.id) {
                info["extra"]["itchCollections"] = json!(collections);
                if !owned.contains(&g.id) {
                    info["extra"]["itchAccess"] = json!("collection_only");
                }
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
                "install_size": file_size(c.size as f64),
                "platform": if linux { "linux" } else { "Windows" },
                "is_dlc": false,
            });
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

fn collection_game(game: &Value) -> Option<Owned> {
    let id = game.get("id")?.as_i64()?;
    let text = |camel: &str, snake: &str| {
        game.get(camel).or_else(|| game.get(snake)).and_then(Value::as_str).unwrap_or_default().trim().to_string()
    };
    let classification = game.get("classification").and_then(Value::as_str).unwrap_or("game");
    if !matches!(classification, "game" | "tool") {
        return None;
    }
    // butlerd serializes API game fields as camelCase. Platform support is in
    // `platforms` and `scannedPlatforms`, not the itch HTTP API's `traits`.
    let has_platform = |platform: &str| {
        let declared = game.get("platforms").and_then(|platforms| platforms.get(platform)).is_some_and(|value| match value {
            Value::String(s) => !s.trim().is_empty(),
            Value::Bool(enabled) => *enabled,
            Value::Null => false,
            _ => true,
        });
        let scanned = game.get("scannedPlatforms").or_else(|| game.get("scanned_platforms")).and_then(Value::as_array);
        declared
            || scanned.is_some_and(|items| {
                items.iter().filter_map(Value::as_str).any(|item| item == platform || item.starts_with(&format!("{platform}-")))
            })
    };
    Some(Owned {
        id,
        title: text("title", "title"),
        url: text("url", "url"),
        cover: text("coverUrl", "cover_url"),
        short_text: text("shortText", "short_text"),
        windows: has_platform("windows"),
        linux: has_platform("linux"),
    })
}

fn cached(paths: &DataPaths) -> Vec<Value> {
    match store(paths).get(KEY) {
        Some(Value::Array(list)) => list,
        _ => build(paths).unwrap_or_default(),
    }
}

pub fn game_info(paths: &DataPaths, app_name: &str) -> Option<Value> {
    cached(paths).into_iter().find(|g| g.get("app_name").and_then(Value::as_str) == Some(app_name))
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    pub owned: usize,
    pub installed: usize,
}

pub fn stats(paths: &DataPaths) -> Stats {
    let games = cached(paths);
    // The store page shows the total number of visible library games.
    Stats { owned: games.len(), installed: games.iter().filter(|g| g.get("is_installed").and_then(Value::as_bool) == Some(true)).count() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::tests::{cave, library, verdict};
    use heronite_data::json_store;

    #[test]
    fn collection_sync_uses_the_read_only_rpc_and_walks_pages() {
        let mut calls = Vec::new();
        let snapshot = fetch_collections(
            &mut |method, params| {
                calls.push((method.to_owned(), params.clone()));
                match (method, params.get("cursor")) {
                    ("Fetch.ProfileCollections", _) => Ok(json!({ "items": [{ "id": 12, "title": "Favorites" }] })),
                    ("Fetch.Collection.Games", None) => Ok(json!({ "items": [{ "game": {"id": 1} }], "nextCursor": "next" })),
                    ("Fetch.Collection.Games", Some(_)) => Ok(json!({ "items": [{ "game": {"id": 2} }] })),
                    _ => anyhow::bail!("unexpected request"),
                }
            },
            7,
        )
        .unwrap();
        assert_eq!(snapshot[0]["games"].as_array().unwrap().len(), 2);
        assert_eq!(calls[1].1["profileId"], 7);
        assert_eq!(calls[1].1["collectionId"], 12);
        assert_eq!(calls[1].1["fresh"], true);
        assert_eq!(calls[2].1["fresh"], false);
    }

    #[test]
    fn incomplete_collection_pages_are_rejected() {
        let stale = collect_pages(|_| Ok(json!({"items": [], "stale": true})), 7, None, 100, 2);
        assert!(stale.unwrap_err().to_string().contains("stale"));

        let repeated = collect_pages(|_| Ok(json!({"items": [], "nextCursor": "same"})), 7, None, 100, 3);
        assert!(repeated.unwrap_err().to_string().contains("repeated"));

        let empty = collect_pages(|_| Ok(json!({"items": null})), 7, None, 100, 2);
        assert!(empty.unwrap().is_empty());
    }

    #[test]
    fn collections_are_deduplicated_and_only_visible_to_the_signed_in_account() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let conn = library(&paths);
        conn.execute_batch("INSERT INTO profiles (id, api_key, user_id) VALUES (7, 'fixture', 7);").unwrap();
        let game = json!({ "id": 50, "title": "Example", "platforms": {"windows": "all"} });
        json_store::write(
            &paths.itch_collections(),
            &json!({
                "userId": 7,
                "collections": [
                    { "title": "Favorites", "games": [{"game": game}] },
                    { "title": "Backlog", "games": [{"game": game}] }
                ]
            }),
        )
        .unwrap();
        let games = build(&paths).unwrap();
        assert_eq!(games.len(), 1);
        assert_eq!(games[0]["extra"]["itchCollections"], json!(["Favorites", "Backlog"]));
        assert!(games[0].get("acquired").is_none());
        assert_eq!(games[0]["extra"]["itchAccess"], "collection_only");
        conn.execute_batch("UPDATE profiles SET user_id = 8 WHERE id = 7").unwrap();
        assert!(build(&paths).unwrap().is_empty());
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
