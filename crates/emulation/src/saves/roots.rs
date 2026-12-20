//! Where a game's saves, prefix, install folder, Steam userdata and backup
//! folder are on this machine.

use std::fs;
use std::path::{Path, PathBuf};

use heronite_data::models::{LocalMetaFile, SavesPath, SavesSettings, SideloadLibraryFile};
use heronite_data::{json_store, DataPaths};
use heronite_launch::probe::Probe;
use heronite_launch::settings::{load_game_settings, GlobalSettings};
use heronite_launch::steam::SteamLocator;

use super::backup::SavesGame;
use super::yaml;
use super::SavesEnv;

/// Folder of the new engine under the app's data folder when nothing else is
/// configured (`<data>/saves`).
pub const DEFAULT_BACKUP_DIR: &str = "saves";

/// `~/x` -> `<home>/x`; empty stays `None`.
pub fn expand_home(value: &str, home: &str) -> Option<String> {
    let p = value.trim();
    if p.is_empty() {
        return None;
    }
    Some(yaml::expand_home(p, home))
}

/// `~/.config/ludusavi/config.yaml` (or under `XDG_CONFIG_HOME`).
pub fn ludusavi_config_path(home: &str) -> Option<PathBuf> {
    let base = match std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        Some(xdg) => PathBuf::from(xdg),
        None if !home.trim().is_empty() => PathBuf::from(home).join(".config"),
        None => return None,
    };
    Some(base.join("ludusavi").join("config.yaml"))
}

/// The backup folder the old Ludusavi config names (`backup.path`), read
/// only when this engine has no `backupPath` of its own.
pub fn legacy_ludusavi_backup_path(home: &str) -> Option<PathBuf> {
    let cfg = ludusavi_config_path(home)?;
    let text = fs::read_to_string(cfg).ok()?;
    let path = yaml::yaml_get(&text, &["backup", "path"])?;
    expand_home(&path, home).map(PathBuf::from)
}

/// Where new backups go: `saves.backupPath` when set, else the old Ludusavi
/// config's `backup.path`, else `<data root>/saves`.
pub fn backup_root(paths: &DataPaths, cfg: &SavesSettings, home: &str) -> PathBuf {
    if let Some(p) = expand_home(&cfg.backup_path, home) {
        return PathBuf::from(p);
    }
    if let Some(p) = legacy_ludusavi_backup_path(home) {
        return p;
    }
    paths.root.join(DEFAULT_BACKUP_DIR)
}

/// The absolute roots a game's save locations are resolved against.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GameRoots {
    /// The Wine/Proton prefix holding `drive_c` (`.../pfx` or the prefix).
    pub prefix: Option<String>,
    /// The game's install folder.
    pub install: Option<String>,
    /// Steam's `userdata` folder (the one holding account folders).
    pub userdata: Option<String>,
    /// The user's home folder.
    pub home: String,
    /// The Steam app id when the game has one.
    pub steam_app_id: Option<String>,
    /// The prefix belongs to this game alone (Steam compatdata or a custom
    /// per-game prefix), not the shared default prefix.
    pub dedicated_prefix: bool,
    /// The game runs as a Windows game (Wine/Proton).
    pub windows_game: bool,
}

/// The prefix itself or its `pfx` child, whichever has `drive_c`.
pub fn wine_prefix_for(prefix: &str, probe: &dyn Probe) -> Option<String> {
    let p = prefix.trim();
    if p.is_empty() {
        return None;
    }
    if probe.exists(&join_path(p, "drive_c")) {
        return Some(p.to_string());
    }
    let pfx = join_path(p, "pfx");
    probe.exists(&join_path(&pfx, "drive_c")).then_some(pfx)
}

pub fn join_path(a: &str, b: &str) -> String {
    if a.is_empty() {
        return b.to_string();
    }
    if b.is_empty() {
        return a.to_string();
    }
    let a = a.trim_end_matches(['/', '\\']);
    let b = b.trim_start_matches(['/', '\\']);
    if cfg!(windows) {
        Path::new(a).join(b).to_string_lossy().into_owned()
    } else {
        format!("{a}/{b}")
    }
}

