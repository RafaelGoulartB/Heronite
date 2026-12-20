//! Exact save locations a store or the game's settings name (Epic
//! `installed.json`, the game's `GamesConfig`, GOG cloud locations and
//! Steam's `remotecache.vdf`), labelled with their evidence source.

use std::fs;
use std::path::{Component, Path, PathBuf};

use heronite_data::game_config;

use super::backup::SavesGame;
use super::roots::{self, GameRoots};
use super::scan::{insert_found, normalize_rel, walk_dir, walk_matching, Found, SaveSource};
use super::wine;
use super::SavesEnv;

/// A cleaned absolute path (no `.` / `..` segments).
fn clean(path: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push(Component::RootDir.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(p) => out.push(p),
        }
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

fn slashed(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// Where a path on this PC lives in the game's roots (`prefix`, `install`,
/// `userdata`, `home`, else `absolute` with the full path as `rel`).
pub fn map_host_path(path: &Path, roots: &GameRoots) -> Option<(String, String)> {
    let abs = clean(path)?;
    let bases: [(&str, Option<&str>); 4] = [
        ("prefix", roots.prefix.as_deref()),
        ("install", roots.install.as_deref()),
        ("userdata", roots.userdata.as_deref()),
        ("home", (!roots.home.is_empty()).then_some(roots.home.as_str())),
    ];
    for (kind, base) in bases {
        let Some(base) = base.and_then(|b| clean(Path::new(b))) else { continue };
        if let Ok(rel) = abs.strip_prefix(&base) {
            return Some((kind.to_string(), slashed(rel)));
        }
    }
    Some(("absolute".into(), slashed(&abs)))
}

/// Resolves a location string from a store/setting (a host path, `~/...`,
/// or a Windows path inside the game's Wine prefix).
pub fn resolve_location(raw: &str, roots: &GameRoots) -> Option<(String, String)> {
    let raw = raw.trim().trim_matches('"');
    if raw.is_empty() {
        return None;
    }
    // A drive-letter path is a host path on Windows and a path inside the
    // Wine prefix on Linux/macOS; `is_absolute` tells the two apart.
    let windows = !Path::new(raw).is_absolute()
        && (raw.contains('%')
            || raw.starts_with("\\\\")
            || (raw.len() >= 2 && raw.as_bytes()[0].is_ascii_alphabetic() && raw.as_bytes()[1] == b':'));
    let host = if windows {
        let prefix = roots.prefix.as_deref().map(Path::new)?;
        let user = roots::wine_user(prefix, None);
        wine::resolve_windows_path(prefix, raw, user.as_deref())?
    } else {
        let expanded = super::yaml::expand_home(raw, &roots.home);
        let p = PathBuf::from(expanded);
        if !p.is_absolute() {
            return None;
        }
        clean(&p)?
    };
    map_host_path(&host, roots)
}

/// Scans one exact location (a file, or a whole folder when it is one).
pub fn scan_location(out: &mut Found, roots: &GameRoots, root: &str, rel: &str, source: SaveSource) {
    let base = if root.eq_ignore_ascii_case("absolute") {
        PathBuf::from(rel)
    } else {
        let Some(base) = roots::root_base(root, roots) else { return };
        if rel.is_empty() {
            PathBuf::from(base)
        } else {
            roots::join_path(base, rel).into()
        }
    };
    if base.is_file() {
        insert_found(out, root, rel, base, source);
    } else if base.is_dir() {
        walk_dir(root, &base, rel, out, source);
    }
}

fn add_raw(out: &mut Found, roots: &GameRoots, raw: &str, source: SaveSource) {
    if let Some((root, rel)) = resolve_location(raw, roots) {
        scan_location(out, roots, &root, &rel, source);
    }
}

fn scan_epic(env: &SavesEnv, game: &SavesGame, roots: &GameRoots, out: &mut Found) {
    let file = env.paths.legendary_config_dir().join("installed.json");
    let Ok(text) = fs::read_to_string(&file) else { return };
    let Ok(doc) = serde_json::from_str::<serde_json::Value>(&text) else { return };
    let Some(entry) = doc.get(&game.app_name) else { return };
    let Some(path) = entry.get("save_path").and_then(serde_json::Value::as_str).filter(|s| !s.trim().is_empty()) else { return };
    add_raw(out, roots, path, SaveSource::StoreExact);
}

fn scan_game_config(env: &SavesEnv, game: &SavesGame, roots: &GameRoots, out: &mut Found) {
    let settings = game_config::load_game(env.paths, &game.app_name, &roots.home);
    if let Some(serde_json::Value::String(path)) = settings.get("savesPath") {
        if !path.trim().is_empty() {
            add_raw(out, roots, path, SaveSource::StoreExact);
        }
    }
    if let Some(serde_json::Value::Array(list)) = settings.get("gogSaves") {
        for entry in list {
            if let Some(path) = entry.get("location").and_then(serde_json::Value::as_str).filter(|s| !s.trim().is_empty()) {
                add_raw(out, roots, path, SaveSource::StoreExact);
            }
        }
    }
}

/// Whether a Steam userdata file is client metadata rather than a save
/// (achievements, stats, configuration).
pub(crate) fn steam_userdata_noise(rel: &str) -> bool {
    let lower = rel.replace('\\', "/").to_ascii_lowercase();
    let name = lower.rsplit('/').next().unwrap_or("");
    if matches!(
        name,
        "achievements-steam.dat"
            | "sharedconfig.vdf"
            | "localconfig.vdf"
            | "remotecache.vdf"
            | "stats.dat"
            | "stats.bin"
            | "userdata.vdf"
            | "steam_appid.txt"
            | "steamcloudsupported.txt"
    ) {
        return true;
    }
    if name.starts_with("configset_") || name.starts_with("achievements") || name.starts_with("stats") {
        return true;
    }
    if lower.split('/').any(|c| matches!(c, "stats" | "achievements")) {
        return true;
    }
    if matches!(lower.rsplit('.').next(), Some("log" | "tmp" | "dmp" | "crash")) {
        return true;
    }
    name.ends_with(".vdf")
}

fn scan_steam(_env: &SavesEnv, game: &SavesGame, roots: &GameRoots, out: &mut Found) {
    let (Some(userdata), Some(id)) = (roots.userdata.as_deref(), game.steam_app_id.as_deref()) else { return };
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
        return;
    }
    let Ok(entries) = fs::read_dir(userdata) else { return };
    let mut accounts: Vec<fs::DirEntry> = entries.filter_map(Result::ok).collect();
    accounts.sort_by_key(|e| e.file_name());
    for account in accounts {
        if !account.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            continue;
        }
        let file = account.path().join(id).join("remotecache.vdf");
        let Ok(text) = fs::read_to_string(&file) else { continue };
        let Ok(vdf) = heronite_launch::vdf::Vdf::parse(&text) else {
            log::warn!("saves: ignoring unreadable Steam remotecache {}", file.display());
            continue;
        };
        let app = vdf.get(id).unwrap_or(&vdf);
        let account_name = account.file_name().to_string_lossy().into_owned();
        for (name, value) in app.entries() {
            let Some(root) = value.str_of("root") else { continue };
            let Some(rel) = normalize_rel(name) else { continue };
            match root.trim() {
                // Steam Cloud root 0: `userdata/<account>/<appid>/`.
                "0" => {
                    if steam_userdata_noise(&rel) {
                        continue;
                    }
                    let full_rel = format!("{account_name}/{id}/{rel}");
                    let full = Path::new(userdata).join(&full_rel);
                    if full.is_file() {
                        insert_found(out, "userdata", &full_rel, full, SaveSource::StoreExact);
                    }
                }
                // Steam Cloud root 1: the game's install folder.
                "1" => {
                    let Some(install) = roots.install.as_deref() else { continue };
                    let full = Path::new(install).join(&rel);
                    if full.is_file() {
                        insert_found(out, "install", &rel, full, SaveSource::StoreExact);
                    }
                }
                _ => {}
            }
        }
    }
}

