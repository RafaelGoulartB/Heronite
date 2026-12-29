use std::collections::{BTreeSet, HashSet};

use anyhow::Result;
use heronite_data::models::{GameInfo, LocalGameMeta, LocalMetaFile};
use heronite_data::store_entries::{self, windows_entry};
use heronite_data::xbox::{LastSync, XboxPrefs, LAUNCH_KIND, SOURCE, STORE_ID_KEY, TITLE_ID_KEY};
use heronite_data::{json_store, DataPaths};
use serde_json::{json, Value};

use crate::XboxGame;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Report {
    pub added: usize,
    pub updated: usize,
}

/// The Collection's app name of a package family: `xbox_<family>`, lowercase, characters other than ASCII letters, digits and `-` as `_`.
pub fn app_name(family: &str) -> String {
    let id: String = family.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c.to_ascii_lowercase() } else { '_' }).collect();
    format!("{SOURCE}_{id}")
}

fn entry(app: &str, game: &XboxGame) -> GameInfo {
    windows_entry(app, &game.title, true, Some(&game.folder))
}

fn meta(app: &str, game: &XboxGame, status: &str) -> LocalGameMeta {
    let mut meta = LocalGameMeta {
        app_name: app.to_string(),
        runner: "sideload".into(),
        source: SOURCE.into(),
        launch_kind: LAUNCH_KIND.into(),
        store_game_id: Some(game.family.clone()),
        title: game.title.clone(),
        launcher_args: Some(game.aumid()),
        completion_status_id: Some(status.to_string()),
        ..Default::default()
    };
    set_title_id(&mut meta, game);
    meta
}

/// Writes the game's title id and Store product id into its metadata, when
/// its files name them.
fn set_title_id(meta: &mut LocalGameMeta, game: &XboxGame) -> bool {
    let mut changed = false;
    for (key, value) in [(TITLE_ID_KEY, &game.title_id), (STORE_ID_KEY, &game.store_id)] {
        let Some(id) = value else { continue };
        if meta.extra.get(key).and_then(Value::as_str) != Some(id.as_str()) {
            meta.extra.insert(key.into(), json!(id));
            changed = true;
        }
    }
    changed
}

pub fn sync(paths: &DataPaths, games: &[XboxGame]) -> Result<Report> {
    let removed = XboxPrefs::load(paths).removed;
    let mut names: Vec<(String, &XboxGame)> = Vec::new();
    for game in games.iter().filter(|g| !g.family.trim().is_empty()) {
        let app = app_name(&game.family);
        if !names.iter().any(|(a, _)| *a == app) {
            names.push((app, game));
        }
    }
    let present: BTreeSet<String> = names.iter().map(|(a, _)| a.clone()).collect();
    let fresh: Vec<(GameInfo, &XboxGame)> = names.iter().filter(|(a, _)| !removed.contains(a)).map(|(a, g)| (entry(a, g), *g)).collect();

    let metas: LocalMetaFile = json_store::read(&paths.local_meta())?;
    let ours: HashSet<String> =
        metas.games.values().filter(|m| m.source == SOURCE && m.launch_kind == LAUNCH_KIND).map(|m| m.app_name.clone()).collect();
    let statuses = heronite_data::status::load_statuses(paths).unwrap_or_else(|_| heronite_data::status::default_statuses());
    let mut changed: BTreeSet<String> = BTreeSet::new();
    json_store::update_if_changed::<LocalMetaFile, _>(&paths.local_meta(), |file| {
        for (info, game) in &fresh {
            match file.games.get_mut(&info.app_name) {
                Some(m) => {
                    let aumid = game.aumid();
                    if m.launcher_args.as_deref() != Some(aumid.as_str()) {
                        m.launcher_args = Some(aumid);
                        changed.insert(info.app_name.clone());
                    }
                    if set_title_id(m, game) {
                        changed.insert(info.app_name.clone());
                    }
                }
                None => {
                    let status = heronite_data::status::inferred_status_id(0.0, &statuses);
                    file.games.insert(info.app_name.clone(), meta(&info.app_name, game, &status));
                }
            }
        }
        Ok(())
    })?;

    let added = store_entries::sync(paths, &fresh, &ours, |app| !present.contains(app), &mut changed)?;
    let report = Report { added, updated: changed.len() };

    let touched = report != Report::default();
    json_store::update_if_changed::<XboxPrefs, _>(&paths.xbox(), |prefs| {
        // Every game taken out stays out of what the account brings, also
        // those taken out before `removed_titles` was kept.
        prefs.removed_titles.extend(prefs.removed.iter().cloned());
        prefs.removed.retain(|a| present.contains(a));
        // Installed again and kept: the account may list it again later.
        let kept: Vec<String> =
            prefs.removed_titles.iter().filter(|a| present.contains(*a) && !prefs.removed.contains(*a)).cloned().collect();
        for a in kept {
            prefs.removed_titles.remove(&a);
        }
        if touched || prefs.last.as_ref().map(|l| l.games) != Some(games.len()) {
            prefs.last = Some(LastSync { at: now(), games: games.len() });
        }
        Ok(())
    })?;
    if report.added > 0 {
        log::info!("Added {} game(s) from the Xbox app to the Collection", report.added);
    }
    Ok(report)
}

