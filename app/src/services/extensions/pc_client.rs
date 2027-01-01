//! Read a Windows client's installation list only on the user's request.
//! A candidate is private to the install dialog. Nothing here registers or launches it.

use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Component, Path, PathBuf, Prefix};

use heronite_data::models::LocalGameMeta;
use heronite_data::CollectionGame;
use heronite_package::id::{is_format_char, is_windows_reserved};
use serde::de::DeserializeOwned;
use serde::Deserialize;

/// Whether to offer the client lookup. Does not read any client files.
pub fn supported(game: &CollectionGame) -> bool {
    lookup(game).is_some()
}

/// Call on a worker after the user asks to look for a game. Show the full path
/// and require confirmation before linking it as an external installation.
pub fn detect(game: &CollectionGame) -> Option<PathBuf> {
    lookup(game)?.find(&dirs::config_dir()?)
}

enum Lookup<'a> {
    IndieGala(&'a str),
    Humble(&'a str),
}

impl Lookup<'_> {
    fn find(self, roaming: &Path) -> Option<PathBuf> {
        match self {
            Self::IndieGala(product) => indiegala(&roaming.join("IGClient/storage/installed.json"), product),
            Self::Humble(title) => humble(&roaming.join("Humble App/config.json"), title),
        }
    }
}

fn lookup(game: &CollectionGame) -> Option<Lookup<'_>> {
    if !cfg!(windows) || game.installed || game.runner != "sideload" {
        return None;
    }
    let meta = game.meta.as_deref().filter(|m| m.app_name == game.app_name)?;
    client_for(meta)
}

fn client_for(meta: &LocalGameMeta) -> Option<Lookup<'_>> {
    let store = meta.source.strip_prefix("ext:")?;
    let id = meta.store_game_id.as_deref()?;
    if meta.runner != "sideload" || meta.app_name != heronite_ext::ext_store_app_name(store, id) {
        return None;
    }
    match (store, meta.plugin_id.as_deref()?) {
        ("indiegala", "indiegala-library") => {
            let product = id.strip_prefix("showcase:")?;
            // The extension also has slug/… and id-<number> fallbacks. Neither is a product key.
            if !(1..=128).contains(&product.len())
                || !product.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                || product.strip_prefix("id-").is_some_and(|s| s.bytes().all(|b| b.is_ascii_digit()))
            {
                return None;
            }
            Some(Lookup::IndieGala(product))
        }
        ("humble", "humble-library") if purchased_id(id) && !meta.title.trim().is_empty() => Some(Lookup::Humble(&meta.title)),
        _ => None,
    }
}

fn purchased_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

// Stream only the install fields into typed records. Serde skips credentials,
// download links, command-line arguments and environment settings.
fn read_list<T: DeserializeOwned>(path: &Path) -> Option<T> {
    const LIMIT: u64 = 8 * 1024 * 1024;
    let file = plain_file(path)?;
    if file.metadata().ok()?.len() > LIMIT {
        return None;
    }
    let mut data = BufReader::new(file.take(LIMIT + 1));
    let parsed = serde_json::from_reader(&mut data).ok()?;
    (data.get_ref().limit() > 0).then_some(parsed)
}

