//! Games of the other launchers imported into the Collection
//! (`heronite_import`): Heroic, Lutris, Bottles and Faugus on Linux, Heroic
//! and Playnite on Windows ([`Launcher::here`]). Which launchers the user turned the
//! import on for is `local_library/launcher-imports.json`.
//!
//! Lutris, Bottles and Faugus keep starting their games: the entries hold
//! the command that asks them to ([`LAUNCH_KIND`]), unless the user picks
//! that they start here ([`ImportPrefs::start_here`]): the ones that can
//! are then brought over as this app's own. Heroic's games added by hand
//! and Playnite's that can start without it are always copied as this
//! app's own and start here; Playnite starts the rest.
//!
//! The folders and Wine prefixes of those games belong to their launcher
//! ([`managed_paths`]), the ones brought over too ([`brought_over`]):
//! uninstalling a game never deletes them.
//! The same goes for the prefix and the games of a store client
//! ([`crate::clients`]) and the games of the Xbox app ([`crate::xbox`]).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::clients::{self, Client};
use crate::json_store;
use crate::models::{Extra, LocalGameMeta, LocalMetaFile};
use crate::paths::DataPaths;
use crate::xbox;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Launcher {
    Heroic,
    Lutris,
    Bottles,
    Faugus,
    /// Windows only.
    Playnite,
}

impl Launcher {
    pub const ALL: [Launcher; 5] = [Launcher::Heroic, Launcher::Lutris, Launcher::Bottles, Launcher::Faugus, Launcher::Playnite];

    /// The launchers this system has, in the order they are shown: Linux's
    /// four, Heroic and Playnite on Windows.
    ///
    /// Debug: `HERONITE_DEBUG_PLAYNITE=1` adds Playnite on Linux, its folder
    /// found through `LOCALAPPDATA` (a copy of one), to try and capture its
    /// import without Windows.
    pub fn here() -> &'static [Launcher] {
        if cfg!(windows) {
            &[Launcher::Heroic, Launcher::Playnite]
        } else if std::env::var("HERONITE_DEBUG_PLAYNITE").is_ok_and(|v| !v.is_empty() && v != "0") {
            &[Launcher::Heroic, Launcher::Lutris, Launcher::Bottles, Launcher::Faugus, Launcher::Playnite]
        } else {
            &[Launcher::Heroic, Launcher::Lutris, Launcher::Bottles, Launcher::Faugus]
        }
    }

    /// Also the `source` of the Collection entries it brought in.
    pub fn id(self) -> &'static str {
        match self {
            Launcher::Heroic => "heroic",
            Launcher::Lutris => "lutris",
            Launcher::Bottles => "bottles",
            Launcher::Faugus => "faugus",
            Launcher::Playnite => "playnite",
        }
    }

    /// The brand (not translated).
    pub fn name(self) -> &'static str {
        match self {
            Launcher::Heroic => "Heroic",
            Launcher::Lutris => "Lutris",
            Launcher::Bottles => "Bottles",
            Launcher::Faugus => "Faugus",
            Launcher::Playnite => "Playnite",
        }
    }

    pub fn from_source(source: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|l| l.id() == source)
    }

    /// Whether the user picks if its games start here, without it
    /// ([`ImportPrefs::start_here`]): Lutris, Bottles and Faugus. Heroic's
    /// and Playnite's games start here whenever they can.
    pub fn can_start_here(self) -> bool {
        matches!(self, Launcher::Lutris | Launcher::Bottles | Launcher::Faugus)
    }

    /// Whether the user picks if its games that are not installed, and the
    /// ones of the stores this app brings in itself, come in too
    /// ([`ImportPrefs::not_installed`], [`ImportPrefs::store_games`]):
    /// Playnite.
    pub fn brings_more(self) -> bool {
        self == Launcher::Playnite
    }
}

/// A Collection entry of a launcher's game that starts here, without it
/// (brought over from Lutris, Bottles, Faugus or Playnite). Heroic's copies
/// are this app's games like any other.
pub fn brought_over(meta: &LocalGameMeta) -> bool {
    Launcher::from_source(&meta.source).is_some_and(|l| l != Launcher::Heroic) && meta.launch_kind != LAUNCH_KIND
}

/// `launchKind` of the games another launcher starts (`launcherArgs` holds
/// its command line).
pub const LAUNCH_KIND: &str = "launcher";
/// `meta` key: the Wine prefix such a game runs in, to follow it when the
/// launcher, already open, takes the request and returns at once.
pub const PREFIX_KEY: &str = "heroniteLauncherPrefix";
/// `meta` key: the folder the program that runs such a game is in, when it
/// is not the game's own (a Playnite game's emulator), to follow it there.
pub const RUNS_FROM_KEY: &str = "heroniteLauncherRunsFrom";

