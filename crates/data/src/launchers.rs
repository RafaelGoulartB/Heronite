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
    Playnite,
    Galaxy,
}

impl Launcher {
    pub const ALL: [Launcher; 6] =
        [Launcher::Heroic, Launcher::Lutris, Launcher::Bottles, Launcher::Faugus, Launcher::Playnite, Launcher::Galaxy];

    /// Import sources in Settings. A Playnite ZIP works on both systems.
    pub fn here() -> &'static [Launcher] {
        if cfg!(windows) {
            &[Launcher::Heroic, Launcher::Galaxy, Launcher::Playnite]
        } else if Self::Galaxy.can_sync() {
            &[Launcher::Heroic, Launcher::Galaxy, Launcher::Playnite, Launcher::Lutris, Launcher::Bottles, Launcher::Faugus]
        } else {
            &[Launcher::Heroic, Launcher::Playnite, Launcher::Lutris, Launcher::Bottles, Launcher::Faugus]
        }
    }

    /// Whether an installation can be detected and kept in sync on this PC.
    pub fn can_sync(self) -> bool {
        match self {
            Self::Galaxy => cfg!(windows) || galaxy_fixture().is_some(),
            Self::Playnite => cfg!(windows) || std::env::var("HERONITE_DEBUG_PLAYNITE").is_ok_and(|v| !v.is_empty() && v != "0"),
            _ => true,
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
            Launcher::Galaxy => "galaxy",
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
            Launcher::Galaxy => "GOG Galaxy",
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
    /// Playnite and Galaxy (its connected platforms).
    pub fn brings_more(self) -> bool {
        matches!(self, Self::Playnite | Self::Galaxy)
    }
}

/// A simulated GOG.com/Galaxy folder for exercising the Windows import in
/// debug builds, including on a Linux development machine.
pub fn galaxy_fixture() -> Option<PathBuf> {
    cfg!(debug_assertions).then(|| std::env::var_os("HERONITE_DEBUG_GALAXY")).flatten().map(PathBuf::from).filter(|root| root.is_absolute())
}

/// Galaxy release keys double as cache path components and client arguments.
/// Validate again at launch, including when reading a restored Collection.
pub fn galaxy_release(key: &str) -> Option<(&str, &str)> {
    let (platform, id) = key.split_once('_')?;
    (!platform.is_empty()
        && platform.len() <= 32
        && platform.bytes().all(|b| b.is_ascii_alphanumeric())
        && !id.is_empty()
        && id.len() <= 180
        && id != "."
        && id != ".."
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.:@".contains(&b))
        && (!matches!(platform, "gog" | "steam") || id.bytes().all(|b| b.is_ascii_digit())))
    .then_some((platform, id))
}

/// A Collection entry of a launcher's game that starts here, without it
/// (brought over from Lutris, Bottles, Faugus or Playnite). Heroic's copies
/// are this app's games like any other.
pub fn brought_over(meta: &LocalGameMeta) -> bool {
    // A Playnite backup lists the game without a local install. A later
    // import from the launcher can still supply its launch settings.
    Launcher::from_source(&meta.source).is_some_and(|l| l != Launcher::Heroic)
        && !matches!(meta.launch_kind.as_str(), LAUNCH_KIND | "unavailable")
}

/// `launchKind` of the games another launcher starts (`launcherArgs` holds
/// its command line).
pub const LAUNCH_KIND: &str = "launcher";

/// A retained entry outside the latest Galaxy sync, e.g. from another
/// account. Prefer a current copy even when both are uninstalled.
pub const GALAXY_ABSENT_KEY: &str = "heroniteGalaxyAbsent";
/// `meta` key: the Wine prefix such a game runs in, to follow it when the
/// launcher, already open, takes the request and returns at once.
pub const PREFIX_KEY: &str = "heroniteLauncherPrefix";
/// `meta` key: the folder the program that runs such a game is in, when it
/// is not the game's own (a Playnite game's emulator), to follow it there.
pub const RUNS_FROM_KEY: &str = "heroniteLauncherRunsFrom";
/// The game's own executable, when known even though the launcher still starts it.
pub const PROGRAM_KEY: &str = "heroniteLauncherProgram";
/// A ZIP only supplies metadata. Any install chosen here belongs to the
/// user until a live Playnite import supplies the launch settings.
pub const BACKUP_ONLY_KEY: &str = "heronitePlayniteBackupOnly";

/// When a launcher's games were last brought in.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LastImport {
    #[serde(default)]
    pub at: String,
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
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub kept_apart: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub removed: BTreeMap<Launcher, BTreeSet<String>>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub start_here: BTreeSet<Launcher>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub not_installed: BTreeSet<Launcher>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub store_games: BTreeSet<Launcher>,
    /// The selected Galaxy library. ProgramData can hold several accounts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub galaxy_user: Option<i64>,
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
    pub owner: &'static str,
    pub app_name: String,
    pub title: String,
}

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
                "executable" if m.source == Launcher::Playnite.id() && m.extra.get(BACKUP_ONLY_KEY) == Some(&Value::Bool(true)) => {
                    return None;
                }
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
    // A recomp another launcher installed: its folder until it is updated here, its prefix for good.
    let recomps = json_store::read_value(&paths.recomps()).unwrap_or(Value::Null);
    for recomp in recomps["recomps"].as_array().into_iter().flatten() {
        let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
        let brought = &recomp["brought"];
        let owner = match brought["launcher"].as_str() {
            Some("recomplauncher") => "RecompLauncher",
            Some("quiver") => "Quiver Launcher",
            _ => continue,
        };
        let folder = (brought["handedOver"] != Value::Bool(true)).then_some(&recomp["folder"]);
        for path in folder.into_iter().chain([&brought["prefix"]]) {
            keep(&text(path), owner, &text(&recomp["appName"]), &text(&recomp["name"]));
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
    fn galaxy_is_a_windows_source_and_old_preferences_still_load() {
        assert_eq!(Launcher::here().contains(&Launcher::Galaxy), cfg!(windows) || galaxy_fixture().is_some());
        assert_eq!(Launcher::from_source("galaxy"), Some(Launcher::Galaxy));
        assert_eq!(Launcher::Galaxy.name(), "GOG Galaxy");
        let mut prefs: ImportPrefs = serde_json::from_str(r#"{"enabled":["playnite"],"other":true}"#).unwrap();
        assert!(prefs.galaxy_user.is_none());
        prefs.galaxy_user = Some(70_000_000_000_000_001);
        prefs.enabled.insert(Launcher::Galaxy);
        let data = serde_json::to_value(&prefs).unwrap();
        assert_eq!(data["other"], true);
        assert_eq!(serde_json::from_value::<ImportPrefs>(data).unwrap(), prefs);
    }

    fn write_collection(paths: &DataPaths, library: Value, meta: Value) {
        json_store::write(&paths.sideload_library(), &library).unwrap();
        json_store::write(&paths.local_meta(), &meta).unwrap();
    }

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

    #[cfg(unix)]
    #[test]
    fn a_recomp_is_its_launchers_until_it_is_updated_here_and_its_prefix_always() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let recomp = |name: &str, brought: Value| serde_json::json!({"appName": name, "name": name, "folder": format!("/g/{name}"), "brought": brought});
        let list = [
            recomp("a", serde_json::json!({"launcher": "recomplauncher", "prefix": "/pfx/a"})),
            recomp("b", serde_json::json!({"launcher": "quiver", "prefix": "/pfx/b", "handedOver": true})),
            recomp("c", Value::Null),
        ];
        json_store::write(&paths.recomps(), &serde_json::json!({"recomps": list})).unwrap();
        let managed = managed_paths(&paths, "/home/u");
        let kept: Vec<_> = managed.iter().map(|m| (m.path.to_str().unwrap(), m.owner)).collect();
        assert_eq!(kept, [("/g/a", "RecompLauncher"), ("/pfx/a", "RecompLauncher"), ("/pfx/b", "Quiver Launcher")]);
    }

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