#[derive(Deserialize)]
struct GalaInstall {
    path: Option<GalaPath>,
    target: GalaTarget,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum GalaPath {
    Single(PathBuf),
    List(Vec<PathBuf>),
}

#[derive(Deserialize)]
struct GalaTarget {
    item_data: GalaItem,
    game_data: Option<GalaGame>,
}

#[derive(Deserialize)]
struct GalaItem {
    id_key_name: String,
    slugged_name: String,
}

#[derive(Deserialize)]
struct GalaGame {
    exe_path: Option<String>,
}

fn indiegala(path: &Path, product: &str) -> Option<PathBuf> {
    let games: Vec<GalaInstall> = read_list(path)?;
    let mut matches = games.into_iter().filter(|g| g.target.item_data.id_key_name == product);
    let game = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    let base = match game.path? {
        GalaPath::Single(dir) => dir,
        GalaPath::List(dirs) => dirs.into_iter().next()?,
    };
    let slug = game.target.item_data.slugged_name;
    if !safe_name(&slug) {
        return None;
    }
    let exe = game.target.game_data?.exe_path?;
    // IGClient may already include the slug in the path relative to its library.
    let exe = exe.strip_prefix(&slug).and_then(|s| s.strip_prefix(['/', '\\'])).unwrap_or(&exe);
    executable(base.join(slug), exe)
}

#[derive(Deserialize)]
struct HumbleConfig {
    #[serde(rename = "game-collection-4")]
    games: Vec<HumbleGame>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HumbleGame {
    game_name: Option<String>,
    machine_name: Option<String>,
    status: Option<String>,
    file_path: Option<PathBuf>,
    download_file_path: Option<PathBuf>,
    executable_path: Option<String>,
}

fn humble(path: &Path, title: &str) -> Option<PathBuf> {
    // The Purchased tab gives entitlement UUIDs, the Humble App uses Vault
    // machine names. A unique, exact store title can only suggest a candidate.
    let config: HumbleConfig = read_list(path)?;
    let mut matches = config
        .games
        .into_iter()
        .filter(|g| matches!(g.status.as_deref(), Some("downloaded" | "installed")) && g.game_name.as_deref() == Some(title));
    let game = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    let root = match game.file_path.filter(|p| !p.as_os_str().is_empty()) {
        Some(dir) => dir,
        // Older clients recorded the library directory and the game's subdirectory separately.
        None => game.download_file_path?.join(game.machine_name.filter(|s| safe_name(s))?),
    };
    executable(root, &game.executable_path?)
}

fn safe_name(name: &str) -> bool {
    !is_windows_reserved(name) && !name.chars().any(is_format_char)
}

fn executable(mut root: PathBuf, relative: &str) -> Option<PathBuf> {
    if root.file_name().is_none() || relative.len() > 4096 || !Path::new(relative).extension()?.eq_ignore_ascii_case("exe") {
        return None;
    }
    for part in relative.split(['/', '\\']) {
        if part == "." {
            continue;
        }
        if !safe_name(part) {
            return None;
        }
        root.push(part);
    }
    let mut header = [0; 2];
    plain_file(&root)?.read_exact(&mut header).ok()?;
    (header == *b"MZ").then_some(root)
}

/// Only paths on a local drive, with no devices, parent traversal, alternate
/// streams or links in any component (including the config file's parents).
fn plain_file(path: &Path) -> Option<File> {
    if !path.is_absolute() || path.to_str()?.len() > 4096 {
        return None;
    }
    let mut current = PathBuf::new();
    for part in path.components() {
        current.push(part);
        match part {
            Component::Prefix(p) if matches!(p.kind(), Prefix::Disk(_)) => continue,
            Component::RootDir => continue,
            Component::Normal(name) if safe_name(name.to_str()?) => {}
            _ => return None,
        }
        let meta = current.symlink_metadata().ok()?;
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & 0x400 != 0 {
                return None; // FILE_ATTRIBUTE_REPARSE_POINT includes junctions.
            }
        }
        if meta.is_symlink() || (current == path && !meta.is_file()) {
            return None;
        }
    }
    File::open(path).ok()
}

#[cfg(test)]
mod tests {
    use std::fs;

    use serde_json::{json, Value};

    use super::*;

    fn candidate(roaming: &Path, meta: &LocalGameMeta) -> Option<PathBuf> {
        client_for(meta)?.find(roaming)
    }

    fn store_game(store: &str, id: &str) -> LocalGameMeta {
        LocalGameMeta {
            runner: "sideload".into(),
            app_name: heronite_ext::ext_store_app_name(store, id),
            source: format!("ext:{store}"),
            plugin_id: Some(format!("{store}-library")),
            store_game_id: Some(id.to_owned()),
            title: "Quail Quest".into(),
            ..Default::default()
        }
    }

