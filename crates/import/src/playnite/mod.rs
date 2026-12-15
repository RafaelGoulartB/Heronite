//! Playnite (Windows): its library is `games.db` in its library folder, a
//! LiteDB 4 file ([`crate::litedb`]), its emulators `emulators.db` beside it,
//! and the games' covers and backgrounds are under `files`. Play time is in
//! seconds.
//!
//! Every game comes with its details and the user's data ([`library`],
//! [`crate::transfer`]: status, favourite, hidden flag, categories, notes,
//! actions, the day it was added). The installed ones Playnite starts with
//! a program or one of its emulators are brought over as this app's own:
//! they start here the way Playnite starts them ([`start`]). A
//! game whose play action is a link opens that link, and a game of a store
//! starts through that store's own link ([`store_link`]: Steam, Epic,
//! Amazon, EA, Ubisoft), without Playnite: the shell opens the link
//! (`url.dll`'s `FileProtocolHandler`, as Playnite does). Only the rest (an add-on's
//! games, a script, GOG, Xbox, Battle.net) start with Playnite's link,
//! `playnite://playnite/start/<id>`: the shell passes it on and returns, and
//! Playnite (opened if it is closed) starts the game with the settings it
//! has there.
//!
//! Its installed games come in, but the ones of the stores this app brings
//! in itself ([`LEFT_TO_STORES`]: Steam, and Epic, GOG, Amazon, Xbox,
//! Battle.net, EA and Ubisoft where they are on) and the ones not installed:
//! those come in only when the user picks so ([`crate::Include`]), never
//! brought over (the ones not installed, as not installed).
//! Every game comes with the user's rating, and with the play sessions Game
//! Activity recorded when that add-on is there ([`activity`]). A hidden game
//! comes in hidden.
//!
//! Where it is: the program the `playnite://` link opens (the last Playnite
//! started, portable or not), else the usual install folder. A portable copy
//! keeps its settings in its own folder, an installed one (it has an
//! uninstaller) in `%APPDATA%\Playnite`; its settings may move the library
//! (`DatabasePath`). Playnite holds its library open while it runs, and
//! nothing can read it then ([`Found::in_use`]).

mod activity;
mod library;
mod start;
#[cfg(test)]
mod transfer_tests;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use heronite_data::launchers::Launcher;
use heronite_platform::Feature;

use crate::litedb::{self, Bson, Document};
use crate::{Found, Game};
use start::{Emulator, Resolver, Vars};

/// Playnite's library plugins of the stores this app has its own page for,
/// with the part of the app that page is (Steam's is always there).
const LEFT_TO_STORES: [(&str, Option<Feature>); 9] = [
    ("cb91dfc9-b977-43bf-8e70-55f46e410fab", None),
    ("00000002-dbd1-46c6-b5d0-b1ba559d10e4", Some(Feature::EpicStore)),
    ("aebe8b7c-6dc3-4a66-af31-e7375c6b5e9e", Some(Feature::GogStore)),
    ("402674cd-4af6-4886-b6ec-0e695bfa0688", Some(Feature::AmazonStore)),
    // Twitch, Amazon's games before Amazon Games.
    ("e2a7d494-c138-489d-bb3f-1d786beeb675", Some(Feature::AmazonStore)),
    ("7e4fbb5e-2ae3-48d4-8ba0-6b30e7a4e287", Some(Feature::XboxStore)),
    // Battle.net, the EA app (Origin) and Ubisoft Connect.
    ("e3c26a3d-d695-4cb7-a769-5ff7612c7edd", Some(Feature::StoreClients)),
    ("85dd7072-2f20-4e76-a007-41035e390724", Some(Feature::StoreClients)),
    ("c2f038e5-8b92-4877-91f1-da9094155fc5", Some(Feature::StoreClients)),
];

