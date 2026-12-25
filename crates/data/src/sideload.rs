use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::path::{Path, PathBuf};

use anyhow::Result;
use heronite_i18n::tr;
use serde_json::{json, Map, Value};

use crate::game_config;
use crate::json_store;
use crate::models::LocalMetaFile;
use crate::paths::DataPaths;

const SHORT_ALPHABET: &[u8; 58] = b"123456789abcdefghijkmnopqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ";
const SHORT_LEN: usize = 22;

/// `short.fromUUID(uuid)` for the 16 bytes of a UUID.
pub fn short_uuid(bytes: [u8; 16]) -> String {
    let mut n = u128::from_be_bytes(bytes);
    let mut out = Vec::with_capacity(SHORT_LEN);
    while n > 0 {
        out.push(SHORT_ALPHABET[(n % 58) as usize]);
        n /= 58;
    }
    while out.len() < SHORT_LEN {
        out.push(SHORT_ALPHABET[0]);
    }
    out.reverse();
    String::from_utf8(out).expect("ascii alphabet")
}

fn random_bytes() -> [u8; 16] {
    // `RandomState` keys come from the OS; two independent hashers give 128
    // bits without an extra dependency.
    let mut out = [0u8; 16];
    for half in out.as_chunks_mut::<8>().0 {
        let mut h = RandomState::new().build_hasher();
        h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
        half.copy_from_slice(&h.finish().to_be_bytes());
    }
    out
}

/// `short.generate()`: the `app_name` of a new sideloaded game.
pub fn generate_app_name() -> String {
    let mut b = random_bytes();
    b[6] = (b[6] & 0x0f) | 0x40; // version 4
    b[8] = (b[8] & 0x3f) | 0x80; // RFC 4122 variant
    short_uuid(b)
}

/// How the program runs; decides `install.platform` and `is_linux_native`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SideloadPlatform {
    Linux,
    Windows,
    Browser,
}

impl SideloadPlatform {
    pub fn install_platform(self) -> &'static str {
        match self {
            SideloadPlatform::Linux => "linux",
            SideloadPlatform::Windows => "Windows",
            SideloadPlatform::Browser => "Browser",
        }
    }
}

/// What the Add/Edit dialog collects.
#[derive(Clone, Debug)]
pub struct SideloadSpec {
    pub app_name: String,
    pub title: String,
    pub executable: String,
    pub platform: SideloadPlatform,
    pub art_cover: String,
    pub art_square: String,
    pub browser_url: String,
    pub custom_user_agent: String,
    pub launch_full_screen: bool,
    pub run_as: Option<String>,
    pub install: bool,
    pub install_folder: String,
    pub command: String,
}

/// The shell command that starts a Linux game, run inside its folder.
pub const COMMAND_KEY: &str = "heroniteCommand";

/// The [`source`](crate::models::LocalGameMeta::source) of a recomp Heronite downloaded.
pub const RECOMP_SOURCE: &str = "recomp";

/// The folder a Windows game starts in when it is not its executable's
/// (a game brought over from Playnite keeps the one it had there).
pub const WORKING_DIR_KEY: &str = "heroniteWorkingDir";

/// The folder `game` starts in, when it has one of its own ([`WORKING_DIR_KEY`]).
pub fn working_dir_of(game: &crate::models::GameInfo) -> Option<&str> {
    game.rest.get(WORKING_DIR_KEY).and_then(Value::as_str).map(str::trim).filter(|d| !d.is_empty())
}

/// `(command, folder)` of a game started by a command (see
/// [`SideloadSpec::command`]).
pub fn command_of(game: &crate::models::GameInfo) -> Option<(&str, &str)> {
    let command = game.rest.get(COMMAND_KEY).and_then(Value::as_str).map(str::trim).filter(|c| !c.is_empty())?;
    let folder = game.install.install_path.as_deref().map(str::trim).filter(|f| !f.is_empty())?;
    Some((command, folder))
}