/// When a launcher's games were last brought in.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LastImport {
    /// RFC 3339.
    #[serde(default)]
    pub at: String,
    /// Games the launcher had.
    #[serde(default)]
    pub games: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportPrefs {
    /// Launchers whose games are imported (and kept in sync).
    #[serde(default)]
    pub enabled: BTreeSet<Launcher>,
    #[serde(default)]
    pub last: BTreeMap<Launcher, LastImport>,
    /// Pairs of a game added here and one of a launcher the user keeps as
    /// two games ([`kept_apart_key`]), never offered to merge again.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub kept_apart: BTreeSet<String>,
    /// Games of each launcher the user took out of the Collection (the app
    /// names the launcher's library has for them): its import leaves them
    /// out until it is turned off and on again.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub removed: BTreeMap<Launcher, BTreeSet<String>>,
    /// Launchers whose games start here, without them
    /// ([`Launcher::can_start_here`]): each game the import can start here
    /// comes over as this app's own, with its program, arguments, Wine
    /// prefix, Wine and environment variables. Turned off, those go back to
    /// asking the launcher.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub start_here: BTreeSet<Launcher>,
    /// Launchers whose games that are not installed come in too, as not
    /// installed ([`Launcher::brings_more`]).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub not_installed: BTreeSet<Launcher>,
    /// Launchers whose games of the stores this app brings in itself (Steam,
    /// Epic, GOG...) come in too, started by the launcher
    /// ([`Launcher::brings_more`]).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub store_games: BTreeSet<Launcher>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// How [`ImportPrefs::kept_apart`] names a pair: `<mine>|<theirs>` (app names).
pub fn kept_apart_key(mine: &str, theirs: &str) -> String {
    format!("{mine}|{theirs}")
}

/// A folder or Wine prefix that another launcher or a store client keeps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Managed {
    pub path: PathBuf,
    /// The brand that keeps it ([`Launcher::name`], [`Client::name`]).
    pub owner: &'static str,
    /// The Collection entry's app name (a `sideload` game); empty for a
    /// client's Wine prefix, which belongs to no single game.
    pub app_name: String,
    /// What is kept there: the game's title, or the client's name for its
    /// prefix.
    pub title: String,
}

/// The folders and Wine prefixes that are not this app's to delete: those
/// of the games Lutris, Bottles, Faugus and Playnite start (the Collection's entries of
/// [`LAUNCH_KIND`]), each store client's Wine prefix and the folders of
/// its games ([`clients::LAUNCH_KIND`]), and the folders of the Xbox app's
/// games ([`xbox::LAUNCH_KIND`]), installed or not. Unreadable files give
/// none. `home` expands the `~` of a client's prefix setting.
pub fn managed_paths(paths: &DataPaths, home: &str) -> Vec<Managed> {
    let metas: LocalMetaFile = json_store::read(&paths.local_meta()).unwrap_or_default();
    // App name -> (who keeps it, the entry).
    let theirs: BTreeMap<&str, (&'static str, &LocalGameMeta)> = metas
        .games
        .values()
        .filter_map(|m| {
            let owner = match m.launch_kind.as_str() {
                LAUNCH_KIND => Launcher::from_source(&m.source)?.name(),
                clients::LAUNCH_KIND => Client::from_id(&m.source)?.name(),
                xbox::LAUNCH_KIND => xbox::NAME,
                // Brought over: its folder (for Playnite often one of many
                // ROMs) and prefix are still the launcher's.
                _ if brought_over(m) => Launcher::from_source(&m.source)?.name(),
                _ => return None,
            };
            Some((m.app_name.as_str(), (owner, m)))
        })
        .collect();
    let mut out = Vec::new();
    let mut keep = |path: &str, owner: &'static str, app_name: &str, title: &str| {
        let path = PathBuf::from(path.trim().trim_end_matches('/'));
        if path.is_absolute() && path.components().count() > 1 {
            out.push(Managed { path, owner, app_name: app_name.to_string(), title: title.to_string() });
        }
    };
    // A client's prefix comes first: a path overlapping it is matched to it
    // before the games inside it.
    for client in Client::ALL {
        if let Some(prefix) = clients::prefix_of(paths, client, home) {
            keep(&prefix.to_string_lossy(), client.name(), "", client.name());
        }
    }
    if theirs.is_empty() {
        return out;
    }
    let library = json_store::read_value(&paths.sideload_library()).unwrap_or(Value::Null);
    let folders: BTreeMap<&str, &str> = library
        .get("games")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|g| Some((g.get("app_name")?.as_str()?, g.get("install")?.get("install_path")?.as_str()?)))
        .collect();
    for (app, (owner, meta)) in theirs {
        let prefix = meta.extra.get(PREFIX_KEY).and_then(Value::as_str);
        for path in [folders.get(app).copied(), prefix].into_iter().flatten() {
            keep(path, owner, app, &meta.title);
        }
    }
    out
}

