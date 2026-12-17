//! `games.setAchievements`: the achievements an extension brings for games, kept in Heronite's own achievements store with each game (`heronite_achievements::imported`), apart from the sets of the game's own sources and shown only where those have none. Each call is one entry of the extension's undo history.

use std::time::{SystemTime, UNIX_EPOCH};

use heronite_achievements::imported::{self, Replaced};
use heronite_achievements::{Achievement, AchievementSet, Grade, Kind, Progress};
use heronite_data::library::CollectionGame;
use heronite_ext::library_host::{AchievementImport, ImportCount, ImportedAchievement};
use heronite_ext::{FieldDelta, UndoEntry};
use serde_json::{json, Value};

use super::library_host::AppLibraryHost;

/// The field of an undo entry's change that holds a game's imported achievements: `before` is the set it had (`null`: none), `after` its counts.
pub(super) const ACHIEVEMENTS_FIELD: &str = "achievements";

fn err(e: anyhow::Error) -> String {
    format!("{e:#}")
}

/// What the call is refused with when another extension imported `g`'s achievements.
fn owned_by(g: &CollectionGame, ext_id: &str) -> String {
    format!("\"{}\" already has achievements imported by {}", g.title, crate::ui::hui::ext_display_name(ext_id))
}

/// A grade by the name the broker checked.
fn grade_of(name: &str) -> Option<Grade> {
    match name {
        "platinum" => Some(Grade::Platinum),
        "gold" => Some(Grade::Gold),
        "silver" => Some(Grade::Silver),
        "bronze" => Some(Grade::Bronze),
        _ => None,
    }
}

/// A kind by the name the broker checked.
fn kind_of(name: &str) -> Option<Kind> {
    match name {
        "progression" => Some(Kind::Progression),
        "winCondition" => Some(Kind::WinCondition),
        "missable" => Some(Kind::Missable),
        _ => None,
    }
}

/// An achievement as the broker checked it, as the achievements store keeps it.
fn achievement_of(a: &ImportedAchievement) -> Result<Achievement, String> {
    let at = |t: &str| chrono::DateTime::parse_from_rfc3339(t).map(|t| t.with_timezone(&chrono::Utc));
    Ok(Achievement {
        id: a.id.clone(),
        name: a.name.clone(),
        description: a.description.clone(),
        hidden: a.hidden,
        unlocked: a.unlocked,
        unlocked_at: a.unlocked_at.as_deref().map(at).transpose().map_err(|e| e.to_string())?,
        rarity: a.rarity,
        grade: a.grade.as_deref().and_then(grade_of),
        kind: a.kind.as_deref().and_then(kind_of),
        progress: a.progress.map(|(current, max)| Progress { current, max }),
        ..Default::default()
    })
}

impl AppLibraryHost {
    /// The order the sets of `g` are shown in (its own sources, then what was imported).
    fn achievement_order(&self, g: &CollectionGame) -> Vec<heronite_achievements::Source> {
        let prefs = heronite_achievements::prefs::read(&self.app_paths);
        heronite_achievements::target::order_of(&heronite_achievements::targets_with(g, &prefs))
    }

    /// Writes what `ext_id` imports for each game, after checking every game: a game another extension imported achievements for refuses the whole call. Gives the undo entry, the counts of each game and the achievements service's keys of the games written.
    pub(super) fn write_achievements(
        &self,
        ext_id: &str,
        label: &str,
        games: Vec<AchievementImport>,
    ) -> Result<(UndoEntry, Vec<ImportCount>, Vec<String>), String> {
        let mut planned = Vec::with_capacity(games.len());
        for import in &games {
            let g = self.game(&import.key)?;
            let copy = heronite_achievements::store::read(&self.paths, &g.runner, &g.app_name);
            if let Some(by) = imported::owner(&copy).filter(|by| *by != ext_id) {
                return Err(owned_by(&g, by));
            }
            let achievements = import.achievements.iter().map(achievement_of).collect::<Result<Vec<_>, _>>()?;
            planned.push((g, achievements));
        }
        let (mut deltas, mut counts, mut keys) = (Vec::new(), Vec::new(), Vec::new());
        for (g, achievements) in planned {
            let (total, unlocked) = (achievements.len(), achievements.iter().filter(|a| a.unlocked).count());
            let order = self.achievement_order(&g);
            match imported::replace(&self.paths, &g.runner, &g.app_name, &order, ext_id, achievements).map_err(err)? {
                // Another extension imported its achievements since they were checked a moment ago.
                Replaced::Owned { by } => return Err(owned_by(&g, &by)),
                Replaced::Done { before } => {
                    counts.push(ImportCount { key: g.key.clone(), total, unlocked });
                    if before.is_none() && total == 0 {
                        continue;
                    }
                    let before = before.map_or(Ok(Value::Null), serde_json::to_value).map_err(|e| e.to_string())?;
                    let after = if total == 0 { Value::Null } else { json!({ "total": total, "unlocked": unlocked }) };
                    deltas.push(FieldDelta { game_key: g.key.clone(), field: ACHIEVEMENTS_FIELD.into(), before, after });
                    keys.push(crate::services::achievements::key_of(&g.runner, &g.app_name));
                }
            }
        }
        let created_at = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
        let entry = UndoEntry {
            id: format!("{created_at:x}{nanos:08x}"),
            ext_id: ext_id.to_owned(),
            label: label.to_owned(),
            created_at,
            changes: deltas,
        };
        Ok((entry, counts, keys))
    }