#[derive(Clone, Debug)]
pub struct SaveOutcome {
    pub added: bool,
    pub game: Value,
}

fn dirname(path: &str) -> String {
    match Path::new(path).parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_string_lossy().into_owned(),
        _ => ".".to_string(),
    }
}

fn build_game(spec: &SideloadSpec) -> Map<String, Value> {
    let mut g = Map::new();
    g.insert("runner".into(), json!("sideload"));
    g.insert("app_name".into(), json!(spec.app_name));
    g.insert("title".into(), json!(spec.title));
    let mut install = json!({
        "executable": spec.executable,
        "platform": spec.platform.install_platform(),
        "is_dlc": false,
    });
    let folder = spec.install_folder.trim().trim_end_matches('/');
    if !folder.is_empty() {
        install["install_path"] = json!(folder);
    }
    g.insert("install".into(), install);
    if !folder.is_empty() {
        g.insert("folder_name".into(), json!(folder));
    } else if !spec.executable.is_empty() {
        g.insert("folder_name".into(), json!(dirname(&spec.executable)));
    }
    g.insert("art_cover".into(), json!(spec.art_cover));
    g.insert("is_installed".into(), json!(true));
    g.insert("art_square".into(), json!(spec.art_square));
    g.insert("canRunOffline".into(), json!(spec.browser_url.is_empty()));
    g.insert("browserUrl".into(), json!(spec.browser_url));
    g.insert("customUserAgent".into(), json!(spec.custom_user_agent));
    g.insert("launchFullScreen".into(), json!(spec.launch_full_screen));
    if spec.platform != SideloadPlatform::Browser {
        g.insert("is_linux_native".into(), json!(spec.platform == SideloadPlatform::Linux));
    }
    if spec.platform == SideloadPlatform::Linux && !spec.command.trim().is_empty() {
        g.insert(COMMAND_KEY.into(), json!(spec.command.trim()));
    }
    g
}

fn merge_into(current: &mut Map<String, Value>, game: Map<String, Value>) {
    // Another program does not start in the old one's working folder.
    let exe = |g: &Map<String, Value>| g.get("install").and_then(|i| i.get("executable")).cloned();
    if exe(current) != exe(&game) {
        current.shift_remove(WORKING_DIR_KEY);
    }
    for key in ["folder_name", "is_linux_native", COMMAND_KEY] {
        if !game.contains_key(key) {
            current.shift_remove(key);
        }
    }
    for (k, v) in game {
        let keep_art = matches!(k.as_str(), "art_cover" | "art_square")
            && v.as_str() == Some("")
            && current.get(&k).and_then(Value::as_str).is_some_and(|s| !s.is_empty());
        if keep_art {
            continue;
        }
        if k == "install" {
            // Keep other `install` keys (install_path, ...) of an edited game.
            if let (Some(Value::Object(old)), Value::Object(new)) = (current.get_mut("install"), &v) {
                for (ik, iv) in new {
                    old.insert(ik.clone(), iv.clone());
                }
                continue;
            }
        }
        current.insert(k, v);
    }
}

fn looks_like_steam_binary(path: &str) -> bool {
    let n = path.replace('\\', "/").to_lowercase();
    path == "steam" || n.ends_with("/steam") || n.ends_with("/steam.exe") || n.ends_with("/steam.sh")
}