    fn fixture(path: &Path, value: &Value) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, serde_json::to_vec(value).unwrap()).unwrap();
    }

    fn program(root: &Path) -> PathBuf {
        let path = root.join("quail/bin/Quail.EXE");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"MZ-test").unwrap();
        path
    }

    #[test]
    fn igclient_requires_the_same_product_and_owner() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let exe = program(root);
        let list = root.join("IGClient/storage/installed.json");
        let mut game = json!({
            "path": [root],
            "target": {
                "item_data": { "id_key_name": "abc123", "slugged_name": "quail", "name": "A different title" },
                "game_data": { "exe_path": "bin\\Quail.EXE", "args": "--unused" }
            }
        });
        let meta = store_game("indiegala", "showcase:abc123");
        fixture(&list, &json!([game]));
        assert_eq!(candidate(root, &meta).as_ref(), Some(&exe));
        game["path"] = json!(root);
        game["target"]["game_data"]["exe_path"] = json!("quail/bin/Quail.EXE");
        fixture(&list, &json!([game]));
        assert_eq!(candidate(root, &meta).as_ref(), Some(&exe));
        for id in ["showcase:other", "showcase:slug/quail", "purchase:quail quest", "abc123"] {
            assert!(candidate(root, &store_game("indiegala", id)).is_none());
        }
        let other = LocalGameMeta { plugin_id: Some("other-library".into()), ..meta.clone() };
        assert!(candidate(root, &other).is_none());
        let wrong_app = LocalGameMeta { app_name: "ext-indiegala-other".into(), ..meta.clone() };
        assert!(candidate(root, &wrong_app).is_none());
        fixture(&list, &json!([game, game]));
        assert!(candidate(root, &meta).is_none());
        fs::write(&list, b"[{").unwrap();
        assert!(candidate(root, &meta).is_none());
    }

    #[test]
    fn humble_only_suggests_a_single_exact_installed_title_in_either_layout() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let exe = program(root);
        let config = root.join("Humble App/config.json");
        let meta = store_game("humble", "717fa515-985f-4217-bae5-ddc5254f2af8");
        let write = |games: Value| fixture(&config, &json!({"game-collection-4":games, "settings":{"other":true}}));
        let mut game = json!({
            "gameName":"Quail Quest", "machineName":"quail", "status":"installed",
            "filePath":root.join("quail"), "executablePath":"bin/Quail.EXE"
        });
        write(json!([game]));
        assert_eq!(candidate(root, &meta).as_ref(), Some(&exe));
        game["status"] = json!("downloaded");
        game["filePath"] = Value::Null;
        game["downloadFilePath"] = json!(root);
        write(json!([game]));
        assert_eq!(candidate(root, &meta).as_ref(), Some(&exe));
        write(json!([game, game]));
        assert!(candidate(root, &meta).is_none());
        game["status"] = json!("downloading");
        write(json!([game]));
        assert!(candidate(root, &meta).is_none());
        game["status"] = json!("installed");
        game["gameName"] = json!("Quail Quest Deluxe");
        game["machineName"] = json!(meta.store_game_id);
        game["filePath"] = json!(root.join("quail"));
        write(json!([game]));
        assert!(candidate(root, &meta).is_none(), "a Purchased UUID is not a Vault machine name");
    }

    #[test]
    fn a_client_can_only_point_to_a_regular_windows_executable_under_the_game_folder() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("game");
        fs::create_dir(&root).unwrap();
        fs::write(dir.path().join("outside.exe"), b"MZ").unwrap();
        fs::create_dir(root.join("directory.exe")).unwrap();
        fs::write(root.join("fake.exe"), b"no").unwrap();
        fs::write(root.join("game.bat"), b"MZ").unwrap();
        for file in ["../outside.exe", "..\\outside.exe", "directory.exe", "fake.exe", "game.bat", "missing.exe", "nul.exe", "a:b.exe"] {
            assert!(executable(root.clone(), file).is_none(), "{file}");
        }
        assert!(executable(root, dir.path().join("outside.exe").to_str().unwrap()).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn neither_configs_nor_game_paths_follow_links() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let exe = program(root);
        symlink(&exe, root.join("file.exe")).unwrap();
        symlink(root.join("quail"), root.join("alias")).unwrap();
        assert!(executable(root.into(), "file.exe").is_none());
        assert!(executable(root.into(), "alias/bin/Quail.EXE").is_none());
        symlink(root, root.join("Humble App")).unwrap();
        fixture(&root.join("config.json"), &json!({"game-collection-4":[]}));
        assert!(read_list::<HumbleConfig>(&root.join("Humble App/config.json")).is_none());
    }
}
