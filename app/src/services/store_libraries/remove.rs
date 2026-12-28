use std::collections::HashSet;
use std::fs;
use std::path::Path;

use heronite_data::library::metadata_key;
use heronite_data::models::{ArtFile, LocalMetaFile, MetadataFile, SessionsFile};
use heronite_data::store_libraries::{self, Source};
use heronite_data::{json_store, DataPaths};
use heronite_shortcuts::menu::Roots;
use serde_json::Value;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Removal {
    pub removed: usize,
    pub running: usize,
}

/// Whether a command line (its words) starts one of the `gone` games: it ends with `--launch <runner> <app name>`, as the shortcuts of this app do.
fn launches<'a>(words: impl IntoIterator<Item = &'a str>, runner: &str, gone: &HashSet<String>) -> bool {
    let words: Vec<&str> = words.into_iter().collect();
    matches!(words.as_slice(), [.., "--launch", r, app] if *r == runner && gone.contains(*app))
}

/// Whether the shortcut file starts one of the `gone` games.
fn starts_one(file: &Path, runner: &str, gone: &HashSet<String>) -> bool {
    match file.extension().and_then(|e| e.to_str()) {
        Some("desktop") => fs::read_to_string(file).is_ok_and(|text| {
            text.lines().filter_map(|l| l.strip_prefix("Exec=")).any(|exec| launches(exec.split_whitespace(), runner, gone))
        }),
        // The shell splits the arguments of a `.lnk` file as the program sees them.
        #[cfg(windows)]
        Some("lnk") => heronite_platform::shortcut::read(file)
            .is_ok_and(|link| launches(heronite_platform::shortcut::split_args(&link.arguments).iter().map(String::as_str), runner, gone)),
        _ => false,
    }
}

/// Removes the desktop and menu shortcuts that start one of the `gone` games, found by what they run (`--launch <runner> <app name>`), not by their title: another game with the same title (a GOG copy of the same game) keeps its own.
pub(in crate::services) fn remove_shortcuts(roots: &Roots, runner: &str, gone: &HashSet<String>) {
    for dir in roots.desktop.iter().chain([&roots.applications]) {
        let Ok(files) = fs::read_dir(dir) else { continue };
        for file in files.flatten().map(|f| f.path()).filter(|p| starts_one(p, runner, gone)) {
            match fs::remove_file(&file) {
                Ok(()) => log::info!("shortcut removed: {}", file.display()),
                Err(e) => log::warn!("Could not remove shortcut {}: {e}", file.display()),
            }
        }
    }
}

/// The `appName` entries of Heroic's `games.recent|favourites|hidden` lists.
fn drop_from_lists(paths: &DataPaths, gone: &HashSet<String>) -> anyhow::Result<()> {
    json_store::update_value(&paths.store_config(), |doc| {
        for list in ["recent", "favourites", "hidden"] {
            if let Some(items) = doc.get_mut("games").and_then(|g| g.get_mut(list)).and_then(Value::as_array_mut) {
                items.retain(|v| v.get("appName").and_then(Value::as_str).is_none_or(|a| !gone.contains(a)));
            }
        }
        Ok(())
    })
}

