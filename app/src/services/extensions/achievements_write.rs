//! `games.setAchievements`: the achievements an extension brings for games, kept in Heronite's own achievements store with each game (`heronite_achievements::imported`), apart from the sets of the game's own sources and shown only where those have none. Each call is one entry of the extension's undo history.
//!
//! `games.updateAchievements`: the extension unlocks achievements of the set it imported (and moves their progress) while the game is played. An unlock is announced as Heronite's own live unlocks are when the game runs and the imported set is what it shows; it is not an entry of the undo history (the user removes the set, or the extension replaces it).

use std::time::{SystemTime, UNIX_EPOCH};

use heronite_achievements::imported::{self, Replaced, ReplacedAll, Updated};
use heronite_achievements::{Achievement, AchievementSet, Grade, Kind, Progress};
use heronite_data::library::CollectionGame;
use heronite_ext::library_host::{AchievementImport, AchievementUpdate, ImportCount, ImportedAchievement, UnlockCount};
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

/// An update as the broker checked it, as the achievements store applies it.
fn update_of(u: &AchievementUpdate) -> Result<imported::Update, String> {
    let at = |t: &str| chrono::DateTime::parse_from_rfc3339(t).map(|t| t.with_timezone(&chrono::Utc));
    Ok(imported::Update {
        id: u.id.clone(),
        unlocked: u.unlocked,
        unlocked_at: u.unlocked_at.as_deref().map(at).transpose().map_err(|e| e.to_string())?,
        progress: u.progress.map(|(current, max)| Progress { current, max }),
    })
}

/// The order the sets of `g` are shown in with the achievements settings `prefs`.
fn order_with(g: &CollectionGame, prefs: &heronite_achievements::prefs::Prefs) -> Vec<heronite_achievements::Source> {
    heronite_achievements::target::order_of(&heronite_achievements::targets_with(g, prefs))
}

/// What a `games.updateAchievements` call wrote, and what of it is announced.
#[derive(Debug, Default)]
pub(super) struct Unlocks {
    pub count: UnlockCount,
    /// The achievements service's key of the game, when anything changed (and was written).
    pub changed: Option<String>,
    /// The game's title and the unlocks to announce (none: nothing is).
    pub announce: Option<(String, Vec<Achievement>)>,
}

impl AppLibraryHost {
    /// Applies what `ext_id` changes of the achievements it imported for game `key` (all or none: see [`imported::update`]). Its new unlocks are announced only while `running` (the game runs now) and when the imported set is what the game shows, each as `may_announce` allows; the others are recorded without a notice.
    pub(super) fn write_unlocks(
        &self,
        ext_id: &str,
        key: &str,
        updates: Vec<AchievementUpdate>,
        running: bool,
        may_announce: &mut dyn FnMut() -> bool,
    ) -> Result<Unlocks, String> {
        let g = self.game(key)?;
        let updates = updates.iter().map(update_of).collect::<Result<Vec<_>, _>>()?;
        if updates.is_empty() {
            return Ok(Unlocks::default());
        }
        let order = self.achievement_order(&g);
        let now = chrono::Utc::now();
        let (unlocked, shown, changed) =
            match imported::update(&self.paths, &g.runner, &g.app_name, &order, ext_id, &updates, now).map_err(err)? {
                Updated::Done { unlocked, shown, changed } => (unlocked, shown, changed),
                Updated::NoSet => {
                    return Err(format!(
                        "\"{}\" has no achievements this extension imported: import them with games.setAchievements first",
                        g.title
                    ))
                }
                Updated::Owned { by } => {
                    return Err(format!(
                        "\"{}\" has achievements imported by {}, not by this extension",
                        g.title,
                        crate::ui::hui::ext_display_name(&by)
                    ))
                }
                Updated::Unknown { id } => {
                    return Err(format!("achievement \"{id}\" is not one this extension imported for \"{}\"", g.title));
                }
                Updated::Relock { id } => return Err(format!("achievement \"{id}\" is unlocked already: an unlock is not taken back")),
            };
        let announced: Vec<Achievement> = match running && shown {
            true => unlocked.iter().filter(|_| may_announce()).cloned().collect(),
            false => Vec::new(),
        };
        Ok(Unlocks {
            count: UnlockCount { unlocked: unlocked.len(), announced: announced.len() },
            changed: changed.then(|| crate::services::achievements::key_of(&g.runner, &g.app_name)),
            announce: (!announced.is_empty()).then(|| (g.title.clone(), announced)),
        })
    }

