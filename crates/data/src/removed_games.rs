//! Games of a store or a launcher the user took out of the Collection, for
//! Settings → Library to bring back (`local_library/removed-games.json`).
//!
//! What keeps such a game out is its source's own list: the launcher
//! import's ([`ImportPrefs::removed`]), the store client's
//! ([`ClientPrefs::removed`]) and the Xbox app's ([`XboxPrefs::removed`]).
//! Steam has none, but a Steam game the Collection also has from another
//! store comes back only as that entry's twin, never as its own entry
//! (`heronite_steam::library::restore` puts it back). This file adds each
//! game's title and source; a game taken out before it existed is listed
//! from its source's list, without a title.
//!
//! Games added by hand, by a folder scan or as ROMs have nothing that brings
//! them back, so they are never listed.

use std::collections::HashSet;

use anyhow::Result;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

use crate::clients::{Client, ClientPrefs};
use crate::json_store;
use crate::launchers::{ImportPrefs, Launcher};
use crate::models::{Extra, LocalMetaFile};
use crate::paths::DataPaths;
use crate::xbox::{self, XboxPrefs};

/// `source` of a Steam game's record.
const STEAM: &str = "steam";

/// Where a removed game came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// The Steam library (its app id).
    Steam(String),
    Launcher(Launcher),
    Client(Client),
    /// The Xbox app.
    Xbox,
}

impl Origin {
    fn source(&self) -> &'static str {
        match self {
            Origin::Steam(_) => STEAM,
            Origin::Launcher(l) => l.id(),
            Origin::Client(c) => c.id(),
            Origin::Xbox => xbox::SOURCE,
        }
    }

    fn parse(source: &str, steam_app_id: Option<&str>) -> Option<Self> {
        match source {
            STEAM => steam_app_id.filter(|id| !id.is_empty()).map(|id| Origin::Steam(id.to_string())),
            xbox::SOURCE => Some(Origin::Xbox),
            other => Launcher::from_source(other).map(Origin::Launcher).or_else(|| Client::from_id(other).map(Origin::Client)),
        }
    }

    /// The store or launcher's name (not translated).
    pub fn name(&self) -> &'static str {
        match self {
            Origin::Steam(_) => "Steam",
            Origin::Launcher(l) => l.name(),
            Origin::Client(c) => c.name(),
            Origin::Xbox => "Xbox",
        }
    }
}

/// A game taken out of the Collection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemovedGame {
    pub app_name: String,
    /// `None` for a game taken out before its title was kept.
    pub title: Option<String>,
    pub origin: Origin,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    #[serde(default)]
    title: String,
    #[serde(default)]
    source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    steam_app_id: Option<String>,
    #[serde(flatten)]
    extra: Extra,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct RemovedFile {
    /// By app name, in the order they were taken out.
    #[serde(default)]
    games: IndexMap<String, Record>,
    #[serde(flatten)]
    extra: Extra,
}

/// Keeps the title and source of games just taken out of the Collection.
pub fn record(paths: &DataPaths, games: &[RemovedGame]) -> Result<()> {
    if games.is_empty() {
        return Ok(());
    }
    json_store::update::<RemovedFile, _>(&paths.removed_games(), |file| {
        for g in games {
            let steam_app_id = match &g.origin {
                Origin::Steam(id) => Some(id.clone()),
                _ => None,
            };
            let record =
                Record { title: g.title.clone().unwrap_or_default(), source: g.origin.source().into(), steam_app_id, extra: Extra::new() };
            file.games.shift_remove(&g.app_name);
            file.games.insert(g.app_name.clone(), record);
        }
        Ok(())
    })
}

/// Lets a store client or the Xbox app bring `game` back on its next sync,
/// and forgets its record. A launcher's list is its import's to change
/// (the app holds it in memory); a Steam game needs its entry written
/// again.
pub fn release(paths: &DataPaths, game: &RemovedGame) -> Result<()> {
    let app = game.app_name.as_str();
    match game.origin {
        Origin::Client(client) => json_store::update_if_changed::<ClientPrefs, _>(&paths.clients(), |prefs| {
            for map in [&mut prefs.removed, &mut prefs.removed_owned] {
                if let Some(set) = map.get_mut(&client) {
                    set.remove(app);
                    if set.is_empty() {
                        map.remove(&client);
                    }
                }
            }
            Ok(())
        })?,
        Origin::Xbox => json_store::update_if_changed::<XboxPrefs, _>(&paths.xbox(), |prefs| {
            prefs.removed.remove(app);
            prefs.removed_titles.remove(app);
            Ok(())
        })?,
        Origin::Steam(_) | Origin::Launcher(_) => {}
    }
    forget(paths, app)
}