fn apply_local_meta(paths: &DataPaths, specs: &[SideloadSpec]) -> Result<()> {
    // Decide before touching the file: skipped games must not even rewrite it.
    let current: LocalMetaFile = json_store::read(&paths.local_meta())?;
    let plans: Vec<(&SideloadSpec, Option<String>)> = specs
        .iter()
        .filter_map(|spec| {
            let executable = spec.executable.trim();
            // A game started by a command runs like an executable one.
            let runnable = !executable.is_empty() || (spec.platform == SideloadPlatform::Linux && !spec.command.trim().is_empty());
            let existing = current.games.get(&spec.app_name);
            if !runnable && existing.is_none() {
                return None;
            }
            if let Some(e) = existing {
                if e.launch_kind == "steam-uri" && (!runnable || looks_like_steam_binary(executable)) {
                    return None;
                }
            }
            // Installing into an emulated entry: the emulator's arguments go away.
            let emulator_args = existing
                .filter(|e| spec.install && runnable && e.launch_kind == "emulator")
                .map(|e| e.launcher_args.clone().unwrap_or_default());
            Some((spec, emulator_args))
        })
        .collect();
    if plans.is_empty() {
        return Ok(());
    }
    json_store::update::<LocalMetaFile, _>(&paths.local_meta(), |file| {
        for (spec, emulator_args) in &plans {
            let executable = spec.executable.trim().to_string();
            let runnable = !executable.is_empty() || (spec.platform == SideloadPlatform::Linux && !spec.command.trim().is_empty());
            let mut meta = file.games.get(&spec.app_name).cloned().unwrap_or_default();
            if emulator_args.is_some() {
                meta.launcher_args = None;
                // No longer an emulated game: it reads as a local one.
                if meta.source == "emulator" {
                    meta.source = "manual".into();
                }
            }
            meta.app_name = spec.app_name.clone();
            meta.runner = "sideload".into();
            if meta.playnite_id.is_empty() {
                meta.playnite_id = format!("heroic_{}", spec.app_name);
            }
            if meta.source.is_empty() {
                meta.source = "manual".into();
            }
            meta.launch_kind = if runnable {
                if meta.launch_kind == "emulator" && !spec.install {
                    "emulator".into()
                } else {
                    "executable".into()
                }
            } else if meta.launch_kind.is_empty() {
                "unavailable".into()
            } else {
                meta.launch_kind.clone()
            };
            if !spec.title.is_empty() {
                meta.title = spec.title.clone();
            } else if meta.title.is_empty() {
                meta.title = spec.app_name.clone();
            }
            meta.remapped_executable = (!executable.is_empty()).then_some(executable);
            if let Some(run_as) = &spec.run_as {
                meta.run_as = Some(run_as.clone());
            }
            file.games.insert(spec.app_name.clone(), meta);
        }
        Ok(())
    })?;
    for (spec, emulator_args) in plans {
        if let Some(args) = emulator_args {
            game_config::forget_emulator_args(paths, &spec.app_name, &args)?;
        }
    }
    Ok(())
}

/// `SideloadLibraryManager.addNewApp` + the overlay hooks: adds the game, or
/// edits it when `app_name` exists.
pub fn save_game(paths: &DataPaths, spec: &SideloadSpec) -> Result<SaveOutcome> {
    let mut out = save_games(paths, std::slice::from_ref(spec))?;
    Ok(out.remove(0))
}

/// [`save_game`] for many games at once (adding the games found in a
/// folder): one write of each file, outcomes in the order of `specs`.
pub fn save_games(paths: &DataPaths, specs: &[SideloadSpec]) -> Result<Vec<SaveOutcome>> {
    if specs.is_empty() {
        return Ok(Vec::new());
    }
    let outcomes = json_store::update_value(&paths.sideload_library(), |doc| {
        let obj = doc.as_object_mut().expect("update_value gives an object");
        let games = obj.entry("games").or_insert_with(|| Value::Array(Vec::new()));
        if !games.is_array() {
            *games = Value::Array(Vec::new());
        }
        let list = games.as_array_mut().expect("array");
        let mut out = Vec::with_capacity(specs.len());
        for spec in specs {
            let game = build_game(spec);
            let index = list.iter().position(|g| g.get("app_name").and_then(Value::as_str) == Some(spec.app_name.as_str()));
            out.push(match index {
                Some(i) => {
                    if let Some(cur) = list[i].as_object_mut() {
                        merge_into(cur, game);
                    } else {
                        list[i] = Value::Object(game);
                    }
                    SaveOutcome { added: false, game: list[i].clone() }
                }
                None => {
                    let v = Value::Object(game);
                    list.push(v.clone());
                    SaveOutcome { added: true, game: v }
                }
            });
        }
        Ok(out)
    })?;
    apply_local_meta(paths, specs)?;
    Ok(outcomes)
}