    /// The order the sets of `g` are shown in (its own sources, then what was imported).
    fn achievement_order(&self, g: &CollectionGame) -> Vec<heronite_achievements::Source> {
        order_with(g, &heronite_achievements::prefs::read(&self.app_paths))
    }

    /// Writes what `ext_id` imports for each game, all or none: a game another extension imported achievements for refuses the whole call. A game whose achievements are the ones it imported already is left as it is: no write, no change in the undo entry. Gives the undo entry, the counts of each game and the achievements service's keys of the games written.
    pub(super) fn write_achievements(
        &self,
        ext_id: &str,
        label: &str,
        games: Vec<AchievementImport>,
    ) -> Result<(UndoEntry, Vec<ImportCount>, Vec<String>), String> {
        let prefs = heronite_achievements::prefs::read(&self.app_paths);
        let (mut planned, mut lists, mut counts) = (Vec::new(), Vec::new(), Vec::new());
        for import in &games {
            let g = self.game(&import.key)?;
            let list = import.achievements.iter().map(achievement_of).collect::<Result<Vec<_>, _>>()?;
            counts.push(ImportCount { key: g.key.clone(), total: list.len(), unlocked: list.iter().filter(|a| a.unlocked).count() });
            let order = order_with(&g, &prefs);
            planned.push((g, order));
            lists.push(list);
        }
        let imports = planned
            .iter()
            .zip(lists)
            .map(|((g, order), achievements)| imported::Import {
                game: heronite_achievements::store::GameRef { runner: &g.runner, app_name: &g.app_name, order },
                achievements,
            })
            .collect();
        let done = match imported::replace(&self.paths, ext_id, imports).map_err(err)? {
            ReplacedAll::Owned { index, by } => return Err(owned_by(&planned[index].0, &by)),
            ReplacedAll::Done(done) => done,
        };
        let (mut deltas, mut keys) = (Vec::new(), Vec::new());
        for (((g, _), count), replaced) in planned.iter().zip(&counts).zip(done) {
            let Replaced::Done { before } = replaced else { continue };
            let before = before.map_or(Ok(Value::Null), serde_json::to_value).map_err(|e| e.to_string())?;
            let after = if count.total == 0 { Value::Null } else { json!({ "total": count.total, "unlocked": count.unlocked }) };
            deltas.push(FieldDelta { game_key: g.key.clone(), field: ACHIEVEMENTS_FIELD.into(), before, after });
            keys.push(crate::services::achievements::key_of(&g.runner, &g.app_name));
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
        let prefs = heronite_achievements::prefs::read(&self.app_paths);
        let mut keys = Vec::new();
        for d in changes.iter().rev() {
            let Some(g) = lib.get(&d.game_key) else {
                log::info!("extension {ext_id}: undo skips the achievements of {}: no longer in the library", d.game_key);
                continue;
            };
            let before: Option<AchievementSet> = serde_json::from_value(d.before.clone()).map_err(|e| e.to_string())?;
            let order = order_with(g, &prefs);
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
        host.game_achievements(KEY, None).unwrap().into_iter().map(|a| a.name).collect()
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
    fn importing_the_same_achievements_again_writes_nothing_and_undoes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (host, mut rx) = host_with_game(dir.path());
        host.set_achievements("migrate", "Import", import(3, 2)).unwrap();
        assert!(matches!(futures::executor::block_on(rx.next()), Some(ExtAppAction::AchievementsChanged(_))));
        let fetched_at = imported_set(&host).fetched_at;
        let (again, counts) = host.set_achievements("migrate", "Again", import(3, 2)).unwrap();
        assert!(again.changes.is_empty(), "no undo change: {:?}", again.changes);
        assert_eq!(counts, [ImportCount { key: KEY.into(), total: 3, unlocked: 2 }], "still counted");
        assert!(rx.try_recv().is_err(), "nothing to read again");
        assert_eq!(imported_set(&host).fetched_at, fetched_at, "not written again");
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

    fn unlock(id: &str) -> AchievementUpdate {
        AchievementUpdate { id: id.into(), unlocked: Some(true), ..Default::default() }
    }

    fn always() -> impl FnMut() -> bool {
        || true
    }

    fn imported_set(host: &AppLibraryHost) -> AchievementSet {
        copy(host).set(Source::Extension).cloned().unwrap()
    }

    #[test]
    fn an_update_unlocks_and_moves_progress_and_announces_only_while_the_game_runs() {
        let dir = tempfile::tempdir().unwrap();
        let (host, _rx) = host_with_game(dir.path());
        host.set_achievements("tracker", "Import", import(4, 1)).unwrap();
        let progress = AchievementUpdate { id: "a3".into(), progress: Some((80, 100)), ..Default::default() };
        let done = host.write_unlocks("tracker", KEY, vec![unlock("a1"), unlock("a0"), progress], true, &mut always()).unwrap();
        assert_eq!(done.count, UnlockCount { unlocked: 1, announced: 1 }, "a0 was unlocked already: it changes nothing");
        let (title, announced) = done.announce.unwrap();
        assert_eq!((title.as_str(), announced.len(), announced[0].id.as_str()), ("Quail Quest", 1, "a1"));
        assert_eq!(done.changed.as_deref(), Some(KEY));
        let set = imported_set(&host);
        assert_eq!(set.unlocked(), 2);
        assert!(set.achievements[1].unlocked_at.is_some() && set.achievements[1].noticed_at.is_some(), "dated now, and news");
        assert_eq!(set.achievements[3].progress, Some(Progress { current: 80, max: 100 }));

        let quiet = host.write_unlocks("tracker", KEY, vec![unlock("a2")], false, &mut always()).unwrap();
        assert_eq!(quiet.count, UnlockCount { unlocked: 1, announced: 0 }, "the game does not run: recorded as an import is");
        assert!(quiet.announce.is_none());
        assert_eq!(imported_set(&host).unlocked(), 3);
    }

    #[test]
    fn an_update_that_changes_nothing_reads_nothing_again() {
        let dir = tempfile::tempdir().unwrap();
        let (host, mut rx) = host_with_game(dir.path());
        host.set_achievements("tracker", "Import", import(2, 1)).unwrap();
        assert!(matches!(futures::executor::block_on(rx.next()), Some(ExtAppAction::AchievementsChanged(_))));
        let progress = AchievementUpdate { id: "a1".into(), progress: Some((4, 10)), ..Default::default() };
        let moved = host.update_achievements("tracker", KEY, vec![progress.clone()], &mut always()).unwrap();
        assert_eq!(moved, UnlockCount { unlocked: 0, announced: 0 });
        assert!(matches!(futures::executor::block_on(rx.next()), Some(ExtAppAction::AchievementsChanged(keys)) if keys == [KEY]));
        let same = host.update_achievements("tracker", KEY, vec![unlock("a0"), progress], &mut always()).unwrap();
        assert_eq!(same, UnlockCount { unlocked: 0, announced: 0 });
        assert!(rx.try_recv().is_err(), "the same progress and an unlock already there: nothing to read again");
    }

    #[test]
    fn an_update_that_names_what_the_extension_did_not_import_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (host, _rx) = host_with_game(dir.path());
        let e = host.write_unlocks("tracker", KEY, vec![unlock("a0")], true, &mut always()).unwrap_err();
        assert_eq!(e, "\"Quail Quest\" has no achievements this extension imported: import them with games.setAchievements first");
        host.set_achievements("tracker", "Import", import(2, 1)).unwrap();

        let e = host.write_unlocks("tracker", KEY, vec![unlock("a1"), unlock("nope")], true, &mut always()).unwrap_err();
        assert_eq!(e, "achievement \"nope\" is not one this extension imported for \"Quail Quest\"");
        let relock = AchievementUpdate { id: "a0".into(), unlocked: Some(false), ..Default::default() };
        let e = host.write_unlocks("tracker", KEY, vec![unlock("a1"), relock], true, &mut always()).unwrap_err();
        assert_eq!(e, "achievement \"a0\" is unlocked already: an unlock is not taken back");
        let e = host.write_unlocks("other", KEY, vec![unlock("a1")], true, &mut always()).unwrap_err();
        assert_eq!(e, "\"Quail Quest\" has achievements imported by tracker, not by this extension");
        assert_eq!(imported_set(&host).unlocked(), 1, "a refused call changes nothing");
        let e = host.write_unlocks("tracker", "sideload_Nope", vec![unlock("a1")], true, &mut always()).unwrap_err();
        assert_eq!(e, "no game sideload_Nope in the library");
    }

    #[test]
    fn an_unlock_past_the_budget_is_recorded_without_a_notice() {
        let dir = tempfile::tempdir().unwrap();
        let (host, _rx) = host_with_game(dir.path());
        host.set_achievements("tracker", "Import", import(5, 0)).unwrap();
        let mut left = 2;
        let mut budget = move || {
            left -= 1;
            left >= 0
        };
        let all = (0..5).map(|i| unlock(&format!("a{i}"))).collect();
        let done = host.write_unlocks("tracker", KEY, all, true, &mut budget).unwrap();
        assert_eq!(done.count, UnlockCount { unlocked: 5, announced: 2 });
        assert_eq!(done.announce.unwrap().1.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["a0", "a1"]);
        assert_eq!(imported_set(&host).unlocked(), 5, "all of them recorded");
    }

    #[test]
    fn an_unlock_behind_the_game_s_own_achievements_is_not_announced() {
        let dir = tempfile::tempdir().unwrap();
        let (host, _rx) = host_with_game(dir.path());
        host.set_achievements("tracker", "Import", import(2, 0)).unwrap();
        let prefs = heronite_achievements::prefs::Prefs { game_files: true, ..Default::default() };
        heronite_achievements::prefs::write(&host.app_paths, &prefs).unwrap();
        let order = host.achievement_order(&host.game(KEY).unwrap());
        let own = AchievementSet {
            source: heronite_achievements::Source::Local,
            achievements: vec![Achievement { id: "own".into(), name: "Own".into(), ..Default::default() }],
            ..imported::set_of("1", Vec::new(), chrono::Utc::now())
        };
        store::update(&host.paths, "sideload", "Quail", &order, |g| g.sets.push(own)).unwrap();
        let done = host.write_unlocks("tracker", KEY, vec![unlock("a0")], true, &mut always()).unwrap();
        assert_eq!(done.count, UnlockCount { unlocked: 1, announced: 0 }, "the game shows its own achievements");
    }

    #[test]
    fn a_live_unlock_reaches_the_achievements_service_to_be_announced() {
        let dir = tempfile::tempdir().unwrap();
        let (host, mut rx) = host_with_game(dir.path());
        host.set_achievements("tracker", "Import", import(2, 0)).unwrap();
        assert!(matches!(futures::executor::block_on(rx.next()), Some(ExtAppAction::AchievementsChanged(_))));
        super::super::events::game_running(KEY, true);
        let counted = host.update_achievements("tracker", KEY, vec![unlock("a1")], &mut always());
        super::super::events::game_running(KEY, false);
        assert_eq!(counted.unwrap(), UnlockCount { unlocked: 1, announced: 1 });
        let told = futures::executor::block_on(rx.next());
        assert!(matches!(told, Some(ExtAppAction::AchievementsChanged(keys)) if keys == [KEY]), "the Achievements section reads it again");
        let Some(ExtAppAction::AchievementsUnlocked { ext_id, key, title, unlocks }) = futures::executor::block_on(rx.next()) else {
            panic!("no announcement")
        };
        assert_eq!((ext_id.as_str(), key.as_str(), title.as_str()), ("tracker", KEY, "Quail Quest"));
        assert_eq!(unlocks.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["a1"]);
    }

    #[test]
    fn games_achievements_preserves_primary_order_and_reads_only_enabled_lists() {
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
            achievements: vec![
                Achievement {
                    id: "own".into(),
                    name: "Own".into(),
                    progress: Some(heronite_achievements::Progress { current: 4, max: 10 }),
                    ..Default::default()
                },
                Achievement {
                    id: "other".into(),
                    hidden: true,
                    name: "Spoiler".into(),
                    progress: Some(heronite_achievements::Progress { current: 2, max: 3 }),
                    ..Default::default()
                },
            ],
            ..imported::set_of("1", Vec::new(), chrono::Utc::now())
        };
        store::update(&host.paths, "sideload", "Quail", &order, |g| g.sets.push(own)).unwrap();
        assert_eq!(names(&host), ["Own", ""], "the game's own source wins");
        let local = host.game_achievements(KEY, Some("local")).unwrap();
        assert_eq!(local, host.game_achievements(KEY, Some("primary")).unwrap());
        assert_eq!((local[0].source.as_str(), local[0].progress), ("local", Some((4, 10))));
        assert_eq!((local[1].name.as_str(), local[1].progress), ("", None));
        let imported = host.game_achievements(KEY, Some("imported")).unwrap();
        assert_eq!((imported[0].source.as_str(), imported[0].name.as_str()), ("imported", "A 0"));
        assert!(host.game_achievements(KEY, Some("unknown")).is_err());
        heronite_achievements::prefs::write(&host.app_paths, &Default::default()).unwrap();
        assert!(host.game_achievements(KEY, Some("local")).unwrap().is_empty());
        assert_eq!(host.game_achievements(KEY, None).unwrap(), imported);
        assert!(copy(&host).set(Source::Extension).is_some(), "the imported set stays, behind it");
    }
}