/// RFC 3339, to the second.
fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

pub fn count(paths: &DataPaths) -> usize {
    let metas: LocalMetaFile = json_store::read(&paths.local_meta()).unwrap_or_default();
    metas.games.values().filter(|m| m.source == SOURCE && m.launch_kind == LAUNCH_KIND).count()
}

pub fn mark_removed(paths: &DataPaths, app_name: &str) -> Result<()> {
    json_store::update_if_changed::<XboxPrefs, _>(&paths.xbox(), |prefs| {
        prefs.removed.insert(app_name.to_string());
        prefs.removed_titles.insert(app_name.to_string());
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_data::Library;

    fn game(family: &str, title: &str) -> XboxGame {
        XboxGame {
            family: family.into(),
            app_id: "Game".into(),
            title: title.into(),
            folder: std::env::temp_dir().join("XboxGames").join(title).join("Content"),
            store_id: None,
            title_id: None,
            package: format!("{family}_1.0.0.0_x64__"),
        }
    }

    fn times(paths: &DataPaths) -> [Option<std::time::SystemTime>; 3] {
        [json_store::mtime(&paths.local_meta()), json_store::mtime(&paths.sideload_library()), json_store::mtime(&paths.xbox())]
    }

    #[test]
    fn adds_refreshes_and_keeps_the_uninstalled_games() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let first = [game("Studio.Forza_abc", "Forza Horizon 5"), game("Studio.Sea_abc", "Sea of Thieves")];
        assert_eq!(sync(&paths, &first).unwrap(), Report { added: 2, updated: 0 });

        let lib = Library::load(&paths).unwrap();
        let forza = lib.get("sideload_xbox_studio_forza_abc").unwrap();
        assert!(forza.installed);
        assert_eq!(forza.launch_kind.as_deref(), Some(LAUNCH_KIND));
        let m = forza.meta.as_ref().unwrap();
        assert_eq!((m.source.as_str(), m.runner.as_str()), ("xbox", "sideload"));
        assert_eq!(m.store_game_id.as_deref(), Some("Studio.Forza_abc"));
        assert_eq!(m.launcher_args.as_deref(), Some("Studio.Forza_abc!Game"));
        assert_eq!(m.completion_status_id.as_deref(), Some("not-played"));
        assert_eq!(XboxPrefs::load(&paths).last.unwrap().games, 2);
        assert_eq!(count(&paths), 2);

        let before = times(&paths);
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert_eq!(sync(&paths, &first).unwrap(), Report::default());
        assert_eq!(times(&paths), before);

        let mut forza = game("Studio.Forza_abc", "Forza Horizon 5");
        forza.app_id = "Launcher".into();
        assert_eq!(sync(&paths, &[forza]).unwrap(), Report { added: 0, updated: 2 });
        let lib = Library::load(&paths).unwrap();
        assert!(!lib.get("sideload_xbox_studio_sea_abc").unwrap().installed, "stays, not installed");
        let m = lib.get("sideload_xbox_studio_forza_abc").unwrap().meta.clone().unwrap();
        assert_eq!(m.launcher_args.as_deref(), Some("Studio.Forza_abc!Launcher"));
        assert!(!m.extra.contains_key(TITLE_ID_KEY));

        let mut forza = game("Studio.Forza_abc", "Forza Horizon 5");
        forza.app_id = "Launcher".into();
        forza.title_id = Some("79FC11E1".into());
        assert_eq!(sync(&paths, std::slice::from_ref(&forza)).unwrap(), Report { added: 0, updated: 1 });
        let m = Library::load(&paths).unwrap().get("sideload_xbox_studio_forza_abc").unwrap().meta.clone().unwrap();
        assert_eq!(m.extra.get(TITLE_ID_KEY), Some(&json!("79FC11E1")));
        assert_eq!(sync(&paths, std::slice::from_ref(&forza)).unwrap(), Report::default());

        forza.title_id = None;
        assert_eq!(sync(&paths, &[forza]).unwrap(), Report::default());
        let m = Library::load(&paths).unwrap().get("sideload_xbox_studio_forza_abc").unwrap().meta.clone().unwrap();
        assert_eq!(m.extra.get(TITLE_ID_KEY), Some(&json!("79FC11E1")));
    }
}
