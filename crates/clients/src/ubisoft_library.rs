//! The games the Ubisoft account owns, from Ubisoft Connect's own cache: no
//! network and no sign-in of Heronite's. Two files of its `cache` folder,
//! which Ubisoft Connect keeps in `%LOCALAPPDATA%\Ubisoft Game Launcher` (in
//! its install folder before late 2025):
//!
//! * `configuration/configurations`: a protobuf message with one record per
//!   product the client knows (field 1, `{1: product id, 2: uplay id,
//!   3: the product's YAML}`). It holds products the account does not own
//!   too (a Ubisoft+ or Game Pass catalog), so it only names the games.
//! * `ownership/<account id>`: 264 bytes of signature and length, then a
//!   protobuf message whose field 1 repeats the products the account owns
//!   (`{1: product id, 2: uplay id, 7: state, 18: activation type, ...}`).
//!
//! The formats and the rules follow Playnite's Ubisoft Connect library and
//! GOG Galaxy's Ubisoft integration (whose tests carry a real
//! `configurations` file); the field names are those of the client's own
//! `ownership_cache.proto` as `ubisoft-demux-node` publishes it. A game is
//! one the account bought (not expired, not a trial, not lent by a
//! subscription), not a DLC (`is_ulc`, or listed in another product's
//! `addons`), not one of another platform's (`third_party_platform`), with
//! something to start (`start_game`) and a name.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::owned::{plain, OwnedGame};
use crate::pbuf::{Fields, Value};
use crate::winpath::join_ci;
use crate::{Client, Place};

/// Where the client keeps its cache today, in the user's folder.
const USER_CACHE: &str = "AppData/Local/Ubisoft Game Launcher/cache";
const CONFIGURATIONS: &str = "configuration/configurations";
const OWNERSHIP: &str = "ownership";
/// The ownership file's signature (256 bytes), checksum and length (4 each)
/// before its message.
const OWNERSHIP_HEADER: usize = 0x108;
/// `state` of an owned product whose license ended.
const EXPIRED: u64 = 4;
/// `activation_type` of a product the account bought (1 is a trial, 2 one
/// a subscription, Ubisoft+, lends).
const PURCHASE: u64 = 0;
/// Names that are a placeholder, not the game's (GOG Galaxy's list).
const PLACEHOLDERS: [&str; 5] = ["", "gamename", "l1", "ubisoft game", "name"];

/// The games the account signed in to Ubisoft Connect in `place` owns,
/// once each. `None` when the cache is not there or cannot be read (the
/// client never ran, or it changed its files).
pub fn owned(place: &Place) -> Option<Vec<OwnedGame>> {
    let cache = caches(place).into_iter().find_map(|dir| {
        let configurations = std::fs::read(join_ci(&dir, CONFIGURATIONS)).ok()?;
        let ownership = std::fs::read(newest_file(&join_ci(&dir, OWNERSHIP))?).ok()?;
        Some((configurations, ownership))
    });
    let Some((configurations, ownership)) = cache else {
        log::debug!("Ubisoft Connect: no cache of the account's library");
        return None;
    };
    let games = games(&configurations, &ownership);
    if games.is_none() {
        log::warn!("Ubisoft Connect: its cache of the account's library could not be read");
    }
    games
}

/// The `cache` folders the client may use in `place`, newest layout first.
fn caches(place: &Place) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = place.users().iter().map(|u| u.path(USER_CACHE)).collect();
    if let Some(dir) = crate::find_exe(Client::Ubisoft, place).as_deref().and_then(Path::parent) {
        out.push(join_ci(dir, "cache"));
    }
    out
}

/// The file of `dir` written last: the account that signed in last.
fn newest_file(dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let meta = e.metadata().ok().filter(|m| m.is_file())?;
            Some((meta.modified().unwrap_or(SystemTime::UNIX_EPOCH), e.path()))
        })
        .max()
        .map(|(_, path)| path)
}

