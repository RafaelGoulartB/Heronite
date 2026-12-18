//! Achievements an extension brought for a game (`games.setAchievements`):
//! what a program the user moves from or a tracker site knows of a game no
//! source of Heronite's reads. One set of [`Source::Extension`] per game,
//! kept in the game's copy with its other sets (the user's history: it stays
//! when the extension is removed), its `external_id` naming the extension.
//!
//! Such a set never changes, hides or merges into a set of the game's own
//! sources: it is last in every game's order ([`crate::target::order_of`]),
//! no refresh reads it, nothing sends it anywhere, and what an import brings
//! is history (none of it is "new", so none is announced). Only the
//! extension's own unlocks while the game is played ([`update`]) are news.

use anyhow::Result;
use chrono::{DateTime, Utc};
use heronite_data::paths::DataPaths;

use crate::model::{Achievement, AchievementSet, GameAchievements, Progress, Source};
use crate::store;

/// The extension that imported the game's achievements, when one did.
pub fn owner(game: &GameAchievements) -> Option<&str> {
    game.set(Source::Extension).map(|s| s.external_id.as_str())
}

/// The set `ext_id` imports, read at `now`.
pub fn set_of(ext_id: &str, achievements: Vec<Achievement>, now: DateTime<Utc>) -> AchievementSet {
    AchievementSet {
        source: Source::Extension,
        external_id: ext_id.to_owned(),
        title: None,
        fetched_at: now,
        lang: None,
        achievements,
        groups: Vec::new(),
        unknown: Default::default(),
    }
}

/// What [`replace`] did to a game.
#[derive(Debug, Clone, PartialEq)]
pub enum Replaced {
    /// The set is the new one (none, for an empty list); `before` is the one
    /// the extension had given before, if any.
    Done { before: Option<Box<AchievementSet>> },
    /// The extension had imported these achievements already (or none, and
    /// the list is empty): nothing was written.
    Same,
}

/// What [`replace`] did.
#[derive(Debug, Clone, PartialEq)]
pub enum ReplacedAll {
    /// What it did to each game, in the order given.
    Done(Vec<Replaced>),
    /// Another extension imported the achievements of the game at `index`:
    /// nothing was written.
    Owned { index: usize, by: String },
}

/// A game's achievements for [`replace`].
pub struct Import<'a> {
    pub game: store::GameRef<'a>,
    pub achievements: Vec<Achievement>,
}

/// Puts each game's achievements in place of what `ext_id` imported for it
/// before (an empty list removes them), all or none: refused when another
/// extension imported the achievements of one of the games. A game whose
/// achievements are the ones `ext_id` imported already is left as it is
/// (the time of the import aside). The index is written once.
pub fn replace(paths: &DataPaths, ext_id: &str, imports: Vec<Import<'_>>) -> Result<ReplacedAll> {
    let games: Vec<store::GameRef<'_>> = imports.iter().map(|i| i.game).collect();
    store::update_all(paths, &games, |copies| {
        let owned = copies.iter().enumerate().find_map(|(i, c)| owner(c).filter(|by| *by != ext_id).map(|by| (i, by.to_owned())));
        if let Some((index, by)) = owned {
            return ReplacedAll::Owned { index, by };
        }
        let now = Utc::now();
        let done = copies
            .iter_mut()
            .zip(imports)
            .map(|(game, import)| {
                let had = game.set(Source::Extension).map_or(&[][..], |s| s.achievements.as_slice());
                if had == import.achievements.as_slice() {
                    return Replaced::Same;
                }
                let before = take(game).map(Box::new);
                if !import.achievements.is_empty() {
                    game.sets.push(set_of(ext_id, import.achievements, now));
                }
                Replaced::Done { before }
            })
            .collect();
        ReplacedAll::Done(done)
    })
}

