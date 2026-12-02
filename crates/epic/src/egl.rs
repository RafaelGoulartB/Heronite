//! Games the Epic Games Launcher installed on this PC (Windows), taken in
//! without downloading them again.
//!
//! The launcher keeps one `<guid>.item` file per installed game in
//! `%ProgramData%\Epic\EpicGamesLauncher\Data\Manifests`, and the game's
//! manifest in `<game>\.egstore`. [`importable`] only reads them. [`import`]
//! runs `legendary import <app> <folder> --platform Windows --with-dlcs` for
//! each of them: legendary records the game in its own `installed.json`,
//! with the version the launcher installed (read from the game's
//! `.egstore`), and the game is legendary's from then on. Nothing of the
//! launcher's is written, moved or deleted.
//!
//! Not `legendary egl-sync`: it links the games to the launcher, so a later
//! sync takes the launcher's (older) version back over one Heronite updated,
//! and it may write manifests into the launcher's folder.
//!
//! It runs after each library refresh when the launcher has games
//! legendary does not know yet (so after the login too), and from the Epic
//! page's button.
//!
//! A game updated in the launcher afterwards keeps the old version in
//! legendary's record, and so an update it already has. [`retake_updated`]
//! has legendary take it in again, from the same folder, after each refresh.

use std::path::{Path, PathBuf};

use heronite_data::{json_store, DataPaths};
use heronite_i18n::{tr, trn};
use serde_json::Value;

use crate::cmd::Legendary;
use crate::library;
use crate::ops::OpResult;

/// One game of the launcher's `.item` files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LauncherGame {
    pub app_name: String,
    pub title: String,
    pub install_location: String,
    /// The version the launcher installed (`AppVersionString`), as legendary
    /// writes it (the manifest's build version).
    pub version: String,
}

/// The launcher's manifests folder on this PC, when it is there (Windows).
pub fn manifests_dir() -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    let program_data = std::env::var_os("ProgramData").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
    Some(program_data.join("Epic").join("EpicGamesLauncher").join("Data").join("Manifests")).filter(|d| d.is_dir())
}

fn text(doc: &Value, key: &str) -> String {
    doc.get(key).and_then(Value::as_str).unwrap_or_default().to_string()
}

/// The complete installs of base games listed in `dir` (DLC and installs
/// the launcher did not finish are left out, like legendary does).
pub fn launcher_games(dir: &Path) -> Vec<LauncherGame> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<LauncherGame> = entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("item")))
        .filter_map(|e| json_store::read_value(&e.path()).ok())
        .filter(|doc| {
            let (app, main) = (text(doc, "AppName"), text(doc, "MainGameAppName"));
            !app.is_empty() && (main.is_empty() || main == app) && doc.get("bIsIncompleteInstall").and_then(Value::as_bool) != Some(true)
        })
        .filter(|doc| {
            // legendary takes the version from the game's own manifest.
            let (location, guid) = (text(doc, "InstallLocation"), text(doc, "InstallationGuid"));
            !guid.is_empty() && Path::new(&location).join(".egstore").join(format!("{guid}.manifest")).is_file()
        })
        .map(|doc| LauncherGame {
            app_name: text(&doc, "AppName"),
            title: Some(text(&doc, "DisplayName")).filter(|t| !t.is_empty()).unwrap_or_else(|| text(&doc, "AppName")),
            install_location: text(&doc, "InstallLocation"),
            version: text(&doc, "AppVersionString"),
        })
        .collect();
    out.sort_by(|a, b| a.title.cmp(&b.title));
    out
}

/// The launcher's games legendary does not have yet and the account owns
/// (its metadata is in legendary's folder). Reads files only.
pub fn importable(data_paths: &DataPaths) -> Vec<LauncherGame> {
    manifests_dir().map(|dir| importable_from(data_paths, &dir)).unwrap_or_default()
}

pub fn importable_from(data_paths: &DataPaths, dir: &Path) -> Vec<LauncherGame> {
    let installed = library::installed_games(data_paths);
    let metadata = library::metadata_dir(data_paths);
    launcher_games(dir)
        .into_iter()
        .filter(|g| !installed.contains_key(&g.app_name) && metadata.join(format!("{}.json", g.app_name)).is_file())
        .collect()
}

