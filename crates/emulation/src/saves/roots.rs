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

/// Shared folders inside a prefix that games still write saves into
/// (CODEX/Steam-emulator layouts use `users/Public/Documents/...`, some
/// installers use `ProgramData`). They are not user profiles: only collect
/// them when the writer is known (a dedicated prefix, or during this game's
/// session).
pub const PREFIX_SHARED_DIRS: &[&str] = &["drive_c/users/Public", "drive_c/ProgramData"];

/// The existing shared folders of a prefix as `(prefix-relative, host path)`.
pub fn prefix_shared_dirs(prefix: &Path) -> Vec<(&'static str, PathBuf)> {
    PREFIX_SHARED_DIRS
        .iter()
        .filter_map(|rel| {
            let path = prefix.join(rel);
            path.is_dir().then_some((*rel, path))
        })
        .collect()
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
    use heronite_data::models::{GameInfo, InstallInfo, LocalGameMeta};
    use heronite_launch::probe::FakeProbe;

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

    fn fake_probe(home: &Path) -> FakeProbe {
        FakeProbe::new(&home.to_string_lossy())
    }

    fn data(dir: &tempfile::TempDir) -> (DataPaths, PathBuf) {
        let home = dir.path().join("home");
        fs::create_dir_all(&home).unwrap();
        (DataPaths::at(dir.path().join("data")), home)
    }

    fn game(app_name: &str, runner: &str) -> SavesGame {
        SavesGame { app_name: app_name.into(), title: "Game".into(), runner: runner.into(), steam_app_id: None }
    }

    #[test]
    fn expand_home_and_join_path_normalize_tildes_and_separators() {
        assert_eq!(expand_home("", "/home/u"), None);
        assert_eq!(expand_home("   ", "/home/u"), None);
        assert_eq!(expand_home("~/saves", "/home/u"), Some("/home/u/saves".into()));
        assert_eq!(expand_home("  ~/saves  ", "/home/u/"), Some("/home/u/saves".into()));
        assert_eq!(expand_home("~", "/home/u"), Some("/home/u".into()));
        assert_eq!(expand_home("~other/x", "/home/u"), Some("~other/x".into()));
        assert_eq!(expand_home("/abs/x", "/home/u"), Some("/abs/x".into()));

        assert_eq!(join_path("", "b"), "b");
        assert_eq!(join_path("a", ""), "a");
        assert_eq!(join_path("", ""), "");
        assert_eq!(PathBuf::from(join_path("a/", "/b")), Path::new("a").join("b"));
        assert_eq!(PathBuf::from(join_path("a\\", "\\b")), Path::new("a").join("b"));
        assert_eq!(PathBuf::from(join_path("a", "b/c")), Path::new("a").join("b/c"));

        let (home, abs) = if cfg!(windows) { (r"C:\home\u", r"C:\abs\x") } else { ("/home/u", "/abs/x") };
        assert_eq!(abs_or_none(Some("~/x"), home), Some(format!("{home}/x")));
        assert_eq!(abs_or_none(Some(&format!("  {abs} ")), home), Some(abs.into()));
        assert_eq!(abs_or_none(Some("relative/x"), home), None);
        assert_eq!(abs_or_none(Some(""), home), None);
        assert_eq!(abs_or_none(None, home), None);
    }

    #[test]
    fn wine_prefix_for_accepts_the_prefix_or_a_pfx_child() {
        let (pfx, nested, both_root) = if cfg!(windows) { (r"C:\pfx", r"C:\nested", r"C:\both") } else { ("/pfx", "/nested", "/both") };
        let probe = FakeProbe::new("/h").with_path(&join_path(pfx, "drive_c")).with_path(&join_path(&join_path(nested, "pfx"), "drive_c"));
        assert_eq!(wine_prefix_for(pfx, &probe), Some(pfx.into()));
        assert_eq!(wine_prefix_for(&format!(" {pfx} "), &probe), Some(pfx.into()));
        assert_eq!(wine_prefix_for(nested, &probe), Some(join_path(nested, "pfx")));
        assert_eq!(wine_prefix_for("/missing", &probe), None);
        assert_eq!(wine_prefix_for("", &probe), None);
        assert_eq!(wine_prefix_for("   ", &probe), None);

        let both =
            FakeProbe::new("/h").with_path(&join_path(both_root, "drive_c")).with_path(&join_path(&join_path(both_root, "pfx"), "drive_c"));
        assert_eq!(wine_prefix_for(both_root, &both), Some(both_root.into()), "the prefix itself wins over its pfx child");
    }

    #[test]
    fn backup_root_uses_the_configured_backup_path() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        let tilde = SavesSettings { backup_path: "~/my-backups".into(), ..Default::default() };
        assert_eq!(backup_root(&paths, &tilde, "/home/u"), PathBuf::from("/home/u/my-backups"));
        let absolute = SavesSettings { backup_path: "/mnt/backups".into(), ..Default::default() };
        assert_eq!(backup_root(&paths, &absolute, "/home/u"), PathBuf::from("/mnt/backups"));
    }

    #[test]
    fn ludusavi_config_path_uses_xdg_when_set_and_otherwise_home() {
        let xdg = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty());
        let home = "/home/someone";
        match xdg {
            Some(xdg) => {
                let expected = Some(PathBuf::from(&xdg).join("ludusavi/config.yaml"));
                assert_eq!(ludusavi_config_path(home), expected);
                assert_eq!(ludusavi_config_path(""), expected);
            }
            None => {
                assert_eq!(ludusavi_config_path(home), Some(PathBuf::from(home).join(".config/ludusavi/config.yaml")));
                assert_eq!(ludusavi_config_path("  "), None);
            }
        }
    }

    #[test]
    fn root_base_and_resolve_saves_path_handle_every_root_kind() {
        let roots = GameRoots {
            prefix: Some("/pfx".into()),
            install: Some("/games/G".into()),
            userdata: Some("/steam/userdata".into()),
            home: "/home/u".into(),
            ..Default::default()
        };
        assert_eq!(root_base("PREFIX", &roots), Some("/pfx"));
        assert_eq!(root_base(" install ", &roots), Some("/games/G"));
        assert_eq!(root_base("userdata", &roots), Some("/steam/userdata"));
        assert_eq!(root_base("home", &roots), Some("/home/u"));
        assert_eq!(root_base("absolute", &roots), None);
        assert_eq!(root_base("other", &roots), None);

        let entry = |root: &str, path: &str| SavesPath { root: root.into(), path: path.into(), extra: Default::default() };
        assert_eq!(resolve_saves_path(&entry("prefix", "drive_c/users/x"), &roots), Some(PathBuf::from("/pfx").join("drive_c/users/x")));
        assert_eq!(resolve_saves_path(&entry(" INSTALL ", "/saves"), &roots), Some(PathBuf::from("/games/G").join("saves")));
        assert_eq!(resolve_saves_path(&entry("userdata", ""), &roots), Some(PathBuf::from("/steam/userdata")));
        assert_eq!(resolve_saves_path(&entry("prefix", ""), &roots), Some(PathBuf::from("/pfx")));
        assert_eq!(resolve_saves_path(&entry("home", "saves"), &roots), Some(PathBuf::from("/home/u/saves")));
        assert_eq!(resolve_saves_path(&entry("absolute", "~/abs/saves"), &roots), Some(PathBuf::from("/home/u/abs/saves")));
        assert_eq!(resolve_saves_path(&entry("absolute", "/abs/saves"), &roots), Some(PathBuf::from("/abs/saves")));
        assert_eq!(resolve_saves_path(&entry("absolute", ""), &roots), None);
        assert_eq!(resolve_saves_path(&entry("absolute", "   "), &roots), None);
        assert_eq!(resolve_saves_path(&entry("unknown", "x"), &roots), None);

        let no_prefix = GameRoots { home: "/home/u".into(), ..Default::default() };
        assert_eq!(resolve_saves_path(&entry("prefix", "x"), &no_prefix), None);
        assert_eq!(resolve_saves_path(&entry("home", "x"), &no_prefix), Some(PathBuf::from("/home/u/x")));
        let no_home = GameRoots::default();
        assert_eq!(root_base("home", &no_home), None);
        assert_eq!(resolve_saves_path(&entry("home", "x"), &no_home), None);
    }

    #[test]
    fn wine_user_skips_shared_users_and_prefers_steamuser_then_login() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing");
        assert_eq!(wine_user(&missing, Some("alice")), None);

        let prefix = dir.path().join("pfx");
        let users = prefix.join("drive_c/users");
        fs::create_dir_all(users.join("Public")).unwrap();
        fs::create_dir_all(users.join("Default")).unwrap();
        fs::write(users.join("fileuser"), b"not a folder").unwrap();
        assert_eq!(wine_user(&prefix, None), None);

        fs::create_dir_all(users.join("zoe")).unwrap();
        fs::create_dir_all(users.join("alice")).unwrap();
        assert_eq!(wine_user(&prefix, None), Some("alice".into()), "first by name when no steamuser/login matches");
        assert_eq!(wine_user(&prefix, Some("zoe")), Some("zoe".into()));
        assert_eq!(wine_user(&prefix, Some("missing")), Some("alice".into()));
        fs::create_dir_all(users.join("steamuser")).unwrap();
        assert_eq!(wine_user(&prefix, Some("zoe")), Some("steamuser".into()), "steamuser wins even with a matching login");

        let single = dir.path().join("single");
        fs::create_dir_all(single.join("drive_c/users/Public")).unwrap();
        fs::create_dir_all(single.join("drive_c/users/bob")).unwrap();
        assert_eq!(wine_user(&single, Some("alice")), Some("bob".into()), "a single user wins over the login name");
    }

    #[test]
    fn paths_same_ignores_trailing_separators() {
        assert!(paths_same(Path::new("/a/b/"), Path::new("/a/b")));
        assert!(paths_same(Path::new("/a/b"), Path::new("/a/b/")));
        assert!(!paths_same(Path::new("/a/b"), Path::new("/a/c")));
    }

    #[test]
    fn game_roots_reads_local_meta_for_install_features_and_steam_id() {
        let dir = tempfile::tempdir().unwrap();
        let (paths, home) = data(&dir);
        let home_str = home.to_string_lossy().into_owned();
        let mut meta = LocalMetaFile::default();
        meta.games.insert(
            "g".into(),
            LocalGameMeta {
                app_name: "g".into(),
                runner: "sideload".into(),
                steam_app_id: Some(" 123 ".into()),
                windows_install_directory: Some("~/win/Game".into()),
                windows_executable: Some("~/win/Game/game.exe".into()),
                ..Default::default()
            },
        );
        json_store::write(&paths.local_meta(), &meta).unwrap();
        let probe = fake_probe(&home);
        let env = SavesEnv::new(&paths, &probe);
        let roots = game_roots(&env, &game("g", "sideload"));
        assert_eq!(roots.home, home_str);
        assert_eq!(roots.steam_app_id.as_deref(), Some("123"));
        assert_eq!(roots.install.as_deref(), Some(format!("{home_str}/win/Game").as_str()));
        assert_eq!(roots.prefix, None);
        assert_eq!(roots.userdata, None);
        assert!(!roots.dedicated_prefix);
        assert!(roots.windows_game, "a Windows install folder makes it a Windows game");
    }

    #[test]
    fn game_roots_install_comes_from_sideload_library_entries() {
        let dir = tempfile::tempdir().unwrap();
        let (paths, home) = data(&dir);
        let home_str = home.to_string_lossy().into_owned();
        let write_lib = |install: InstallInfo, folder_name: Option<&str>, runner: &str| {
            let lib = SideloadLibraryFile {
                games: vec![GameInfo {
                    runner: runner.into(),
                    app_name: "sg".into(),
                    title: "SG".into(),
                    folder_name: folder_name.map(str::to_string),
                    install,
                    ..Default::default()
                }],
                ..Default::default()
            };
            json_store::write(&paths.sideload_library(), &lib).unwrap();
        };
        let probe = fake_probe(&home);
        let env = SavesEnv::new(&paths, &probe);

        write_lib(
            InstallInfo {
                install_path: Some("~/games/SG".into()),
                platform: Some("windows".into()),
                executable: Some("~/ignored/x.exe".into()),
                ..Default::default()
            },
            None,
            "sideload",
        );
        let roots = game_roots(&env, &game("sg", "sideload"));
        assert_eq!(roots.install.as_deref(), Some(format!("{home_str}/games/SG").as_str()));
        assert!(roots.windows_game);
        assert_eq!(roots.prefix, None);

        write_lib(InstallInfo::default(), Some("~/games/Folder"), "sideload");
        let roots = game_roots(&env, &game("sg", "sideload"));
        assert_eq!(roots.install.as_deref(), Some(format!("{home_str}/games/Folder").as_str()));
        assert!(!roots.windows_game);

        write_lib(InstallInfo { executable: Some("~/games/Bin/run.exe".into()), ..Default::default() }, None, "sideload");
        let roots = game_roots(&env, &game("sg", "sideload"));
        assert_eq!(roots.install.as_deref(), Some(format!("{home_str}/games/Bin").as_str()));
        assert!(roots.windows_game, "a .exe executable marks it as a Windows game");

        write_lib(InstallInfo { install_path: Some("~/games/SG".into()), ..Default::default() }, None, "steam");
        let roots = game_roots(&env, &game("sg", "sideload"));
        assert_eq!(roots.install, None, "a library entry of another runner is ignored");
        assert!(!roots.windows_game);
    }

    #[test]
    fn game_roots_prefix_and_dedicated_flag_follow_the_game_config() {
        let dir = tempfile::tempdir().unwrap();
        let (paths, home) = data(&dir);
        let home_str = home.to_string_lossy().into_owned();
        let game = game("g", "sideload");
        let set_prefix = |prefix: &str| {
            json_store::write(&paths.game_config("g"), &serde_json::json!({ "g": { "winePrefix": prefix } })).unwrap();
        };

        let probe = fake_probe(&home);
        let env = SavesEnv::new(&paths, &probe);
        let roots = game_roots(&env, &game);
        assert_eq!(roots.prefix, None, "no drive_c anywhere means no prefix");
        assert!(!roots.dedicated_prefix);
        assert!(!roots.windows_game);

        set_prefix("~/wine/custom");
        let custom = format!("{home_str}/wine/custom");
        let probe = fake_probe(&home).with_path(&join_path(&custom, "drive_c"));
        let roots = game_roots(&SavesEnv::new(&paths, &probe), &game);
        assert_eq!(roots.prefix.as_deref(), Some(custom.as_str()));
        assert!(roots.dedicated_prefix);
        assert!(roots.windows_game);

        set_prefix("~/wine/nested");
        let nested = format!("{home_str}/wine/nested");
        let nested_pfx = join_path(&nested, "pfx");
        let probe = fake_probe(&home).with_path(&join_path(&nested_pfx, "drive_c"));
        let roots = game_roots(&SavesEnv::new(&paths, &probe), &game);
        assert_eq!(roots.prefix.as_deref(), Some(nested_pfx.as_str()));
        assert!(roots.dedicated_prefix);

        let shared = heronite_data::game_config::shared_wine_prefix(&home_str);
        set_prefix(&shared);
        let probe = fake_probe(&home).with_path(&join_path(&shared, "drive_c"));
        let roots = game_roots(&SavesEnv::new(&paths, &probe), &game);
        assert_eq!(roots.prefix.as_deref(), Some(shared.as_str()));
        assert!(!roots.dedicated_prefix, "the shared prefix is not dedicated to one game");

        fs::remove_file(paths.game_config("g")).unwrap();
        let default = format!("{}/Games/Heronite/Prefixes/default", home_str);
        let probe = fake_probe(&home).with_path(&join_path(&default, "drive_c"));
        let roots = game_roots(&SavesEnv::new(&paths, &probe), &game);
        assert_eq!(roots.prefix.as_deref(), Some(default.as_str()));
        assert!(!roots.dedicated_prefix, "the default shared prefix is not dedicated");
    }

    #[test]
    fn game_roots_steam_app_finds_install_userdata_and_dedicated_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let (paths, home) = data(&dir);
        let steam = home.join(".steam/steam");
        fs::create_dir_all(steam.join("config")).unwrap();
        fs::create_dir_all(steam.join("steamapps/common/MyGame")).unwrap();
        fs::create_dir_all(steam.join("steamapps/compatdata/1234/pfx/drive_c")).unwrap();
        fs::create_dir_all(steam.join("userdata/111/1234")).unwrap();
        fs::write(
            steam.join("steamapps/appmanifest_1234.acf"),
            "\"AppState\"\n{\n\t\"appid\"\t\t\"1234\"\n\t\"name\"\t\t\"My Game\"\n\t\"StateFlags\"\t\t\"4\"\n\t\"installdir\"\t\t\"MyGame\"\n}\n",
        )
        .unwrap();
        let home_str = home.to_string_lossy().into_owned();
        let probe = fake_probe(&home).with_steam_roots(vec![steam.clone()]).with_path(&steam.join("config").to_string_lossy());
        let mut game = game("g", "steam");
        game.steam_app_id = Some("1234".into());
        let roots = game_roots(&SavesEnv::new(&paths, &probe), &game);
        assert_eq!(roots.steam_app_id.as_deref(), Some("1234"));
        let install_dir = steam.join("steamapps").join("common").join("MyGame");
        assert_eq!(roots.install.as_deref(), Some(install_dir.to_string_lossy().as_ref()));
        assert_eq!(roots.userdata.as_deref(), Some(steam.join("userdata").to_string_lossy().as_ref()));
        let pfx = steam.join("steamapps").join("compatdata").join("1234").join("pfx");
        assert_eq!(roots.prefix.as_deref(), Some(pfx.to_string_lossy().as_ref()));
        assert!(roots.dedicated_prefix, "Steam's compatdata prefix belongs to this game");
        assert!(roots.windows_game);
        assert_eq!(roots.home, home_str);
    }

    #[test]
    fn game_roots_steam_app_id_prefers_the_game_then_meta_and_needs_digits() {
        let dir = tempfile::tempdir().unwrap();
        let (paths, home) = data(&dir);
        let mut meta = LocalMetaFile::default();
        meta.games.insert(
            "g".into(),
            LocalGameMeta { app_name: "g".into(), runner: "sideload".into(), steam_app_id: Some(" 42 ".into()), ..Default::default() },
        );
        json_store::write(&paths.local_meta(), &meta).unwrap();
        let probe = fake_probe(&home);
        let env = SavesEnv::new(&paths, &probe);

        let roots = game_roots(&env, &game("g", "sideload"));
        assert_eq!(roots.steam_app_id.as_deref(), Some("42"));
        assert_eq!(roots.install, None);
        assert_eq!(roots.userdata, None);
        assert_eq!(roots.prefix, None);
        assert!(!roots.windows_game);

        let mut override_game = game("g", "sideload");
        override_game.steam_app_id = Some(" 99 ".into());
        let roots = game_roots(&env, &override_game);
        assert_eq!(roots.steam_app_id.as_deref(), Some("99"), "the game's own id wins over meta");

        let mut garbage = game("g", "sideload");
        garbage.steam_app_id = Some("not-a-number".into());
        let roots = game_roots(&env, &garbage);
        assert_eq!(roots.steam_app_id.as_deref(), Some("not-a-number"));
        assert_eq!(roots.install, None, "a non-numeric id cannot name a Steam folder");
        assert_eq!(roots.userdata, None);
        assert_eq!(roots.prefix, None);
        assert!(!roots.windows_game);
    }

    #[test]
    fn legendary_install_path_needs_the_runner_and_an_absolute_path() {
        let dir = tempfile::tempdir().unwrap();
        let (paths, home) = data(&dir);
        let install = dir.path().join("FIST");
        fs::create_dir_all(&install).unwrap();
        fs::create_dir_all(paths.legendary_config_dir()).unwrap();
        fs::write(
            paths.legendary_config_dir().join("installed.json"),
            serde_json::json!({
                "bf4808": { "install_path": install.to_string_lossy().into_owned(), "executable": "g.exe", "save_path": null },
                "rel1": { "install_path": "relative/dir", "executable": "g.exe", "save_path": null }
            })
            .to_string(),
        )
        .unwrap();
        let probe = fake_probe(&home);
        let env = SavesEnv::new(&paths, &probe);

        let roots = game_roots(&env, &game("bf4808", "sideload"));
        assert_eq!(roots.install, None, "legendary's installed.json only applies to legendary games");
        assert!(!roots.windows_game);

        let roots = game_roots(&env, &game("rel1", "legendary"));
        assert_eq!(roots.install, None, "a relative install path is ignored");

        let roots = game_roots(&env, &game("bf4808", "legendary"));
        assert_eq!(roots.install.as_deref(), Some(install.to_string_lossy().as_ref()));
    }
}