/// The link that starts a game of Playnite's library plugin `plugin` in its
/// store's own app, without Playnite: the one Playnite's plugin opens, with
/// the store's id for the game (its `GameId`). None for the stores that
/// start games otherwise (GOG Galaxy, Xbox, Battle.net) or an odd id.
fn store_link(plugin: &str, game_id: &str) -> Option<String> {
    let id = game_id.trim();
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || "-_.:".contains(c)) {
        return None;
    }
    Some(match plugin {
        "cb91dfc9-b977-43bf-8e70-55f46e410fab" if id.bytes().all(|b| b.is_ascii_digit()) => format!("steam://rungameid/{id}"),
        "00000002-dbd1-46c6-b5d0-b1ba559d10e4" => format!("com.epicgames.launcher://apps/{id}?action=launch&silent=true"),
        "402674cd-4af6-4886-b6ec-0e695bfa0688" => format!("amazon-games://play/{id}"),
        "85dd7072-2f20-4e76-a007-41035e390724" => format!("origin2://game/launch?offerIds={id}"),
        "c2f038e5-8b92-4877-91f1-da9094155fc5" => format!("uplay://launch/{id}/0"),
        _ => return None,
    })
}

/// Whether the games of Playnite's library plugin `plugin` are left to this
/// app's own store page.
fn left_to_stores(plugin: &str) -> bool {
    LEFT_TO_STORES.iter().any(|(id, feature)| *id == plugin && feature.is_none_or(heronite_platform::supported))
}

/// Where one Playnite keeps its program, its library and its settings (its
/// add-ons' data too, [`activity`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Install {
    pub program: PathBuf,
    pub library: PathBuf,
    pub config: PathBuf,
}

pub fn detect() -> Result<Option<Found>> {
    let appdata = std::env::var_os("APPDATA").map(PathBuf::from);
    let usual = std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("Playnite"));
    let found = [linked_program(), usual].into_iter().flatten().find_map(|p| install(&p, appdata.as_deref()));
    found.map(|i| read(&i)).transpose()
}

/// The folder of the program the `playnite://` link opens.
fn linked_program() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        use heronite_platform::registry::{string, Hive};
        program_of(&string(Hive::CurrentUser, r"Software\Classes\Playnite\shell\open\command", "")?)
    }
    #[cfg(not(windows))]
    None
}

/// The folder of the program of a command line
/// (`"C:\Playnite\Playnite.DesktopApp.exe" --uridata "%1"`).
#[cfg_attr(not(windows), allow(dead_code))]
fn program_of(command: &str) -> Option<PathBuf> {
    let command = command.trim();
    let exe = match command.strip_prefix('"') {
        Some(rest) => rest.split('"').next()?,
        None => command.split_whitespace().next()?,
    };
    Path::new(exe).parent().filter(|p| p.is_absolute()).map(Path::to_path_buf)
}