/// The games of `configurations` that `ownership` says the account owns.
/// `None` when either file is not what it should be.
fn games(configurations: &[u8], ownership: &[u8]) -> Option<Vec<OwnedGame>> {
    let owned = owned_ids(ownership)?;
    let mut records = Vec::new();
    let mut fields = Fields::new(configurations);
    for (number, value) in fields.by_ref() {
        if let (1, Value::Bytes(record)) = (number, value) {
            records.extend(Record::read(record));
        }
    }
    // A cut file could miss the game whose `addons` names a DLC.
    if fields.is_malformed() {
        return None;
    }
    let addons: HashSet<u32> = records.iter().flat_map(|r| r.product.addons.iter().copied()).collect();
    let mut seen_ids = HashSet::new();
    let mut seen_titles = HashSet::new();
    let mut out = Vec::new();
    for r in &records {
        let p = &r.product;
        let owns = r.ids().any(|id| owned.contains(&id));
        if !owns || p.ulc || p.third_party || !p.starts || addons.contains(&r.product_id) {
            continue;
        }
        let Some(title) = p.title() else { continue };
        if !seen_ids.insert(r.product_id) || !seen_titles.insert(plain(&title)) {
            continue;
        }
        out.push(OwnedGame { id: r.product_id.to_string(), title });
    }
    Some(out)
}

/// The product and uplay ids the account owns now. `None` when the file is
/// not an ownership cache.
fn owned_ids(file: &[u8]) -> Option<HashSet<u32>> {
    let message = file.get(OWNERSHIP_HEADER..)?;
    let mut ids = HashSet::new();
    let mut fields = Fields::new(message);
    for (number, value) in fields.by_ref() {
        let (1, Value::Bytes(game)) = (number, value) else { continue };
        let (mut these, mut state, mut activation) = (Vec::new(), 0, 0);
        let mut game_fields = Fields::new(game);
        for (n, v) in game_fields.by_ref() {
            match (n, v) {
                (1 | 2, Value::Varint(id)) => these.extend(u32::try_from(id).ok().filter(|id| *id > 0)),
                (7, Value::Varint(s)) => state = s,
                (18, Value::Varint(a)) => activation = a,
                _ => {}
            }
        }
        if game_fields.is_malformed() {
            return None;
        }
        if state != EXPIRED && activation == PURCHASE {
            ids.extend(these);
        }
    }
    (!fields.is_malformed()).then_some(ids)
}

/// One record of `configurations`.
struct Record {
    product_id: u32,
    uplay_id: u32,
    product: Product,
}

impl Record {
    fn read(record: &[u8]) -> Option<Self> {
        let (mut product_id, mut uplay_id, mut yaml) = (0, 0, None);
        let mut fields = Fields::new(record);
        for (number, value) in fields.by_ref() {
            match (number, value) {
                (1, Value::Varint(id)) => product_id = u32::try_from(id).ok()?,
                (2, Value::Varint(id)) => uplay_id = u32::try_from(id).ok()?,
                (3, Value::Bytes(text)) => yaml = Some(String::from_utf8_lossy(text)),
                _ => {}
            }
        }
        if fields.is_malformed() || product_id == 0 {
            return None;
        }
        Some(Self { product_id, uplay_id, product: Product::read(&yaml?) })
    }

    /// Its ids, as the ownership cache may name it (GOG Galaxy matches both).
    fn ids(&self) -> impl Iterator<Item = u32> {
        [self.product_id, self.uplay_id].into_iter().filter(|id| *id > 0)
    }
}

/// What the rules need of a product's YAML.
#[derive(Debug, Default, PartialEq)]
struct Product {
    /// `root.name`: the name, or a key of `localizations.default`.
    name: String,
    /// `root.installer.game_identifier`, when the name is a placeholder.
    identifier: String,
    /// `localizations.default`.
    names: Vec<(String, String)>,
    ulc: bool,
    third_party: bool,
    /// `root.start_game` has something to start.
    starts: bool,
    /// `root.addons[].id`: the DLC of this game.
    addons: Vec<u32>,
}