/// The game `app_name` starts `executable` from now on and is installed: an update moved its
/// program, or it was installed again. Everything else of it stays. `false`: it is not in the
/// library.
pub fn set_program(paths: &DataPaths, app_name: &str, executable: &str, platform: SideloadPlatform) -> Result<bool> {
    let found = json_store::update_value(&paths.sideload_library(), |doc| {
        let games = doc.get_mut("games").and_then(Value::as_array_mut);
        let game = games.and_then(|l| l.iter_mut().find(|g| g.get("app_name").and_then(Value::as_str) == Some(app_name)));
        let Some(game) = game.and_then(Value::as_object_mut) else { return Ok(false) };
        let install = game.entry("install").or_insert_with(|| json!({}));
        if !install.is_object() {
            *install = json!({});
        }
        install["executable"] = json!(executable);
        install["platform"] = json!(platform.install_platform());
        if install.get("install_path").is_some() {
            install["install_path"] = json!(dirname(executable));
        }
        game.insert("folder_name".into(), json!(dirname(executable)));
        game.insert("is_linux_native".into(), json!(platform == SideloadPlatform::Linux));
        game.insert("is_installed".into(), json!(true));
        Ok(true)
    })?;
    if found {
        json_store::update::<LocalMetaFile, _>(&paths.local_meta(), |file| {
            if let Some(meta) = file.games.get_mut(app_name) {
                meta.launch_kind = "executable".into();
                meta.remapped_executable = Some(executable.to_string());
            }
            Ok(())
        })?;
    }
    Ok(found)
}

/// The Wine settings a new Windows game gets (`writeConfig` of the dialog):
/// prefix, Wine version and CrossOver bottle, over the defaults Heroic writes
/// for a new game file. `wine_version` is the chosen `WineInstallation`.
pub fn init_game_config(
    paths: &DataPaths,
    home: &str,
    app_name: &str,
    wine_prefix: &str,
    wine_version: Option<Value>,
    crossover_bottle: &str,
) -> Result<()> {
    let mut changes: Vec<(String, Value)> = Vec::new();
    if !wine_prefix.trim().is_empty() {
        changes.push(("winePrefix".into(), json!(wine_prefix.trim())));
    }
    if let Some(v) = wine_version {
        changes.push(("wineVersion".into(), v));
    }
    changes.push(("wineCrossoverBottle".into(), json!(crossover_bottle)));
    game_config::set_game_settings(paths, app_name, home, &changes)
}

/// Fills the art of a sideloaded game where it has none (`art_cover`,
/// `art_square`; empty values are skipped).
pub fn fill_art(paths: &DataPaths, app_name: &str, art_cover: &str, art_square: &str) -> Result<()> {
    json_store::update_value(&paths.sideload_library(), |doc| {
        let entry = doc
            .get_mut("games")
            .and_then(Value::as_array_mut)
            .and_then(|l| l.iter_mut().find(|g| g.get("app_name").and_then(Value::as_str) == Some(app_name)))
            .and_then(Value::as_object_mut);
        if let Some(g) = entry {
            for (key, value) in [("art_cover", art_cover), ("art_square", art_square)] {
                let empty = g.get(key).and_then(Value::as_str).is_none_or(str::is_empty);
                if empty && !value.is_empty() {
                    g.insert(key.into(), json!(value));
                }
            }
        }
        Ok(())
    })
}

