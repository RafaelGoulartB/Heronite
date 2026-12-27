use std::collections::{BTreeMap, BTreeSet, HashSet};

use anyhow::Result;
use heronite_data::clients::{ClientPrefs, LastSync, LAUNCH_KIND};
use heronite_data::models::{GameInfo, InstallInfo, LocalGameMeta, LocalMetaFile};
use heronite_data::{json_store, DataPaths};
use serde_json::{json, Map, Value};

use crate::{Client, ClientGame};

/// What a sync changed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Report {
    pub added: usize,
    pub updated: usize,
}

pub fn app_name(client: Client, id: &str) -> String {
    let id: String = id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c.to_ascii_lowercase() } else { '_' }).collect();
    format!("{}_{id}", client.id())
}

/// The sideload entry of a game the client has.
fn entry(app: &str, game: &ClientGame) -> GameInfo {
    let mut info = GameInfo {
        runner: "sideload".into(),
        app_name: app.to_string(),
        title: game.title.clone(),
        is_installed: true,
        is_linux_native: Some(false),
        install: InstallInfo {
            executable: Some(String::new()),
            platform: Some("windows".into()),
            install_path: game.folder.as_ref().map(|f| f.to_string_lossy().into_owned()),
            is_dlc: Some(false),
            ..Default::default()
        },
        ..Default::default()
    };
    info.rest.insert("canRunOffline".into(), Value::Bool(true));
    info
}

fn meta(client: Client, app: &str, game: &ClientGame, status: &str) -> LocalGameMeta {
    LocalGameMeta {
        app_name: app.to_string(),
        runner: "sideload".into(),
        source: client.id().into(),
        launch_kind: LAUNCH_KIND.into(),
        store_game_id: Some(game.id.clone()),
        title: game.title.clone(),
        launcher_args: Some(game.launch.clone()),
        completion_status_id: Some(status.to_string()),
        ..Default::default()
    }
}

/// Sets on an existing sideload entry what the client may have changed.
fn refresh(entry: &mut Map<String, Value>, fresh: &GameInfo) {
    entry.insert("title".into(), json!(fresh.title));
    entry.insert("is_installed".into(), json!(true));
    entry.insert("is_linux_native".into(), json!(false));
    let install = entry.entry("install").or_insert_with(|| json!({}));
    if !install.is_object() {
        *install = json!({});
    }
    // A folder the client no longer names (a drive that is not mounted) is
    // kept, for the games that start from it.
    if let Some(path) = &fresh.install.install_path {
        install["install_path"] = json!(path);
    }
    install["platform"] = json!("windows");
    install["executable"] = json!("");
}

fn own_names(client: Client, games: &[ClientGame]) -> HashSet<String> {
    games.iter().map(|g| app_name(client, &g.id)).collect()
}

/// The entry of the Collection (its app name) of each of the client's
/// `games`, once each: there already, or to be made.
fn names<'a>(
    client: Client,
    games: &'a [ClientGame],
    metas: &LocalMetaFile,
    removed: &BTreeSet<String>,
    account_read: bool,
) -> Vec<(String, &'a ClientGame)> {
    let own = own_names(client, games);
    let mut names: Vec<(String, &ClientGame)> = Vec::new();
    for game in games.iter().filter(|g| !g.id.trim().is_empty()) {
        let mut app = app_name(client, &game.id);
        // A game the account brought in (`crate::owned`) under another of
        // the ids the installed copy lists becomes that entry, installed;
        // one the user took out under such a name stays out.
        if account_read && !metas.games.contains_key(&app) && !removed.contains(&app) {
            let ids: Vec<&str> = crate::ea::linked_ids(&game.launch).collect();
            let taken_out = ids.iter().map(|id| app_name(client, id)).filter(|a| !own.contains(a)).find(|a| removed.contains(a));
            let adopted = metas.games.values().find(|m| {
                m.source == client.id()
                    && !own.contains(&m.app_name)
                    && !names.iter().any(|(a, _)| *a == m.app_name)
                    && m.store_game_id.as_deref().is_some_and(|id| ids.contains(&id))
            });
            if let Some(a) = taken_out {
                app = a;
            } else if let Some(m) = adopted {
                app = m.app_name.clone();
            }
        }
        if !names.iter().any(|(a, _)| *a == app) {
            names.push((app, game));
        }
    }
    names
}