/// The app names are shared by several files (play time, sessions, favourites).
/// Keep those records if another runner still has the same id.
fn clean_up(paths: &DataPaths, roots: &Roots, runner: &str, gone: &HashSet<String>) -> anyhow::Result<()> {
    let others = store_libraries::other_names(paths, runner)?;
    let unique: HashSet<String> = gone.difference(&others).cloned().collect();
    remove_shortcuts(roots, runner, gone);
    let keys: HashSet<String> = gone.iter().map(|app| metadata_key(runner, app)).collect();
    let mut first_error: Option<anyhow::Error> = None;
    let mut step = |result: anyhow::Result<()>| {
        if let Err(e) = result {
            log::warn!("Removing {runner} games: {e:#}");
            first_error.get_or_insert(e);
        }
    };
    step(json_store::update::<SessionsFile, _>(&paths.sessions(), |f| {
        f.sessions.retain(|app, _| !unique.contains(app));
        Ok(())
    }));
    step(json_store::update::<ArtFile, _>(&paths.art(), |f| {
        f.games.retain(|key, _| !keys.contains(key));
        Ok(())
    }));
    step(json_store::update::<MetadataFile, _>(&paths.metadata(), |f| {
        f.games.retain(|key, _| !keys.contains(key));
        Ok(())
    }));
    step(heronite_metadata::review::update(paths, |f| {
        f.games.retain(|key, _| !keys.contains(key));
        Ok(())
    }));
    step(json_store::update_value(&paths.timestamps(), |doc| {
        if let Some(map) = doc.as_object_mut() {
            map.retain(|app, _| !unique.contains(app));
        }
        Ok(())
    }));
    step(drop_from_lists(paths, &unique));
    if runner != "sideload" {
        step(json_store::update_if_changed::<LocalMetaFile, _>(&paths.local_meta(), |f| {
            f.games.retain(|app, m| m.runner != runner || !unique.contains(app));
            Ok(())
        }));
    }
    for app in gone {
        // The pictures the app saved for the game (its own art and the metadata's).
        let _ = fs::remove_dir_all(paths.art_dir().join(heronite_metadata::util::folder_name(runner, app)));
        heronite_metadata::images::remove_metadata_art(paths, runner, app);
    }
    if let Some(e) = first_error {
        return Err(e);
    }
    Ok(())
}

/// Keep the metadata that identifies these imports until cleanup succeeds,
/// so a partial failure can be retried.
pub(in crate::services) fn remove_sideload(paths: &DataPaths, roots: &Roots, gone: &HashSet<String>) -> anyhow::Result<usize> {
    if gone.is_empty() {
        return Ok(0);
    }
    json_store::update_value(&paths.sideload_library(), |doc| {
        if let Some(games) = doc.get_mut("games").and_then(Value::as_array_mut) {
            games.retain(|g| g.get("app_name").and_then(Value::as_str).is_none_or(|a| !gone.contains(a)));
        }
        Ok(())
    })?;
    clean_up(paths, roots, "sideload", gone)?;
    json_store::update::<LocalMetaFile, _>(&paths.local_meta(), |f| {
        f.games.retain(|app, _| !gone.contains(app));
        Ok(())
    })?;
    Ok(gone.len())
}

