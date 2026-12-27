pub mod battlenet;
pub mod collection;
pub mod ea;
pub mod ea_account;
pub mod games_folder;
pub mod native;
pub mod owned;
pub mod place;
pub mod reg;
pub mod rockstar;
pub mod run;
pub mod setup;
pub mod ubisoft;
pub mod ubisoft_library;
pub use heronite_platform::winpath;

mod files;
mod pbuf;
mod spawn;
mod ubisoft_vdat;
mod xml;

use std::path::{Path, PathBuf};

pub use heronite_data::clients::Client;
use heronite_data::DataPaths;
use heronite_launch::host::{run_mode, Os, RunMode};
pub use place::Place;

/// Whether the client is signed in, as far as its files tell.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Account {
    /// Its files say nothing either way (never opened, or unreadable).
    #[default]
    Unknown,
    SignedOut,
    /// Signed in; the account's name or email when the client keeps it.
    SignedIn(Option<String>),
}

/// A game the client has installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientGame {
    /// The client's id for the game (Battle.net's product uid, Ubisoft's install id, EA's first content id, Rockstar's title id).
    pub id: String,
    pub title: String,
    /// The game's folder (a Linux path in a prefix), when known.
    pub folder: Option<PathBuf>,
    /// What the client is asked to start it: the entry's `launcherArgs` (`--exec="launch WoW"`, `uplay://launch/635/0`).
    pub launch: String,
}

/// What Heronite knows about a client on this PC (a few file reads).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Status {
    /// The prefix the client is set up in; `None` while it never was, and on Windows, where it has none.
    pub prefix: Option<PathBuf>,
    /// The client's program, when it is installed (in the prefix, or on this PC).
    pub exe: Option<PathBuf>,
    pub account: Account,
    /// The games it has installed, by title.
    pub games: Vec<ClientGame>,
}

impl Status {
    pub fn installed(&self) -> bool {
        self.exe.is_some()
    }
}

pub fn native() -> bool {
    run_mode(Os::Windows) == RunMode::Native
}

/// Where `client` lives: this PC where the clients run as they are, else the prefix it was set up in (`None` while it never was).
pub fn place_of(paths: &DataPaths, client: Client, home: &str) -> Option<Place> {
    place_for(paths, client, home, native())
}

fn place_for(paths: &DataPaths, client: Client, home: &str, native: bool) -> Option<Place> {
    if native {
        return Some(Place::machine());
    }
    heronite_data::clients::prefix_of(paths, client, home).map(Place::Prefix)
}

/// Looks at the client and its sign-in. Only enumerate games if the user
/// has enabled reading this library.
pub fn status(paths: &DataPaths, client: Client, home: &str) -> Status {
    status_for(paths, client, home, native())
}

fn status_for(paths: &DataPaths, client: Client, home: &str, native: bool) -> Status {
    let read_games = heronite_data::store_libraries::Source::Client(client).enabled(paths);
    place_for(paths, client, home, native).map(|place| inspect(client, &place, read_games)).unwrap_or_default()
}

/// The client and its installed games.
pub fn status_in(client: Client, place: &Place) -> Status {
    inspect(client, place, true)
}

/// With reading off the client can still be opened and managed, without
/// enumerating its game folders, databases or registry entries.
pub fn inspect(client: Client, place: &Place, read_games: bool) -> Status {
    let exe = find_exe(client, place);
    let account = if exe.is_some() { account(client, place) } else { Account::Unknown };
    let mut games = if read_games && exe.is_some() { games(client, place) } else { Vec::new() };
    games.sort_by_key(|g| g.title.to_lowercase());
    Status { prefix: place.prefix().map(Path::to_path_buf), exe, account, games }
}

/// The client's program in `place` (`Client::exe_candidates`, plus where a
/// client that moves its program between versions keeps it).
pub fn find_exe(client: Client, place: &Place) -> Option<PathBuf> {
    let usual = client.exe_candidates().iter().map(|rel| place.drive(rel)).find(|p| p.is_file());
    usual
        .or_else(|| match client {
            Client::Ea => ea::versioned_exe(place),
            _ => None,
        })
        .or_else(|| place.prefix().is_none().then(|| registered_exe(client, place)).flatten())
}

/// The client's program in the folder its installer wrote down.
fn registered_exe(client: Client, place: &Place) -> Option<PathBuf> {
    client.install_keys().iter().find_map(|(key, value)| {
        let keys = place.machine_keys(&[key]);
        let named = keys.iter().find(|k| k.path.eq_ignore_ascii_case(key))?.str(value)?;
        client.exe_in_folder(&place.local_path(named)?, |p| p.is_file())
    })
}

/// The games `client` has installed in `place`.
pub fn games(client: Client, place: &Place) -> Vec<ClientGame> {
    match client {
        Client::BattleNet => battlenet::games(place),
        Client::Ea => ea::games(place),
        Client::Ubisoft => ubisoft::games(place),
        Client::Rockstar => rockstar::games(place),
    }
}

/// The folder of the game among `games` that a store page's link `uri` starts (`uplay://launch/<id>/0`),
/// or whose title is `title` when the link names no game of the client's.
pub fn linked_game(games: Vec<ClientGame>, title: &str, uri: &str) -> Option<PathBuf> {
    let id = uri.strip_prefix("uplay://launch/").map(|rest| rest.split('/').next().unwrap_or(rest));
    let plain = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
    let title = plain(title);
    let by_id = games.iter().position(|g| id == Some(g.id.as_str()));
    let at = by_id.or_else(|| games.iter().position(|g| !title.is_empty() && plain(&g.title) == title))?;
    games.into_iter().nth(at)?.folder
}