/// One change to an achievement of an imported set, while the game is played
/// (`games.updateAchievements`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Update {
    pub id: String,
    /// `Some(true)` unlocks it; `Some(false)` says it is still locked, which
    /// is refused for one that is unlocked.
    pub unlocked: Option<bool>,
    /// When it was unlocked (else the time of the update).
    pub unlocked_at: Option<DateTime<Utc>>,
    /// Its progress now, in place of what it had.
    pub progress: Option<Progress>,
}

/// What [`update`] did.
#[derive(Debug, Clone, PartialEq)]
pub enum Updated {
    /// The changes are written: `unlocked` the achievements that went from
    /// locked to unlocked, as they are now; `shown` whether the imported set
    /// is the one the game shows (its own sources have none); `changed`
    /// whether anything changed at all (else nothing was written).
    Done { unlocked: Vec<Achievement>, shown: bool, changed: bool },
    /// Nothing changed: the game has no imported set.
    NoSet,
    /// Nothing changed: another extension imported the game's achievements.
    Owned { by: String },
    /// Nothing changed: the imported set has no achievement `id`.
    Unknown { id: String },
    /// Nothing changed: `id` is unlocked, and an unlock is not taken back.
    Relock { id: String },
}

/// Applies `updates` to the set `ext_id` imported for the game, all or none:
/// an id the set does not have, a set of another extension's (or none), or
/// an unlocked achievement said to be locked changes nothing. An unlock
/// without a time is dated `now`, and each new unlock is noticed `now` (news,
/// not history); unlocking one that is unlocked changes nothing.
pub fn update(
    paths: &DataPaths,
    runner: &str,
    app_name: &str,
    order: &[Source],
    ext_id: &str,
    updates: &[Update],
    now: DateTime<Utc>,
) -> Result<Updated> {
    let (_, updated) = store::update(paths, runner, app_name, order, |game| {
        let shown = game.primary(order).is_some_and(|s| s.source == Source::Extension);
        let Some(set) = game.sets.iter_mut().find(|s| s.source == Source::Extension) else { return Updated::NoSet };
        if set.external_id != ext_id {
            return Updated::Owned { by: set.external_id.clone() };
        }
        let mut at = Vec::with_capacity(updates.len());
        for u in updates {
            let Some(i) = set.achievements.iter().position(|a| a.id == u.id) else { return Updated::Unknown { id: u.id.clone() } };
            if u.unlocked == Some(false) && set.achievements[i].unlocked {
                return Updated::Relock { id: u.id.clone() };
            }
            at.push(i);
        }
        let (mut unlocked, mut changed) = (Vec::new(), false);
        for (u, i) in updates.iter().zip(at) {
            let a = &mut set.achievements[i];
            if let Some(progress) = u.progress.filter(|p| a.progress != Some(*p)) {
                a.progress = Some(progress);
                changed = true;
            }
            if u.unlocked == Some(true) && !a.unlocked {
                a.unlocked = true;
                a.unlocked_at = Some(u.unlocked_at.unwrap_or(now));
                a.noticed_at = Some(now);
                unlocked.push(a.clone());
                changed = true;
            }
        }
        Updated::Done { unlocked, shown, changed }
    })?;
    Ok(updated)
}

/// Undoes an import of `ext_id`: the game gets `before` back (none: no
/// imported set). False, and nothing changes, when another extension's set
/// is there now.
pub fn restore(
    paths: &DataPaths,
    runner: &str,
    app_name: &str,
    order: &[Source],
    ext_id: &str,
    before: Option<AchievementSet>,
) -> Result<bool> {
    let (_, done) = store::update(paths, runner, app_name, order, |game| {
        if owner(game).is_some_and(|by| by != ext_id) {
            return false;
        }
        take(game);
        game.sets.extend(before.filter(|s| s.source == Source::Extension && !s.achievements.is_empty()));
        true
    })?;
    Ok(done)
}

/// The user removes the game's imported achievements, whichever extension
/// brought them; gives the set removed.
pub fn remove(paths: &DataPaths, runner: &str, app_name: &str, order: &[Source]) -> Result<Option<AchievementSet>> {
    Ok(store::update(paths, runner, app_name, order, take)?.1)
}