impl Product {
    /// Reads the few keys it needs, line by line: block mappings and lists
    /// of `key: value` lines (what the client writes), whatever else there
    /// is skipped.
    fn read(yaml: &str) -> Self {
        let mut p = Product::default();
        // The keys the current line is under, with their column.
        let mut path: Vec<(usize, String)> = Vec::new();
        for raw in yaml.lines() {
            let line = raw.trim_end().replace('\t', " ");
            let text = line.trim_start();
            if text.is_empty() || text.starts_with('#') || text.starts_with("---") {
                continue;
            }
            let mut column = line.len() - text.len();
            let text = match text.strip_prefix('-').filter(|r| r.is_empty() || r.starts_with(' ')) {
                // A list item: its first key is one column past the dash's.
                Some(rest) => {
                    path.retain(|(c, _)| *c <= column);
                    let rest_trimmed = rest.trim_start();
                    column += 1 + rest.len() - rest_trimmed.len();
                    rest_trimmed
                }
                None => {
                    path.retain(|(c, _)| *c < column);
                    text
                }
            };
            let Some((key, value)) = key_value(text) else { continue };
            let value = scalar(value);
            let keys: Vec<&str> = path.iter().map(|(_, k)| k.as_str()).chain([key.as_str()]).collect();
            match keys.as_slice() {
                ["root", "name"] => p.name = value,
                ["root", "is_ulc"] => p.ulc = truthy(&value),
                ["root", "third_party_platform"] => p.third_party = true,
                ["root", "start_game"] => p.starts |= !matches!(value.as_str(), "" | "{}" | "~" | "null"),
                ["root", "start_game", _, ..] => p.starts = true,
                ["root", "addons", "id"] => p.addons.extend(value.parse::<u32>().ok()),
                ["root", "installer", "game_identifier"] => p.identifier = value,
                ["localizations", "default", k] => p.names.push((k.to_string(), value)),
                _ => {}
            }
            path.push((column, key));
        }
        p
    }

