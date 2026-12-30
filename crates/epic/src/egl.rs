//! Games the Epic Games Launcher installed on this PC (Windows), taken in without downloading them again.

use std::collections::BTreeMap;
use std::path::Path;

use heronite_data::store_libraries::Source;
use heronite_data::{json_store, DataPaths};
use heronite_i18n::{tr, trn};
use heronite_launch::epic_launcher::installs::{Installs, LauncherGame, Sources};
use serde_json::Value;

use crate::cmd::Legendary;
use crate::library;
use crate::ops::OpResult;

/// An install list exists even if every game has been removed.
pub fn has_install_list() -> bool {
    Sources::detect().is_some()
}

fn text(doc: &Value, key: &str) -> String {
    doc.get(key).and_then(Value::as_str).unwrap_or_default().to_string()
}

fn scan(data_paths: &DataPaths) -> Option<Installs> {
    if !Source::Epic.enabled(data_paths) {
        return None;
    }
    Some(Sources::detect()?.read())
}

/// The launcher's games legendary does not have yet and the account owns (its metadata is in legendary's folder).
fn importable_from(data_paths: &DataPaths, installs: &Installs) -> Vec<LauncherGame> {
    if !Source::Epic.enabled(data_paths) {
        return Vec::new();
    }
    let installed = library::installed_games(data_paths);
    let metadata = library::metadata_dir(data_paths);
    installs
        .games
        .iter()
        .filter(|g| !installed.contains_key(&g.app_name) && metadata.join(format!("{}.json", g.app_name)).is_file())
        .cloned()
        .collect()
}

/// Without a .mancpn sidecar, legendary imports the latest online manifest
/// and marks the install for verification, even if the local files are older.
/// Show the local version without changing legendary's manifest cache.
pub(crate) fn use_local_versions(installed: &mut BTreeMap<String, Value>) {
    if !cfg!(windows) || !installed.values().any(|entry| entry["needs_verification"] == true) {
        return;
    }
    if let Some(mut sources) = Sources::detect().filter(|s| s.journal.is_some()) {
        sources.manifests = None;
        use_journal_versions(installed, &sources.read());
    }
}

fn use_journal_versions(installed: &mut BTreeMap<String, Value>, installs: &Installs) {
    for game in installs.games.iter().filter(|g| g.v2 && !g.version.is_empty()) {
        let Some(entry) = installed.get_mut(&game.app_name) else { continue };
        if entry["needs_verification"] == true && same_folder(&text(entry, "install_path"), &game.install_location) {
            entry["version"] = Value::String(game.version.clone());
        }
    }
}

fn updated_by_launcher_from(data_paths: &DataPaths, installs: &Installs) -> Vec<LauncherGame> {
    if !Source::Epic.enabled(data_paths) {
        return Vec::new();
    }
    let installed = library::installed_games(data_paths);
    let assets = json_store::read_value(&data_paths.legendary_config_dir().join("assets.json")).unwrap_or(Value::Null);
    installs
        .games
        .iter()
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
        .cloned()
        .collect()
}

/// The latest Windows build of `app` in legendary's `assets.json`.
fn latest_version<'a>(assets: &'a Value, app: &str) -> Option<&'a str> {
    let list = assets.get("Windows")?.as_array()?;
    list.iter().find(|a| a.get("app_name").and_then(Value::as_str) == Some(app))?.get("build_version")?.as_str()
}

/// legendary records the folder through Python's `abspath`, the launcher as it wrote it: Windows paths ignore case and take either slash.
fn same_folder(a: &str, b: &str) -> bool {
    let norm = |p: &str| p.replace('\\', "/").trim_end_matches('/').to_lowercase();
    !a.is_empty() && norm(a) == norm(b)
}

fn update_in_progress(folder: &Path) -> bool {
    let store = folder.join(".egstore");
    store.join("bps").exists() || std::fs::read_dir(store.join("Pending")).is_ok_and(|mut d| d.next().is_some())
}