/// Drops the record of `app_name`.
pub fn forget(paths: &DataPaths, app_name: &str) -> Result<()> {
    json_store::update_if_changed::<RemovedFile, _>(&paths.removed_games(), |file| {
        file.games.shift_remove(app_name);
        Ok(())
    })
}

/// The games still kept out of the Collection, by title (the ones without
/// one last). A game back in the Collection, or whose source no longer
/// keeps it out (a store client that uninstalled it), is not listed.
pub fn list(paths: &DataPaths) -> Vec<RemovedGame> {
    let file: RemovedFile = json_store::read(&paths.removed_games()).unwrap_or_default();
    let metas: LocalMetaFile = json_store::read(&paths.local_meta()).unwrap_or_default();
    let imports = ImportPrefs::load(paths);
    let clients = ClientPrefs::load(paths);
    let xbox = XboxPrefs::load(paths);
    let steam_entries: HashSet<&str> =
        metas.games.values().filter(|m| m.launch_kind == "steam-uri").filter_map(|m| m.steam_app_id.as_deref()).collect();

    let kept_out = |app: &str, origin: &Origin| -> bool {
        if metas.games.contains_key(app) {
            return false;
        }
        match origin {
            Origin::Steam(id) => !steam_entries.contains(id.as_str()),
            // Only while its import is on: turning it on brings every game back.
            Origin::Launcher(l) => imports.enabled.contains(l) && imports.removed.get(l).is_some_and(|s| s.contains(app)),
            Origin::Client(c) => [clients.removed.get(c), clients.removed_owned.get(c)].into_iter().flatten().any(|s| s.contains(app)),
            Origin::Xbox => xbox.removed.contains(app) || xbox.removed_titles.contains(app),
        }
    };

    let mut out: Vec<RemovedGame> = file
        .games
        .iter()
        .filter_map(|(app, r)| {
            let origin = Origin::parse(&r.source, r.steam_app_id.as_deref())?;
            let title = Some(r.title.trim().to_string()).filter(|t| !t.is_empty());
            Some(RemovedGame { app_name: app.clone(), title, origin })
        })
        .filter(|g| kept_out(&g.app_name, &g.origin))
        .collect();

    // Taken out before this file kept them. A client's `removed_owned` is
    // left out: it also holds the EA app's other ids of a game taken out,
    // which never were entries of their own.
    let launchers = imports.removed.iter().flat_map(|(l, set)| set.iter().map(move |a| (a, Origin::Launcher(*l))));
    let clients_out = clients.removed.iter().flat_map(|(c, set)| set.iter().map(move |a| (a, Origin::Client(*c))));
    let xbox_out = xbox.removed.iter().chain(&xbox.removed_titles).map(|a| (a, Origin::Xbox));
    let mut seen: HashSet<String> = file.games.keys().cloned().collect();
    for (app, origin) in launchers.chain(clients_out).chain(xbox_out) {
        if seen.insert(app.clone()) && kept_out(app, &origin) {
            out.push(RemovedGame { app_name: app.clone(), title: None, origin });
        }
    }
    out.sort_by_cached_key(|g| (g.title.is_none(), g.title.as_deref().unwrap_or(&g.app_name).to_lowercase()));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::LocalGameMeta;

    fn paths() -> (tempfile::TempDir, DataPaths) {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        (dir, paths)
    }

    fn game(app: &str, title: &str, origin: Origin) -> RemovedGame {
        RemovedGame { app_name: app.into(), title: Some(title.into()), origin }
    }

    #[test]
    fn lists_the_games_their_source_keeps_out_by_title() {
        let (_dir, paths) = paths();
        let mut imports = ImportPrefs::default();
        imports.enabled.insert(Launcher::Lutris);
        imports.removed.entry(Launcher::Lutris).or_default().extend(["lutris_1".to_string(), "lutris_9".to_string()]);
        // Its import is off: nothing would bring it back.
        imports.removed.entry(Launcher::Bottles).or_default().insert("bottles_3".into());
        imports.save(&paths).unwrap();
        let mut clients = ClientPrefs::default();
        clients.removed.entry(Client::Ea).or_default().insert("ea_7".into());
        clients.removed_owned.entry(Client::Ea).or_default().insert("ea_copy".into());
        clients.save(&paths).unwrap();
        record(
            &paths,
            &[
                game("lutris_1", "Zeta", Origin::Launcher(Launcher::Lutris)),
                game("ea_7", "alpha", Origin::Client(Client::Ea)),
                game("steam_620", "Portal 2", Origin::Steam("620".into())),
                // Its launcher no longer keeps it out.
                game("lutris_5", "Gone", Origin::Launcher(Launcher::Lutris)),
            ],
        )
        .unwrap();

        let listed = list(&paths);
        let names: Vec<(&str, Option<&str>)> = listed.iter().map(|g| (g.app_name.as_str(), g.title.as_deref())).collect();
        // `ea_copy` is only another id of a game taken out; `lutris_9` has no title.
        assert_eq!(names, [("ea_7", Some("alpha")), ("steam_620", Some("Portal 2")), ("lutris_1", Some("Zeta")), ("lutris_9", None)]);
        assert_eq!(listed[1].origin, Origin::Steam("620".into()));
    }

    #[test]
    fn a_game_back_in_the_collection_is_not_listed() {
        let (_dir, paths) = paths();
        record(&paths, &[game("steam_620", "Portal 2", Origin::Steam("620".into()))]).unwrap();
        let mut metas = LocalMetaFile::default();
        let meta = LocalGameMeta {
            app_name: "steam_620".into(),
            launch_kind: "steam-uri".into(),
            steam_app_id: Some("620".into()),
            ..Default::default()
        };
        metas.games.insert("steam_620".into(), meta);
        json_store::write(&paths.local_meta(), &metas).unwrap();
        assert!(list(&paths).is_empty());
    }

    #[test]
    fn release_lets_the_client_and_the_xbox_app_bring_it_back() {
        let (_dir, paths) = paths();
        let mut clients = ClientPrefs::default();
        clients.removed.entry(Client::Ea).or_default().extend(["ea_7".to_string(), "ea_8".to_string()]);
        clients.removed_owned.entry(Client::Ea).or_default().insert("ea_7".into());
        clients.save(&paths).unwrap();
        let mut x = XboxPrefs::default();
        x.removed.insert("xbox_a".into());
        x.removed_titles.insert("xbox_a".into());
        x.save(&paths).unwrap();
        let ea = game("ea_7", "Alpha", Origin::Client(Client::Ea));
        let xb = game("xbox_a", "Beta", Origin::Xbox);
        record(&paths, &[ea.clone(), xb.clone()]).unwrap();

        release(&paths, &ea).unwrap();
        release(&paths, &xb).unwrap();

        let clients = ClientPrefs::load(&paths);
        assert_eq!(clients.removed[&Client::Ea].iter().collect::<Vec<_>>(), ["ea_8"]);
        assert!(clients.removed_owned.is_empty());
        let x = XboxPrefs::load(&paths);
        assert!(x.removed.is_empty() && x.removed_titles.is_empty());
        let left: Vec<String> = list(&paths).into_iter().map(|g| g.app_name).collect();
        assert_eq!(left, ["ea_8"]);
        let file: RemovedFile = json_store::read(&paths.removed_games()).unwrap();
        assert!(file.games.is_empty());
    }

    #[test]
    fn records_keep_unknown_fields_and_skip_unknown_sources() {
        let (_dir, paths) = paths();
        std::fs::create_dir_all(paths.removed_games().parent().unwrap()).unwrap();
        std::fs::write(
            paths.removed_games(),
            r#"{"games":{"lutris_1":{"title":"A","source":"lutris","at":"x"},"zz_1":{"title":"B","source":"future"}},"v":2}"#,
        )
        .unwrap();
        let mut imports = ImportPrefs::default();
        imports.enabled.insert(Launcher::Lutris);
        imports.removed.entry(Launcher::Lutris).or_default().insert("lutris_1".into());
        imports.save(&paths).unwrap();
        assert_eq!(list(&paths).len(), 1);
        record(&paths, &[game("bottles_2", "C", Origin::Launcher(Launcher::Bottles))]).unwrap();
        let raw = json_store::read_value(&paths.removed_games()).unwrap();
        assert_eq!(raw["v"], 2);
        assert_eq!(raw["games"]["lutris_1"]["at"], "x");
        assert_eq!(raw["games"]["zz_1"]["source"], "future");
    }
}
