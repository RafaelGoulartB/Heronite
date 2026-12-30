//! Owned games via the Steam Web API. No Steam sign-in or running client is needed.

use std::collections::{HashMap, HashSet};

use heronite_data::install_health::Mounts;
use heronite_data::steam_owned::{account_id, SteamOwnedFile, SteamOwnedGame};
use heronite_i18n::tr;
use heronite_launch::steam::{installed_app_ids, not_a_game, SteamLocator};
use serde::Deserialize;

use super::http::{Http, Request};
use crate::library::LibraryRead;

#[derive(Deserialize)]
struct Reply {
    response: Owned,
}

#[derive(Deserialize)]
struct Owned {
    // A private library can give an empty object. Only an explicit zero means no games.
    game_count: usize,
    #[serde(default)]
    games: Vec<Game>,
}

#[derive(Deserialize)]
struct Game {
    appid: u32,
    #[serde(default)]
    name: String,
    #[serde(default)]
    playtime_forever: u64,
    rtime_last_played: Option<i64>,
}

pub fn valid_id(id: &str) -> bool {
    id.len() == 17 && id.bytes().all(|c| c.is_ascii_digit()) && account_id(id).is_some_and(|id| id > 0)
}

/// Optional confirmation detail. A profile without a display name can still
/// be identified by its SteamID64 and games. Never use it to authorize a read.
pub fn display_name(http: &dyn Http, steam_id: &str, key: &str) -> Option<String> {
    if !valid_id(steam_id) || !valid_key(key) {
        return None;
    }
    let url = format!("https://api.steampowered.com/ISteamUser/GetPlayerSummaries/v2/?steamids={steam_id}");
    let reply = http.send(Request::get(url, key)).ok()?;
    if reply.status != 200 {
        return None;
    }
    let doc: serde_json::Value = serde_json::from_str(&reply.body).ok()?;
    let player = doc.pointer("/response/players/0")?;
    if player.get("steamid")?.as_str()? != steam_id {
        return None;
    }
    let name = player.get("personaname")?.as_str()?.trim();
    (!name.is_empty() && !name.contains(key)).then(|| name.chars().filter(|c| !c.is_control()).take(64).collect())
}

fn valid_key(key: &str) -> bool {
    key.len() == 32 && key.bytes().all(|c| c.is_ascii_hexdigit())
}

pub fn read(http: &dyn Http, steam_id: &str, key: &str, locator: &SteamLocator, previous: &SteamOwnedFile) -> Result<LibraryRead, String> {
    if !valid_id(steam_id) {
        return Err(tr!("Enter your 17-digit SteamID64.").into());
    }
    if !valid_key(key) {
        return Err(tr!("Check your Steam Web API key.").into());
    }
    let url = format!(
        "https://api.steampowered.com/IPlayerService/GetOwnedGames/v1/?steamid={steam_id}&include_appinfo=true&include_played_free_games=true&skip_unvetted_apps=false"
    );
    // Never show the server's body or request diagnostics: either could echo credentials.
    let unavailable = || tr!("Could not reach the Steam Web API. Try again later.").to_string();
    let denied = || tr!("Steam didn’t return your library. Check your SteamID64 and game privacy settings.").to_string();
    let response = http.send(Request::get(url, key)).map_err(|_| unavailable())?;
    match response.status {
        401 | 403 => return Err(tr!("Steam rejected the API key. Check it and try again.").into()),
        429 => return Err(tr!("Steam is limiting requests. Try again later.").into()),
        200 if response.eresult.is_none_or(|r| r == 1) => {}
        _ => return Err(unavailable()),
    }
    let Owned { game_count, games } = serde_json::from_str::<Reply>(&response.body).map_err(|_| denied())?.response;
    if game_count != games.len() {
        return Err(denied());
    }

    let old: HashMap<_, _> = previous.games.iter().map(|g| (g.app_id.as_str(), g)).collect();
    let same_account = previous.steam_id.as_deref() == Some(steam_id);
    let installed = installed_app_ids(locator);
    let (missing_drive, unmounted) = locator.unmounted_library_apps(&Mounts::current());
    let hidden = crate::hidden::hidden_app_ids(&locator.installs(), steam_id);
    let mut ids = HashSet::with_capacity(game_count);
    let mut owned = Vec::with_capacity(game_count);
    for game in games {
        if game.appid == 0 || !ids.insert(game.appid) {
            return Err(denied());
        }
        let app_id = game.appid.to_string();
        let previous = old.get(app_id.as_str()).copied();
        let last_install = previous.is_some_and(|g| g.installed);
        let cached = previous.filter(|_| same_account);
        let name = match game.name.trim() {
            "" => cached.map_or("", |g| g.name.as_str()),
            name => name,
        };
        // A delisted app can lack app info. Don't discard the rest of a valid
        // library for one unknown ID, or create a nameless Collection entry.
        if name.is_empty() || not_a_game(name, &app_id) {
            continue;
        }
        // GetOwnedGames can't tell us about local installs, hidden games or purchase dates.
        let mut entry = cached.cloned().unwrap_or_else(|| SteamOwnedGame { app_id, ..Default::default() });
        entry.name = name.to_string();
        entry.installed = installed.contains(&entry.app_id) || (last_install && (missing_drive || unmounted.contains(&entry.app_id)));
        entry.hidden |= hidden.contains(&entry.app_id);
        entry.playtime_minutes = game.playtime_forever.max(entry.playtime_minutes);
        entry.last_played = game.rtime_last_played.filter(|&t| t > 0).max(entry.last_played);
        owned.push(entry);
    }
    if owned.is_empty() && (!previous.games.is_empty() || game_count != 0) {
        return Err(denied());
    }
    Ok(LibraryRead { steam_id: Some(steam_id.to_owned()), owned, family: Vec::new() })
}