    /// Undoes the imports among `changes` (each game gets back what `ext_id` had imported for it before, or none), unless another extension's achievements are there now. Gives the achievements service's keys of the games written.
    pub(super) fn revert_achievements(&self, ext_id: &str, changes: &[&FieldDelta]) -> Result<Vec<String>, String> {
        let lib = self.library()?;
        let mut keys = Vec::new();
        for d in changes.iter().rev() {
            let Some(g) = lib.get(&d.game_key) else {
                log::info!("extension {ext_id}: undo skips the achievements of {}: no longer in the library", d.game_key);
                continue;
            };
            let before: Option<AchievementSet> = serde_json::from_value(d.before.clone()).map_err(|e| e.to_string())?;
            let order = self.achievement_order(g);
            if imported::restore(&self.paths, &g.runner, &g.app_name, &order, ext_id, before).map_err(err)? {
                keys.push(crate::services::achievements::key_of(&g.runner, &g.app_name));
            } else {
                log::info!("extension {ext_id}: undo leaves the achievements of {}: another extension imported them since", d.game_key);
            }
        }
        Ok(keys)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use futures::channel::mpsc::{unbounded, UnboundedReceiver};
    use futures::StreamExt;
    use heronite_achievements::{store, GameAchievements, Source};
    use heronite_data::library::Library;
    use heronite_data::sideload::{self, SideloadPlatform};
    use heronite_ext::library_host::LibraryHost;

    use super::super::ExtAppAction;
    use super::*;

    fn host_with_game(dir: &Path) -> (AppLibraryHost, UnboundedReceiver<ExtAppAction>) {
        let paths = heronite_data::DataPaths::at(dir);
        let spec = sideload::SideloadSpec {
            app_name: "Quail".into(),
            title: "Quail Quest".into(),
            // Inside `dir`, so it is an absolute path on Windows too (the
            // game's files are a source only for a program with one).
            executable: dir.join("quail").join("run").to_string_lossy().into_owned(),
            platform: SideloadPlatform::Linux,
            art_cover: String::new(),
            art_square: String::new(),
            browser_url: String::new(),
            custom_user_agent: String::new(),
            launch_full_screen: false,
            run_as: None,
            install: false,
            install_folder: String::new(),
            command: String::new(),
        };
        sideload::save_games(&paths, &[spec]).unwrap();
        let (tx, rx) = unbounded();
        let host = AppLibraryHost::new(paths.clone(), tx);
        host.set_library(Arc::new(Library::load(&paths).unwrap()));
        (host, rx)
    }

    const KEY: &str = "sideload_Quail";

    fn import(n: usize, unlocked: usize) -> Vec<AchievementImport> {
        let achievements = (0..n)
            .map(|i| ImportedAchievement {
                id: format!("a{i}"),
                name: format!("A {i}"),
                unlocked: i < unlocked,
                unlocked_at: (i < unlocked).then(|| "2024-03-02T20:15:00Z".to_owned()),
                ..Default::default()
            })
            .collect();
        vec![AchievementImport { key: KEY.into(), achievements }]
    }

    fn copy(host: &AppLibraryHost) -> GameAchievements {
        store::read(&host.paths, "sideload", "Quail")
    }

    fn names(host: &AppLibraryHost) -> Vec<String> {
        host.game_achievements(KEY).unwrap().into_iter().map(|a| a.name).collect()
    }

    #[test]
    fn an_import_is_written_with_the_game_and_its_undo_takes_it_back() {
        let dir = tempfile::tempdir().unwrap();
        let (host, mut rx) = host_with_game(dir.path());
        let (entry, counts) = host.set_achievements("migrate", "Import", import(3, 2)).unwrap();
        assert_eq!(counts, [ImportCount { key: KEY.into(), total: 3, unlocked: 2 }]);
        assert_eq!(entry.changes.len(), 1);
        assert_eq!((entry.changes[0].field.as_str(), &entry.changes[0].before), (ACHIEVEMENTS_FIELD, &Value::Null));
        let set = copy(&host).set(Source::Extension).cloned().unwrap();
        assert_eq!((set.external_id.as_str(), set.total(), set.unlocked()), ("migrate", 3, 2));
        assert_eq!(set.achievements[0].unlocked_at.map(|t| t.to_rfc3339()).as_deref(), Some("2024-03-02T20:15:00+00:00"));
        let told = futures::executor::block_on(rx.next());
        assert!(matches!(told, Some(ExtAppAction::AchievementsChanged(keys)) if keys == ["sideload_Quail"]));
        assert!(rx.try_recv().is_err(), "nothing else: no unlock is announced, no library reload");

        let (again, _) = host.set_achievements("migrate", "Again", import(1, 0)).unwrap();
        assert_eq!(copy(&host).set(Source::Extension).unwrap().total(), 1, "the extension replaces its own");
        host.undo_batch("migrate", &again).unwrap();
        assert_eq!(copy(&host).set(Source::Extension).unwrap().total(), 3, "the undo brings back what it had imported before");
        host.undo_batch("migrate", &entry).unwrap();
        assert_eq!(copy(&host).set(Source::Extension), None);
    }

    #[test]
    fn a_game_another_extension_imported_achievements_for_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let (host, _rx) = host_with_game(dir.path());
        host.set_achievements("first", "Import", import(2, 1)).unwrap();
        let e = host.set_achievements("second", "Import", import(5, 5)).unwrap_err();
        assert_eq!(e, "\"Quail Quest\" already has achievements imported by first");
        assert_eq!(copy(&host).set(Source::Extension).unwrap().external_id, "first");
        let e = host.set_achievements("second", "Clear", import(0, 0)).unwrap_err();
        assert!(e.contains("already has achievements imported"), "an empty list does not remove another's either: {e}");
    }