/// The Playnite whose program is in `program`, when its library is there.
/// `appdata` is `%APPDATA%`.
pub fn install(program: &Path, appdata: Option<&Path>) -> Option<Install> {
    let portable = !program.join("unins000.exe").is_file();
    let config = if portable { program.to_path_buf() } else { appdata?.join("Playnite") };
    let setting = std::fs::read_to_string(config.join("config.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(t.trim_start_matches('\u{feff}')).ok())
        .and_then(|v| v.get("DatabasePath")?.as_str().map(str::to_owned))
        .filter(|s| !s.trim().is_empty());
    let candidates = [setting.map(|s| database_path(&s, program, appdata)), Some(config.join("library"))];
    let library = candidates.into_iter().flatten().find(|l| l.join("games.db").is_file())?;
    Some(Install { program: program.to_path_buf(), library, config })
}

/// Playnite's `DatabasePath` setting, as a folder: `{PlayniteDir}` is its
/// program's folder, `%AppData%` the roaming one, and a relative path is in
/// its program's folder.
fn database_path(setting: &str, program: &Path, appdata: Option<&Path>) -> PathBuf {
    let mut path = setting.trim().replace("{PlayniteDir}", &program.to_string_lossy());
    if let (Some(at), Some(appdata)) = (path.to_ascii_lowercase().find("%appdata%"), appdata) {
        path.replace_range(at..at + "%appdata%".len(), &appdata.to_string_lossy());
    }
    let path = PathBuf::from(path);
    if path.is_absolute() {
        path
    } else {
        program.join(path)
    }
}

/// Whether reading a file failed because another program holds it (Windows'
/// sharing and lock violations).
fn held_open(e: &std::io::Error) -> bool {
    cfg!(windows) && matches!(e.raw_os_error(), Some(32 | 33))
}

/// The games of the Playnite `install`; its library held open (Playnite
/// runs) gives none, [`Found::in_use`].
pub fn read(install: &Install) -> Result<Found> {
    let mut found = Found {
        launcher: Launcher::Playnite,
        location: install.library.clone(),
        flatpak: false,
        games: Vec::new(),
        heroic: None,
        in_use: false,
    };
    let file = install.library.join("games.db");
    let bytes = match std::fs::read(&file) {
        Ok(bytes) => bytes,
        Err(e) if held_open(&e) => {
            found.in_use = true;
            return Ok(found);
        }
        Err(e) => return Err(e).with_context(|| format!("reading {}", file.display())),
    };
    let docs = litedb::documents(&bytes).with_context(|| format!("reading {}", file.display()))?;
    let resolver = Resolver::new(install, emulators(install));
    let names = library::Names::read(&install.library);
    let activity = activity::Activity::of(&install.config);
    found.games = docs.iter().filter_map(|d| game(d, install, &resolver, &names, &activity)).collect();
    found.games.sort_by_cached_key(|g| g.title.to_lowercase());
    Ok(found)
}

/// Playnite's emulators, by their id. None when they cannot be read: their
/// games then start through Playnite, followed by their own folder.
fn emulators(install: &Install) -> HashMap<String, Emulator> {
    let file = install.library.join("emulators.db");
    let docs = std::fs::read(&file).map_err(anyhow::Error::from).and_then(|b| litedb::documents(&b));
    let docs = docs.unwrap_or_else(|e| {
        log::debug!("Reading {}: {e:#}", file.display());
        Vec::new()
    });
    docs.iter().filter_map(|d| Some((d.guid("_id")?, Emulator::read(d, &install.program)))).collect()
}

/// Playnite's variables in a path: `{PlayniteDir}`, and `{InstallDir}` (the
/// game's folder) when there is one.
fn expand(path: &str, program: &Path, folder: Option<&Path>) -> String {
    let mut out = path.trim().replace("{PlayniteDir}", &program.to_string_lossy());
    if let Some(folder) = folder {
        out = out.replace("{InstallDir}", &folder.to_string_lossy());
    }
    out
}

/// `path` without the separators at its end, when it is a full path.
fn absolute(path: &str) -> Option<PathBuf> {
    let trimmed = path.trim_end_matches(['\\', '/']);
    // A drive's root keeps its separator (`D:\`).
    let path = PathBuf::from(if trimmed.ends_with(':') { path } else { trimmed });
    path.is_absolute().then_some(path)
}

/// A picture of the game: a file of the library's `files` folder (or the
/// library's own), of Playnite's folder (`{PlayniteDir}`), or a full path
/// (also a `file:` link); `\` and `/` alike, as Playnite writes them on
/// Windows. Links Playnite has not downloaded are left out.
fn media(value: &str, install: &Install) -> Option<String> {
    use heronite_metadata::providers::{usable_playnite_file, PLAYNITE_IMAGE_MAX_BYTES};
    // A web address is none (`usable_playnite_file`).
    let value = value.trim();
    let found = usable_playnite_file(&install.library, Some(value), PLAYNITE_IMAGE_MAX_BYTES).or_else(|| {
        // `{PlayniteDir}` is Playnite's program folder, which need not hold its library.
        let rest = value.get(..13).filter(|p| p.eq_ignore_ascii_case("{PlayniteDir}")).map(|_| &value[13..])?;
        let path = install.program.join(rest.replace('\\', "/").trim_start_matches('/'));
        path.is_file().then_some(path)
    });
    // One separator throughout (`\` on Windows).
    found.map(|p| p.components().collect::<PathBuf>().to_string_lossy().into_owned())
}

/// Lower-case for comparing Windows paths.
fn key(path: &Path) -> String {
    path.to_string_lossy().to_lowercase().replace('/', "\\")
}

/// Where the program of the game's first play action runs from, when it is
/// not the game's folder: an emulator's folder, or the folder of a program
/// elsewhere. The session follows the programs running from there.
fn runs_from(d: &Document, folder: Option<&Path>, install: &Install, emulators: &HashMap<String, Emulator>) -> Option<String> {
    let Some(Bson::Array(actions)) = d.get("GameActions") else { return None };
    let action = actions.iter().find_map(|a| match a {
        Bson::Document(a) if a.bool("IsPlayAction") == Some(true) => Some(a),
        _ => None,
    })?;
    let dir = match action.str("Type")? {
        "Emulator" => emulators.get(&action.guid("EmulatorId")?)?.dir.clone()?,
        "File" => absolute(&expand(action.str("Path")?, &install.program, folder))?.parent()?.to_path_buf(),
        _ => return None,
    };
    if folder.is_some_and(|f| key(&dir).starts_with(&key(f))) {
        return None;
    }
    Some(dir.to_string_lossy().into_owned())
}

/// One game of the library, unless it has no name. Every one carries what
/// Playnite knew of it; one that is not installed is never brought over
/// (it has no [`crate::transfer::Transfer::start`]).
fn game(d: &Document, install: &Install, resolver: &Resolver, names: &library::Names, activity: &activity::Activity) -> Option<Game> {
    let id = d.guid("_id")?;
    let title = d.str("Name").map(str::trim).filter(|t| !t.is_empty())?.to_string();
    let installed = d.bool("IsInstalled").unwrap_or(false);
    let plugin = d.guid("PluginId").unwrap_or_default();
    let store = left_to_stores(&plugin);
    let folder = d.str("InstallDirectory").filter(|_| installed).and_then(|f| absolute(&expand(f, &install.program, None)));
    let vars = Vars::of(d, install, folder.as_deref(), names.platform(d).as_deref());
    let (play, start) = match resolver.start(d, &vars).filter(|_| installed) {
        Some((play, start)) => (Some(play), Some(start)),
        None => (start::play_index(d), None),
    };
    let actions = start::other_actions(d, play, &vars);
    let transfer = Some(Box::new(library::transfer(d, install, names, start, actions)));
    let seconds = d.int("Playtime").unwrap_or(0).max(0);
    let last_played = d
        .date("LastActivity")
        .filter(|ms| *ms > 0)
        .and_then(chrono::DateTime::from_timestamp_millis)
        .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
    let media = |key: &str| d.str(key).and_then(|v| media(v, install));
    // Without Playnite where something else can start it: the store's link
    // first, as Playnite offers its plugin's action first, unless the user
    // turned that off for the game.
    let store_link = || store_link(&plugin, d.str("GameId").unwrap_or_default());
    let link = if d.bool("IncludeLibraryPluginAction") == Some(false) {
        start::link(d, &vars).or_else(store_link)
    } else {
        store_link().or_else(|| start::link(d, &vars))
    };
    let command = match link {
        // The shell opens it as Playnite does; explorer.exe would split it
        // at an `=` or `,` (Epic's and EA's links have them). The launch
        // splits the line as shell words: its backslashes are kept.
        Some(link) => format!("rundll32.exe url.dll,FileProtocolHandler {}", start::shlex_literal(&link)),
        None => format!("explorer.exe playnite://playnite/start/{id}"),
    };
    Some(Game {
        command,
        runs_from: if installed { runs_from(d, folder.as_deref(), install, &resolver.emulators) } else { None },
        folder: folder.map(|f| f.to_string_lossy().into_owned()),
        title,
        windows: true,
        minutes: (seconds as f64 / 60.0).round() as u64,
        last_played,
        cover: media("CoverImage"),
        banner: media("BackgroundImage"),
        prefix: None,
        transfer,
        own: None,
        not_installed: !installed,
        store,
        stars: d.int("UserScore").and_then(crate::transfer::stars),
        sessions: activity.sessions(&id),
        id,
    })
}

// Playnite and its paths are Windows' (the Linux launchers' tests are Unix ones).
#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::litedb::write::{file, guid_bytes};

    fn guid(text: &str) -> Bson {
        Bson::Binary(4, guid_bytes(text))
    }

    fn s(text: &str) -> Bson {
        Bson::String(text.into())
    }

    fn doc(fields: Vec<(&str, Bson)>) -> Document {
        Document(fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
    }

    const NO_PLUGIN: &str = "00000000-0000-0000-0000-000000000000";
    const STEAM: &str = "cb91dfc9-b977-43bf-8e70-55f46e410fab";
    const DUCKSTATION: &str = "b289681d-4922-4bc4-b54f-9fb0cf2525dc";

    fn played(id: &str, name: &str, plugin: &str, installed: bool, extra: Vec<(&str, Bson)>) -> Document {
        let mut fields = vec![("_id", guid(id)), ("Name", s(name)), ("PluginId", guid(plugin)), ("IsInstalled", Bson::Bool(installed))];
        fields.extend(extra);
        // Playnite writes it; the first one counts, so one in `extra` wins.
        fields.push(("Hidden", Bson::Bool(false)));
        doc(fields)
    }

    fn action(fields: Vec<(&str, Bson)>) -> Bson {
        Bson::Document(doc(fields))
    }

    /// A portable Playnite in `dir`, its library holding `games`.
    fn portable(dir: &Path, games: &[Document], emulators: &[Document]) -> Install {
        let library = dir.join("library");
        std::fs::create_dir_all(library.join("files/0001")).unwrap();
        std::fs::write(library.join("games.db"), file(games)).unwrap();
        std::fs::write(library.join("emulators.db"), file(emulators)).unwrap();
        std::fs::write(dir.join("config.json"), "\u{feff}{\"DatabasePath\": \"{PlayniteDir}\\\\library\"}").unwrap();
        std::fs::write(library.join("files/0001/cover.jpg"), b"x").unwrap();
        install(dir, None).unwrap()
    }

    #[test]
    fn reads_its_games_hidden_ones_too() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let games = [
            played(
                "00000001-0000-0000-0000-000000000001",
                "Sekiro: Shadows Die Twice",
                NO_PLUGIN,
                true,
                vec![
                    ("InstallDirectory", s(r"C:\Games\Sekiro\")),
                    ("Playtime", Bson::Int64(4081)),
                    ("LastActivity", Bson::DateTime(1_767_323_045_123)),
                    ("CoverImage", s(r"0001\cover.jpg")),
                    ("BackgroundImage", s("https://example.com/bg.jpg")),
                    (
                        "GameActions",
                        Bson::Array(vec![action(vec![
                            ("Type", s("File")),
                            ("Path", s(r"{InstallDir}\sekiro.exe")),
                            ("IsPlayAction", Bson::Bool(true)),
                        ])]),
                    ),
                ],
            ),
            played(
                "00000002-0000-0000-0000-000000000002",
                "Castlevania - Symphony of the Night",
                NO_PLUGIN,
                true,
                vec![
                    ("InstallDirectory", s(r"D:\Games\PS\Castlevania")),
                    (
                        "GameActions",
                        Bson::Array(vec![
                            action(vec![("Type", s("Emulator")), ("EmulatorId", guid(DUCKSTATION)), ("IsPlayAction", Bson::Bool(true))]),
                            action(vec![("Type", s("File")), ("Path", s(r"D:\Other\x.exe")), ("IsPlayAction", Bson::Bool(true))]),
                        ]),
                    ),
                ],
            ),
            played("00000003-0000-0000-0000-000000000003", "Portal", STEAM, true, vec![("UserScore", Bson::Int32(80))]),
            played(
                "00000004-0000-0000-0000-000000000004",
                "Not installed",
                NO_PLUGIN,
                false,
                vec![
                    ("InstallDirectory", s(r"C:\Games\Gone")),
                    (
                        "GameActions",
                        Bson::Array(vec![action(vec![
                            ("Type", s("File")),
                            ("Path", s(r"{InstallDir}\gone.exe")),
                            ("IsPlayAction", Bson::Bool(true)),
                        ])]),
                    ),
                ],
            ),
            played("00000005-0000-0000-0000-000000000005", "Hidden", NO_PLUGIN, true, vec![("Hidden", Bson::Bool(true))]),
            played("00000006-0000-0000-0000-000000000006", "  ", NO_PLUGIN, true, vec![]),
        ];
        let emulators = [doc(vec![("_id", guid(DUCKSTATION)), ("Name", s("DuckStation")), ("InstallDir", s(r"D:\Emulators\duckstation"))])];
        let install = portable(root, &games, &emulators);
        assert_eq!(install.library, root.join("library"));

        let found = read(&install).unwrap();
        assert!(!found.in_use && !found.flatpak);
        assert_eq!(found.launcher, Launcher::Playnite);
        let names: Vec<_> = found.games.iter().map(|g| g.title.as_str()).collect();
        assert_eq!(names, ["Castlevania - Symphony of the Night", "Hidden", "Not installed", "Portal", "Sekiro: Shadows Die Twice"]);
        // Only the installed ones of no store come in unless the user picks more.
        assert_eq!(found.count(crate::Include::default()), 3);
        assert_eq!(found.count(crate::Include { not_installed: true, store_games: true }), 5);
        let starts = |g: &Game| g.transfer.as_ref().unwrap().start.is_some();

        // Hidden, and only Playnite starts it: it comes in, hidden.
        let hidden = &found.games[1];
        assert!(hidden.transfer.as_ref().unwrap().hidden && !starts(hidden));
        let portal = &found.games[3];
        assert!(portal.store && !portal.not_installed && !starts(portal));
        assert_eq!(portal.stars, Some(4));
        // Not installed: it never starts here, and has no folder.
        let gone = &found.games[2];
        assert!(gone.not_installed && !gone.store && !starts(gone));
        assert_eq!((gone.folder.as_deref(), gone.runs_from.as_deref(), gone.stars), (None, None, None));

        let sekiro = &found.games[4];
        assert!(!sekiro.not_installed && !sekiro.store);
        assert_eq!(sekiro.id, "00000001-0000-0000-0000-000000000001");
        assert_eq!(sekiro.command, "explorer.exe playnite://playnite/start/00000001-0000-0000-0000-000000000001");
        assert_eq!(sekiro.minutes, 68);
        assert_eq!(sekiro.last_played.as_deref(), Some("2026-01-02T03:04:05.123Z"));
        assert_eq!(sekiro.cover.as_deref(), Some(root.join(r"library\files\0001\cover.jpg").to_str().unwrap()));
        assert_eq!(sekiro.banner, None, "a link Playnite has not downloaded");
        assert!(sekiro.windows && sekiro.prefix.is_none());
        assert_eq!(sekiro.folder.as_deref(), Some(r"C:\Games\Sekiro"));
        // Its program is in its folder: followed by it.
        assert_eq!(sekiro.runs_from, None);
        let castlevania = &found.games[0];
        assert_eq!(castlevania.folder.as_deref(), Some(r"D:\Games\PS\Castlevania"));
        assert_eq!(castlevania.runs_from.as_deref(), Some(r"D:\Emulators\duckstation"), "its emulator's folder");
    }

    /// While Playnite runs its library cannot be read: no games, and no
    /// error either.
    #[test]
    fn a_library_held_open_is_in_use() {
        use std::os::windows::fs::OpenOptionsExt;
        let d = tempfile::tempdir().unwrap();
        let game = played("00000001-0000-0000-0000-000000000001", "Game", NO_PLUGIN, true, vec![]);
        let install = portable(d.path(), &[game], &[]);
        let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(install.library.join("games.db")).unwrap();
        let found = read(&install).unwrap();
        assert!(found.in_use && found.games.is_empty());
        assert_eq!(found.count(Default::default()), 0);
        assert!(
            crate::sync(
                &heronite_data::DataPaths::at(d.path().join("data")),
                d.path(),
                &found,
                &Default::default(),
                false,
                Default::default()
            )
            .is_err(),
            "nothing is marked as not installed"
        );
        drop(held);
        let found = read(&install).unwrap();
        assert!(!found.in_use && found.games.len() == 1);
    }

    #[test]
    fn its_library_may_be_elsewhere() {
        let d = tempfile::tempdir().unwrap();
        let (program, appdata) = (d.path().join("Playnite"), d.path().join("Roaming"));
        let library = appdata.join("Playnite/library");
        std::fs::create_dir_all(&library).unwrap();
        std::fs::create_dir_all(&program).unwrap();
        std::fs::write(library.join("games.db"), file(&[])).unwrap();
        // A portable copy without its library is not one.
        assert_eq!(install(&program, Some(&appdata)), None);
        // Installed: its settings are in the roaming folder.
        std::fs::write(program.join("unins000.exe"), b"").unwrap();
        let config = appdata.join("Playnite");
        assert_eq!(install(&program, Some(&appdata)), Some(Install { program: program.clone(), library: library.clone(), config }));
        assert_eq!(install(&program, None), None);
        // Moved by its settings.
        let moved = d.path().join("Moved");
        std::fs::create_dir_all(&moved).unwrap();
        std::fs::write(moved.join("games.db"), file(&[])).unwrap();
        let setting = serde_json::json!({ "DatabasePath": moved.to_string_lossy() }).to_string();
        std::fs::write(appdata.join("Playnite/config.json"), setting).unwrap();
        assert_eq!(install(&program, Some(&appdata)).map(|i| i.library), Some(moved));
        assert!(read(&install(&program, Some(&appdata)).unwrap()).unwrap().games.is_empty());
    }

    #[test]
    fn database_paths_and_commands_are_expanded() {
        let (program, appdata) = (Path::new(r"C:\Playnite"), Path::new(r"C:\Users\u\AppData\Roaming"));
        assert_eq!(database_path(r"{PlayniteDir}\library", program, None), PathBuf::from(r"C:\Playnite\library"));
        assert_eq!(database_path(r"%AppData%\Playnite\library", program, Some(appdata)), appdata.join(r"Playnite\library"));
        assert_eq!(database_path("library", program, None), program.join("library"));
        assert_eq!(program_of(r#""C:\Play nite\Playnite.DesktopApp.exe" --uridata "%1""#), Some(PathBuf::from(r"C:\Play nite")));
        assert_eq!(program_of(r"C:\Playnite\Playnite.DesktopApp.exe --uridata %1"), Some(PathBuf::from(r"C:\Playnite")));
        assert_eq!(absolute(r"D:\"), Some(PathBuf::from(r"D:\")));
        assert_eq!(program_of(r#""Playnite.DesktopApp.exe""#), None);
        assert_eq!(absolute("games"), None);
    }

    #[test]
    fn only_the_stores_this_app_brings_in_are_left_out() {
        assert!(left_to_stores(STEAM));
        assert!(!left_to_stores(NO_PLUGIN));
        // itch.io: no page of its own here.
        assert!(!left_to_stores("00000001-ebb2-4eec-abcb-7c89937a42bb"));
        let epic = "00000002-dbd1-46c6-b5d0-b1ba559d10e4";
        assert_eq!(left_to_stores(epic), heronite_platform::supported(Feature::EpicStore));
    }
}