pub(super) fn run(
    paths: &DataPaths,
    roots: &Roots,
    source: Source,
    mut entries: HashSet<String>,
    busy: &HashSet<String>,
) -> Result<Removal, String> {
    entries.retain(|app| !busy.contains(app));
    let result = if entries.is_empty() {
        Ok(0)
    } else if let Some((file, key)) = source.catalogue(paths) {
        // The catalogue is a cache. Leave the store's installation records and login intact.
        clean_up(paths, roots, source.runner(), &entries).and_then(|()| {
            json_store::update_value_if_changed(&file, |doc| {
                if let Some(games) = doc.get_mut(key).and_then(Value::as_array_mut) {
                    games.retain(|game| {
                        let dlc = game.pointer("/install/is_dlc").and_then(Value::as_bool) == Some(true);
                        !(busy.is_empty() && dlc || game.get("app_name").and_then(Value::as_str).is_some_and(|app| entries.contains(app)))
                    });
                }
                Ok(entries.len())
            })
        })
    } else {
        remove_sideload(paths, roots, &entries)
    };
    result.map(|removed| Removal { removed, running: busy.len() }).map_err(|e| format!("{e:#}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_data::clients::Client;
    use serde_json::json;

    fn roots(paths: &DataPaths) -> Roots {
        Roots { desktop: None, applications: paths.root.join("menu") }
    }

    #[test]
    fn each_client_and_xbox_leave_manual_other_and_running_games_alone() {
        for source in Client::ALL.map(Source::Client).into_iter().chain([Source::Xbox]) {
            let dir = tempfile::tempdir().unwrap();
            let paths = DataPaths::at(dir.path());
            let kind = if source == Source::Xbox { "xbox" } else { "client" };
            let game = |app: &str, store: &str, launch: &str| {
                json!({
                    "runner": "sideload", "appName": app, "source": store, "launchKind": launch
                })
            };
            let metas = json!({"games":{
                "installed": game("installed", source.id(), kind),
                "owned": game("owned", source.id(), kind),
                "running": game("running", source.id(), kind),
                "manual": game("manual", source.id(), "executable"),
                "other": game("other", "steam", "steam-uri")
            }});
            json_store::write(&paths.local_meta(), &metas).unwrap();
            let games: Vec<_> = metas["games"]
                .as_object()
                .unwrap()
                .keys()
                .map(|app| json!({"app_name":app, "runner":"sideload", "is_installed":app != "owned"}))
                .collect();
            json_store::write(&paths.sideload_library(), &json!({"games": games})).unwrap();
            let busy = HashSet::from(["running".to_string()]);
            let report = run(&paths, &roots(&paths), source, source.added(&paths).unwrap(), &busy).unwrap();
            assert_eq!(report, Removal { removed: 2, running: 1 });
            assert_eq!(source.added(&paths).unwrap(), busy);
            let left = json_store::read_value(&paths.sideload_library()).unwrap();
            let meta = json_store::read_value(&paths.local_meta()).unwrap();
            assert_eq!(left["games"].as_array().unwrap().len(), 3);
            for app in ["manual", "other", "running"] {
                assert!(left["games"].as_array().unwrap().iter().any(|g| g["app_name"] == app));
                assert!(meta["games"].get(app).is_some());
            }
        }
    }

    #[test]
    fn account_stores_keep_installations_and_do_not_clean_up_another_runners_copy() {
        for source in [Source::Epic, Source::Gog, Source::Amazon, Source::Itch] {
            let dir = tempfile::tempdir().unwrap();
            let paths = DataPaths::at(dir.path());
            let roots = roots(&paths);
            fs::create_dir(&roots.applications).unwrap();
            let program = paths.root.join("game.exe");
            fs::write(&program, "untouched").unwrap();
            let (file, key) = source.catalogue(&paths).unwrap();
            let runner = source.runner();
            let catalogue = json!({"__timestamp":{(key):"today"}, "unrelated":42, (key):[
                {"app_name":"ours","runner":runner, "install":{"install_path":program}, "is_installed":true},
                {"app_name":"shared","runner":runner},
                {"app_name":"queued","runner":runner},
                {"app_name":"dlc","runner":runner,"install":{"is_dlc":true}}
            ]});
            json_store::write(&file, &catalogue).unwrap();
            let manual = json!({"games":[{"app_name":"shared","runner":"sideload","title":"Manual"}]});
            json_store::write(&paths.sideload_library(), &manual).unwrap();
            json_store::write(&paths.timestamps(), &json!({"ours":{}, "shared":{}, "queued":{}})).unwrap();
            json_store::write(&paths.store_config(), &json!({"games":{"hidden":[{"appName":"shared"},{"appName":"ours"}]}})).unwrap();
            let shortcut = roots.applications.join("game.desktop");
            let other = roots.applications.join("other.desktop");
            fs::write(&shortcut, format!("Exec=heronite --launch {runner} shared")).unwrap();
            fs::write(&other, "Exec=heronite --launch sideload shared").unwrap();

            let busy = HashSet::from(["queued".to_string()]);
            let entries = source.added(&paths).unwrap();
            assert_eq!(entries.len(), 3);
            let report = run(&paths, &roots, source, entries, &busy).unwrap();
            assert_eq!(report, Removal { removed: 2, running: 1 });
            assert_eq!(source.added(&paths).unwrap(), busy);
            assert_eq!(json_store::read_value(&paths.sideload_library()).unwrap(), manual);
            assert_eq!(json_store::read_value(&paths.timestamps()).unwrap(), json!({"shared":{}, "queued":{}}));
            assert_eq!(json_store::read_value(&paths.store_config()).unwrap()["games"]["hidden"], json!([{"appName":"shared"}]));
            assert!(other.is_file() && !shortcut.exists());
            assert_eq!(fs::read_to_string(program).unwrap(), "untouched");
            assert_eq!(run(&paths, &roots, source, busy, &HashSet::new()).unwrap().removed, 1);
            let cache = json_store::read_value(&file).unwrap();
            assert_eq!(cache[key], json!([]));
            assert_eq!(cache["unrelated"], 42);
        }
    }
}