pub fn sync(paths: &DataPaths, client: Client, games: &[ClientGame]) -> Result<Report> {
    let mut prefs = ClientPrefs::load(paths);
    let removed = prefs.removed.remove(&client).unwrap_or_default();
    // Only once the account's library was read: without it, the games are
    // named as they always were.
    let account_read = prefs.owned.contains_key(&client);
    let metas: LocalMetaFile = json_store::read(&paths.local_meta())?;
    let own = own_names(client, games);
    let names = names(client, games, &metas, &removed, account_read);
    let present: BTreeSet<String> = names.iter().map(|(a, _)| a.clone()).collect();
    // An installed EA game the user took out stays out of the account's
    // import under every id its copy lists, not only the one it had.
    let hidden: BTreeSet<String> = if client == Client::Ea {
        names
            .iter()
            .filter(|(a, _)| removed.contains(a))
            .flat_map(|(_, g)| crate::ea::linked_ids(&g.launch).map(|id| app_name(client, id)).collect::<Vec<_>>())
            .filter(|a| !own.contains(a) || removed.contains(a))
            .collect()
    } else {
        BTreeSet::new()
    };
    let fresh: Vec<(GameInfo, &ClientGame)> = names.iter().filter(|(a, _)| !removed.contains(a)).map(|(a, g)| (entry(a, g), *g)).collect();
    let wanted: HashSet<&str> = fresh.iter().map(|(i, _)| i.app_name.as_str()).collect();

    let ours: HashSet<String> = metas.games.values().filter(|m| m.source == client.id()).map(|m| m.app_name.clone()).collect();
    let statuses = heronite_data::status::load_statuses(paths).unwrap_or_else(|_| heronite_data::status::default_statuses());
    let mut changed: BTreeSet<String> = BTreeSet::new();
    json_store::update_if_changed::<LocalMetaFile, _>(&paths.local_meta(), |file| {
        for (info, game) in &fresh {
            match file.games.get_mut(&info.app_name) {
                Some(m) => {
                    if m.launcher_args.as_deref() != Some(game.launch.as_str()) {
                        m.launcher_args = Some(game.launch.clone());
                        changed.insert(info.app_name.clone());
                    }
                }
                None => {
                    let status = heronite_data::status::inferred_status_id(0.0, &statuses);
                    file.games.insert(info.app_name.clone(), meta(client, &info.app_name, game, &status));
                }
            }
        }
        Ok(())
    })?;

    let mut report = Report::default();
    // A client without games has nothing to put in the file (or to take out).
    let nothing = fresh.is_empty() && ours.is_empty();
    json_store::update_value_if_changed(&paths.sideload_library(), |doc| {
        if nothing {
            return Ok(());
        }
        if !doc.is_object() {
            *doc = json!({});
        }
        let games = doc.as_object_mut().expect("object").entry("games").or_insert_with(|| json!([]));
        if !games.is_array() {
            *games = json!([]);
        }
        let list = games.as_array_mut().expect("array");
        let mut seen = HashSet::new();
        for item in list.iter_mut() {
            let Some(obj) = item.as_object_mut() else { continue };
            let Some(app) = obj.get("app_name").and_then(Value::as_str).map(str::to_owned) else { continue };
            if let Some((info, _)) = fresh.iter().find(|(i, _)| i.app_name == app) {
                seen.insert(app.clone());
                let before = obj.clone();
                refresh(obj, info);
                if *obj != before {
                    changed.insert(app);
                }
            } else if ours.contains(&app)
                && !wanted.contains(app.as_str())
                && !removed.contains(&app)
                && obj.get("is_installed") != Some(&json!(false))
            {
                obj.insert("is_installed".into(), json!(false));
                changed.insert(app);
            }
        }
        for (info, _) in fresh.iter().filter(|(i, _)| !seen.contains(&i.app_name)) {
            list.push(serde_json::to_value(info)?);
            report.added += 1;
            changed.remove(&info.app_name);
        }
        Ok(())
    })?;
    report.updated = changed.len();

    // The user's list loses what the client no longer has; the date moves
    // when the Collection did or the client has another number of games.
    let touched = report != Report::default();
    json_store::update_if_changed::<ClientPrefs, _>(&paths.clients(), |prefs| {
        if !hidden.is_empty() {
            prefs.removed_owned.entry(client).or_default().extend(hidden.iter().cloned());
        }
        if let Some(list) = prefs.removed.get_mut(&client) {
            list.retain(|a| present.contains(a));
            if list.is_empty() {
                prefs.removed.remove(&client);
            }
        }
        if touched || prefs.last.get(&client).map(|l| l.games) != Some(games.len()) {
            prefs.last.insert(client, LastSync { at: now(), games: games.len() });
        }
        Ok(())
    })?;
    if report.added > 0 {
        log::info!("Added {} game(s) from {} to the Collection", report.added, client.name());
    }
    Ok(report)
}

