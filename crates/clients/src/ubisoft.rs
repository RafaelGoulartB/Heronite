//! Ubisoft Connect: its games from the registry (`Ubisoft\Launcher\Installs`), its sign-in from `ConnectSecureStorage.dat`
//! and the account's name from `user.vdat` (`user.dat` before version 175).

use std::collections::HashSet;
use std::path::Path;

use crate::files::{last_part, UNINSTALL};
use crate::pbuf::{Fields, Value};
use crate::place::User;
use crate::ubisoft_vdat::{self, Unsealer};
use crate::winpath::join_ci;
use crate::{Account, ClientGame, Place};

/// The key of each game the launcher installed, in the 32-bit view (where the launcher writes it) and in the native one.
const INSTALLS: [&str; 2] = ["Software\\Wow6432Node\\Ubisoft\\Launcher\\Installs", "Software\\Ubisoft\\Launcher\\Installs"];
const STORAGE: &str = "AppData/Local/Ubisoft Game Launcher/ConnectSecureStorage.dat";
const LOCAL: &str = "AppData/Local/Ubisoft Game Launcher";
const USER_DAT: &str = "AppData/Local/Ubisoft Game Launcher/user.dat";
/// `user.dat` encrypted, since version 175 (which may leave the old one behind).
const USER_VDAT: &str = "AppData/Local/Ubisoft Game Launcher/user.vdat";
/// In the secure storage while the account is remembered.
const REMEMBER_ME: &[u8] = b"RememberMeTicket";
/// The first byte of `uplay_install.state` once the game is installed.
const INSTALLED_STATE: u8 = 0x0A;

/// The games Ubisoft Connect has installed in `place`.
pub fn games(place: &Place) -> Vec<ClientGame> {
    let under: Vec<&str> = INSTALLS.iter().chain(&UNINSTALL).copied().collect();
    let keys = place.machine_keys(&under);
    // The title the launcher gave the game's Uninstall key (`Uplay Install 635`).
    let title_of = |id: &str| {
        let key = format!("Uplay Install {id}");
        keys.iter()
            .filter(|k| UNINSTALL.iter().any(|u| k.is_child_of(u)) && k.name().eq_ignore_ascii_case(&key))
            .find_map(|k| k.str("DisplayName").map(str::to_string))
    };
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for key in keys.iter().filter(|k| INSTALLS.iter().any(|i| k.is_child_of(i))) {
        let id = key.name().trim().to_string();
        let Some(dir) = key.str("InstallDir") else { continue };
        if id.is_empty() || !seen.insert(id.clone()) {
            continue;
        }
        let folder = place.local_path(dir);
        if let Some(folder) = &folder {
            if !folder.is_dir() || still_downloading(folder) {
                continue;
            }
        }
        let title = title_of(&id).or_else(|| last_part(dir).map(str::to_string)).unwrap_or_else(|| id.clone());
        let launch = format!("uplay://launch/{id}/0");
        out.push(ClientGame { id, title, folder, launch });
    }
    out
}

/// Whether the game's `uplay_install.state` says it is not installed yet.
fn still_downloading(folder: &Path) -> bool {
    use std::io::Read;
    let Ok(mut file) = std::fs::File::open(join_ci(folder, "uplay_install.state")) else { return false };
    let mut first = [0u8; 1];
    matches!(file.read(&mut first), Ok(1)) && first[0] != INSTALLED_STATE
}

/// Whether Ubisoft Connect is signed in.
pub fn account(place: &Place) -> Account {
    let mut out = Account::Unknown;
    for user in place.users() {
        let Ok(storage) = std::fs::read(user.path(STORAGE)) else { continue };
        if storage.windows(REMEMBER_ME.len()).any(|w| w == REMEMBER_ME) {
            let name = user_file(&user, place).and_then(|dat| account_name(&dat));
            return Account::SignedIn(name);
        }
        out = Account::SignedOut;
    }
    out
}

/// The account's message: `user.vdat` decrypted, else `user.dat`.
fn user_file(user: &User, place: &Place) -> Option<Vec<u8>> {
    let encrypted = user.path(USER_VDAT);
    if !encrypted.is_file() {
        return std::fs::read(user.path(USER_DAT)).ok();
    }
    ubisoft_vdat::read(&encrypted, &[user.path(LOCAL)], &Unsealer::of(place))
        .inspect_err(|e| log::warn!("Ubisoft Connect: the account's name could not be read: {e:#}"))
        .ok()
}

/// The username (field 1 of `user.dat`), else the email (field 5), when the file is a message and they read as a name.
fn account_name(dat: &[u8]) -> Option<String> {
    let (mut name, mut email) = (None, None);
    let mut fields = Fields::new(dat);
    for (number, value) in fields.by_ref() {
        match (number, value) {
            (1, Value::Bytes(_)) if name.is_none() => name = value.as_str().filter(|s| readable(s)).map(str::to_string),
            (5, Value::Bytes(_)) if email.is_none() => email = value.as_str().filter(|s| readable(s)).map(str::to_string),
            _ => {}
        }
    }
    if fields.is_malformed() {
        return None;
    }
    name.or(email)
}