fn take(game: &mut GameAchievements) -> Option<AchievementSet> {
    let i = game.sets.iter().position(|s| s.source == Source::Extension)?;
    Some(game.sets.remove(i))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::target::{order_of, SourceTarget};

    fn a(id: &str, unlocked: bool) -> Achievement {
        Achievement { id: id.into(), name: id.into(), unlocked, ..Default::default() }
    }

    fn gog(achievements: Vec<Achievement>) -> AchievementSet {
        AchievementSet { source: Source::Gog, ..set_of("", achievements, Utc::now()) }
    }

    /// [`replace`] of one game: what it did to it, else who owns its achievements.
    fn replace(
        paths: &DataPaths,
        runner: &str,
        app: &str,
        order: &[Source],
        ext: &str,
        list: Vec<Achievement>,
    ) -> Result<Replaced, String> {
        let game = store::GameRef { runner, app_name: app, order };
        match super::replace(paths, ext, vec![Import { game, achievements: list }]).unwrap() {
            ReplacedAll::Done(mut done) => Ok(done.remove(0)),
            ReplacedAll::Owned { by, .. } => Err(by),
        }
    }

    #[test]
    fn an_imported_set_comes_after_every_source_of_the_game() {
        let targets = [
            SourceTarget::Gog { product_id: "1".into() },
            SourceTarget::Steam { app_id: "2".into() },
            SourceTarget::Retro(Default::default()),
        ];
        let order = order_of(&targets);
        assert_eq!(order.last(), Some(&Source::Extension));
        assert_eq!(order.iter().filter(|s| **s == Source::Extension).count(), 1);
        assert_eq!(order_of(&[]), [Source::Extension], "a game with no source of its own shows what was imported");

        let imported = set_of("migrate", vec![a("x", true)], Utc::now());
        let mut game = GameAchievements { sets: vec![imported.clone(), gog(vec![a("g", false)])], ..Default::default() };
        assert_eq!(game.primary(&order).map(|s| s.source), Some(Source::Gog), "the game's own source wins, wherever its set is kept");
        game.sets[1].achievements.clear();
        assert_eq!(game.primary(&order).map(|s| s.source), Some(Source::Extension), "shown when the game's own sources have none");
        game.sets.remove(0);
        assert_eq!(game.primary(&order), None);
    }

    #[test]
    fn no_refresh_reads_or_sends_an_imported_set() {
        assert!(!Source::Extension.is_read());
        assert!(Source::ALL.iter().filter(|s| **s != Source::Extension).all(|s| s.is_read()));
        assert!(!Source::Extension.is_localized());
        for game_files in [false, true] {
            for live_steam in [false, true] {
                let prefs = crate::prefs::Prefs { game_files, live_steam, ..Default::default() };
                assert!(!crate::live::sources(&prefs).contains(&Source::Extension), "no live check reads it");
            }
        }
    }

    #[test]
    fn a_refresh_keeps_the_imported_set_and_announces_none_of_it() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        let order = order_of(&[]);
        let replaced = replace(&paths, "sideload", "g", &order, "migrate", vec![a("old", true), a("next", false)]);
        assert_eq!(replaced, Ok(Replaced::Done { before: None }));

        let (http, accounts) = (heronite_metadata::Http::default(), crate::accounts::Accounts::default());
        let ctx = crate::sources::Ctx { paths: &paths, http: &http, accounts: &accounts, lang: "en" };
        let target = SourceTarget::Local(crate::target::LocalTarget {
            app_name: "g".into(),
            folders: vec![dir.path().join("none")],
            ..Default::default()
        });
        let out = crate::sync::refresh(&ctx, "sideload", "g", std::slice::from_ref(&target));
        assert!(out.new_unlocks.is_empty());
        let copy = store::read(&paths, "sideload", "g");
        assert_eq!(owner(&copy), Some("migrate"));
        assert_eq!(copy.set(Source::Extension).unwrap().total(), 2);
        assert_eq!(copy.set(Source::Extension).unwrap().achievements[0].noticed_at, None, "history, not news");
    }

    fn unlock(id: &str) -> Update {
        Update { id: id.into(), unlocked: Some(true), ..Default::default() }
    }

    #[test]
    fn an_update_unlocks_and_moves_progress_of_the_extension_s_own_set_only() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let order = order_of(&[]);
        let now = Utc::now();
        let up = |ext: &str, updates: &[Update]| update(&paths, "sideload", "g", &order, ext, updates, now).unwrap();
        assert_eq!(up("tracker", &[unlock("a")]), Updated::NoSet);
        replace(&paths, "sideload", "g", &order, "tracker", vec![a("a", false), a("b", true), a("c", false)]).unwrap();

        assert_eq!(up("other", &[unlock("a")]), Updated::Owned { by: "tracker".into() });
        assert_eq!(up("tracker", &[unlock("a"), unlock("nope")]), Updated::Unknown { id: "nope".into() });
        let relock = Update { id: "b".into(), unlocked: Some(false), ..Default::default() };
        assert_eq!(up("tracker", &[unlock("a"), relock]), Updated::Relock { id: "b".into() });
        let set = store::read(&paths, "sideload", "g").set(Source::Extension).cloned().unwrap();
        assert!(!set.achievements[0].unlocked, "a refused call changes nothing");

        let at = Utc::now() - chrono::Duration::minutes(5);
        let progress = Update { id: "c".into(), progress: Some(Progress { current: 80, max: 100 }), ..Default::default() };
        let dated = Update { id: "a".into(), unlocked: Some(true), unlocked_at: Some(at), progress: None };
        let Updated::Done { unlocked, shown, changed: true } = up("tracker", &[dated, unlock("b"), progress.clone()]) else { panic!() };
        assert!(shown, "no source of its own: the imported set is what the game shows");
        assert_eq!(unlocked.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["a"], "b was unlocked already");
        assert_eq!((unlocked[0].unlocked_at, unlocked[0].noticed_at), (Some(at), Some(now)), "news, dated as given");
        let set = store::read(&paths, "sideload", "g").set(Source::Extension).cloned().unwrap();
        assert_eq!(set.unlocked(), 2);
        assert_eq!(set.achievements[2].progress, Some(Progress { current: 80, max: 100 }));
        let nothing = Updated::Done { unlocked: Vec::new(), shown: true, changed: false };
        assert_eq!(up("tracker", &[unlock("a"), progress]), nothing, "unlocking twice, or the same progress, changes nothing");
        let Updated::Done { unlocked, .. } = up("tracker", &[unlock("c")]) else { panic!() };
        assert_eq!(unlocked[0].unlocked_at, Some(now), "without a time: now");
    }

    #[test]
    fn an_imported_set_behind_the_game_s_own_is_not_shown() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let order = order_of(&[SourceTarget::Gog { product_id: "1".into() }]);
        store::write(&paths, "gog", "1", &GameAchievements { sets: vec![gog(vec![a("g", false)])], ..Default::default() }, &order).unwrap();
        replace(&paths, "gog", "1", &order, "tracker", vec![a("x", false)]).unwrap();
        let done = update(&paths, "gog", "1", &order, "tracker", &[unlock("x")], Utc::now()).unwrap();
        assert!(matches!(done, Updated::Done { ref unlocked, shown: false, .. } if unlocked.len() == 1), "{done:?}");
    }

    #[test]
    fn the_store_keeps_an_imported_set_and_its_counts() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let order = order_of(&[]);
        replace(&paths, "sideload", "g", &order, "migrate", vec![a("x", true), a("y", false)]).unwrap();
        let copy = store::read(&paths, "sideload", "g");
        assert_eq!(copy.sets.len(), 1);
        assert_eq!(copy.sets[0].source, Source::Extension);
        assert_eq!(copy.sets[0].external_id, "migrate");
        let line = &store::read_index(&paths).games["sideload_g"];
        assert_eq!((line.source, line.total, line.unlocked), (Source::Extension, 2, 1));
        let doc: serde_json::Value = serde_json::from_slice(&std::fs::read(store::game_file(&paths, "sideload", "g")).unwrap()).unwrap();
        assert_eq!(doc["sets"][0]["source"], "extension");
    }

    #[test]
    fn the_same_achievements_again_write_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let order = order_of(&[]);
        replace(&paths, "sideload", "g", &order, "migrate", vec![a("x", true), a("y", false)]).unwrap();
        let file = store::game_file(&paths, "sideload", "g");
        let at = std::fs::metadata(&file).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert_eq!(replace(&paths, "sideload", "g", &order, "migrate", vec![a("x", true), a("y", false)]), Ok(Replaced::Same));
        assert_eq!(std::fs::metadata(&file).unwrap().modified().unwrap(), at, "not written again");
        let changed = replace(&paths, "sideload", "g", &order, "migrate", vec![a("x", true), a("y", true)]);
        assert!(matches!(changed, Ok(Replaced::Done { before: Some(_) })), "{changed:?}");
    }

    #[test]
    fn a_call_with_a_game_another_extension_imported_writes_none_of_them() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let order = order_of(&[]);
        replace(&paths, "sideload", "theirs", &order, "first", vec![a("t", true)]).unwrap();
        let game = |app_name| store::GameRef { runner: "sideload", app_name, order: &order };
        let imports = vec![
            Import { game: game("mine"), achievements: vec![a("m", true)] },
            Import { game: game("theirs"), achievements: vec![a("x", true)] },
        ];
        assert_eq!(super::replace(&paths, "second", imports).unwrap(), ReplacedAll::Owned { index: 1, by: "first".into() });
        assert_eq!(owner(&store::read(&paths, "sideload", "mine")), None, "the other game is not written either");
        assert!(!store::read_index(&paths).games.contains_key("sideload_mine"));
    }

    #[test]
    fn only_the_extension_that_imported_a_set_replaces_it() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let order = order_of(&[SourceTarget::Gog { product_id: "1".into() }]);
        store::write(&paths, "gog", "1", &GameAchievements { sets: vec![gog(vec![a("g", true)])], ..Default::default() }, &order).unwrap();

        replace(&paths, "gog", "1", &order, "first", vec![a("x", true)]).unwrap();
        let refused = replace(&paths, "gog", "1", &order, "second", vec![a("y", true)]);
        assert_eq!(refused, Err("first".into()));
        let again = replace(&paths, "gog", "1", &order, "first", vec![a("z", false)]);
        let Ok(Replaced::Done { before: Some(before) }) = again else { panic!("{again:?}") };
        assert_eq!(before.achievements[0].id, "x");

        let copy = store::read(&paths, "gog", "1");
        assert_eq!(copy.set(Source::Gog).unwrap().achievements[0].id, "g", "the game's own set is untouched");
        assert_eq!(copy.set(Source::Extension).unwrap().achievements[0].id, "z");

        assert!(!restore(&paths, "gog", "1", &order, "second", None).unwrap());
        assert!(restore(&paths, "gog", "1", &order, "first", Some(*before)).unwrap());
        assert_eq!(store::read(&paths, "gog", "1").set(Source::Extension).unwrap().achievements[0].id, "x");

        assert!(remove(&paths, "gog", "1", &order).unwrap().is_some());
        let copy = store::read(&paths, "gog", "1");
        assert_eq!(owner(&copy), None);
        assert_eq!(copy.sets.len(), 1, "only the imported set goes");
        assert_eq!(replace(&paths, "gog", "1", &order, "second", Vec::new()), Ok(Replaced::Same), "nothing to remove");
    }
}