/// Whether `path` (`real`: its canonical form) is, is inside or holds `m`.
fn touches(m: &Managed, path: &Path, real: Option<&Path>) -> bool {
    let overlap = |a: &Path, b: &Path| a.starts_with(b) || b.starts_with(a);
    overlap(path, &m.path) || real.is_some_and(|r| m.path.canonicalize().is_ok_and(|mp| overlap(r, &mp)))
}

/// The first of the [`managed_paths`] that `path` is, is inside or holds.
pub fn managed_by<'a>(managed: &'a [Managed], path: &Path) -> Option<&'a Managed> {
    let real = path.canonicalize().ok();
    managed.iter().find(|m| touches(m, path, real.as_deref()))
}

/// All of them: a client's prefix holds many games.
pub fn managed_in<'a>(managed: &'a [Managed], path: &Path) -> Vec<&'a Managed> {
    let real = path.canonicalize().ok();
    managed.iter().filter(|m| touches(m, path, real.as_deref())).collect()
}

impl ImportPrefs {
    /// A missing or unreadable file: nothing imported.
    pub fn load(paths: &DataPaths) -> Self {
        json_store::read(&paths.launcher_imports()).unwrap_or_default()
    }

    pub fn save(&self, paths: &DataPaths) -> Result<()> {
        json_store::write(&paths.launcher_imports(), self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefs_round_trip_and_keep_unknown_keys() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        assert_eq!(ImportPrefs::load(&paths), ImportPrefs::default());
        std::fs::create_dir_all(paths.launcher_imports().parent().unwrap()).unwrap();
        std::fs::write(paths.launcher_imports(), r#"{"enabled":["lutris"],"future":1}"#).unwrap();
        let mut prefs = ImportPrefs::load(&paths);
        assert!(prefs.enabled.contains(&Launcher::Lutris));
        prefs.enabled.insert(Launcher::Faugus);
        prefs.last.insert(Launcher::Faugus, LastImport { at: "2026-10-19T10:00:00Z".into(), games: 3 });
        prefs.save(&paths).unwrap();
        let again = ImportPrefs::load(&paths);
        assert_eq!(again.enabled.iter().copied().collect::<Vec<_>>(), [Launcher::Lutris, Launcher::Faugus]);
        assert_eq!(again.last[&Launcher::Faugus].games, 3);
        assert_eq!(again.extra.get("future"), Some(&serde_json::json!(1)));
        assert_eq!(Launcher::from_source("faugus"), Some(Launcher::Faugus));
        assert_eq!(Launcher::from_source("playnite"), Some(Launcher::Playnite));
    }

    #[test]
    fn each_system_has_its_own_launchers() {
        let here = Launcher::here();
        assert_eq!(here.contains(&Launcher::Playnite), cfg!(windows));
        assert_eq!(here.contains(&Launcher::Lutris), !cfg!(windows));
        assert!(here.contains(&Launcher::Heroic), "Heroic runs on both");
    }

    fn write_collection(paths: &DataPaths, library: Value, meta: Value) {
        json_store::write(&paths.sideload_library(), &library).unwrap();
        json_store::write(&paths.local_meta(), &meta).unwrap();
    }

    // Lutris and the Wine store clients keep Linux paths.
    #[cfg(unix)]
    #[test]
    fn the_launchers_games_are_kept_by_the_launcher() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        write_collection(
            &paths,
            serde_json::json!({"games": [
                {"app_name": "lutris_7", "install": {"install_path": "/home/u/Games/heroes/"}},
                {"app_name": "playnite_1", "install": {"install_path": "/home/u/ROMs/ps1"}}]}),
            serde_json::json!({"games": {
                "lutris_7": {"appName": "lutris_7", "runner": "sideload", "source": "lutris", "launchKind": "launcher", "title": "Heroes III",
                             "heroniteLauncherPrefix": "/home/u/Prefixes/heroes"},
                "playnite_1": {"appName": "playnite_1", "runner": "sideload", "source": "playnite", "launchKind": "emulator", "title": "Castlevania"},
                "by_hand": {"appName": "by_hand", "runner": "sideload", "source": "lutris", "launchKind": "executable", "title": "By hand"}}}),
        );
        let managed = managed_paths(&paths, "/home/u");
        let kept: Vec<_> = managed.iter().map(|m| (m.path.to_str().unwrap(), m.owner, m.app_name.as_str(), m.title.as_str())).collect();
        assert_eq!(
            kept,
            [
                ("/home/u/Games/heroes", "Lutris", "lutris_7", "Heroes III"),
                ("/home/u/Prefixes/heroes", "Lutris", "lutris_7", "Heroes III"),
                ("/home/u/ROMs/ps1", "Playnite", "playnite_1", "Castlevania"),
            ]
        );
        assert_eq!(managed_by(&managed, Path::new("/home/u/Games/heroes/drive_c")).map(|m| m.owner), Some("Lutris"));
        assert_eq!(managed_by(&managed, Path::new("/home/u/Games/other")), None);
    }

    // Lutris and the Wine store clients keep Linux paths.
    /// A client's prefix is kept without any game, its games' folders too.
    #[cfg(unix)]
    #[test]
    fn a_clients_prefix_and_games_are_kept_by_the_client() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        assert!(managed_paths(&paths, "/home/u").is_empty());

        let setting = |client: Client, prefix: &str| {
            crate::game_config::set_game_setting(&paths, client.config_app(), "/home/u", "winePrefix", prefix.into()).unwrap();
        };
        setting(Client::BattleNet, "~/Prefixes/Battle.net");
        setting(Client::Ea, "");
        assert_eq!(
            managed_paths(&paths, "/home/u"),
            [Managed {
                path: "/home/u/Prefixes/Battle.net".into(),
                owner: "Battle.net",
                app_name: String::new(),
                title: "Battle.net".into()
            }]
        );

        write_collection(
            &paths,
            serde_json::json!({"games": [
                {"app_name": "battlenet_wow", "install": {"install_path": "/home/u/Prefixes/Battle.net/drive_c/WoW"}},
                {"app_name": "ubisoft_635", "install": {"install_path": "/games/ubi/Anno"}},
                {"app_name": "lutris_7", "install": {"install_path": "/home/u/Games/heroes"}}]}),
            serde_json::json!({"games": {
                "battlenet_wow": {"appName": "battlenet_wow", "runner": "sideload", "source": "battlenet", "launchKind": "client", "title": "World of Warcraft"},
                "ubisoft_635": {"appName": "ubisoft_635", "runner": "sideload", "source": "ubisoft", "launchKind": "client", "title": "Anno 1800"},
                "lutris_7": {"appName": "lutris_7", "runner": "sideload", "source": "lutris", "launchKind": "launcher", "title": "Heroes III"},
                "odd": {"appName": "odd", "runner": "sideload", "source": "lutris", "launchKind": "client", "title": "Not a client's"}}}),
        );
        let managed = managed_paths(&paths, "/home/u");
        let kept: Vec<_> = managed.iter().map(|m| (m.path.to_str().unwrap(), m.owner, m.title.as_str())).collect();
        assert_eq!(
            kept,
            [
                ("/home/u/Prefixes/Battle.net", "Battle.net", "Battle.net"),
                ("/home/u/Prefixes/Battle.net/drive_c/WoW", "Battle.net", "World of Warcraft"),
                ("/home/u/Games/heroes", "Lutris", "Heroes III"),
                ("/games/ubi/Anno", "Ubisoft Connect", "Anno 1800"),
            ]
        );
        // The prefix is what a path in it is matched to, not the game inside.
        let wow = Path::new("/home/u/Prefixes/Battle.net/drive_c/WoW/Data");
        assert_eq!(managed_by(&managed, wow).map(|m| m.app_name.as_str()), Some(""));
        assert_eq!(managed_in(&managed, wow).len(), 2);
        assert_eq!(managed_in(&managed, Path::new("/home/u/Prefixes")).len(), 2, "a folder holding them");
        assert_eq!(managed_by(&managed, Path::new("/games/ubi")).map(|m| m.owner), Some("Ubisoft Connect"));
        assert_eq!(managed_by(&managed, Path::new("/games/other")), None);
    }

    // The Xbox app's games are Windows packages.
    #[cfg(windows)]
    #[test]
    fn the_xbox_apps_games_are_kept_by_it() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        write_collection(
            &paths,
            serde_json::json!({"games": [{"app_name": "xbox_game_abc", "install": {"install_path": r"D:\XboxGames\Game\Content"}}]}),
            serde_json::json!({"games": {
                "xbox_game_abc": {"appName": "xbox_game_abc", "runner": "sideload", "source": "xbox", "launchKind": "xbox", "title": "Game"}}}),
        );
        let managed = managed_paths(&paths, r"C:\Users\u");
        let kept: Vec<_> = managed.iter().map(|m| (m.path.to_str().unwrap(), m.owner, m.title.as_str())).collect();
        assert_eq!(kept, [(r"D:\XboxGames\Game\Content", "Xbox", "Game")]);
        assert_eq!(managed_by(&managed, Path::new(r"D:\XboxGames")).map(|m| m.owner), Some("Xbox"));
    }
}