/// A short text of printable characters, not a piece of binary.
fn readable(s: &str) -> bool {
    (1..=64).contains(&s.chars().count()) && !s.chars().any(char::is_control)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(path: &Path, bytes: impl AsRef<[u8]>) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    const REG: &str = r#"WINE REGISTRY Version 2

[Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Uplay Install 635] 1
"DisplayName"="Far Cry\x00ae 3"

[Software\\Wow6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Uplay Install 5059] 1
"DisplayName"="Assassin's Creed Valhalla"

[Software\\Wow6432Node\\Ubisoft\\Launcher\\Installs\\635] 1
"InstallDir"="C:/Program Files (x86)/Ubisoft/Ubisoft Game Launcher/games/Far Cry 3/"

[Software\\Wow6432Node\\Ubisoft\\Launcher\\Installs\\5059] 1
"InstallDir"="C:/Program Files (x86)/Ubisoft/Ubisoft Game Launcher/games/Assassin's Creed Valhalla/"

[Software\\Wow6432Node\\Ubisoft\\Launcher\\Installs\\7] 1
"InstallDir"="C:/Program Files (x86)/Ubisoft/Ubisoft Game Launcher/games/Downloading/"

[Software\\Wow6432Node\\Ubisoft\\Launcher\\Installs\\8] 1
"InstallDir"="C:/Program Files (x86)/Ubisoft/Ubisoft Game Launcher/games/Plain Folder/"

[Software\\Wow6432Node\\Ubisoft\\Launcher\\Installs\\9] 1
"InstallDir"="C:/Program Files (x86)/Ubisoft/Ubisoft Game Launcher/games/Gone/"

[Software\\Ubisoft\\Launcher\\Installs\\635] 1
"InstallDir"="C:/Program Files (x86)/Ubisoft/Ubisoft Game Launcher/games/Far Cry 3/"

[Software\\Wow6432Node\\Ubisoft\\Launcher] 1
"InstallDir"="C:/Program Files (x86)/Ubisoft/Ubisoft Game Launcher/"
"#;

    #[test]
    fn lists_the_installs_with_the_title_of_their_uninstall_key() {
        let dir = tempfile::tempdir().unwrap();
        let games_dir = dir.path().join("drive_c/Program Files (x86)/Ubisoft/Ubisoft Game Launcher/games");
        put(&games_dir.join("Far Cry 3/uplay_install.state"), [0x0A, 0x02]);
        std::fs::create_dir_all(games_dir.join("Assassin's Creed Valhalla")).unwrap();
        put(&games_dir.join("Downloading/uplay_install.state"), [0x08, 0x01]);
        std::fs::create_dir_all(games_dir.join("Plain Folder")).unwrap();
        put(&dir.path().join("system.reg"), REG);

        let games = games(&dir.path().into());
        let got: Vec<_> = games.iter().map(|g| (g.id.as_str(), g.title.as_str(), g.launch.as_str())).collect();
        assert_eq!(
            got,
            [
                ("635", "Far Cry® 3", "uplay://launch/635/0"),
                ("5059", "Assassin's Creed Valhalla", "uplay://launch/5059/0"),
                ("8", "Plain Folder", "uplay://launch/8/0"),
            ]
        );
        assert_eq!(games[0].folder.as_deref(), Some(games_dir.join("Far Cry 3").as_path()));
    }

    fn user_dat(name: &str, email: &str) -> Vec<u8> {
        crate::pbuf::tests::Writer::default().text(1, name).num(2, 7).text(5, email).0
    }

    const SIGNED_IN: &[u8] = b"\x00RememberMeTicket\x00";

    #[test]
    fn the_account_name_from_user_vdat_over_a_stale_user_dat() {
        use crate::ubisoft_vdat::tests::{prefix_with_key, seal, KEY, KEY_ID};
        let (prefix, local) = prefix_with_key("rafa");
        let place = Place::Prefix(prefix.path().to_path_buf());
        put(&local.join("ConnectSecureStorage.dat"), SIGNED_IN);
        put(&local.join("user.dat"), user_dat("OldName", "old@example.com"));
        assert_eq!(account(&place), Account::SignedIn(Some("OldName".into())), "before 175");

        put(&local.join("user.vdat"), seal(&user_dat("NewName", "new@example.com"), KEY_ID, &KEY, [4; 12]));
        assert_eq!(account(&place), Account::SignedIn(Some("NewName".into())));

        // Unreadable: still signed in, without a name (not the stale one).
        put(&local.join("user.vdat"), seal(&user_dat("NewName", ""), KEY_ID, &[1; 32], [4; 12]));
        assert_eq!(account(&place), Account::SignedIn(None));
    }
}