/// `GameInfo` of a sideloaded game from the raw library file.
pub fn find_game(paths: &DataPaths, app_name: &str) -> Result<Option<Value>> {
    let doc = json_store::read_value(&paths.sideload_library())?;
    Ok(doc
        .get("games")
        .and_then(Value::as_array)
        .and_then(|l| l.iter().find(|g| g.get("app_name").and_then(Value::as_str) == Some(app_name)))
        .cloned())
}

// Removing: the game itself goes through `heronite_metadata::remove`
// (Heronite's "Remove from Collection"); only the Wine prefix is handled here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PrefixOutcome {
    Removed(PathBuf),
    /// Left alone, with the reason (Heroic's sanity checks).
    Skipped(String),
}

/// Heroic's `removePrefix` sanity checks, plus refusing the home folder, its
/// parents and the filesystem root.
pub fn check_prefix_removable(prefix: &Path, protected: &[PathBuf], home: &Path) -> Result<(), String> {
    if !prefix.exists() {
        return Err(tr!("Prefix folder {path} doesn't exist", path = prefix.display()));
    }
    if prefix.parent().is_none() || home.starts_with(prefix) {
        return Err(tr!("Won't delete {path}: it contains your home folder", path = prefix.display()));
    }
    if protected.iter().any(|p| !p.as_os_str().is_empty() && p == prefix) {
        return Err(tr!("Can't delete {path}: it is a shared or default folder", path = prefix.display()));
    }
    let non_empty = std::fs::read_dir(prefix).map(|mut d| d.next().is_some()).unwrap_or(false);
    if non_empty && !prefix.join("drive_c").exists() && !prefix.join("pfx").exists() {
        return Err(tr!(
            "Can't delete {path}: it has no drive_c/pfx folder. If this is the right prefix, delete it by hand",
            path = prefix.display()
        ));
    }
    Ok(())
}

