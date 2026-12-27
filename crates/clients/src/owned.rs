use std::collections::HashSet;

use anyhow::Result;
use heronite_data::clients::{ClientPrefs, LastSync, LAUNCH_KIND};
use heronite_data::models::{GameInfo, InstallInfo, LocalGameMeta, LocalMetaFile};
use heronite_data::{json_store, DataPaths};
use serde_json::{json, Value};

use crate::collection::{self, Report};
use crate::Client;

/// A game the account owns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnedGame {
    /// The client's id for the game, the one its installed copy has (EA's content id, Ubisoft's product id).
    pub id: String,
    pub title: String,
}

/// A title as it is compared: letters and digits only, lowercase (`Mass Effect™ Legendary Edition` is `masseffectlegendaryedition`).
pub(crate) fn plain(title: &str) -> String {
    title.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

fn entry(app: &str, game: &OwnedGame) -> GameInfo {
    let mut info = GameInfo {
        runner: "sideload".into(),
        app_name: app.to_string(),
        title: game.title.clone(),
        is_installed: false,
        is_linux_native: Some(false),
        install: InstallInfo {
            executable: Some(String::new()),
            platform: Some("windows".into()),
            is_dlc: Some(false),
            ..Default::default()
        },
        ..Default::default()
    };
    info.rest.insert("canRunOffline".into(), Value::Bool(true));
    info
}

pub fn sync(paths: &DataPaths, client: Client, owned: &[OwnedGame]) -> Result<Report> {
    // The account request may have started before the user opted out.
    if !heronite_data::store_libraries::Source::Client(client).enabled(paths) {
        return Ok(Report::default());
    }
    let prefs = ClientPrefs::load(paths);
    let removed: HashSet<&String> =
        [prefs.removed.get(&client), prefs.removed_owned.get(&client)].into_iter().flatten().flatten().collect();
    let metas: LocalMetaFile = json_store::read(&paths.local_meta())?;
    let ours: Vec<&LocalGameMeta> = metas.games.values().filter(|m| m.source == client.id()).collect();
    let known_ids: HashSet<&str> = ours
        .iter()
        .flat_map(|m| m.store_game_id.as_deref().into_iter().chain(m.launcher_args.as_deref().into_iter().flat_map(crate::ea::linked_ids)))
        .collect();
    let known_titles: HashSet<String> = ours.iter().map(|m| plain(&m.title)).filter(|t| !t.is_empty()).collect();

    let mut new: Vec<(String, &OwnedGame)> = Vec::new();
    for game in owned {
        let app = collection::app_name(client, &game.id);
        let title = plain(&game.title);
        if game.id.trim().is_empty() || title.is_empty() || removed.contains(&app) || metas.games.contains_key(&app) {
            continue;
        }
        if known_ids.contains(game.id.as_str())
            || known_titles.contains(&title)
            || new.iter().any(|(a, g)| *a == app || plain(&g.title) == title)
        {
            continue;
        }
        new.push((app, game));
    }

    let mut report = Report::default();
    if !new.is_empty() {
        // The entry first: metadata alone would hide the game from the
        // next read without showing it.
        let mut added: HashSet<String> = HashSet::new();
        json_store::update_value_if_changed(&paths.sideload_library(), |doc| {
            if !doc.is_object() {
                *doc = json!({});
            }
            let games = doc.as_object_mut().expect("object").entry("games").or_insert_with(|| json!([]));
            if !games.is_array() {
                *games = json!([]);
            }
            let list = games.as_array_mut().expect("array");
            for (app, game) in &new {
                // The client's own sync may have added it meanwhile.
                if list.iter().any(|g| g.get("app_name").and_then(Value::as_str) == Some(app.as_str())) {
                    continue;
                }
                list.push(serde_json::to_value(entry(app, game))?);
                added.insert(app.clone());
            }
            Ok(())
        })?;
        let statuses = heronite_data::status::load_statuses(paths).unwrap_or_else(|_| heronite_data::status::default_statuses());
        json_store::update_if_changed::<LocalMetaFile, _>(&paths.local_meta(), |file| {
            for (app, game) in new.iter().filter(|(a, _)| added.contains(a)) {
                if file.games.contains_key(app) {
                    continue;
                }
                let meta = LocalGameMeta {
                    app_name: app.clone(),
                    runner: "sideload".into(),
                    source: client.id().into(),
                    launch_kind: LAUNCH_KIND.into(),
                    store_game_id: Some(game.id.clone()),
                    title: game.title.clone(),
                    launcher_args: (client == Client::Ea).then(|| crate::ea::launch_link(std::slice::from_ref(&game.id))),
                    completion_status_id: Some(heronite_data::status::inferred_status_id(0.0, &statuses)),
                    ..Default::default()
                };
                file.games.insert(app.clone(), meta);
            }
            Ok(())
        })?;
        report.added = added.len();
    }

    json_store::update_if_changed::<ClientPrefs, _>(&paths.clients(), |prefs| {
        prefs
            .owned
            .insert(client, LastSync { at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true), games: owned.len() });
        Ok(())
    })?;
    if report.added > 0 {
        log::info!("Added {} game(s) {} owns to the Collection, not installed", report.added, client.name());
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ClientGame;
    use heronite_data::Library;

    fn owned(id: &str, title: &str) -> OwnedGame {
        OwnedGame { id: id.into(), title: title.into() }
    }

    fn installed(ids: &[&str], title: &str) -> ClientGame {
        let ids: Vec<String> = ids.iter().map(|s| s.to_string()).collect();
        ClientGame {
            id: ids[0].clone(),
            title: title.into(),
            folder: Some(format!("/pfx/drive_c/Program Files/EA Games/{title}").into()),
            launch: crate::ea::launch_link(&ids),
        }
    }

    fn lib(paths: &DataPaths) -> Library {
        Library::load(paths).unwrap()
    }

    #[test]
    fn a_late_account_response_cannot_reimport_games_after_opt_out() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let library = heronite_data::store_libraries::Source::Client(Client::Ea);
        let games = [owned("123", "Test game")];
        library.set_enabled(&paths, false).unwrap();
        assert_eq!(sync(&paths, Client::Ea, &games).unwrap(), Report::default());
        assert!(!paths.local_meta().exists());
        assert!(!paths.sideload_library().exists());
        assert!(!paths.clients().exists());
        library.set_enabled(&paths, true).unwrap();
        assert_eq!(sync(&paths, Client::Ea, &games).unwrap().added, 1);
    }

    #[test]
    fn owned_games_come_in_as_not_installed_and_install_into_the_same_entry() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        collection::sync(&paths, Client::Ea, &[installed(&["71067", "71068"], "Mass Effect\u{2122} Andromeda")]).unwrap();

        let list = [
            owned("71067", "Mass Effect Andromeda"),
            owned("71068", "Mass Effect Andromeda Deluxe"),
            owned("9999", "MASS EFFECT: Andromeda"),
            owned("1002", "Unravel Two"),
            owned("1002", "Unravel Two (again)"),
            owned("1003", "\u{2122}"),
        ];
        assert_eq!(sync(&paths, Client::Ea, &list).unwrap(), Report { added: 1, updated: 0 });
        let l = lib(&paths);
        let unravel = l.get("sideload_ea_1002").unwrap();
        assert!(!unravel.installed);
        assert_eq!(unravel.title, "Unravel Two");
        let m = unravel.meta.as_ref().unwrap();
        assert_eq!((m.source.as_str(), m.launch_kind.as_str()), ("ea", LAUNCH_KIND));
        assert_eq!(m.store_game_id.as_deref(), Some("1002"));
        assert_eq!(m.launcher_args.as_deref(), Some("\"origin2://game/launch?offerIds=1002&autoDownload=1\""));
        assert_eq!(m.completion_status_id.as_deref(), Some("not-played"));
        assert!(l.get("sideload_ea_9999").is_none() && l.get("sideload_ea_71068").is_none());
        assert!(l.get("sideload_ea_71067").unwrap().installed);
        assert_eq!(ClientPrefs::load(&paths).owned[&Client::Ea].games, 6);

        let both = [installed(&["71067", "71068"], "Mass Effect\u{2122} Andromeda"), installed(&["1002"], "Unravel Two")];
        assert_eq!(collection::sync(&paths, Client::Ea, &both).unwrap(), Report { added: 0, updated: 1 });
        let l = lib(&paths);
        assert!(l.get("sideload_ea_1002").unwrap().installed);
        assert_eq!(l.games.iter().filter(|g| g.app_name.starts_with("ea_")).count(), 2);

        collection::sync(&paths, Client::Ea, &both[..1]).unwrap();
        assert!(!lib(&paths).get("sideload_ea_1002").unwrap().installed);
        assert_eq!(sync(&paths, Client::Ea, &list).unwrap(), Report::default());
    }
}