pub fn mark_all_uninstalled(
    paths: &DataPaths,
    client: Client,
    mounts: &heronite_data::install_health::Mounts,
    mount_cache: &heronite_data::install_health::MountCache,
) -> Result<Report> {
    let metas: LocalMetaFile = json_store::read(&paths.local_meta())?;
    let ours: HashSet<String> = metas.games.values().filter(|m| m.source == client.id()).map(|m| m.app_name.clone()).collect();
    if ours.is_empty() {
        return Ok(Report::default());
    }
    let mut updated = 0usize;
    json_store::update_value_if_changed(&paths.sideload_library(), |doc| {
        let Some(list) = doc.get_mut("games").and_then(Value::as_array_mut) else { return Ok(()) };
        for item in list.iter_mut() {
            let Some(obj) = item.as_object_mut() else { continue };
            let Some(app) = obj.get("app_name").and_then(Value::as_str).map(str::to_owned) else { continue };
            if !ours.contains(&app) || obj.get("is_installed") == Some(&json!(false)) {
                continue;
            }
            let folder = obj.get("install").and_then(|i| i.get("install_path")).and_then(Value::as_str).filter(|s| !s.is_empty());
            if let Some(folder) = folder {
                let key = format!("sideload_{app}");
                if heronite_data::install_health::is_path_storage_unavailable(std::path::Path::new(folder), mount_cache.get(&key), mounts) {
                    continue;
                }
            }
            obj.insert("is_installed".into(), json!(false));
            updated += 1;
        }
        Ok(())
    })?;
    if updated > 0 {
        json_store::update_if_changed::<ClientPrefs, _>(&paths.clients(), |prefs| {
            prefs.last.insert(client, LastSync { at: now(), games: 0 });
            Ok(())
        })?;
    }
    Ok(Report { added: 0, updated })
}

/// RFC 3339, to the second.
fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// The Collection's entry (its app name) of each of the client's `games` that
/// is in it, by the game's id, as [`sync`] names them.
pub fn entries(paths: &DataPaths, client: Client, games: &[ClientGame], prefs: &ClientPrefs) -> BTreeMap<String, String> {
    if games.is_empty() {
        return BTreeMap::new();
    }
    let metas: LocalMetaFile = json_store::read(&paths.local_meta()).unwrap_or_default();
    let none = BTreeSet::new();
    let names = names(client, games, &metas, prefs.removed.get(&client).unwrap_or(&none), prefs.owned.contains_key(&client));
    names.into_iter().filter(|(app, _)| metas.games.contains_key(app)).map(|(app, g)| (g.id.clone(), app)).collect()
}

/// How many Collection entries came from each client (one read of the Collection's file).
pub fn counts(paths: &DataPaths) -> BTreeMap<Client, usize> {
    let metas: LocalMetaFile = json_store::read(&paths.local_meta()).unwrap_or_default();
    let mut out: BTreeMap<Client, usize> = Client::ALL.iter().map(|c| (*c, 0)).collect();
    for client in
        metas.games.values().filter(|m| m.runner == "sideload" && m.launch_kind == LAUNCH_KIND).filter_map(|m| Client::from_id(&m.source))
    {
        *out.entry(client).or_default() += 1;
    }
    out
}