fn retake(data_paths: &DataPaths, legendary: &Legendary, games: &[LauncherGame]) -> usize {
    let mut taken = 0;
    for game in games {
        if !Source::Epic.enabled(data_paths) {
            break;
        }
        let app = game.app_name.as_str();
        log::info!("{app}: the Epic Games Launcher updated it to {}, taking it in again", game.version);
        // Even with --keep-files, legendary drops the DLC registrations
        // together with the base game. Ask it to restore them on re-import.
        let had_dlcs = game.v2
            && library::installed_games(data_paths)
                .values()
                .any(|entry| entry["is_dlc"] == true && same_folder(&text(entry, "install_path"), &game.install_location));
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
        let why = match legendary.run(&import_args(game, had_dlcs), &[]) {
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
fn import_args(game: &LauncherGame, had_dlcs: bool) -> Vec<String> {
    // EGLv2 lists add-ons separately. Do not ask legendary to guess which
    // of the account's add-ons share this install.
    let dlcs = if game.v2 && !had_dlcs { "--skip-dlcs" } else { "--with-dlcs" };
    let args = ["import", &game.app_name, &game.install_location, "--platform", "Windows", dlcs];
    args.into_iter().map(String::from).collect()
}

/// legendary takes in the launcher's games (see the module docs). Blocking.
pub fn import(data_paths: &DataPaths, legendary: &Legendary) -> OpResult {
    let new = scan(data_paths)
        .map(|installs| {
            reconcile_uninstalled_from(data_paths, &installs, &heronite_data::install_health::Mounts::current());
            importable_from(data_paths, &installs)
        })
        .unwrap_or_default();
    import_games(data_paths, legendary, &new).1
}

/// Takes `games` in one by one: how many legendary took, and what to say.
fn import_games(data_paths: &DataPaths, legendary: &Legendary, games: &[LauncherGame]) -> (usize, OpResult) {
    let mut added = 0;
    let mut failed: Option<(String, String)> = None;
    for game in games {
        if !Source::Epic.enabled(data_paths) {
            break;
        }
        let why = match legendary.run(&import_args(game, false), &[]) {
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
/// lists and whose install folder is gone on a mounted volume.
pub fn reconcile_uninstalled(data_paths: &DataPaths) -> usize {
    let Some(installs) = scan(data_paths) else { return 0 };
    reconcile_uninstalled_from(data_paths, &installs, &heronite_data::install_health::Mounts::current())
}

fn reconcile_uninstalled_from(data_paths: &DataPaths, installs: &Installs, mounts: &heronite_data::install_health::Mounts) -> usize {
    use heronite_data::install_health::{is_path_storage_unavailable, MountCache};
    use heronite_data::install_origins::{self, same_install_path, Origin};

    if installs.read_error || !Source::Epic.enabled(data_paths) {
        return 0;
    }
    let present: std::collections::HashMap<_, _> = installs.games.iter().map(|g| (g.app_name.as_str(), g)).collect();
    let Ok(installed) = library::read_installed_games(data_paths) else { return 0 };
    let cache = MountCache::load(data_paths);
    // A game being moved across drives is left alone: its folder and record change under the move.
    let moving = crate::moves::pending_move(data_paths).map(|j| j.app_name);
    let origins = install_origins::load(data_paths);
    for (key, origin) in &origins {
        let Some(app) = key.strip_prefix("legendary:") else { continue };
        if origin.origin == Origin::EpicLauncher
            && moving.as_deref() != Some(app)
            && !installed.get(app).is_some_and(|entry| same_install_path(&text(entry, "install_path"), &origin.install_path))
        {
            install_origins::forget(data_paths, "legendary", app);
        }
    }
    let mut removed = 0;
    for (app, entry) in &installed {
        if moving.as_ref() == Some(app) || installs.pending.contains_key(app) {
            continue;
        }
        let synced = !text(entry, "egl_guid").is_empty();
        let current_path = text(entry, "install_path");
        let folder = Path::new(&current_path);
        if !folder.is_absolute() {
            continue;
        }
        let origin = origins.get(&heronite_data::models::game_key("legendary", app));
        let listed = present.get(app.as_str());
        if let Some(game) = listed.filter(|game| same_folder(&game.install_location, &current_path)) {
            // Legendary syncs classic manifests itself. Once EGLv2 adopts
            // this folder the old GUID may remain in installed.json.
            if origin.is_none() && (!synced || game.v2) {
                let _ = install_origins::record(data_paths, "legendary", app, Origin::EpicLauncher, &current_path);
            }
            continue;
        }
        let from_launcher = origin.is_some_and(|r| r.origin == Origin::EpicLauncher && same_install_path(&r.install_path, &current_path));
        // A new launcher copy can replace a missing record from another source.
        // Never replace a live copy or infer its removal just from the journal.
        if !from_launcher
            && (synced
                || listed.is_none()
                || folder.try_exists().unwrap_or(true)
                || !library::metadata_dir(data_paths).join(format!("{app}.json")).is_file())
        {
            continue;
        }
        let key = format!("legendary_{app}");
        if is_path_storage_unavailable(folder, cache.get(&key), mounts) {
            continue;
        }
        // The launcher is staging an update: its files come and go.
        if update_in_progress(folder) {
            continue;
        }
        let exec = text(entry, "executable");
        let exec_missing = !exec.is_empty() && !heronite_data::install_health::exists_relative_ci(folder, &exec);
        if !folder.is_dir() || std::fs::read_dir(folder).is_ok_and(|mut rd| rd.next().is_none()) || exec_missing {
            // With egl-sync even --keep-files can remove the launcher's
            // manifest. Only retire the local record for a migrated copy.
            if synced {
                if let Err(err) = crate::ops::remove_installed_record(data_paths, app) {
                    log::warn!("removing the old launcher record for {app}: {err:#}");
                    continue;
                }
            } else if !crate::ops::forget(data_paths, app).ok {
                continue;
            }
            removed += 1;
        }
    }
    if removed > 0 {
        log::info!("Epic Games Launcher: {removed} uninstalled game(s) taken off the list");
    }
    removed
}

/// Do not retry a failed import (and its network requests) on every
/// focus change. The full library refresh and manual import always retry.
#[derive(Default)]
pub struct Recheck {
    previous: Vec<LauncherGame>,
}

impl Recheck {
    fn untried(&mut self, current: Vec<LauncherGame>) -> Vec<LauncherGame> {
        let previous = std::mem::replace(&mut self.previous, current);
        self.previous.iter().filter(|game| !previous.contains(game)).cloned().collect()
    }

    /// Use the cached account catalog when returning from the launcher.
    /// Version checks wait for the next full refresh.
    pub fn run(&mut self, data_paths: &DataPaths) -> bool {
        let Some(installs) = scan(data_paths) else { return false };
        let removed = reconcile_uninstalled_from(data_paths, &installs, &heronite_data::install_health::Mounts::current());
        let new = self.untried(importable_from(data_paths, &installs));
        if new.is_empty() || !crate::user::is_logged_in(data_paths) {
            return removed > 0;
        }
        let Ok(legendary) = Legendary::locate(data_paths) else { return removed > 0 };
        import_games(data_paths, &legendary, &new).0 > 0 || removed > 0
    }
}

/// Use one snapshot for removals, updates and additions: EGLv2 can append
/// records while legendary works. Only removals are local when listing failed.
pub(crate) fn refresh(data_paths: &DataPaths, legendary: Option<&Legendary>) -> Option<OpResult> {
    let installs = scan(data_paths)?;
    reconcile_uninstalled_from(data_paths, &installs, &heronite_data::install_health::Mounts::current());
    let legendary = legendary?;
    retake(data_paths, legendary, &updated_by_launcher_from(data_paths, &installs));
    let new = importable_from(data_paths, &installs);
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
    use serde_json::json;
    use std::path::PathBuf;

    fn classic(dir: &Path) -> Installs {
        Sources { manifests: Some(dir.to_path_buf()), ..Default::default() }.read()
    }

    fn item(dir: &Path, guid: &str, doc: Value) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(format!("{guid}.item")), doc.to_string()).unwrap();
    }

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
    fn an_online_manifest_does_not_hide_an_older_local_build() {
        let dir = tempfile::tempdir().unwrap();
        let game = LauncherGame {
            app_name: "Fortnite".into(),
            title: "Fortnite".into(),
            install_location: dir.path().to_string_lossy().into_owned(),
            version: "1".into(),
            v2: true,
        };
        let installs = Installs { games: vec![game], ..Default::default() };
        for (verified, folder, version) in
            [(false, dir.path().to_path_buf(), "1"), (true, dir.path().to_path_buf(), "2"), (false, dir.path().join("Other"), "2")]
        {
            let mut entry = record(&folder, "2");
            entry["needs_verification"] = json!(!verified);
            let mut installed = BTreeMap::from([("Fortnite".into(), entry)]);
            use_journal_versions(&mut installed, &installs);
            assert_eq!(installed["Fortnite"]["version"], version);
        }
    }

    #[test]
    fn focus_changes_do_not_keep_retrying_the_same_import() {
        let mut recheck = Recheck::default();
        let mut games = vec![LauncherGame {
            app_name: "Example".into(),
            title: "Example".into(),
            install_location: "Games".into(),
            version: "1".into(),
            v2: true,
        }];
        assert_eq!(recheck.untried(games.clone()), games);
        assert!(recheck.untried(games.clone()).is_empty());
        games[0].version = "2".into();
        assert_eq!(recheck.untried(games.clone()), games);
        assert!(recheck.untried(vec![]).is_empty());
        assert_eq!(recheck.untried(games.clone()), games);
    }

    #[test]
    fn both_launchers_share_one_list_and_a_migrated_game_is_imported_once() {
        use crate::cmd::testing::{fake_tool, Reply};
        use heronite_data::install_origins::{self, Origin};

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let paths = DataPaths::at(root.join("h"));
        let manifests = root.join("Manifests");
        let journal = root.join("installations.jsonl");
        for app in ["Fortnite", "Removed", "Classic"] {
            launcher_install(root, &manifests, app, app, json!({"AppVersionString":"1"}));
        }
        let metadata = library::metadata_dir(&paths);
        std::fs::create_dir_all(&metadata).unwrap();
        let folder = root.join("Epic Games").join("Fortnite");
        std::fs::create_dir_all(&folder).unwrap();
        let current = json!({
            "installationId":"GUIDFortnite", "artifactId":"Fortnite", "complete":true,
            "dir": folder, "platform":"Windows", "version":"2"
        });
        let deleted = json!({"installationId":"GUIDRemoved","deleted":true});
        std::fs::write(&journal, format!("{current}\n{deleted}\n")).unwrap();
        let both = Sources { manifests: Some(manifests), journal: Some(journal) }.read();
        assert_eq!(both.games.len(), 2);
        assert_eq!(both.games[0].app_name, "Classic");
        assert!(import_args(&both.games[0], false).contains(&"--with-dlcs".into()));
        std::fs::write(
            metadata.join("Fortnite.json"),
            json!({"metadata":{"title":"Fortnite","namespace":"fn","id":"catalog","releaseInfo":[{"platform":["Windows"]}]}}).to_string(),
        )
        .unwrap();
        let new = importable_from(&paths, &both);
        assert_eq!(new.len(), 1, "only the game the account owns");
        use heronite_launch::epic_launcher::installs::Registration;
        assert_eq!(both.registration("Fortnite", &folder.to_string_lossy()), Some(Registration::V2));
        assert_eq!(both.registration("Classic", &root.join("Classic").to_string_lossy()), Some(Registration::Classic));
        assert_eq!(both.registration("Fortnite", &root.join("Fortnite").to_string_lossy()), None);
        assert!(import_args(&new[0], true).contains(&"--with-dlcs".into()));
        let installed = json!({"Fortnite":record(&folder,"2")});
        let tool = fake_tool(root).on(
            &["import", "Fortnite", "--skip-dlcs"],
            Reply::new().write_file(paths.legendary_config_dir().join("installed.json"), &installed.to_string()),
        );
        let lg = Legendary::with_bin(tool.bin(), paths.legendary_config_dir());
        let (added, result) = import_games(&paths, &lg, &new);
        assert_eq!(added, 1, "{}", result.message);
        assert_eq!(tool.calls(), [format!("import Fortnite {} --platform Windows --skip-dlcs", folder.display())]);
        assert_eq!(install_origins::get(&paths, "legendary", "Fortnite").unwrap().origin, Origin::EpicLauncher);
        assert!(importable_from(&paths, &both).is_empty());
        let collection = heronite_data::Library::load_with(&paths, false).unwrap();
        let game = &collection.get("legendary_Fortnite").unwrap().game;
        assert!(game.is_installed);
        assert_eq!(
            heronite_launch::epic_launcher::install_uri(game),
            "com.epicgames.launcher://apps/fn%3Acatalog%3AFortnite?action=installer"
        );

        legendary_has(&paths, json!({"Fortnite":record(&folder,"1")}), &[("Fortnite", "2")]);
        assert_eq!(updated_by_launcher_from(&paths, &both), new);
    }

    #[test]
    fn a_reinstall_elsewhere_replaces_only_a_missing_copy() {
        use heronite_data::install_health::{MountPoint, Mounts};
        use heronite_data::install_origins::{self, Origin};

        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("h"));
        let old = dir.path().join("Old");
        let new = dir.path().join("New");
        let journal = dir.path().join("installations.jsonl");
        let point = old.ancestors().last().unwrap().to_path_buf();
        let mounts = Mounts::from_entries(vec![MountPoint { point, fs: "ext4".into(), source: "/dev/root".into() }]);
        let metadata = library::metadata_dir(&paths);
        std::fs::create_dir_all(&metadata).unwrap();
        std::fs::write(metadata.join("Fortnite.json"), "{}").unwrap();
        std::fs::create_dir(&new).unwrap();
        let entry = json!({"installationId":"new","artifactId":"Fortnite","dir":new,"platform":"Windows","complete":true});
        std::fs::write(&journal, entry.to_string()).unwrap();
        let installs = Sources { journal: Some(journal), ..Default::default() }.read();
        assert_eq!(installs.registration("Fortnite", &old.to_string_lossy()), None);
        for recorded in [false, true] {
            legendary_has(&paths, json!({"Fortnite":record(&old,"1")}), &[]);
            if recorded {
                install_origins::record(&paths, "legendary", "Fortnite", Origin::EpicLauncher, &old.to_string_lossy()).unwrap();
            }
            std::fs::create_dir(&old).unwrap();
            std::fs::write(old.join("Game.exe"), "game").unwrap();
            assert_eq!(reconcile_uninstalled_from(&paths, &installs, &mounts), 0);
            assert!(importable_from(&paths, &installs).is_empty());
            std::fs::remove_dir_all(&old).unwrap();
            assert_eq!(reconcile_uninstalled_from(&paths, &installs, &mounts), 1);
            assert_eq!(importable_from(&paths, &installs)[0].install_location, new.to_string_lossy());
        }
    }

    #[test]
    fn v2_only_forgets_a_missing_import_after_a_confirmed_removal() {
        use heronite_data::install_health::{MountPoint, Mounts};
        use heronite_data::install_origins::{self, Origin};

        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("h"));
        let folder = dir.path().join("Rocket League");
        let path = dir.path().join("installations.jsonl");
        let source = Sources { journal: Some(path.clone()), ..Default::default() };
        let root = folder.ancestors().last().unwrap().to_path_buf();
        let mounts = Mounts::from_entries(vec![MountPoint { point: root, fs: "ext4".into(), source: "/dev/root".into() }]);
        legendary_has(&paths, json!({"Sugar":record(&folder,"1"),"Local":record(&folder,"1")}), &[]);
        // A manual import (including the workaround for #843) has no origin.
        std::fs::create_dir(&folder).unwrap();
        let installed = json!({"installationId":"one","artifactId":"Sugar","dir":folder,"platform":"Windows","complete":true});
        std::fs::write(&path, installed.to_string()).unwrap();
        assert_eq!(reconcile_uninstalled_from(&paths, &source.read(), &mounts), 0);
        assert_eq!(install_origins::get(&paths, "legendary", "Sugar").unwrap().origin, Origin::EpicLauncher);
        assert!(install_origins::get(&paths, "legendary", "Local").is_none());
        std::fs::remove_dir(&folder).unwrap();
        let pending = json!({"installationId":"one","artifactId":"Sugar","dir":folder,"platform":"Windows","complete":false});
        let deleted = json!({"installationId":"one","deleted":true});
        for (data, removed) in [(pending.to_string(), 0), (format!("{pending}\n{{"), 0), (format!("{pending}\n{deleted}"), 1)] {
            std::fs::write(&path, data).unwrap();
            assert_eq!(reconcile_uninstalled_from(&paths, &source.read(), &mounts), removed);
        }
        assert_eq!(library::installed_games(&paths).keys().map(String::as_str).collect::<Vec<_>>(), ["Local"]);
    }

    #[test]
    fn v2_removal_retires_a_migrated_egl_sync_record_without_touching_classic_manifests() {
        use heronite_data::install_health::{MountPoint, Mounts};
        use heronite_data::install_origins::{self, Origin};

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let paths = DataPaths::at(root.join("h"));
        let manifests = root.join("Manifests");
        let journal = root.join("installations.jsonl");
        let sources = Sources { manifests: Some(manifests.clone()), journal: Some(journal.clone()) };
        let point = root.ancestors().last().unwrap().to_path_buf();
        let mounts = Mounts::from_entries(vec![MountPoint { point, fs: "ext4".into(), source: "/dev/root".into() }]);
        let mut installed = json!({});
        for app in ["Migrated", "Classic"] {
            launcher_install(root, &manifests, app, app, json!({}));
            installed[app] = record(&root.join(app), "1");
            installed[app]["egl_guid"] = json!(format!("GUID{app}"));
        }
        legendary_has(&paths, installed, &[]);
        let live = json!({"installationId":"GUIDMigrated","artifactId":"Migrated","dir":root.join("Migrated"),"platform":"Windows","complete":true});
        std::fs::write(&journal, live.to_string()).unwrap();
        assert_eq!(reconcile_uninstalled_from(&paths, &sources.read(), &mounts), 0);
        assert_eq!(install_origins::get(&paths, "legendary", "Migrated").unwrap().origin, Origin::EpicLauncher);
        assert!(install_origins::get(&paths, "legendary", "Classic").is_none());
        std::fs::remove_dir_all(root.join("Migrated")).unwrap();
        std::fs::write(&journal, json!({"installationId":"GUIDMigrated","deleted":true}).to_string()).unwrap();
        assert_eq!(reconcile_uninstalled_from(&paths, &sources.read(), &mounts), 1);
        assert_eq!(library::installed_games(&paths).keys().map(String::as_str).collect::<Vec<_>>(), ["Classic"]);
        for app in ["Migrated", "Classic"] {
            assert!(manifests.join(format!("GUID{app}.item")).is_file());
        }
    }

    #[test]
    fn launcher_games_are_only_importable_while_epic_reading_is_on() {
        let dir = tempfile::tempdir().unwrap();
        let manifests = dir.path().join("Manifests");
        let paths = DataPaths::at(dir.path().join("h"));
        launcher_install(dir.path(), &manifests, "One", "One", json!({}));
        let metadata = library::metadata_dir(&paths);
        std::fs::create_dir_all(&metadata).unwrap();
        std::fs::write(metadata.join("One.json"), "{}").unwrap();
        assert_eq!(importable_from(&paths, &classic(&manifests)).len(), 1);
        Source::Epic.set_enabled(&paths, false).unwrap();
        assert!(importable_from(&paths, &classic(&manifests)).is_empty());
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
        std::fs::create_dir_all(at("Updating").join(".egstore").join("bps")).unwrap();
        std::fs::create_dir_all(at("Pending").join(".egstore").join("Pending")).unwrap();
        std::fs::write(at("Pending").join(".egstore").join("Pending").join("chunk"), "x").unwrap();
        let fortnite = at("Fortnite").to_string_lossy().to_uppercase().replace('/', "\\") + "\\";
        legendary_has(
            &data_paths,
            json!({
                "Fortnite": {"version": "1", "platform": "Windows", "install_path": fortnite, "egl_guid": ""},
                "Older": record(&at("Older"), "2"),
                "Same": record(&at("Same"), "2"),
                "Synced": {"version": "1", "platform": "Windows", "install_path": at("Synced").to_string_lossy(), "egl_guid": "GUIDSynced"},
                "Elsewhere": record(&dir.path().join("other").join("Elsewhere"), "1"),
                "Updating": record(&at("Updating"), "1"),
                "Pending": record(&at("Pending"), "1"),
            }),
            &apps.map(|app| (app, "2")),
        );
        let names: Vec<String> = updated_by_launcher_from(&data_paths, &classic(&manifests)).into_iter().map(|g| g.app_name).collect();
        assert_eq!(names, ["Fortnite"]);
        Source::Epic.set_enabled(&data_paths, false).unwrap();
        assert!(updated_by_launcher_from(&data_paths, &classic(&manifests)).is_empty());
        Source::Epic.set_enabled(&data_paths, true).unwrap();
        legendary_has(&data_paths, json!({"Fortnite": record(&at("Fortnite"), "1")}), &[("Fortnite", "3")]);
        assert!(updated_by_launcher_from(&data_paths, &classic(&manifests)).is_empty());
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

        let leftover_dir = dir.path().join("Fortnite");
        std::fs::create_dir_all(leftover_dir.join("Logs")).unwrap();
        std::fs::write(leftover_dir.join("Logs").join("crash.log"), "x").unwrap();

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
        Source::Epic.set_enabled(&data_paths, false).unwrap();
        assert_eq!(reconcile_uninstalled_from(&data_paths, &classic(&manifests), &mounts), 0);
        Source::Epic.set_enabled(&data_paths, true).unwrap();
        assert_eq!(reconcile_uninstalled_from(&data_paths, &classic(&manifests), &mounts), 1);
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
        assert_eq!(reconcile_uninstalled_from(&data_paths, &classic(&manifests), &mounts), 0);
        let remaining = library::installed_games(&data_paths);
        assert!(remaining.contains_key("Moving") && remaining.contains_key("Updating"));
        let origins: Vec<String> =
            install_origins::by_origin(&data_paths, Origin::EpicLauncher).into_iter().map(|(_, app, _)| app).collect();
        assert!(origins.contains(&"Moving".to_string()) && origins.contains(&"Updating".to_string()), "{origins:?}");

        std::fs::remove_file(moves::journal_path(&data_paths)).unwrap();
        std::fs::remove_dir_all(updating_dir.join(".egstore")).unwrap();
        assert_eq!(reconcile_uninstalled_from(&data_paths, &classic(&manifests), &mounts), 2);
    }
}