    fn localized(&self, key: &str) -> Option<&str> {
        self.names.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    /// Its name: `root.name` or the text it is the key of (Playnite), else
    /// the installer's name for it or `GAMENAME` (GOG Galaxy). `None` when
    /// all of them are empty or a placeholder.
    fn title(&self) -> Option<String> {
        let real = |s: &str| !PLACEHOLDERS.contains(&s.trim().to_lowercase().as_str());
        let name = self.localized(&self.name).unwrap_or(&self.name);
        [name, &self.identifier, self.localized("GAMENAME").unwrap_or_default()].into_iter().find(|s| real(s)).map(|s| s.trim().to_string())
    }
}

/// `key: value` (or `key:`), the key without quotes.
fn key_value(text: &str) -> Option<(String, &str)> {
    let at = text.char_indices().find(|&(i, c)| c == ':' && text[i + 1..].chars().next().is_none_or(|n| n == ' '))?.0;
    let key = text[..at].trim().trim_matches(['"', '\'']);
    (!key.is_empty()).then(|| (key.to_string(), &text[at + 1..]))
}

/// A scalar's text: quoted (`"..."` with its escapes, `'...'`) or plain
/// (without a trailing ` # comment`).
fn scalar(value: &str) -> String {
    let value = value.trim();
    let mut chars = value.chars();
    match chars.next() {
        Some('"') => {
            let mut out = String::new();
            while let Some(c) = chars.next() {
                match c {
                    '"' => break,
                    '\\' => match chars.next() {
                        Some('n') => out.push('\n'),
                        Some('t') => out.push('\t'),
                        Some(other) => out.push(other),
                        None => break,
                    },
                    c => out.push(c),
                }
            }
            out
        }
        Some('\'') => {
            let inner = &value[1..];
            let mut out = String::new();
            let mut rest = inner;
            while let Some(i) = rest.find('\'') {
                out.push_str(&rest[..i]);
                if rest[i + 1..].starts_with('\'') {
                    out.push('\'');
                    rest = &rest[i + 2..];
                } else {
                    return out;
                }
            }
            out.push_str(rest);
            out
        }
        _ => value.split(" #").next().unwrap_or_default().trim().to_string(),
    }
}

/// YAML 1.1's true (`yes`, `true`, `on`), which the client writes.
fn truthy(value: &str) -> bool {
    matches!(value.to_ascii_lowercase().as_str(), "yes" | "true" | "on" | "y")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pbuf::tests::Writer;

    /// A `configurations` record.
    fn record(product_id: u64, uplay_id: u64, yaml: &str) -> Vec<u8> {
        Writer::default().num(1, product_id).num(2, uplay_id).text(3, yaml).0
    }

    /// A `configurations` file of `records`.
    fn configurations(records: &[Vec<u8>]) -> Vec<u8> {
        records.iter().fold(Writer::default(), |w, r| w.bytes(1, r)).0
    }

    /// An owned product: its ids, `state` and `activation_type`.
    fn owned_game(product_id: u64, state: u64, activation: u64) -> Vec<u8> {
        Writer::default()
            .num(1, product_id)
            .num(2, product_id)
            .text(4, "")
            .num(5, 0)
            .num(6, 0)
            .num(7, state)
            .num(8, product_id + 19)
            .num(9, 3552)
            .num(18, activation)
            .text(19, "86263886-327a-4328-ac69-527f0d20a237")
            .0
    }

    /// An ownership file: its header, then `games` and the product ids.
    fn ownership(games: &[Vec<u8>]) -> Vec<u8> {
        let message = games.iter().fold(Writer::default(), |w, g| w.bytes(1, g)).num(2, 17138).0;
        let mut file = vec![0xA5; 256];
        file.extend_from_slice(&[0x6E, 0xE7, 0x38, 0x1E]);
        file.extend_from_slice(&(message.len() as u32).to_le_bytes());
        file.extend(message);
        file
    }

    /// A game as the client describes it, after the shape of the real
    /// records in GOG Galaxy's test file.
    fn game_yaml(name: &str) -> String {
        format!(
            "#----------\r\n# GAME\r\n#----------\r\nversion: 2.0\r\nroot:\r\n  name: \"{name}\"\r\n  thumb_image: 8a66.jpg\r\n  start_game:\r\n    online:\r\n      executables:\r\n      - path:\r\n          relative: Game.exe\r\n        working_directory:\r\n          register: HKEY_LOCAL_MACHINE\\SOFTWARE\\Ubisoft\\Launcher\\Installs\\46\\InstallDir\r\n  space_id: 5dea230f\r\n  club:\r\n    enabled: yes\r\n"
        )
    }

    const LOCALIZED: &str = "version: 2.0
root:
  name: l1
  sort_string: Assassin's Creed 05.1
  start_game:
    online:
      executables:
        - path:
            relative: AC3SP.exe
          description: EXE_DESCRIPTION_1
  addons:
    - id: 116
      name: RELATED_GAMENAME_116
    - id: 117
      is_visible: no
  space_id: 4a1562a4
localizations:
  default:
    AC3_SP_DESCRIPTION: Singleplayer
    l1: \"Assassin's Creed® III\"
    RELATED_GAMENAME_116: \"Assassin's Creed® III - The Hidden Secrets Pack\"
  de:
    l1: Assassin's Creed® III (de)
";

    const STEAM: &str = "version: 2.0
root:
  name: \"Tom Clancy's Splinter Cell Conviction\"
  start_game:
    steam:
      steam_app_id: 33220
      game_installation_status_register: HKEY_CURRENT_USER\\SOFTWARE\\Valve\\Steam\\Apps\\33220\\Installed
  third_party_platform:
    name: Steam
";

    const ULC: &str = "version: 2.0
root:
  name: \"Assassin's Creed IV Black Flag - AC Initiates\"
  thumb_image: 5214.jpg
  is_ulc: yes
";

    #[test]
    fn reads_the_keys_the_rules_need() {
        let p = Product::read(LOCALIZED);
        assert_eq!(p.name, "l1");
        assert_eq!(p.addons, [116, 117]);
        assert!(p.starts && !p.ulc && !p.third_party);
        // Another language's name is not the default one.
        assert_eq!(p.title().as_deref(), Some("Assassin's Creed® III"));
        assert_eq!(p.localized("RELATED_GAMENAME_116"), Some("Assassin's Creed® III - The Hidden Secrets Pack"));
        assert!(Product::read(STEAM).third_party);
        assert_eq!(
            Product::read(ULC),
            Product { name: "Assassin's Creed IV Black Flag - AC Initiates".into(), ulc: true, ..Default::default() }
        );
        let crlf = Product::read(&game_yaml("Far Cry® 3"));
        assert_eq!((crlf.name.as_str(), crlf.starts), ("Far Cry® 3", true));
        // Nothing to start, a placeholder name, a single-quoted one.
        let p = Product::read("root:\n  name: GAMENAME\n  start_game:\n  installer:\n    game_identifier: Far Cry 4\n");
        assert_eq!((p.starts, p.title().as_deref()), (false, Some("Far Cry 4")));
        assert_eq!(scalar("'It''s here' "), "It's here");
        assert_eq!(scalar("Plain text # note"), "Plain text");
        assert_eq!(key_value("homepage_url: http://x.ubi.com"), Some(("homepage_url".into(), " http://x.ubi.com")));
        assert_eq!(key_value("http://x"), None);
    }

    #[test]
    fn only_owned_startable_games_with_a_name_once_each() {
        let records = [
            record(46, 46, &game_yaml("Far Cry® 3")),
            // Its name is a key of its localizations.
            record(54, 54, LOCALIZED),
            // DLC: a ULC, and a product that is another's addon.
            record(1902, 1902, ULC),
            record(116, 116, &game_yaml("Assassin's Creed® III - The Hidden Secrets Pack")),
            // Steam's copy.
            record(13, 13, STEAM),
            // YAML that is not one, and a name that is a placeholder only.
            record(77, 77, "\u{1}\u{2}: : ]["),
            record(78, 78, "root:\n  name: ''\n  start_game:\n    online: {}\n"),
            // Twice: by id, and by name under another id.
            record(46, 46, &game_yaml("Far Cry® 3 Again")),
            record(4311, 4311, &game_yaml("FAR CRY 3")),
            // Owned under its uplay id; one the account does not own.
            record(635, 720, &game_yaml("Assassin's Creed® Unity")),
            record(5059, 5059, &game_yaml("Assassin's Creed® Valhalla")),
            // Expired, lent by Ubisoft+, and a trial.
            record(5595, 5595, &game_yaml("Anno 1800")),
            record(3600, 3600, &game_yaml("Rayman Legends")),
            record(4932, 4932, &game_yaml("Riders Republic")),
        ];
        let owned = ownership(
            &[46, 54, 1902, 116, 13, 77, 78, 4311, 720]
                .map(|id| owned_game(id, 3, 0))
                .into_iter()
                .chain([owned_game(5595, EXPIRED, PURCHASE), owned_game(3600, 3, 2), owned_game(4932, 3, 1)])
                .collect::<Vec<_>>(),
        );
        let got = games(&configurations(&records), &owned).unwrap();
        let got: Vec<(&str, &str)> = got.iter().map(|g| (g.id.as_str(), g.title.as_str())).collect();
        assert_eq!(got, [("46", "Far Cry® 3"), ("54", "Assassin's Creed® III"), ("635", "Assassin's Creed® Unity")]);
    }

    #[test]
    fn a_cut_or_foreign_file_is_not_read() {
        let owned = ownership(&[owned_game(46, 3, 0), owned_game(54, 3, 0)]);
        let file = configurations(&[record(46, 46, &game_yaml("Far Cry® 3")), record(54, 54, &game_yaml("Far Cry® 4"))]);
        assert_eq!(games(&file, &owned).map(|g| g.len()), Some(2));
        assert_eq!(games(&file[..file.len() - 40], &owned), None);
        // Not the files at all.
        assert_eq!(games(b"\xFF\xFF\xFF\xFF not protobuf", &owned), None);
        assert_eq!(games(&configurations(&[]), &[0u8; 20]), None);
        let mut bad = ownership(&[]);
        bad.extend_from_slice(&[0x0A, 0x09, 0x08]);
        assert_eq!(games(&configurations(&[]), &bad), None);
        // An account that owns nothing.
        assert_eq!(games(&file, &ownership(&[])), Some(Vec::new()));
    }

    /// A prefix with Ubisoft Connect's cache, where `cache` is relative to
    /// the prefix's `drive_c`.
    fn prefix_with_cache(cache: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("drive_c").join(cache);
        std::fs::create_dir_all(cache.join("configuration")).unwrap();
        std::fs::create_dir_all(cache.join("ownership")).unwrap();
        let configs = configurations(&[record(46, 46, &game_yaml("Far Cry® 3")), record(54, 54, &game_yaml("Far Cry® 4"))]);
        std::fs::write(cache.join("configuration/configurations"), configs).unwrap();
        std::fs::write(cache.join("ownership/0a1b2c3d-old-account"), ownership(&[owned_game(54, 3, 0)])).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(cache.join("ownership/9f8e7d6c-account"), ownership(&[owned_game(46, 3, 0)])).unwrap();
        dir
    }

    #[test]
    fn the_cache_is_found_in_the_users_folder_or_beside_the_client() {
        let titles = |dir: &tempfile::TempDir| -> Option<Vec<String>> {
            owned(&dir.path().into()).map(|g| g.into_iter().map(|g| g.title).collect())
        };
        // The account that signed in last.
        let now = prefix_with_cache("users/steamuser/AppData/Local/Ubisoft Game Launcher/cache");
        assert_eq!(titles(&now), Some(vec!["Far Cry® 3".to_string()]));

        let before = prefix_with_cache("Program Files (x86)/Ubisoft/Ubisoft Game Launcher/cache");
        assert_eq!(titles(&before), None, "no client there to look beside");
        let launcher = before.path().join("drive_c/Program Files (x86)/Ubisoft/Ubisoft Game Launcher");
        std::fs::write(launcher.join("upc.exe"), "MZ").unwrap();
        assert_eq!(titles(&before), Some(vec!["Far Cry® 3".to_string()]));

        // No ownership file: nothing is known of the account.
        std::fs::remove_dir_all(launcher.join("cache/ownership")).unwrap();
        assert_eq!(titles(&before), None);
        assert_eq!(titles(&tempfile::tempdir().unwrap()), None);
    }

    #[test]
    fn owned_games_come_in_not_installed_once_and_stay_out_once_removed() {
        use crate::collection::{self, Report};
        use crate::{owned, ClientGame};
        use heronite_data::clients::ClientPrefs;
        use heronite_data::models::LocalMetaFile;
        use heronite_data::{json_store, DataPaths, Library};

        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let lib = || Library::load(&paths).unwrap();
        let far_cry = |installed: bool| ClientGame {
            id: "46".into(),
            title: "Far Cry\u{ae} 3".into(),
            folder: installed.then(|| "/pfx/drive_c/Program Files (x86)/Ubisoft/Ubisoft Game Launcher/games/Far Cry 3".into()),
            launch: "uplay://launch/46/0".into(),
        };
        // Far Cry 3 installed; the account also owns Far Cry 4 and Assassin's Creed III.
        collection::sync(&paths, Client::Ubisoft, &[far_cry(true)]).unwrap();
        let records = [
            record(46, 46, &game_yaml("Far Cry\u{ae} 3")),
            record(420, 420, &game_yaml("Far Cry\u{ae} 4")),
            record(54, 54, &game_yaml("Assassin's Creed\u{ae} III")),
        ];
        let list = games(&configurations(&records), &ownership(&[46, 420, 54].map(|id| owned_game(id, 3, 0)))).unwrap();
        assert_eq!(owned::sync(&paths, Client::Ubisoft, &list).unwrap(), Report { added: 2, updated: 0 });
        let l = lib();
        let fc4 = l.get("sideload_ubisoft_420").unwrap();
        assert!(!fc4.installed);
        let meta = fc4.meta.as_ref().unwrap();
        assert_eq!((meta.source.as_str(), meta.store_game_id.as_deref()), ("ubisoft", Some("420")));
        assert!(l.get("sideload_ubisoft_46").unwrap().installed);
        assert_eq!(l.games.iter().filter(|g| g.app_name.starts_with("ubisoft_")).count(), 3, "Far Cry 3 once");
        assert_eq!(ClientPrefs::load(&paths).owned[&Client::Ubisoft].games, 3);

        // Installed later in Ubisoft Connect: the same entry, installed.
        let fc4_installed =
            ClientGame { id: "420".into(), title: "Far Cry\u{ae} 4".into(), launch: "uplay://launch/420/0".into(), ..far_cry(true) };
        collection::sync(&paths, Client::Ubisoft, &[far_cry(true), fc4_installed]).unwrap();
        assert!(lib().get("sideload_ubisoft_420").unwrap().installed);
        assert_eq!(lib().games.iter().filter(|g| g.app_name.starts_with("ubisoft_")).count(), 3);

        // Assassin's Creed III taken out of the Collection (the app takes the
        // entry out, then marks it): the client's sync forgets it, the
        // account's never brings it back.
        json_store::update::<LocalMetaFile, _>(&paths.local_meta(), |f| {
            f.games.shift_remove("ubisoft_54");
            Ok(())
        })
        .unwrap();
        json_store::update_value(&paths.sideload_library(), |doc| {
            doc["games"].as_array_mut().unwrap().retain(|g| g["app_name"] != "ubisoft_54");
            Ok(())
        })
        .unwrap();
        collection::mark_removed(&paths, Client::Ubisoft, "ubisoft_54", &[far_cry(true)]).unwrap();
        collection::sync(&paths, Client::Ubisoft, &[far_cry(true)]).unwrap();
        assert!(ClientPrefs::load(&paths).removed.is_empty());
        assert_eq!(owned::sync(&paths, Client::Ubisoft, &list).unwrap(), Report::default());
        assert!(lib().get("sideload_ubisoft_54").is_none());
    }
}