/// Takes every entry of `client` out of the Collection (their play time,
/// sessions and journal stay in their own files). How many were removed.
pub fn remove(paths: &DataPaths, client: Client) -> Result<usize> {
    let mut gone = HashSet::new();
    json_store::update::<LocalMetaFile, _>(&paths.local_meta(), |file| {
        file.games.retain(|app, m| {
            let ours = m.source == client.id();
            if ours {
                gone.insert(app.clone());
            }
            !ours
        });
        Ok(())
    })?;
    if gone.is_empty() {
        return Ok(0);
    }
    json_store::update_value(&paths.sideload_library(), |doc| {
        if let Some(list) = doc.get_mut("games").and_then(Value::as_array_mut) {
            list.retain(|g| !g.get("app_name").and_then(Value::as_str).is_some_and(|a| gone.contains(a)));
        }
        Ok(())
    })?;
    Ok(gone.len())
}

pub fn mark_removed(paths: &DataPaths, client: Client, app_name: &str, installed: &[ClientGame]) -> Result<()> {
    let mut owned_names = vec![app_name.to_string()];
    if client == Client::Ea {
        let names = |g: &ClientGame| -> Vec<String> { crate::ea::linked_ids(&g.launch).map(|id| self::app_name(client, id)).collect() };
        if let Some(copy) = installed.iter().map(names).find(|n| n.iter().any(|a| a == app_name)) {
            // Not another installed game's own name: that one the user kept.
            let others: HashSet<String> = installed.iter().map(|g| self::app_name(client, &g.id)).filter(|a| a != app_name).collect();
            owned_names.extend(copy.into_iter().filter(|a| !others.contains(a)));
        }
    }
    json_store::update_if_changed::<ClientPrefs, _>(&paths.clients(), |prefs| {
        prefs.removed.entry(client).or_default().insert(app_name.to_string());
        if matches!(client, Client::Ea | Client::Ubisoft) {
            prefs.removed_owned.entry(client).or_default().extend(owned_names);
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_data::Library;

    fn game(id: &str, title: &str) -> ClientGame {
        ClientGame {
            id: id.into(),
            title: title.into(),
            folder: Some(format!("/prefix/drive_c/Games/{id}").into()),
            launch: format!("--exec=\"launch {id}\""),
        }
    }

    fn times(paths: &DataPaths) -> [Option<std::time::SystemTime>; 3] {
        [json_store::mtime(&paths.local_meta()), json_store::mtime(&paths.sideload_library()), json_store::mtime(&paths.clients())]
    }

    fn pause() {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }

    #[test]
    fn a_game_the_account_brought_in_under_another_id_is_that_entry() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let ea = |id: &str| app_name(Client::Ea, id);
        // The account brought in 1 and 2.
        sync(&paths, Client::Ea, &[game("1", "First"), game("2", "Second")]).unwrap();
        let mut prefs = ClientPrefs::load(&paths);
        prefs.owned.insert(Client::Ea, LastSync { at: "2026-12-24T10:00:00Z".into(), games: 2 });
        let linked = |id: &str, ids: &str| ClientGame { launch: format!("origin2://game/launch?offerIds={ids}"), ..game(id, id) };
        // 9 lists 1 too, but 1 is another installed game's own.
        let games = [game("1", "First"), linked("9", "9,1,2"), linked("7", "7")];
        let found = entries(&paths, Client::Ea, &games, &prefs);
        assert_eq!(found, BTreeMap::from([("1".to_string(), ea("1")), ("9".to_string(), ea("2"))]), "7 is not in the Collection");
    }

    #[test]
    fn adds_refreshes_and_keeps_the_games_a_client_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let first = [game("WoW", "World of Warcraft"), game("D3", "Diablo III")];
        assert_eq!(sync(&paths, Client::BattleNet, &first).unwrap(), Report { added: 2, updated: 0 });

        let lib = Library::load(&paths).unwrap();
        let wow = lib.get("sideload_battlenet_wow").unwrap();
        assert!(wow.installed);
        assert_eq!(wow.title, "World of Warcraft");
        assert_eq!(wow.launch_kind.as_deref(), Some(LAUNCH_KIND));
        let m = wow.meta.as_ref().unwrap();
        assert_eq!((m.source.as_str(), m.runner.as_str()), ("battlenet", "sideload"));
        assert_eq!(m.store_game_id.as_deref(), Some("WoW"));
        assert_eq!(m.launcher_args.as_deref(), Some(r#"--exec="launch WoW""#));
        assert_eq!(m.completion_status_id.as_deref(), Some("not-played"));

        let sideload: Value = json_store::read_value(&paths.sideload_library()).unwrap();
        let first_entry = &sideload["games"][0];
        assert_eq!(first_entry["install"]["platform"], "windows");
        assert_eq!(first_entry["install"]["executable"], "");
        assert_eq!(first_entry["install"]["install_path"], "/prefix/drive_c/Games/WoW");
        assert_eq!(first_entry["install"]["is_dlc"], false);
        assert_eq!(first_entry["is_linux_native"], false);
        assert_eq!(first_entry["canRunOffline"], true);
        assert_eq!(first_entry["runner"], "sideload");

        let prefs = ClientPrefs::load(&paths);
        assert_eq!(prefs.last[&Client::BattleNet].games, 2);
        assert!(prefs.last[&Client::BattleNet].at.ends_with('Z'));

        let before = times(&paths);
        pause();
        assert_eq!(sync(&paths, Client::BattleNet, &first).unwrap(), Report::default());
        assert_eq!(times(&paths), before);

        let mut renamed = game("WoW", "World of Warcraft Classic");
        renamed.folder = Some("/prefix/drive_c/Games/Elsewhere".into());
        renamed.launch = r#"--exec="launch WoWC""#.into();
        assert_eq!(sync(&paths, Client::BattleNet, &[renamed]).unwrap(), Report { added: 0, updated: 2 });
        let lib = Library::load(&paths).unwrap();
        assert_eq!(lib.get("sideload_battlenet_wow").unwrap().title, "World of Warcraft Classic");
        let m = lib.get("sideload_battlenet_wow").unwrap().meta.clone().unwrap();
        assert_eq!(m.launcher_args.as_deref(), Some(r#"--exec="launch WoWC""#));
        assert!(!lib.get("sideload_battlenet_d3").unwrap().installed, "a game the client dropped stays, not installed");
        assert_eq!(ClientPrefs::load(&paths).last[&Client::BattleNet].games, 1);

        assert_eq!(sync(&paths, Client::BattleNet, &first).unwrap(), Report { added: 0, updated: 2 });
        assert!(Library::load(&paths).unwrap().get("sideload_battlenet_d3").unwrap().installed);
    }

    #[test]
    fn mark_all_uninstalled_preserves_removed_and_skips_offline_drive() {
        use heronite_data::install_health::{MountCache, MountPoint, Mounts};
        use std::path::PathBuf;

        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let (root_mount, offline_mount, offline_path) =
            if cfg!(windows) { (r"C:\", r"Z:\", r"Z:\Game") } else { ("/", "/run/media/offline", "/run/media/offline/Game") };
        let local_game = ClientGame { id: "1".into(), title: "Local".into(), folder: Some(dir.path().join("local")), launch: "x".into() };
        let offline_game =
            ClientGame { id: "2".into(), title: "Offline".into(), folder: Some(PathBuf::from(offline_path)), launch: "y".into() };
        sync(&paths, Client::Ea, &[local_game, offline_game]).unwrap();
        mark_removed(&paths, Client::Ea, "ea_3", &[]).unwrap();

        let mounts_online = Mounts::from_entries(vec![
            MountPoint { point: PathBuf::from(root_mount), fs: "ext4".into(), source: "/dev/root".into() },
            MountPoint { point: PathBuf::from(offline_mount), fs: "ext4".into(), source: "/dev/sdb1".into() },
        ]);
        let mut cache = MountCache::default();
        cache.observe("sideload_ea_2", std::path::Path::new(offline_path), &mounts_online);
        let mounts_offline =
            Mounts::from_entries(vec![MountPoint { point: PathBuf::from(root_mount), fs: "ext4".into(), source: "/dev/root".into() }]);

        let rep = mark_all_uninstalled(&paths, Client::Ea, &mounts_offline, &cache).unwrap();
        assert_eq!(rep, Report { added: 0, updated: 1 });
        let lib = Library::load(&paths).unwrap();
        assert!(!lib.get("sideload_ea_1").unwrap().installed);
        assert!(lib.get("sideload_ea_2").unwrap().installed, "offline drive game stays installed");
        assert!(ClientPrefs::load(&paths).removed[&Client::Ea].contains("ea_3"), "removed list preserved");
    }
}