/// Deletes the Wine prefix of a game (Heroic's `removePrefix`). Never touches
/// the shared prefix, the default install/prefix folders, a folder or prefix
/// of a game another launcher starts, a store client's prefix or the folder of
/// one of its games, or anything that does not look like a prefix.
pub fn remove_prefix(paths: &DataPaths, app_name: &str, home: &str) -> PrefixOutcome {
    let settings = game_config::load_game(paths, app_name, home);
    let global = game_config::load_global(paths, home);
    let Some(prefix) = settings.get("winePrefix").and_then(Value::as_str).filter(|p| !p.is_empty()) else {
        return PrefixOutcome::Skipped(tr!("The game has no Wine prefix").into());
    };
    let text = |k: &str| global.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let protected: Vec<PathBuf> = [
        text("defaultInstallPath"),
        game_config::shared_wine_prefix(home),
        text("defaultWinePrefix"),
        text("defaultWinePrefixDir"),
        text("winePrefix"),
    ]
    .into_iter()
    .chain(crate::store_folders::all(&global, home))
    .map(PathBuf::from)
    .collect();
    let prefix = PathBuf::from(prefix);
    if let Some(m) = crate::launchers::managed_by(&crate::launchers::managed_paths(paths, home), &prefix) {
        return PrefixOutcome::Skipped(tr!(
            "Won't delete {path}: {launcher} keeps {title} there. Uninstall it from {launcher}",
            path = prefix.display(),
            launcher = m.owner,
            title = m.title
        ));
    }
    if let Err(why) = check_prefix_removable(&prefix, &protected, Path::new(home)) {
        return PrefixOutcome::Skipped(why);
    }
    match std::fs::remove_dir_all(&prefix) {
        Ok(()) => PrefixOutcome::Removed(prefix),
        Err(e) => PrefixOutcome::Skipped(tr!("Could not delete {path}: {e}", path = prefix.display(), e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn setup() -> (tempfile::TempDir, DataPaths) {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        (dir, paths)
    }

    fn spec(app: &str, exe: &str, platform: SideloadPlatform) -> SideloadSpec {
        SideloadSpec {
            app_name: app.into(),
            title: "My Game".into(),
            executable: exe.into(),
            platform,
            art_cover: "https://example.com/hero.jpg".into(),
            art_square: "https://example.com/grid.jpg".into(),
            browser_url: String::new(),
            custom_user_agent: String::new(),
            launch_full_screen: false,
            run_as: None,
            install: false,
            install_folder: String::new(),
            command: String::new(),
        }
    }

    const LIBRARY: &str = "{\n\t\"games\": [\n\t\t{\n\t\t\t\"runner\": \"sideload\",\n\t\t\t\"app_name\": \"steam_400\",\n\t\t\t\"title\": \"Portal\",\n\t\t\t\"is_installed\": false,\n\t\t\t\"install\": {\n\t\t\t\t\"executable\": \"\",\n\t\t\t\t\"platform\": \"linux\",\n\t\t\t\t\"is_dlc\": false\n\t\t\t},\n\t\t\t\"zzCustom\": [\n\t\t\t\t1\n\t\t\t]\n\t\t}\n\t],\n\t\"zzOther\": true\n}";

    #[test]
    fn adding_appends_in_heroics_key_order_and_keeps_the_rest_byte_identical() {
        let (_d, paths) = setup();
        fs::create_dir_all(paths.sideload_library().parent().unwrap()).unwrap();
        fs::write(paths.sideload_library(), LIBRARY).unwrap();
        let out = save_game(&paths, &spec("abc", "/g/My Game/game.exe", SideloadPlatform::Windows)).unwrap();
        assert!(out.added);
        let text = fs::read_to_string(paths.sideload_library()).unwrap();
        assert!(text.starts_with(&LIBRARY[..LIBRARY.find("\n\t\t}\n\t],").unwrap()]), "{text}");
        assert!(text.ends_with("\n\t\"zzOther\": true\n}"));
        assert!(!text.ends_with('\n'));
        let doc: Value = serde_json::from_str(&text).unwrap();
        let g = &doc["games"][1];
        let keys: Vec<&str> = g.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "runner",
                "app_name",
                "title",
                "install",
                "folder_name",
                "art_cover",
                "is_installed",
                "art_square",
                "canRunOffline",
                "browserUrl",
                "customUserAgent",
                "launchFullScreen",
                "is_linux_native"
            ]
        );
        assert_eq!(g["install"], json!({"executable": "/g/My Game/game.exe", "platform": "Windows", "is_dlc": false}));
        assert_eq!(g["folder_name"], "/g/My Game");
        assert_eq!(g["is_linux_native"], false);
        assert_eq!(g["canRunOffline"], true);
        assert_eq!(g["art_square"], "https://example.com/grid.jpg");
    }

    #[test]
    fn overlay_meta_follows_addnewapp() {
        let (_d, paths) = setup();
        save_game(&paths, &spec("abc", "/g/x.exe", SideloadPlatform::Windows)).unwrap();
        let metas: LocalMetaFile = json_store::read(&paths.local_meta()).unwrap();
        let m = &metas.games["abc"];
        assert_eq!(m.runner, "sideload");
        assert_eq!(m.playnite_id, "heroic_abc");
        assert_eq!(m.source, "manual");
        assert_eq!(m.launch_kind, "executable");
        assert_eq!(m.remapped_executable.as_deref(), Some("/g/x.exe"));
        assert_eq!(m.title, "My Game");
        assert_eq!(m.run_as, None);
        let raw = json_store::read_value(&paths.local_meta()).unwrap();
        let keys: Vec<&str> = raw["games"]["abc"].as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, ["appName", "runner", "playniteId", "source", "launchKind", "title", "remappedExecutable"]);
    }

    #[test]
    fn editing_merges_and_keeps_unknown_fields_art_and_position() {
        let (_d, paths) = setup();
        fs::create_dir_all(paths.sideload_library().parent().unwrap()).unwrap();
        fs::write(paths.sideload_library(), LIBRARY).unwrap();
        save_game(&paths, &spec("steam_400", "/g/portal.sh", SideloadPlatform::Linux)).unwrap();
        let mut s = spec("steam_400", "/g/portal2.sh", SideloadPlatform::Linux);
        s.title = "Portal Renamed".into();
        s.art_cover = String::new();
        s.art_square = String::new();
        let out = save_game(&paths, &s).unwrap();
        assert!(!out.added);
        let doc = json_store::read_value(&paths.sideload_library()).unwrap();
        assert_eq!(doc["games"].as_array().unwrap().len(), 1);
        let g = &doc["games"][0];
        assert_eq!(g["title"], "Portal Renamed");
        assert_eq!(g["zzCustom"], json!([1]));
        assert_eq!(g["art_square"], "https://example.com/grid.jpg");
        assert_eq!(g["install"]["executable"], "/g/portal2.sh");
        assert_eq!(g["is_installed"], true);
        assert_eq!(g.as_object().unwrap().keys().next().unwrap(), "runner");
    }

    #[test]
    fn a_moved_program_changes_nothing_else_of_the_game() {
        let (_d, paths) = setup();
        save_game(&paths, &spec("abc", "/g/v1/game", SideloadPlatform::Linux)).unwrap();
        crate::sideload_uninstall::mark_uninstalled(&paths, "abc").unwrap();
        assert!(set_program(&paths, "abc", "/g/v2/game", SideloadPlatform::Linux).unwrap());
        let g = find_game(&paths, "abc").unwrap().unwrap();
        assert_eq!((g["install"]["executable"].as_str(), g["folder_name"].as_str()), (Some("/g/v2/game"), Some("/g/v2")));
        assert_eq!((g["title"].as_str(), g["is_installed"].as_bool()), (Some("My Game"), Some(true)));
        assert_eq!(g["art_square"], "https://example.com/grid.jpg");
        let metas: LocalMetaFile = json_store::read(&paths.local_meta()).unwrap();
        assert_eq!(metas.games["abc"].remapped_executable.as_deref(), Some("/g/v2/game"));
        assert!(!set_program(&paths, "gone", "/g/v2/game", SideloadPlatform::Linux).unwrap());
        assert!(find_game(&paths, "gone").unwrap().is_none());
    }

    #[test]
    fn existing_meta_is_preserved_and_run_as_is_applied() {
        let (_d, paths) = setup();
        fs::create_dir_all(paths.local_meta().parent().unwrap()).unwrap();
        fs::write(
            paths.local_meta(),
            "{\n\t\"games\": {\n\t\t\"g\": {\n\t\t\t\"appName\": \"g\",\n\t\t\t\"runner\": \"sideload\",\n\t\t\t\"playniteId\": \"pid\",\n\t\t\t\"source\": \"steam\",\n\t\t\t\"launchKind\": \"emulator\",\n\t\t\t\"title\": \"Old\",\n\t\t\t\"emulatorId\": \"pcsx2\",\n\t\t\t\"zz\": 1\n\t\t}\n\t}\n}",
        )
        .unwrap();
        let mut s = spec("g", "/g/emu.AppImage", SideloadPlatform::Linux);
        s.run_as = Some("linux".into());
        save_game(&paths, &s).unwrap();
        let raw = json_store::read_value(&paths.local_meta()).unwrap();
        let m = &raw["games"]["g"];
        assert_eq!(m["playniteId"], "pid");
        assert_eq!(m["source"], "steam");
        assert_eq!(m["launchKind"], "emulator");
        assert_eq!(m["emulatorId"], "pcsx2");
        assert_eq!(m["zz"], 1);
        assert_eq!(m["runAs"], "linux");
        assert_eq!(m["title"], "My Game");
    }

    #[test]
    fn installing_an_emulated_game_makes_it_an_executable_game() {
        let (_d, paths) = setup();
        fs::create_dir_all(paths.local_meta().parent().unwrap()).unwrap();
        fs::write(
            paths.local_meta(),
            "{\n\t\"games\": {\n\t\t\"g\": {\n\t\t\t\"appName\": \"g\",\n\t\t\t\"runner\": \"sideload\",\n\t\t\t\"source\": \"emulator\",\n\t\t\t\"launchKind\": \"emulator\",\n\t\t\t\"launcherArgs\": \"-batch {ImagePath}\",\n\t\t\t\"title\": \"Old\"\n\t\t}\n\t}\n}",
        )
        .unwrap();
        fs::create_dir_all(paths.game_config("g").parent().unwrap()).unwrap();
        fs::write(paths.game_config("g"), r#"{"g": {"launcherArgs": "-batch {ImagePath}", "showFps": true}, "version": "v0"}"#).unwrap();
        let mut s = spec("g", "/g/game.exe", SideloadPlatform::Windows);
        s.install = true;
        save_game(&paths, &s).unwrap();
        let metas: LocalMetaFile = json_store::read(&paths.local_meta()).unwrap();
        assert_eq!(metas.games["g"].launch_kind, "executable");
        assert_eq!(metas.games["g"].remapped_executable.as_deref(), Some("/g/game.exe"));
        assert_eq!(metas.games["g"].launcher_args, None);
        let config = json_store::read_value(&paths.game_config("g")).unwrap();
        assert_eq!(config["g"]["launcherArgs"], "");
        assert_eq!(config["g"]["showFps"], true);
    }

    #[test]
    fn steam_uri_games_keep_their_meta_when_the_executable_is_steam() {
        let (_d, paths) = setup();
        fs::create_dir_all(paths.local_meta().parent().unwrap()).unwrap();
        let before = "{\n\t\"games\": {\n\t\t\"g\": {\n\t\t\t\"appName\": \"g\",\n\t\t\t\"runner\": \"sideload\",\n\t\t\t\"launchKind\": \"steam-uri\",\n\t\t\t\"title\": \"S\"\n\t\t}\n\t}\n}";
        fs::write(paths.local_meta(), before).unwrap();
        save_game(&paths, &spec("g", "/usr/bin/steam", SideloadPlatform::Linux)).unwrap();
        assert_eq!(fs::read_to_string(paths.local_meta()).unwrap(), before);
    }

    #[test]
    fn prefix_removal_follows_heroics_sanity_checks() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let pfx = home.join("Games/Heronite/Prefixes/My Game");
        fs::create_dir_all(pfx.join("drive_c")).unwrap();
        let shared = home.join("Games/Heronite/Prefixes/shared");
        fs::create_dir_all(shared.join("drive_c")).unwrap();
        let junk = home.join("Games/Heronite/Prefixes/junk");
        fs::create_dir_all(&junk).unwrap();
        fs::write(junk.join("notes.txt"), "x").unwrap();
        let protected = vec![shared.clone(), home.join("Games/Heronite")];
        assert!(check_prefix_removable(&pfx, &protected, &home).is_ok());
        assert!(check_prefix_removable(&shared, &protected, &home).unwrap_err().contains("shared or default"));
        assert!(check_prefix_removable(&junk, &protected, &home).unwrap_err().contains("drive_c/pfx"));
        assert!(check_prefix_removable(&home, &protected, &home).unwrap_err().contains("home folder"));
        assert!(check_prefix_removable(Path::new("/"), &protected, &home).is_err());
        assert!(check_prefix_removable(&home.join("nope"), &protected, &home).unwrap_err().contains("doesn't exist"));
        let empty = home.join("empty");
        fs::create_dir_all(&empty).unwrap();
        assert!(check_prefix_removable(&empty, &protected, &home).is_ok());
    }
}
