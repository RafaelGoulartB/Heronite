//! Where a game's saves, prefix, install folder, Steam userdata and backup
//! folder are on this machine.

use std::fs;
use std::path::{Path, PathBuf};

use crate::config::{SavesPath, SavesSettings};
use crate::host::{SavesHost, SideloadInfo};

use super::backup::SavesGame;
use super::yaml;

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
pub fn backup_root(data_root: &Path, cfg: &SavesSettings, home: &str) -> PathBuf {
    if let Some(p) = expand_home(&cfg.backup_path, home) {
        return PathBuf::from(p);
    }
    if let Some(p) = legacy_ludusavi_backup_path(home) {
        return p;
    }
    data_root.join(DEFAULT_BACKUP_DIR)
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
pub fn wine_prefix_for(prefix: &str, host: &dyn SavesHost) -> Option<String> {
    let p = prefix.trim();
    if p.is_empty() {
        return None;
    }
    if host.exists(&join_path(p, "drive_c")) {
        return Some(p.to_string());
    }
    let pfx = join_path(p, "pfx");
    host.exists(&join_path(&pfx, "drive_c")).then_some(pfx)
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

fn windows_like_install(meta: &crate::host::LocalMetaInfo, half: Option<&SideloadInfo>) -> bool {
    if let Some(g) = half {
        if g.platform.as_deref().is_some_and(|p| p.eq_ignore_ascii_case("windows")) {
            return true;
        }
        if g.executable.as_deref().is_some_and(|e| e.to_ascii_lowercase().ends_with(".exe")) {
            return true;
        }
    }
    meta.windows_executable.is_some() || meta.windows_install_directory.is_some()
}

/// Resolves a game's roots from its metadata, Steam and Wine setup.
pub fn game_roots(host: &dyn SavesHost, game: &SavesGame) -> GameRoots {
    let home = host.home();
    let meta = host.local_meta(&game.app_name);
    let sideload = host.sideload(game);

    let steam_app_id = game
        .steam_app_id
        .clone()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| meta.steam_app_id.clone().filter(|s| !s.trim().is_empty()))
        .map(|s| s.trim().to_owned());

    let mut roots = GameRoots { home: home.clone(), steam_app_id: steam_app_id.clone(), ..Default::default() };

    if let Some(id) = steam_app_id.as_deref().filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())) {
        let data = host.steam_data(id);
        roots.install = data.install;
        roots.userdata = data.userdata;
        for lib in data.library_roots {
            let pfx = Path::new(&lib).join("steamapps").join("compatdata").join(id).join("pfx");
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
            .and_then(|g| abs_or_none(g.install_path.as_deref(), &home).or_else(|| abs_or_none(g.folder_name.as_deref(), &home)))
        {
            roots.install = Some(p);
        } else if let Some(p) = sideload
            .as_ref()
            .and_then(|g| abs_or_none(g.executable.as_deref(), &home))
            .and_then(|e| Path::new(&e).parent().map(|p| p.to_string_lossy().into_owned()))
        {
            roots.install = Some(p);
        } else if let Some(p) = abs_or_none(meta.windows_install_directory.as_deref(), &home) {
            roots.install = Some(p);
        } else if let Some(p) = host.legendary_install_path(game).and_then(|raw| abs_or_none(Some(&raw), &home)) {
            roots.install = Some(p);
        }
    }

    if roots.prefix.is_none() {
        if let Some(raw) = host.configured_wine_prefix(&game.app_name) {
            if let Some(p) = wine_prefix_for(&raw, host) {
                let shared = host.shared_wine_prefixes(&home);
                let norm = |s: &str| s.trim_end_matches(['/', '\\']).to_string();
                let is_shared = shared.iter().any(|s| norm(s) == norm(&p));
                roots.dedicated_prefix = !is_shared;
                roots.prefix = Some(p);
            }
        }
    }

    roots.windows_game = roots.prefix.is_some() || windows_like_install(&meta, sideload.as_ref());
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

    use crate::host::{BackupRecord, LearnedObservation, LocalMetaInfo, SteamData};

    struct StubHost {
        paths: Vec<String>,
    }

    impl StubHost {
        fn new(paths: &[&str]) -> Self {
            Self { paths: paths.iter().map(|p| p.to_string()).collect() }
        }
    }

    impl SavesHost for StubHost {
        fn home(&self) -> String {
            String::new()
        }
        fn exists(&self, path: &str) -> bool {
            self.paths.iter().any(|p| p == path)
        }
        fn data_root(&self) -> PathBuf {
            PathBuf::new()
        }
        fn load_saves_settings(&self) -> anyhow::Result<SavesSettings> {
            Ok(SavesSettings::default())
        }
        fn local_meta(&self, _app_name: &str) -> LocalMetaInfo {
            LocalMetaInfo::default()
        }
        fn sideload(&self, _game: &SavesGame) -> Option<SideloadInfo> {
            None
        }
        fn legendary_install_path(&self, _game: &SavesGame) -> Option<String> {
            None
        }
        fn steam_data(&self, _steam_app_id: &str) -> SteamData {
            SteamData::default()
        }
        fn configured_wine_prefix(&self, _app_name: &str) -> Option<String> {
            None
        }
        fn shared_wine_prefixes(&self, _home: &str) -> Vec<String> {
            Vec::new()
        }
        fn epic_save_path(&self, _app_name: &str) -> Option<String> {
            None
        }
        fn game_config_save_locations(&self, _app_name: &str, _home: &str) -> Vec<String> {
            Vec::new()
        }
        fn record_saves_backup(&self, _record: &BackupRecord) -> anyhow::Result<()> {
            Ok(())
        }
        fn cleanup_learned_noise(&self) -> anyhow::Result<usize> {
            Ok(0)
        }
        fn record_learned_saves(&self, _runner: &str, _app_name: &str, _observations: &[LearnedObservation]) -> anyhow::Result<()> {
            Ok(())
        }
        fn import_learned_saves(&self, _runner: &str, _app_name: &str, _observations: &[LearnedObservation]) -> anyhow::Result<usize> {
            Ok(0)
        }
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
        let pfx_drive = join_path(pfx, "drive_c");
        let nested_pfx = join_path(nested, "pfx");
        let nested_drive = join_path(&nested_pfx, "drive_c");
        let host = StubHost::new(&[&pfx_drive, &nested_drive]);
        assert_eq!(wine_prefix_for(pfx, &host), Some(pfx.into()));
        assert_eq!(wine_prefix_for(&format!(" {pfx} "), &host), Some(pfx.into()));
        assert_eq!(wine_prefix_for(nested, &host), Some(nested_pfx));
        assert_eq!(wine_prefix_for("/missing", &host), None);
        assert_eq!(wine_prefix_for("", &host), None);
        assert_eq!(wine_prefix_for("   ", &host), None);

        let both_drive = join_path(both_root, "drive_c");
        let both_pfx_drive = join_path(&join_path(both_root, "pfx"), "drive_c");
        let both = StubHost::new(&[&both_drive, &both_pfx_drive]);
        assert_eq!(wine_prefix_for(both_root, &both), Some(both_root.into()), "the prefix itself wins over its pfx child");
    }

    #[test]
    fn backup_root_uses_the_configured_backup_path() {
        let dir = tempfile::tempdir().unwrap();
        let data_root = dir.path().join("data");
        let tilde = SavesSettings { backup_path: "~/my-backups".into(), ..Default::default() };
        assert_eq!(backup_root(&data_root, &tilde, "/home/u"), PathBuf::from("/home/u/my-backups"));
        let absolute = SavesSettings { backup_path: "/mnt/backups".into(), ..Default::default() };
        assert_eq!(backup_root(&data_root, &absolute, "/home/u"), PathBuf::from("/mnt/backups"));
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
}