fn abs_or_none(value: Option<&str>, home: &str) -> Option<String> {
    let v = value?.trim();
    if v.is_empty() {
        return None;
    }
    let expanded = yaml::expand_home(v, home);
    let p = Path::new(&expanded);
    p.is_absolute().then_some(expanded)
}

/// The install folder kept in the sideload library / overlay meta.
fn sideload_library_game(paths: &DataPaths, game: &SavesGame) -> Option<heronite_data::models::GameInfo> {
    let file: SideloadLibraryFile = json_store::read(&paths.sideload_library()).ok()?;
    file.games.into_iter().find(|g| g.app_name == game.app_name && (g.runner == game.runner || g.runner.is_empty()))
}

fn windows_like_install(paths: &DataPaths, game: &SavesGame, half: Option<&heronite_data::models::GameInfo>) -> bool {
    if let Some(g) = half {
        if g.install.platform.as_deref().is_some_and(|p| p.eq_ignore_ascii_case("windows")) {
            return true;
        }
        if g.install.executable.as_deref().is_some_and(|e| e.to_ascii_lowercase().ends_with(".exe")) {
            return true;
        }
    }
    let metas: LocalMetaFile = json_store::read(&paths.local_meta()).unwrap_or_default();
    metas.games.get(&game.app_name).is_some_and(|m| m.windows_executable.is_some() || m.windows_install_directory.is_some())
}

/// The install folder legendary records in `installed.json` for an Epic
/// game. Older versions leave it out of the library entry.
fn legendary_install_path(paths: &DataPaths, game: &SavesGame, home: &str) -> Option<String> {
    if game.runner != "legendary" {
        return None;
    }
    let doc = json_store::read_value(&paths.legendary_config_dir().join("installed.json")).ok()?;
    let path = doc.get(game.app_name.as_str())?.get("install_path")?.as_str()?;
    abs_or_none(Some(path), home)
}

/// Resolves a game's roots from its metadata, Steam and Wine setup.
pub fn game_roots(env: &SavesEnv, game: &SavesGame) -> GameRoots {
    let home = env.probe.home();
    let global = GlobalSettings::load(env.paths);
    let metas: LocalMetaFile = json_store::read(&env.paths.local_meta()).unwrap_or_default();
    let meta = metas.games.get(&game.app_name);
    let sideload = sideload_library_game(env.paths, game);

    let steam_app_id = game
        .steam_app_id
        .clone()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| meta.and_then(|m| m.steam_app_id.clone()).filter(|s| !s.trim().is_empty()))
        .map(|s| s.trim().to_owned());

    let mut roots = GameRoots { home: home.clone(), steam_app_id: steam_app_id.clone(), ..Default::default() };

    let locator = SteamLocator::detect(&global, env.probe);
    if let Some(id) = steam_app_id.as_deref().filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())) {
        roots.install = locator.install_dir(id).map(|p| p.to_string_lossy().into_owned());
        roots.userdata = locator.userdata_dir(id).map(|p| p.to_string_lossy().into_owned());
        for lib in locator.library_roots() {
            let pfx = lib.join("steamapps").join("compatdata").join(id).join("pfx");
            if pfx.join("drive_c").is_dir() {
                roots.prefix = Some(pfx.to_string_lossy().into_owned());
                roots.dedicated_prefix = true;
                break;
            }
        }
    }

    if roots.install.is_none() {
        if let Some(p) = sideload
            .as_ref()
            .and_then(|g| abs_or_none(g.install.install_path.as_deref(), &home).or_else(|| abs_or_none(g.folder_name.as_deref(), &home)))
        {
            roots.install = Some(p);
        } else if let Some(p) = sideload
            .as_ref()
            .and_then(|g| abs_or_none(g.install.executable.as_deref(), &home))
            .and_then(|e| Path::new(&e).parent().map(|p| p.to_string_lossy().into_owned()))
        {
            roots.install = Some(p);
        } else if let Some(p) = meta.and_then(|m| abs_or_none(m.windows_install_directory.as_deref(), &home)) {
            roots.install = Some(p);
        } else if let Some(p) = legendary_install_path(env.paths, game, &home) {
            roots.install = Some(p);
        }
    }

    if roots.prefix.is_none() {
        let settings = load_game_settings(env.paths, &game.app_name, &global, env.probe);
        if let Some(p) = wine_prefix_for(&settings.wine_prefix, env.probe) {
            let default_shared = format!("{}/default", heronite_data::game_config::default_wine_prefix_dir(&home));
            let shared = heronite_data::game_config::shared_wine_prefix(&home);
            let norm = |s: &str| s.trim_end_matches(['/', '\\']).to_string();
            let is_shared = norm(&p) == norm(&default_shared) || norm(&p) == norm(&shared);
            roots.dedicated_prefix = !is_shared;
            roots.prefix = Some(p);
        }
    }

    roots.windows_game = roots.prefix.is_some() || windows_like_install(env.paths, game, sideload.as_ref());
    roots
}