    #[test]
    fn an_empty_list_with_nothing_imported_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (host, _rx) = host_with_game(dir.path());
        let (entry, counts) = host.set_achievements("migrate", "Clear", import(0, 0)).unwrap();
        assert!(entry.changes.is_empty());
        assert_eq!(counts, [ImportCount { key: KEY.into(), total: 0, unlocked: 0 }]);
        assert!(!store::game_file(&host.paths, "sideload", "Quail").exists());
    }

    #[test]
    fn the_user_removes_an_import_without_the_extension() {
        let dir = tempfile::tempdir().unwrap();
        let (host, _rx) = host_with_game(dir.path());
        let (entry, _) = host.set_achievements("migrate", "Import", import(2, 1)).unwrap();
        let order = heronite_achievements::target::order_of(&[]);
        let removed = imported::remove(&host.paths, "sideload", "Quail", &order).unwrap();
        assert_eq!(removed.map(|s| s.total()), Some(2));
        assert_eq!(copy(&host).set(Source::Extension), None);
        host.undo_batch("migrate", &entry).unwrap();
        assert_eq!(copy(&host).set(Source::Extension), None, "an undo after the removal brings nothing back");
        host.set_achievements("other", "Import", import(1, 0)).unwrap();
        assert_eq!(copy(&host).set(Source::Extension).unwrap().external_id, "other", "another extension may import it now");
    }

    #[test]
    fn games_achievements_answers_the_imported_set_only_where_the_game_s_own_sources_have_none() {
        let dir = tempfile::tempdir().unwrap();
        let (host, _rx) = host_with_game(dir.path());
        host.set_achievements("migrate", "Import", import(2, 1)).unwrap();
        assert_eq!(names(&host), ["A 0", "A 1"], "no source of its own: the imported ones");

        // The game's files become a source of it (Settings → Achievements), and they have achievements.
        let prefs = heronite_achievements::prefs::Prefs { game_files: true, ..Default::default() };
        heronite_achievements::prefs::write(&host.app_paths, &prefs).unwrap();
        let order = host.achievement_order(&host.game(KEY).unwrap());
        assert_eq!(order, [Source::Local, Source::Extension]);
        let own = AchievementSet {
            source: Source::Local,
            achievements: vec![Achievement { id: "own".into(), name: "Own".into(), ..Default::default() }],
            ..imported::set_of("1", Vec::new(), chrono::Utc::now())
        };
        store::update(&host.paths, "sideload", "Quail", &order, |g| g.sets.push(own)).unwrap();
        assert_eq!(names(&host), ["Own"], "the game's own source wins");
        assert!(copy(&host).set(Source::Extension).is_some(), "the imported set stays, behind it");
    }
}