/// Redirected Wine user folders (`Shell Folders` pointing outside the
/// prefix's standard `drive_c/users/<user>` tree, e.g. to another drive
/// mapped with `dosdevices`). Standard folders are covered by the default
/// user-folder scan, so only redirected ones are added here.
fn scan_wine_shell_folders(game: &SavesGame, roots: &GameRoots, out: &mut Found) {
    let Some(prefix) = roots.prefix.as_deref().map(Path::new) else { return };
    let Some(user) = roots::wine_user(prefix, None) else { return };
    let standard = prefix.join("drive_c").join("users").join(&user);
    let tokens = super::scan::game_tokens(game);
    for (_, dir) in wine::known_folders(prefix, &user) {
        if !dir.is_dir() || dir.starts_with(&standard) {
            continue;
        }
        let Some((root, rel)) = map_host_path(&dir, roots) else { continue };
        if roots.dedicated_prefix {
            walk_dir(&root, &dir, &rel, out, SaveSource::WineShell);
        } else if !tokens.is_empty() {
            walk_matching(&root, &dir, &rel, &tokens, 0, out, SaveSource::WineShell);
        }
    }
}

/// Adds every exact save location known for `game` to `out`.
pub fn scan_precise(env: &SavesEnv, game: &SavesGame, roots: &GameRoots, out: &mut Found) {
    scan_epic(env, game, roots, out);
    scan_game_config(env, game, roots, out);
    scan_steam(env, game, roots, out);
    scan_wine_shell_folders(game, roots, out);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roots(dir: &Path) -> GameRoots {
        GameRoots {
            prefix: Some(dir.join("prefix").to_string_lossy().into_owned()),
            install: Some(dir.join("install").to_string_lossy().into_owned()),
            userdata: Some(dir.join("userdata").to_string_lossy().into_owned()),
            home: dir.join("home").to_string_lossy().into_owned(),
            steam_app_id: Some("1749630".into()),
            dedicated_prefix: true,
            windows_game: true,
        }
    }

    #[test]
    fn maps_paths_into_roots_and_absolute() {
        let dir = tempfile::tempdir().unwrap();
        let r = roots(dir.path());
        let (root, rel) = resolve_location(&format!("{}/prefix/drive_c/users/steamuser/Documents/G", dir.path().display()), &r).unwrap();
        assert_eq!(root, "prefix");
        assert_eq!(rel, "drive_c/users/steamuser/Documents/G");
        let (root, rel) = resolve_location(&format!("{}/elsewhere/x.sav", dir.path().display()), &r).unwrap();
        assert_eq!(root, "absolute");
        assert!(rel.ends_with("/elsewhere/x.sav"));
    }

    #[test]
    fn reads_steam_remotecache_roots_and_filters_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let r = roots(dir.path());
        let ud = dir.path().join("userdata/237614787/1749630");
        fs::create_dir_all(ud.join("remote")).unwrap();
        fs::write(ud.join("achievements-steam.dat"), b"x").unwrap();
        fs::write(ud.join("remote/world.wld"), b"save").unwrap();
        let install = dir.path().join("install");
        fs::create_dir_all(install.join("Game_Data/Saves/0")).unwrap();
        fs::write(install.join("Game_Data/Saves/0/prefs.bin"), b"prefs").unwrap();
        let vdf = r#""1749630"
{
    "ChangeNumber" "0"
    "OSType" "0"
    "achievements-steam.dat"
    {
        "root" "0"
        "size" "1"
    }
    "remote/world.wld"
    {
        "root" "0"
        "size" "4"
    }
    "Game_Data/Saves/0/prefs.bin"
    {
        "root" "1"
        "size" "5"
    }
}
"#;
        fs::write(ud.join("remotecache.vdf"), vdf).unwrap();
        let paths = heronite_data::DataPaths::at(dir.path().join("data"));
        let probe = heronite_launch::SystemProbe;
        let env = SavesEnv::new(&paths, &probe);
        let game = SavesGame { app_name: "g".into(), title: "Game".into(), runner: "steam".into(), steam_app_id: Some("1749630".into()) };
        let mut out = Found::new();
        scan_steam(&env, &game, &r, &mut out);
        let keys: Vec<(&str, &str)> = out.keys().map(|(r, rel)| (r.as_str(), rel.as_str())).collect();
        assert!(keys.contains(&("userdata", "237614787/1749630/remote/world.wld")));
        assert!(keys.contains(&("install", "Game_Data/Saves/0/prefs.bin")));
        assert!(!keys.iter().any(|(_, rel)| rel.contains("achievements")));
    }

    #[test]
    fn reads_epic_save_path_and_game_config_locations() {
        let dir = tempfile::tempdir().unwrap();
        let r = roots(dir.path());
        let data = heronite_data::DataPaths::at(dir.path().join("data"));
        fs::create_dir_all(data.legendary_config_dir()).unwrap();
        let save_dir = dir.path().join("prefix/drive_c/save");
        fs::create_dir_all(&save_dir).unwrap();
        fs::write(save_dir.join("a.sav"), b"a").unwrap();
        fs::write(
            data.legendary_config_dir().join("installed.json"),
            serde_json::json!({ "epicgame": { "save_path": format!("{}/prefix/drive_c/save", dir.path().display()) } }).to_string(),
        )
        .unwrap();
        let gog_dir = dir.path().join("prefix/drive_c/gog");
        fs::create_dir_all(&gog_dir).unwrap();
        fs::write(gog_dir.join("b.sav"), b"b").unwrap();
        let cfg = serde_json::json!({ "goggame": { "gogSaves": [{"name": "__default", "location": format!("{}/prefix/drive_c/gog", dir.path().display())}], "savesPath": "" } });
        fs::create_dir_all(data.games_config_dir()).unwrap();
        fs::write(data.game_config("goggame"), cfg.to_string()).unwrap();
        let probe = heronite_launch::SystemProbe;
        let env = SavesEnv::new(&data, &probe);
        let mut out = Found::new();
        let game = SavesGame { app_name: "epicgame".into(), title: "Epic".into(), runner: "legendary".into(), steam_app_id: None };
        scan_epic(&env, &game, &r, &mut out);
        assert!(out.contains_key(&("prefix".to_string(), "drive_c/save/a.sav".into())));
        let game = SavesGame { app_name: "goggame".into(), title: "Gog".into(), runner: "gog".into(), steam_app_id: None };
        scan_game_config(&env, &game, &r, &mut out);
        assert!(out.contains_key(&("prefix".to_string(), "drive_c/gog/b.sav".into())));
        assert_eq!(out.values().next().map(|(_, s)| *s), Some(SaveSource::StoreExact));
    }
}