/// The launcher's games legendary took in whose copy the launcher updated
/// since: the launcher has the latest version (`assets.json`, as fresh as
/// the last refresh) and legendary still records an older one. Reads files
/// only.
pub fn updated_by_launcher_from(data_paths: &DataPaths, dir: &Path) -> Vec<LauncherGame> {
    let installed = library::installed_games(data_paths);
    let assets = json_store::read_value(&data_paths.legendary_config_dir().join("assets.json")).unwrap_or(Value::Null);
    launcher_games(dir)
        .into_iter()
        .filter(|g| {
            let Some(entry) = installed.get(&g.app_name) else { return false };
            // Only the latest: a launcher copy older than legendary's (one
            // Heronite updated) is never taken back.
            latest_version(&assets, &g.app_name) == Some(g.version.as_str())
                && text(entry, "version") != g.version
                && text(entry, "platform") == "Windows"
                // Linked by `legendary egl-sync`: legendary syncs it itself,
                // and its uninstall would delete the launcher's manifest.
                && text(entry, "egl_guid").is_empty()
                && same_folder(&text(entry, "install_path"), &g.install_location)
                && !update_in_progress(Path::new(&g.install_location))
        })
        .collect()
}

/// The latest Windows build of `app` in legendary's `assets.json`.
fn latest_version<'a>(assets: &'a Value, app: &str) -> Option<&'a str> {
    let list = assets.get("Windows")?.as_array()?;
    list.iter().find(|a| a.get("app_name").and_then(Value::as_str) == Some(app))?.get("build_version")?.as_str()
}

/// legendary records the folder through Python's `abspath`, the launcher as
/// it wrote it: Windows paths ignore case and take either slash.
fn same_folder(a: &str, b: &str) -> bool {
    let norm = |p: &str| p.replace('\\', "/").trim_end_matches('/').to_lowercase();
    !a.is_empty() && norm(a) == norm(b)
}

/// The launcher is updating the game, or stopped halfway: legendary would
/// record it as needing a verification (its `import_game` looks at the same
/// files).
fn update_in_progress(folder: &Path) -> bool {
    let store = folder.join(".egstore");
    store.join("bps").exists() || std::fs::read_dir(store.join("Pending")).is_ok_and(|mut d| d.next().is_some())
}

/// After a refresh: legendary takes in again the games the launcher updated
/// ([`updated_by_launcher_from`]), so they stop showing an update they
/// already have. How many it took. Blocking.
pub fn retake_updated(data_paths: &DataPaths, legendary: &Legendary) -> usize {
    manifests_dir().map(|dir| retake(data_paths, legendary, &updated_by_launcher_from(data_paths, &dir))).unwrap_or(0)
}

/// legendary has no command that rereads a game's version: it forgets the
/// game, keeping its files (`--skip-uninstaller`: no game uninstaller
/// runs), then imports it from the same folder like [`import`]. The record
/// starts over like a first import (a cloud save path is detected again).
fn retake(data_paths: &DataPaths, legendary: &Legendary, games: &[LauncherGame]) -> usize {
    let mut taken = 0;
    for game in games {
        let app = game.app_name.as_str();
        log::info!("{app}: the Epic Games Launcher updated it to {}, taking it in again", game.version);
        let forget = ["uninstall", app, "-y", "--keep-files", "--skip-uninstaller"];
        // legendary exits with 0 when another of it holds its lock: its record tells.
        let why = match legendary.run(&forget, &[]) {
            Ok(_) if !library::installed_games(data_paths).contains_key(app) => None,
            Ok(out) => Some(out.error_lines()),
            Err(err) => Some(format!("{err:#}")),
        };
        if let Some(why) = why {
            log::warn!("{app}: legendary kept the old version, trying again on the next refresh: {why}");
            continue;
        }
        let why = match legendary.run(&import_args(game), &[]) {
            Ok(out) => match library::installed_games(data_paths).get(app) {
                Some(entry) => {
                    if text(entry, "version") != game.version {
                        log::warn!("{app}: legendary read version {} from the game's folder", text(entry, "version"));
                    }
                    taken += 1;
                    continue;
                }
                None => {
                    Some(out.error_lines()).filter(|w| !w.is_empty()).unwrap_or_else(|| format!("legendary exited with {:?}", out.code))
                }
            },
            Err(err) => format!("{err:#}"),
        };
        // Not installed now, so the import of new games right after tries again.
        log::warn!("{app}: legendary did not take the updated game in: {why}");
    }
    taken
}