/// The games the account signed in to `client` owns, from the client's own
/// files in `place` (Ubisoft Connect's cache).
pub fn owned_games(client: Client, place: &Place) -> Option<Vec<owned::OwnedGame>> {
    match client {
        Client::Ubisoft => ubisoft_library::owned(place),
        Client::BattleNet | Client::Ea | Client::Rockstar => None,
    }
}

/// Whether `client` is signed in, from its files in `place`.
pub fn account(client: Client, place: &Place) -> Account {
    match client {
        Client::BattleNet => battlenet::account(place),
        Client::Ea => ea::account(place),
        Client::Ubisoft => ubisoft::account(place),
        Client::Rockstar => rockstar::account(place),
    }
}

/// The folders of the prefix's Windows users (`drive_c/users/<name>`, not `Public`): `steamuser` under Proton, the login name under Wine.
pub fn user_dirs(prefix: &Path) -> Vec<PathBuf> {
    let users = heronite_data::clients::drive_c(prefix).join("users");
    let Ok(rd) = std::fs::read_dir(&users) else { return Vec::new() };
    let mut out: Vec<PathBuf> = rd
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()) && !e.file_name().eq_ignore_ascii_case("public"))
        .map(|e| e.path())
        .collect();
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const REG: &str = r#"WINE REGISTRY Version 2

[Software\\Wow6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Uplay Install 635] 1
"DisplayName"="Far Cry 3"

[Software\\Wow6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Uplay Install 720] 1
"DisplayName"="Anno 1800"

[Software\\Wow6432Node\\Ubisoft\\Launcher\\Installs\\635] 1
"InstallDir"="C:/Program Files (x86)/Ubisoft/Ubisoft Game Launcher/games/Far Cry 3/"

[Software\\Wow6432Node\\Ubisoft\\Launcher\\Installs\\720] 1
"InstallDir"="C:/Program Files (x86)/Ubisoft/Ubisoft Game Launcher/games/Anno 1800/"
"#;

    #[test]
    fn follows_the_settings_to_the_prefix_the_program_and_the_games() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let prefix = dir.path().join("prefixes/Ubisoft Connect");
        heronite_data::game_config::set_game_setting(&paths, Client::Ubisoft.config_app(), "/home/u", "winePrefix", json!(prefix)).unwrap();

        let status_now = || status_for(&paths, Client::Ubisoft, "/home/u", false);
        assert_eq!(status_now(), Status { prefix: Some(prefix.clone()), ..Default::default() });

        let wine = prefix.join("pfx");
        let drive = wine.join("drive_c");
        let games = drive.join("Program Files (x86)/Ubisoft/Ubisoft Game Launcher");
        std::fs::create_dir_all(games.join("games/Far Cry 3")).unwrap();
        std::fs::create_dir_all(games.join("games/Anno 1800")).unwrap();
        std::fs::write(games.join("upc.exe"), "MZ").unwrap();
        std::fs::write(wine.join("system.reg"), REG).unwrap();
        let storage = drive.join("users/steamuser/AppData/Local/Ubisoft Game Launcher");
        std::fs::create_dir_all(&storage).unwrap();
        std::fs::write(storage.join("ConnectSecureStorage.dat"), b"..RememberMeTicket..").unwrap();

        let status = status_now();
        assert!(status.installed());
        assert_eq!(status.exe, Some(games.join("upc.exe")));
        assert_eq!(status.account, Account::SignedIn(None));
        let listed: Vec<_> = status.games.iter().map(|g| (g.id.as_str(), g.title.as_str())).collect();
        assert_eq!(listed, [("720", "Anno 1800"), ("635", "Far Cry 3")]);
        assert_eq!(status.games[1].folder, Some(games.join("games/Far Cry 3")));

        let source = heronite_data::store_libraries::Source::Client(Client::Ubisoft);
        source.set_enabled(&paths, false).unwrap();
        let paused = status_now();
        assert!(paused.games.is_empty());
        assert_eq!(paused.exe, status.exe);
        assert_eq!(paused.account, status.account);
        source.set_enabled(&paths, true).unwrap();
        assert_eq!(status_now().games, status.games);
    }

    #[test]
    fn finds_a_client_program_in_a_prefix_regardless_of_case() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("drive_c/program files (x86)/ubisoft/ubisoft game launcher/upc.exe");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, "MZ").unwrap();
        let found = find_exe(Client::Ubisoft, &dir.path().into()).unwrap();
        assert_eq!(found.canonicalize().unwrap(), exe.canonicalize().unwrap());
    }

    #[test]
    fn a_link_names_a_game_by_its_id_or_else_by_its_title() {
        let game = |id: &str, title: &str| ClientGame {
            id: id.into(),
            title: title.into(),
            folder: Some(PathBuf::from(format!("/games/{id}"))),
            launch: String::new(),
        };
        let games = || vec![game("1875", "Assassin's Creed® Syndicate"), game("410", "Watch Dogs")];
        let folder = |title: &str, uri: &str| linked_game(games(), title, uri).map(|f| f.to_string_lossy().into_owned());
        assert_eq!(folder("Other", "uplay://launch/410/0").as_deref(), Some("/games/410"));
        assert_eq!(folder("Assassins Creed Syndicate", "link2ea://launchgame/abc").as_deref(), Some("/games/1875"));
        assert_eq!(folder("", "link2ea://launchgame/abc"), None);
    }
}
