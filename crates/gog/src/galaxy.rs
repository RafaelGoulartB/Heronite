//! Games GOG Galaxy installed on this PC (Windows), shown as installed without downloading them again.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::Result;
use heronite_data::store_libraries::Source;
use heronite_data::DataPaths;
use serde_json::json;

use crate::disk::dir_size;
use crate::installed::{self, Installed, GALAXY_KEY};
use crate::{lang, library};

/// Galaxy's key of installed games (the 32-bit view: Galaxy is a 32-bit program).
pub const GAMES_KEY: &str = r"SOFTWARE\WOW6432Node\GOG.com\Games";

/// The values of one game's key that matter here.
#[cfg(windows)]
const VALUES: [&str; 7] = ["path", "gameName", "buildId", "ver", "langCode", "language", "dependsOn"];

/// One key below [`GAMES_KEY`]: its name (the game's id) and its text values.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    pub values: BTreeMap<String, String>,
}

impl Entry {
    fn get(&self, name: &str) -> &str {
        self.values.get(name).map(|v| v.trim()).unwrap_or("")
    }
}

/// The keys below `key` of the registry (Windows; nothing elsewhere).
#[cfg(windows)]
pub fn read_entries(hive: heronite_platform::registry::Hive, key: &str) -> Vec<Entry> {
    use heronite_platform::registry;
    registry::subkeys(hive, key)
        .into_iter()
        .map(|id| {
            let sub = format!(r"{key}\{id}");
            let values = VALUES.iter().filter_map(|v| Some((v.to_string(), registry::string(hive, &sub, v)?))).collect();
            Entry { id, values }
        })
        .collect()
}