/// The base folder of a root kind for this game, when the root exists.
pub fn root_base<'a>(kind: &str, roots: &'a GameRoots) -> Option<&'a str> {
    match kind.trim().to_ascii_lowercase().as_str() {
        "prefix" => roots.prefix.as_deref(),
        "install" => roots.install.as_deref(),
        "userdata" => roots.userdata.as_deref(),
        "home" => (!roots.home.is_empty()).then_some(roots.home.as_str()),
        _ => None,
    }
}

/// Resolves one configured save location.
pub fn resolve_saves_path(entry: &SavesPath, roots: &GameRoots) -> Option<PathBuf> {
    let root = entry.root.trim().to_ascii_lowercase();
    let path = entry.path.trim();
    if root == "absolute" {
        let expanded = yaml::expand_home(path, &roots.home);
        return (!expanded.is_empty()).then(|| PathBuf::from(expanded));
    }
    let base = root_base(&root, roots)?;
    if path.is_empty() {
        Some(PathBuf::from(base))
    } else {
        Some(PathBuf::from(join_path(base, path)))
    }
}

/// The Wine user folder in a prefix (`Public` is shared): `steamuser` when
/// there (Proton), the only one, the login name, then the first by name.
pub fn wine_user(prefix: &Path, login: Option<&str>) -> Option<String> {
    let mut users: Vec<String> = fs::read_dir(prefix.join("drive_c/users"))
        .ok()?
        .filter_map(Result::ok)
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n != "Public" && n != "Default")
        .collect();
    users.sort();
    if users.iter().any(|u| u == "steamuser") {
        return Some("steamuser".into());
    }
    if users.len() == 1 {
        return users.pop();
    }
    if let Some(login) = login.filter(|l| users.iter().any(|u| u == l)) {
        return Some(login.to_string());
    }
    users.into_iter().next()
}

#[allow(dead_code)]
pub fn paths_same(a: &Path, b: &Path) -> bool {
    if cfg!(windows) {
        let norm = |p: &Path| p.to_string_lossy().replace('\\', "/").trim_end_matches('/').to_ascii_lowercase();
        norm(a) == norm(b)
    } else {
        let norm = |p: &Path| p.to_string_lossy().trim_end_matches('/').to_string();
        norm(a) == norm(b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legendary_install_path_comes_from_installed_json() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        let install = dir.path().join("FIST");
        fs::create_dir_all(&install).unwrap();
        fs::create_dir_all(paths.legendary_config_dir()).unwrap();
        fs::write(
            paths.legendary_config_dir().join("installed.json"),
            serde_json::json!({
                "bf4808": {
                    "install_path": install.to_string_lossy().into_owned(),
                    "executable": "ZingangGame.exe",
                    "save_path": null
                }
            })
            .to_string(),
        )
        .unwrap();
        let probe = heronite_launch::SystemProbe;
        let env = SavesEnv::new(&paths, &probe);
        let game = SavesGame { app_name: "bf4808".into(), title: "F.I.S.T.".into(), runner: "legendary".into(), steam_app_id: None };
        let roots = game_roots(&env, &game);
        let expected = install.to_string_lossy().into_owned();
        assert_eq!(roots.install.as_deref(), Some(expected.as_str()));
    }
}