#[cfg(test)]
mod tests {
    use heronite_data::steam_owned::{FamilyShare, SteamSource};
    use heronite_data::{json_store, DataPaths};

    use super::*;
    use crate::account::http::Fake;

    const ID: &str = "76561197960287930";
    const KEY: &str = "0123456789ABCDEF0123456789ABCDEF";

    fn locator(dir: &std::path::Path) -> SteamLocator {
        let steam = dir.join("steam");
        SteamLocator { home: dir.into(), steam_path: steam.clone(), system_roots: vec![], platform_roots: vec![steam] }
    }

    #[test]
    fn preview_only_names_the_requested_player() {
        let reply = r#"{"response":{"players":[{"steamid":"76561197960287930","personaname":"Alex"}]}}"#;
        let fake = Fake::new(&[(200, 1, reply), (200, 1, reply), (403, 15, KEY)]);
        assert_eq!(display_name(&fake, ID, KEY).as_deref(), Some("Alex"));
        assert!(display_name(&fake, "76561197960288000", KEY).is_none());
        assert!(display_name(&fake, ID, KEY).is_none());
        for req in fake.sent() {
            assert!(!req.url.contains(KEY));
            assert_eq!(req.api_key.as_deref(), Some(KEY));
        }
    }

    #[test]
    fn the_key_is_only_in_the_header_and_no_local_steam_is_needed() {
        let dir = tempfile::tempdir().unwrap();
        let fake = Fake::new(&[(
            200,
            1,
            r#"{"response":{"game_count":3,"games":[
            {"appid":620,"name":"Portal 2","playtime_forever":125,"rtime_last_played":1499373907},
            {"appid":1493710,"name":"Proton Experimental"},
            {"appid":400,"name":"Portal","rtime_last_played":0}]}}"#,
        )]);
        let paths = DataPaths::at(dir.path());
        let games = read(&fake, ID, KEY, &locator(dir.path()), &SteamOwnedFile::default()).unwrap();
        let sent = fake.sent();
        assert_eq!(sent.len(), 1);
        assert!(sent[0].url.starts_with("https://api.steampowered.com/IPlayerService/GetOwnedGames/v1/"));
        assert!(sent[0].url.contains(&format!("steamid={ID}")));
        assert!(sent[0].url.contains("include_appinfo=true&include_played_free_games=true"));
        assert!(!sent[0].url.contains(KEY));
        assert_eq!(sent[0].api_key.as_deref(), Some(KEY));
        let report = crate::library::import_from(&paths, games, None, SteamSource::Account).unwrap();
        assert_eq!((report.added, report.playtime), (2, 1));
        let cache = SteamOwnedFile::read(&paths);
        assert_eq!(cache.source, Some(SteamSource::Account));
        assert!(!cache.games.iter().any(|g| g.installed));
        assert_eq!(cache.games[1].last_played, None);
        let timestamps = json_store::read_value(&paths.timestamps()).unwrap();
        assert_eq!(timestamps["steam_620"]["totalPlayed"], 125);
        assert_eq!(timestamps["steam_620"]["lastPlayed"], "2017-07-06T20:45:07.000Z");
    }

    #[test]
    fn switching_sources_preserves_client_details_and_uses_manifests_without_duplicate_games() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let locator = locator(dir.path());
        let apps = locator.steam_path.join("steamapps");
        std::fs::create_dir_all(&apps).unwrap();
        std::fs::write(apps.join("appmanifest_620.acf"), r#""AppState" { "appid" "620" "name" "Portal 2" "StateFlags" "4" }"#).unwrap();
        let client = LibraryRead {
            steam_id: Some(ID.to_owned()),
            owned: vec![SteamOwnedGame {
                app_id: "620".into(),
                name: "Portal 2".into(),
                hidden: true,
                purchased: Some(123),
                playtime_minutes: 90,
                ..Default::default()
            }],
            family: vec![SteamOwnedGame {
                app_id: "400".into(),
                name: "Portal".into(),
                share: Some(FamilyShare { owner_id: "42".into(), ..Default::default() }),
                ..Default::default()
            }],
        };
        crate::library::import(&paths, client.clone(), None).unwrap();
        let fake =
            Fake::new(&[(200, 1, r#"{"response":{"game_count":1,"games":[{"appid":620,"name":"Portal 2","playtime_forever":91}]}}"#)]);
        let web = read(&fake, ID, KEY, &locator, &SteamOwnedFile::read(&paths)).unwrap();
        let report = crate::library::import_from(&paths, web, None, SteamSource::Account).unwrap();
        assert_eq!((report.added, report.family_removed, report.playtime), (0, 0, 1));
        let cache = SteamOwnedFile::read(&paths);
        let game = cache.get("620").unwrap();
        assert!(game.hidden);
        assert!(game.installed);
        assert_eq!(game.purchased, Some(123));
        assert_eq!(cache.family, client.family);
        assert!(!crate::library::import(&paths, client, None).unwrap().changed());
    }

    #[test]
    fn a_different_account_never_inherits_private_details_or_removes_shared_games() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let locator = locator(dir.path());
        let client = LibraryRead {
            steam_id: Some(ID.to_owned()),
            owned: vec![SteamOwnedGame {
                app_id: "620".into(),
                name: "Portal 2".into(),
                hidden: true,
                purchased: Some(123),
                playtime_minutes: 90,
                last_played: Some(1000),
                ..Default::default()
            }],
            family: vec![SteamOwnedGame {
                app_id: "400".into(),
                name: "Portal".into(),
                share: Some(FamilyShare { owner_id: "42".into(), ..Default::default() }),
                ..Default::default()
            }],
        };
        crate::library::import(&paths, client, None).unwrap();
        let other = "76561197960288000";
        let fake = Fake::new(&[
            (
                200,
                1,
                r#"{"response":{"game_count":2,"games":[{"appid":620,"name":"Portal 2","playtime_forever":3},{"appid":400,"name":"Portal"}]}}"#,
            ),
            (200, 1, r#"{"response":{"game_count":1,"games":[{"appid":620,"name":"Portal 2"}]}}"#),
        ]);
        let web = read(&fake, other, KEY, &locator, &SteamOwnedFile::read(&paths)).unwrap();
        let game = &web.owned[0];
        assert!(!game.hidden);
        assert_eq!((game.purchased, game.playtime_minutes, game.last_played), (None, 3, None));
        crate::library::import_from(&paths, web, None, SteamSource::Account).unwrap();
        let other_cache = SteamOwnedFile::read(&paths);
        assert_eq!(other_cache.steam_id.as_deref(), Some(other));
        assert!(other_cache.family.is_empty());
        let web = read(&fake, ID, KEY, &locator, &other_cache).unwrap();
        let report = crate::library::import_from(&paths, web, None, SteamSource::Account).unwrap();
        assert_eq!(report.family_removed, 0);
        assert!(heronite_data::Library::load(&paths).unwrap().get("sideload_steam_400").is_some());
    }

    #[test]
    fn a_missing_name_does_not_block_the_rest_of_the_library() {
        let dir = tempfile::tempdir().unwrap();
        let locator = locator(dir.path());
        let cache = SteamOwnedFile {
            steam_id: Some(ID.into()),
            games: vec![SteamOwnedGame { app_id: "620".into(), name: "Portal 2".into(), ..Default::default() }],
            ..Default::default()
        };
        let fake =
            Fake::new(&[(200, 1, r#"{"response":{"game_count":3,"games":[{"appid":620},{"appid":400,"name":"Portal"},{"appid":81}]}}"#)]);
        let games = read(&fake, ID, KEY, &locator, &cache).unwrap();
        assert_eq!(games.owned.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), ["Portal 2", "Portal"]);
    }

    #[test]
    fn inaccessible_or_incomplete_responses_do_not_replace_the_library() {
        let dir = tempfile::tempdir().unwrap();
        let locator = locator(dir.path());
        let cache = SteamOwnedFile { games: vec![SteamOwnedGame::default()], ..Default::default() };
        let fake = Fake::new(&[]);
        for id in ["", "0", "76561197960265728", "76561197960287930&key=x", "99999999999999999"] {
            assert!(read(&fake, id, KEY, &locator, &cache).is_err());
        }
        for key in ["", "abc", "x\r\n", "0123456789abcdef0123456789abcdef0"] {
            assert!(read(&fake, ID, key, &locator, &cache).is_err());
        }
        assert!(fake.sent().is_empty());
        for response in [
            (200, 1, r#"{"response":{}}"#),
            (200, 1, r#"{"response":{"game_count":0}}"#),
            (200, 1, r#"{"response":{"game_count":2,"games":[{"appid":1,"name":"One"}]}}"#),
            (200, 1, r#"{"response":{"game_count":2,"games":[{"appid":1,"name":"One"},{"appid":1,"name":"Duplicate"}]}}"#),
            (200, 1, r#"{"response":{"game_count":1,"games":[{"appid":1}]}}"#),
            (200, 1, "bad JSON"),
            (403, 15, KEY),
            (429, 84, KEY),
            (503, 1, KEY),
        ] {
            let error = read(&Fake::new(&[response]), ID, KEY, &locator, &cache).unwrap_err();
            assert!(!error.contains(KEY));
        }
        let empty = Fake::new(&[(200, 1, r#"{"response":{"game_count":0}}"#)]);
        assert!(read(&empty, ID, KEY, &locator, &SteamOwnedFile::default()).unwrap().owned.is_empty());
    }
}