/// Galaxy's installed games on this PC; empty without Galaxy (or off Windows).
pub fn galaxy_entries() -> Vec<Entry> {
    #[cfg(windows)]
    {
        read_entries(heronite_platform::registry::Hive::LocalMachine, GAMES_KEY)
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// Whether GOG Galaxy has a game in `folder` or inside it.
pub fn owns_folder(folder: &str) -> bool {
    galaxy_entries().iter().any(|e| heronite_data::install_origins::is_within(e.get("path"), folder))
}

/// Whether GOG Galaxy has `app_name` installed, wherever it is.
pub fn has_installed(app_name: &str) -> bool {
    galaxy_entries().iter().any(|e| e.id == app_name && !e.get("path").is_empty())
}

/// Whether GOG Galaxy has installed games on this PC (no files read).
pub fn has_games() -> bool {
    #[cfg(windows)]
    {
        !heronite_platform::registry::subkeys(heronite_platform::registry::Hive::LocalMachine, GAMES_KEY).is_empty()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// What [`import`] changed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    /// Games newly shown as installed.
    pub added: Vec<String>,
    /// Games Galaxy no longer has, taken off the list.
    pub removed: Vec<String>,
    /// Galaxy games already listed (their record refreshed).
    pub kept: usize,
    /// Those of them Galaxy moved or updated.
    pub changed: usize,
}

/// Records GOG Galaxy's games of the library as installed (see the module
/// docs).
pub fn import(paths: &DataPaths) -> Result<Report> {
    if !Source::Gog.enabled(paths) {
        return Ok(Report::default());
    }
    import_from(paths, &galaxy_entries())
}

/// The language code of an entry: `langCode`, else the English name in `language`, else `en-US`.
fn language(entry: &Entry) -> String {
    if !entry.get("langCode").is_empty() {
        return entry.get("langCode").to_string();
    }
    lang::code_of(entry.get("language")).unwrap_or("en-US").to_string()
}

/// [`import`] with the entries given (tests use fixtures).
pub fn import_from(paths: &DataPaths, entries: &[Entry]) -> Result<Report> {
    let mut report = Report::default();
    if !Source::Gog.enabled(paths) {
        return Ok(report);
    }
    let current = installed::load(paths);
    let usable = |e: &&Entry| {
        let path = e.get("path");
        !e.id.is_empty() && !path.is_empty() && Path::new(path).join(format!("goggame-{}.info", e.id)).is_file()
    };
    let games: Vec<&Entry> = entries.iter().filter(usable).filter(|e| e.get("dependsOn").is_empty()).collect();

    for game in &games {
        let old = current.iter().find(|i| i.app_name == game.id);
        // Heronite's own install, or a game of another account.
        if old.is_some_and(|o| !o.from_galaxy()) || !library::owns(paths, &game.id) {
            continue;
        }
        let path = game.get("path").trim_end_matches(['\\', '/']).to_string();
        let mut entry = Installed::new(&game.id);
        entry.platform = "windows".into();
        entry.install_size = match old.filter(|o| o.install_path == path && !o.install_size.is_empty()) {
            Some(o) => o.install_size.clone(),
            None => heronite_epic::util::file_size(dir_size(Path::new(&path)) as f64),
        };
        entry.install_path = path;
        entry.version = game.get("ver").to_string();
        entry.build_id = game.get("buildId").to_string();
        entry.language = language(game);
        entry.installed_dlcs =
            entries.iter().filter(usable).filter(|d| d.get("dependsOn") == game.id && d.id != game.id).map(|d| d.id.clone()).collect();
        entry.extra.insert(GALAXY_KEY.into(), json!(true));
        // Also for games imported before origins were recorded: GOG Galaxy starts the games it
        // installed by this record.
        let _ = heronite_data::install_origins::record(
            paths,
            "gog",
            &game.id,
            heronite_data::install_origins::Origin::GogGalaxy,
            &entry.install_path,
        );
        if old == Some(&entry) {
            report.kept += 1;
            continue;
        }
        installed::upsert(paths, &entry)?;
        library::sync_install_state(paths, &game.id, Path::new(&entry.install_path).file_name().and_then(|n| n.to_str()));
        // Galaxy ran the game's installers when it installed it.
        if let Err(e) = heronite_launch::native_setup::record(paths, "gog", &game.id, &entry.install_path) {
            log::warn!("recording the setup of GOG game {}: {e:#}", game.id);
        }
        match old {
            Some(_) => {
                report.kept += 1;
                report.changed += 1;
            }
            None => report.added.push(game.id.clone()),
        }
    }

    let mounts = heronite_data::install_health::Mounts::current();
    let cache = heronite_data::install_health::MountCache::load(paths);
    for gone in current.iter().filter(|i| i.from_galaxy() && !games.iter().any(|g| g.id == i.app_name)) {
        // Keep the entry when Galaxy still lists the game and its volume is simply unmounted.
        let still_in_registry = entries.iter().any(|e| e.id == gone.app_name && !e.get("path").is_empty());
        let key = format!("gog_{}", gone.app_name);
        if still_in_registry
            && !gone.install_path.is_empty()
            && heronite_data::install_health::is_path_storage_unavailable(Path::new(&gone.install_path), cache.get(&key), &mounts)
        {
            continue;
        }
        installed::remove(paths, &gone.app_name)?;
        heronite_data::install_origins::forget(paths, "gog", &gone.app_name);
        crate::updates::forget(paths, &gone.app_name);
        heronite_launch::native_setup::forget(paths, "gog", &gone.app_name);
        library::sync_install_state(paths, &gone.app_name, None);
        report.removed.push(gone.app_name.clone());
    }
    if !report.added.is_empty() || !report.removed.is_empty() {
        log::info!("GOG Galaxy: {} games added, {} taken off the list", report.added.len(), report.removed.len());
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd::testing::{setup, sign_in};
    use heronite_epic::cache_store::CacheStore;

    fn entry(id: &str, values: &[(&str, &str)]) -> Entry {
        Entry { id: id.into(), values: values.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect() }
    }

    fn folder(dir: &Path, name: &str, id: &str) -> String {
        let game = dir.join("GOG Galaxy").join("Games").join(name);
        std::fs::create_dir_all(&game).unwrap();
        std::fs::write(game.join(format!("goggame-{id}.info")), "{}").unwrap();
        std::fs::write(game.join("game.exe"), [0u8; 2048]).unwrap();
        game.display().to_string()
    }

    fn library(paths: &DataPaths, ids: &[&str]) {
        let games: Vec<_> = ids.iter().map(|id| json!({"app_name": id, "title": id, "is_installed": false, "install": {}})).collect();
        CacheStore::new(paths, "gog_library", None).set("games", json!(games)).unwrap();
    }

    #[test]
    fn galaxy_games_of_the_library_show_as_installed() {
        let (dir, paths) = setup();
        sign_in(&paths);
        library(&paths, &["1", "2", "3"]);
        let one = folder(dir.path(), "One", "1");
        let dlc_dir = one.clone();
        std::fs::write(Path::new(&dlc_dir).join("goggame-11.info"), "{}").unwrap();
        let two = folder(dir.path(), "Two", "2");
        let foreign = folder(dir.path(), "Foreign", "9");
        let entries = [
            entry(
                "1",
                &[
                    ("path", &format!("{one}{}", std::path::MAIN_SEPARATOR)),
                    ("gameName", "One"),
                    ("buildId", "555"),
                    ("ver", "1.2"),
                    ("langCode", "de-DE"),
                ],
            ),
            entry("11", &[("path", &one), ("dependsOn", "1")]),
            entry("2", &[("path", &two), ("language", "French")]),
            entry("9", &[("path", &foreign)]),
            entry("3", &[("path", &dir.path().join("gone").display().to_string())]),
            entry("4", &[]),
        ];
        let report = import_from(&paths, &entries).unwrap();
        assert_eq!(report.added, ["1", "2"]);

        let got = installed::get(&paths, "1").unwrap();
        assert!(got.from_galaxy());
        assert_eq!(got.install_path, one);
        assert_eq!((got.platform.as_str(), got.version.as_str(), got.build_id.as_str()), ("windows", "1.2", "555"));
        assert_eq!((got.language.as_str(), got.installed_dlcs.clone()), ("de-DE", vec!["11".to_string()]));
        assert_eq!(got.install_size, "2 KiB");
        assert_eq!(installed::get(&paths, "2").unwrap().language, "fr-FR");
        assert!(heronite_launch::native_setup::is_recorded(&paths, "gog", "1", &one));
        assert!(installed::get(&paths, "9").is_none() && installed::get(&paths, "3").is_none());
        let game = library::game_info(&paths, "1").unwrap();
        assert_eq!((game["is_installed"].as_bool(), game["folder_name"].as_str()), (Some(true), Some("One")));

        // An entry imported before origins were recorded gets one.
        heronite_data::install_origins::forget(&paths, "gog", "1");
        let report = import_from(&paths, &entries).unwrap();
        assert_eq!((report.added.len(), report.removed.len(), report.kept, report.changed), (0, 0, 2, 0));
        let origin = heronite_data::install_origins::get(&paths, "gog", "1").map(|o| o.origin);
        assert_eq!(origin, Some(heronite_data::install_origins::Origin::GogGalaxy));
        let moved = folder(dir.path(), "One moved", "1");
        let mut after = entries.clone();
        after[0].values.insert("path".into(), moved.clone());
        let report = import_from(&paths, &after).unwrap();
        assert_eq!((report.kept, report.changed), (2, 1));
        assert_eq!(installed::get(&paths, "1").unwrap().install_path, moved);
        import_from(&paths, &entries).unwrap();
        // A stale registry read must not mark installations as removed after opting out.
        Source::Gog.set_enabled(&paths, false).unwrap();
        assert_eq!(import_from(&paths, &entries[..2]).unwrap(), Report::default());
        assert!(installed::get(&paths, "2").is_some());
        Source::Gog.set_enabled(&paths, true).unwrap();
        let report = import_from(&paths, &entries[..2]).unwrap();
        assert_eq!(report.removed, ["2"]);
        assert!(installed::get(&paths, "2").is_none());
        assert!(Path::new(&two).join("game.exe").exists());
        assert_eq!(library::game_info(&paths, "2").unwrap()["is_installed"], false);
    }

    #[test]
    fn galaxys_files_are_never_moved_updated_repaired_or_deleted() {
        let (dir, paths) = setup();
        library(&paths, &["1"]);
        let one = folder(dir.path(), "One", "1");
        import_from(&paths, &[entry("1", &[("path", &one)])]).unwrap();
        let cancel = heronite_data::proc::Cancel::new();
        let err = crate::ops::move_install(&paths, "1", &dir.path().join("elsewhere").display().to_string(), &cancel, &mut |_| {});
        assert!(err.unwrap_err().to_string().contains("GOG Galaxy"));
        let g = crate::cmd::Gogdl::with_bin("gogdl", &paths);
        assert!(crate::ops::repair(&paths, &g, "1", &cancel, &mut |_| {}).unwrap_err().to_string().contains("GOG Galaxy"));
        let note = crate::ops::uninstall(&paths, "1").unwrap().expect("a note");
        assert!(note.contains("GOG Galaxy"), "{note}");
        assert!(Path::new(&one).join("game.exe").exists());
        assert!(installed::get(&paths, "1").is_none());
    }
}