/// legendary's command line that takes `game` in.
pub fn import_args(game: &LauncherGame) -> Vec<String> {
    let args = ["import", &game.app_name, &game.install_location, "--platform", "Windows", "--with-dlcs"];
    args.into_iter().map(String::from).collect()
}

/// legendary takes in the launcher's games (see the module docs). Blocking.
pub fn import(data_paths: &DataPaths, legendary: &Legendary) -> OpResult {
    import_games(data_paths, legendary, &importable(data_paths)).1
}

/// Takes `games` in one by one: how many legendary took, and what to say.
fn import_games(data_paths: &DataPaths, legendary: &Legendary, games: &[LauncherGame]) -> (usize, OpResult) {
    let mut added = 0;
    let mut failed: Option<(String, String)> = None;
    for game in games {
        let why = match legendary.run(&import_args(game), &[]) {
            // legendary may exit with 0 after an error: its record tells.
            Ok(_) if library::installed_games(data_paths).contains_key(&game.app_name) => {
                let _ = heronite_data::install_origins::record(
                    data_paths,
                    "legendary",
                    &game.app_name,
                    heronite_data::install_origins::Origin::EpicLauncher,
                    &game.install_location,
                );
                added += 1;
                continue;
            }
            Ok(out) => {
                let why = out.error_lines();
                if why.is_empty() {
                    tr!("legendary exited with {code}", code = format!("{:?}", out.code))
                } else {
                    why
                }
            }
            Err(err) => format!("{err:#}"),
        };
        log::warn!("taking {} in from the Epic Games Launcher: {why}", game.app_name);
        failed.get_or_insert((game.title.clone(), why));
    }
    if added > 0 {
        if let Err(err) = library::write_library(data_paths) {
            log::warn!("rebuilding the library: {err:#}");
        }
    }
    log::info!("{added} game(s) taken in from the Epic Games Launcher");
    let r = match (added, failed) {
        (0, None) => OpResult::ok(tr!("No new games from the Epic Games Launcher")),
        (0, Some((title, error))) => {
            OpResult::err(tr!("{title} could not be taken in from the Epic Games Launcher: {error}", title, error))
        }
        (n, _) => {
            OpResult::ok(trn!(n, "{n} game taken in from the Epic Games Launcher", "{n} games taken in from the Epic Games Launcher"))
        }
    };
    (added, r)
}

/// Forgets Epic Games Launcher-imported games that the launcher no longer
/// lists and whose install folder is gone on a mounted volume. Returns how
/// many were removed.
pub fn reconcile_uninstalled(data_paths: &DataPaths) -> usize {
    let Some(dir) = manifests_dir() else { return 0 };
    reconcile_uninstalled_from(data_paths, &dir, &heronite_data::install_health::Mounts::current())
}

pub fn reconcile_uninstalled_from(data_paths: &DataPaths, dir: &Path, mounts: &heronite_data::install_health::Mounts) -> usize {
    use heronite_data::install_health::{is_path_storage_unavailable, MountCache};
    use heronite_data::install_origins::{self, same_install_path, Origin};

    let present: std::collections::HashSet<String> = launcher_games(dir).into_iter().map(|g| g.app_name).collect();
    let installed = library::installed_games(data_paths);
    let cache = MountCache::load(data_paths);
    // A game being moved across drives is left alone: its folder and record change under the move.
    let moving = crate::moves::pending_move(data_paths).map(|j| j.app_name);
    let mut removed = 0;
    for (runner, app, origin_path) in install_origins::by_origin(data_paths, Origin::EpicLauncher) {
        if runner != "legendary" || moving.as_deref() == Some(app.as_str()) {
            continue;
        }
        let Some(entry) = installed.get(&app) else {
            install_origins::forget(data_paths, "legendary", &app);
            continue;
        };
        let current_path = text(entry, "install_path");
        if !same_install_path(&current_path, &origin_path) {
            install_origins::forget(data_paths, "legendary", &app);
            continue;
        }
        if present.contains(&app) {
            continue;
        }
        let key = format!("legendary_{app}");
        if is_path_storage_unavailable(Path::new(&current_path), cache.get(&key), mounts) {
            continue;
        }
        let folder = Path::new(&current_path);
        // The launcher is staging an update: its files come and go.
        if update_in_progress(folder) {
            continue;
        }
        let exec = text(entry, "executable");
        let exec_missing = !exec.is_empty() && !heronite_data::install_health::exists_relative_ci(folder, &exec);
        if !folder.is_dir() || std::fs::read_dir(folder).is_ok_and(|mut rd| rd.next().is_none()) || exec_missing {
            let res = crate::ops::forget(data_paths, &app);
            if res.ok {
                install_origins::forget(data_paths, "legendary", &app);
                removed += 1;
            }
        }
    }
    if removed > 0 {
        log::info!("Epic Games Launcher: {removed} uninstalled game(s) taken off the list");
    }
    removed
}

/// After a refresh: takes the launcher's new games in, when it has any.
pub fn import_new(data_paths: &DataPaths, legendary: &Legendary) -> Option<OpResult> {
    let new = importable(data_paths);
    if new.is_empty() {
        return None;
    }
    log::info!("the Epic Games Launcher has {} game(s) to take in: {:?}", new.len(), new.iter().map(|g| &g.app_name).collect::<Vec<_>>());
    let (added, r) = import_games(data_paths, legendary, &new);
    // legendary took none of them: said once, in the log.
    if added == 0 {
        log::info!("{}", r.message);
        return None;
    }
    Some(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd::testing::{fake_tool, Reply};
    use serde_json::json;

    fn item(dir: &Path, guid: &str, doc: Value) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(format!("{guid}.item")), doc.to_string()).unwrap();
    }

    /// A launcher install of `app` in `<root>/<app>` with its manifest.
    fn launcher_install(root: &Path, manifests: &Path, app: &str, title: &str, extra: Value) {
        let guid = format!("GUID{app}");
        let folder = root.join(app);
        std::fs::create_dir_all(folder.join(".egstore")).unwrap();
        std::fs::write(folder.join(".egstore").join(format!("{guid}.manifest")), "x").unwrap();
        let mut doc = json!({
            "AppName": app, "MainGameAppName": app, "DisplayName": title,
            "InstallLocation": folder.to_string_lossy(), "InstallationGuid": guid, "bIsIncompleteInstall": false
        });
        for (k, v) in extra.as_object().unwrap() {
            doc[k] = v.clone();
        }
        item(manifests, &guid, doc);
    }

    #[test]
    fn complete_base_game_installs_are_listed() {
        let dir = tempfile::tempdir().unwrap();
        let manifests = dir.path().join("Manifests");
        launcher_install(dir.path(), &manifests, "Calluna", "Control", json!({}));
        launcher_install(dir.path(), &manifests, "Fish", "Hades", json!({}));
        launcher_install(dir.path(), &manifests, "Dlc1", "Control: AWE", json!({"MainGameAppName": "Calluna"}));
        launcher_install(dir.path(), &manifests, "Half", "Half", json!({"bIsIncompleteInstall": true}));
        // Its manifest is gone: legendary could not take it.
        launcher_install(dir.path(), &manifests, "Gone", "Gone", json!({}));
        std::fs::remove_dir_all(dir.path().join("Gone").join(".egstore")).unwrap();
        std::fs::write(manifests.join("broken.item"), "{").unwrap();
        let games = launcher_games(&manifests);
        assert_eq!(games.iter().map(|g| g.title.as_str()).collect::<Vec<_>>(), ["Control", "Hades"]);
        assert_eq!(games[0].install_location, dir.path().join("Calluna").to_string_lossy());
    }

    #[test]
    fn only_owned_games_legendary_does_not_have_are_importable() {
        let dir = tempfile::tempdir().unwrap();
        let manifests = dir.path().join("Manifests");
        let data_paths = DataPaths::at(dir.path().join("h"));
        let cfg = data_paths.legendary_config_dir();
        std::fs::create_dir_all(cfg.join("metadata")).unwrap();
        for app in ["Calluna", "Fish"] {
            launcher_install(dir.path(), &manifests, app, app, json!({}));
            std::fs::write(cfg.join("metadata").join(format!("{app}.json")), "{}").unwrap();
        }
        launcher_install(dir.path(), &manifests, "NotOwned", "NotOwned", json!({}));
        std::fs::write(cfg.join("installed.json"), json!({"Fish": {"app_name": "Fish"}}).to_string()).unwrap();
        let names: Vec<String> = importable_from(&data_paths, &manifests).into_iter().map(|g| g.app_name).collect();
        assert_eq!(names, ["Calluna"]);
    }

    fn game(app: &str, folder: &str) -> LauncherGame {
        LauncherGame { app_name: app.into(), title: format!("{app} title"), install_location: folder.into(), version: "1".into() }
    }

    #[test]
    fn each_game_is_imported_with_its_folder_and_the_new_ones_counted() {
        let dir = tempfile::tempdir().unwrap();
        let data_paths = DataPaths::at(dir.path().join("h"));
        std::fs::create_dir_all(data_paths.legendary_config_dir()).unwrap();
        let tool = fake_tool(dir.path())
            .on(
                &["import", "Calluna", "*"],
                Reply::new().write_file("${LEGENDARY_CONFIG_PATH}/installed.json", r#"{"Calluna": {"app_name": "Calluna"}}"#),
            )
            // legendary logs the error and exits with 0.
            .otherwise(Reply::new().err("[cli] ERROR: Game executable could not be found"));
        let lg = Legendary::with_bin(tool.bin(), data_paths.legendary_config_dir());
        let games = [game("Calluna", r"D:\Epic Games\Control"), game("Fish", r"D:\Epic Games\Hades")];
        let (added, r) = import_games(&data_paths, &lg, &games);
        assert!(r.ok, "{}", r.message);
        assert_eq!((added, r.message.as_str()), (1, "1 game taken in from the Epic Games Launcher"));
        assert_eq!(import_args(&games[0]), ["import", "Calluna", r"D:\Epic Games\Control", "--platform", "Windows", "--with-dlcs"]);
        assert_eq!(tool.calls().len(), 2, "{:?}", tool.calls());
        assert!(data_paths.legendary_library().exists(), "the library is rebuilt");
        // Nothing to take in: nothing runs.
        assert_eq!(import_games(&data_paths, &lg, &[]).1.message, "No new games from the Epic Games Launcher");
    }

    #[test]
    fn an_import_that_takes_nothing_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let data_paths = DataPaths::at(dir.path().join("h"));
        let tool = fake_tool(dir.path()).otherwise(Reply::new().err("[cli] ERROR: Legendary is missing game metadata").exit(1));
        let lg = Legendary::with_bin(tool.bin(), data_paths.legendary_config_dir());
        let (added, r) = import_games(&data_paths, &lg, &[game("Calluna", r"D:\Control")]);
        assert_eq!(added, 0);
        assert!(!r.ok && r.message.contains("Calluna title") && r.message.contains("missing game metadata"), "{}", r.message);
    }

    /// legendary's `installed.json` is `games`, and `latest` the latest
    /// Windows build of each app.
    fn legendary_has(data_paths: &DataPaths, games: Value, latest: &[(&str, &str)]) {
        let cfg = data_paths.legendary_config_dir();
        std::fs::create_dir_all(&cfg).unwrap();
        std::fs::write(cfg.join("installed.json"), games.to_string()).unwrap();
        let assets: Vec<Value> = latest.iter().map(|(app, v)| json!({"app_name": app, "build_version": v})).collect();
        std::fs::write(cfg.join("assets.json"), json!({"Windows": assets}).to_string()).unwrap();
    }

    fn record(folder: &Path, version: &str) -> Value {
        json!({"version": version, "platform": "Windows", "install_path": folder.to_string_lossy(), "egl_guid": ""})
    }

    #[test]
    fn games_the_launcher_updated_to_the_latest_version_are_found() {
        let dir = tempfile::tempdir().unwrap();
        let manifests = dir.path().join("Manifests");
        let data_paths = DataPaths::at(dir.path().join("h"));
        let apps = ["Fortnite", "Older", "Same", "Synced", "Elsewhere", "Updating", "Pending"];
        for app in apps {
            let version = if app == "Older" { "1" } else { "2" };
            launcher_install(dir.path(), &manifests, app, app, json!({"AppVersionString": version}));
        }
        let at = |app: &str| dir.path().join(app);
        // The launcher is halfway through an update.
        std::fs::create_dir_all(at("Updating").join(".egstore").join("bps")).unwrap();
        std::fs::create_dir_all(at("Pending").join(".egstore").join("Pending")).unwrap();
        std::fs::write(at("Pending").join(".egstore").join("Pending").join("chunk"), "x").unwrap();
        // Windows writes the same folder in other ways.
        let fortnite = at("Fortnite").to_string_lossy().to_uppercase().replace('/', "\\") + "\\";
        legendary_has(
            &data_paths,
            json!({
                "Fortnite": {"version": "1", "platform": "Windows", "install_path": fortnite, "egl_guid": ""},
                // Heronite updated it; the launcher's copy is the old one.
                "Older": record(&at("Older"), "2"),
                "Same": record(&at("Same"), "2"),
                "Synced": {"version": "1", "platform": "Windows", "install_path": at("Synced").to_string_lossy(), "egl_guid": "GUIDSynced"},
                "Elsewhere": record(&dir.path().join("other").join("Elsewhere"), "1"),
                "Updating": record(&at("Updating"), "1"),
                "Pending": record(&at("Pending"), "1"),
            }),
            &apps.map(|app| (app, "2")),
        );
        let names: Vec<String> = updated_by_launcher_from(&data_paths, &manifests).into_iter().map(|g| g.app_name).collect();
        assert_eq!(names, ["Fortnite"]);
        // A launcher version that is not the latest one stays as it is.
        legendary_has(&data_paths, json!({"Fortnite": record(&at("Fortnite"), "1")}), &[("Fortnite", "3")]);
        assert!(updated_by_launcher_from(&data_paths, &manifests).is_empty());
    }

    #[test]
    fn an_updated_game_is_forgotten_with_its_files_and_imported_again() {
        let dir = tempfile::tempdir().unwrap();
        let data_paths = DataPaths::at(dir.path().join("h"));
        legendary_has(&data_paths, json!({"Calluna": record(Path::new(r"D:\Control"), "1")}), &[("Calluna", "2")]);
        assert_eq!(library::updates_available(&data_paths), ["Calluna"], "the update the launcher already installed");
        let imported = r#"{"Calluna": {"version": "2", "platform": "Windows"}}"#;
        let tool = fake_tool(dir.path())
            .on(&["uninstall", "Calluna"], Reply::new().write_file("${LEGENDARY_CONFIG_PATH}/installed.json", "{}"))
            .on(&["import", "Calluna"], Reply::new().write_file("${LEGENDARY_CONFIG_PATH}/installed.json", imported));
        let lg = Legendary::with_bin(tool.bin(), data_paths.legendary_config_dir());
        assert_eq!(retake(&data_paths, &lg, &[game("Calluna", r"D:\Control")]), 1);
        assert!(library::updates_available(&data_paths).is_empty());
        assert_eq!(
            tool.calls(),
            ["uninstall Calluna -y --keep-files --skip-uninstaller", r"import Calluna D:\Control --platform Windows --with-dlcs"]
        );
    }

    #[test]
    fn a_game_legendary_did_not_forget_is_not_imported() {
        let dir = tempfile::tempdir().unwrap();
        let data_paths = DataPaths::at(dir.path().join("h"));
        legendary_has(&data_paths, json!({"Calluna": record(Path::new(r"D:\Control"), "1")}), &[]);
        // Another legendary holds the lock: it logs and exits with 0.
        let tool = fake_tool(dir.path()).otherwise(Reply::new().err("[cli] CRITICAL: Failed to acquire installed data lock"));
        let lg = Legendary::with_bin(tool.bin(), data_paths.legendary_config_dir());
        assert_eq!(retake(&data_paths, &lg, &[game("Calluna", r"D:\Control")]), 0);
        assert_eq!(tool.calls().len(), 1, "{:?}", tool.calls());
        assert!(library::installed_games(&data_paths).contains_key("Calluna"), "the old record stays");
    }

    #[test]
    fn reconcile_uninstalled_forgets_removed_egl_game_and_protects_offline_drive() {
        use heronite_data::install_health::{MountCache, MountPoint, Mounts};
        use heronite_data::install_origins::{self, Origin};

        let dir = tempfile::tempdir().unwrap();
        let data_paths = DataPaths::at(dir.path().join("h"));
        let manifests = dir.path().join("manifests");
        std::fs::create_dir_all(&manifests).unwrap();
        let (root_mount, offline_mount, offline_path) =
            if cfg!(windows) { (r"C:\", r"Z:\", r"Z:\OfflineGame") } else { ("/", "/run/media/offline", "/run/media/offline/OfflineGame") };
        let gone_dir = dir.path().join("Games/GoneGame");
        let kept_dir = dir.path().join("KeptGame");
        let offline_dir = Path::new(offline_path);

        // KeptGame is still in EGL manifests; GoneGame and OfflineGame are not.
        launcher_install(dir.path(), &manifests, "KeptGame", "Kept Game", json!({}));
        legendary_has(
            &data_paths,
            json!({
                "GoneGame": record(&gone_dir, "1"),
                "KeptGame": record(&kept_dir, "1"),
                "OfflineGame": record(offline_dir, "1")
            }),
            &[],
        );
        install_origins::record(&data_paths, "legendary", "GoneGame", Origin::EpicLauncher, &gone_dir.to_string_lossy()).unwrap();
        install_origins::record(&data_paths, "legendary", "KeptGame", Origin::EpicLauncher, &kept_dir.to_string_lossy()).unwrap();
        install_origins::record(&data_paths, "legendary", "OfflineGame", Origin::EpicLauncher, &offline_dir.to_string_lossy()).unwrap();
        let mounts_online = Mounts::from_entries(vec![
            MountPoint { point: PathBuf::from(root_mount), fs: "ext4".into(), source: "/dev/root".into() },
            MountPoint { point: PathBuf::from(offline_mount), fs: "ext4".into(), source: "/dev/sdb1".into() },
        ]);
        let mut cache = MountCache::default();
        cache.observe("legendary_OfflineGame", offline_dir, &mounts_online);
        cache.save(&data_paths);

        let mounts =
            Mounts::from_entries(vec![MountPoint { point: PathBuf::from(root_mount), fs: "ext4".into(), source: "/dev/root".into() }]);
        assert_eq!(reconcile_uninstalled_from(&data_paths, &manifests, &mounts), 1);
        let remaining = library::installed_games(&data_paths);
        assert!(!remaining.contains_key("GoneGame"));
        assert!(remaining.contains_key("KeptGame"));
        assert!(remaining.contains_key("OfflineGame"));
    }

    #[test]
    fn reconcile_uninstalled_forgets_removed_egl_game_with_leftover_files_when_exec_is_gone() {
        use heronite_data::install_health::{MountPoint, Mounts};
        use heronite_data::install_origins::{self, Origin};

        let dir = tempfile::tempdir().unwrap();
        let data_paths = DataPaths::at(dir.path().join("h"));
        let manifests = dir.path().join("manifests");
        std::fs::create_dir_all(&manifests).unwrap();
        let root_mount = if cfg!(windows) { r"C:\" } else { "/" };

        // Leftover files remain after EGL uninstall, but the game's executable is gone.
        let leftover_dir = dir.path().join("Fortnite");
        std::fs::create_dir_all(leftover_dir.join("Logs")).unwrap();
        std::fs::write(leftover_dir.join("Logs").join("crash.log"), "x").unwrap();

        // Still has its executable: should not be forgotten even without an EGL manifest.
        let intact_dir = dir.path().join("IntactGame");
        std::fs::create_dir_all(intact_dir.join("Bin")).unwrap();
        std::fs::write(intact_dir.join("Bin").join("Game.exe"), "x").unwrap();

        legendary_has(
            &data_paths,
            json!({
                "Fortnite": {
                    "version": "1",
                    "platform": "Windows",
                    "install_path": leftover_dir.to_string_lossy(),
                    "executable": r"Bin\Fortnite.exe",
                    "egl_guid": ""
                },
                "IntactGame": {
                    "version": "1",
                    "platform": "Windows",
                    "install_path": intact_dir.to_string_lossy(),
                    "executable": r"Bin\Game.exe",
                    "egl_guid": ""
                }
            }),
            &[("Fortnite", "2")],
        );
        install_origins::record(&data_paths, "legendary", "Fortnite", Origin::EpicLauncher, &leftover_dir.to_string_lossy()).unwrap();
        install_origins::record(&data_paths, "legendary", "IntactGame", Origin::EpicLauncher, &intact_dir.to_string_lossy()).unwrap();

        let mounts =
            Mounts::from_entries(vec![MountPoint { point: PathBuf::from(root_mount), fs: "ext4".into(), source: "/dev/root".into() }]);
        assert_eq!(reconcile_uninstalled_from(&data_paths, &manifests, &mounts), 1);
        let remaining = library::installed_games(&data_paths);
        assert!(!remaining.contains_key("Fortnite"));
        assert!(remaining.contains_key("IntactGame"));
        assert!(library::updates_available(&data_paths).is_empty());
    }

    #[test]
    fn reconcile_uninstalled_skips_a_game_being_moved_or_updated() {
        use crate::moves::{self, MoveJournal, Phase};
        use heronite_data::install_health::{MountPoint, Mounts};
        use heronite_data::install_origins::{self, Origin};

        let dir = tempfile::tempdir().unwrap();
        let data_paths = DataPaths::at(dir.path().join("h"));
        let manifests = dir.path().join("manifests");
        std::fs::create_dir_all(&manifests).unwrap();
        let root_mount = if cfg!(windows) { r"C:\" } else { "/" };

        // Neither game is in the launcher's manifests, and both executables are gone.
        let moving_dir = dir.path().join("Games").join("Moving");
        std::fs::create_dir_all(&moving_dir).unwrap();
        let updating_dir = dir.path().join("Games").join("Updating");
        std::fs::create_dir_all(updating_dir.join(".egstore").join("bps")).unwrap();
        let exe = |folder: &Path| json!({"version": "1", "platform": "Windows", "install_path": folder.to_string_lossy(), "executable": r"Bin\Game.exe", "egl_guid": ""});
        legendary_has(&data_paths, json!({"Moving": exe(&moving_dir), "Updating": exe(&updating_dir)}), &[]);
        install_origins::record(&data_paths, "legendary", "Moving", Origin::EpicLauncher, &moving_dir.to_string_lossy()).unwrap();
        install_origins::record(&data_paths, "legendary", "Updating", Origin::EpicLauncher, &updating_dir.to_string_lossy()).unwrap();

        let new_parent = dir.path().join("Other");
        let journal = MoveJournal {
            app_name: "Moving".into(),
            source: moving_dir.to_string_lossy().into_owned(),
            destination: new_parent.join("Moving").to_string_lossy().into_owned(),
            new_parent: new_parent.to_string_lossy().into_owned(),
            phase: Phase::Copying,
        };
        heronite_data::json_store::write(&moves::journal_path(&data_paths), &journal).unwrap();
        assert_eq!(moves::pending_move(&data_paths).map(|j| j.app_name).as_deref(), Some("Moving"));

        let mounts =
            Mounts::from_entries(vec![MountPoint { point: PathBuf::from(root_mount), fs: "ext4".into(), source: "/dev/root".into() }]);
        assert_eq!(reconcile_uninstalled_from(&data_paths, &manifests, &mounts), 0);
        let remaining = library::installed_games(&data_paths);
        assert!(remaining.contains_key("Moving") && remaining.contains_key("Updating"));
        let origins: Vec<String> =
            install_origins::by_origin(&data_paths, Origin::EpicLauncher).into_iter().map(|(_, app, _)| app).collect();
        assert!(origins.contains(&"Moving".to_string()) && origins.contains(&"Updating".to_string()), "{origins:?}");

        // Once the move and the update are over, both are forgotten.
        std::fs::remove_file(moves::journal_path(&data_paths)).unwrap();
        std::fs::remove_dir_all(updating_dir.join(".egstore")).unwrap();
        assert_eq!(reconcile_uninstalled_from(&data_paths, &manifests, &mounts), 2);
    }

    /// Read-only look at this PC's launcher, if it has one:
    /// `cargo test -p heronite-epic egl::tests::this_pcs_launcher -- --nocapture`.
    #[test]
    fn this_pcs_launcher() {
        match manifests_dir() {
            Some(dir) => {
                let games = launcher_games(&dir);
                println!("Epic Games Launcher manifests at {}: {} game(s)", dir.display(), games.len());
                for g in games {
                    println!("  {} ({}) in {}", g.title, g.app_name, g.install_location);
                }
            }
            None => println!("no Epic Games Launcher manifests on this PC"),
        }
    }
}
