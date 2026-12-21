use std::collections::HashMap;

use anyhow::Result;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

use crate::json_store;
use crate::library::CollectionGame;
use crate::models::Extra;
use crate::paths::DataPaths;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct AddedFile {
    #[serde(default)]
    added: IndexMap<String, String>,
    #[serde(flatten)]
    extra: Extra,
}

fn day(value: &str) -> Option<&str> {
    let d = value.trim().get(..10)?;
    let b = d.as_bytes();
    (b[4] == b'-' && b[7] == b'-' && d.bytes().enumerate().all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())).then_some(d)
}

fn first_day(game: &CollectionGame, today: &str) -> String {
    let sessions = game.sessions.iter().flat_map(|s| s.iter()).filter_map(|s| day(&s.started_at));
    let first = game.first_played.as_deref().and_then(day).into_iter().chain(sessions).min();
    first.unwrap_or(today).to_owned()
}

/// The local day the store says the account got the game.
fn acquired_day(game: &CollectionGame) -> Option<String> {
    let raw = game.game.acquired.as_deref()?.trim();
    match chrono::DateTime::parse_from_rfc3339(raw) {
        Ok(at) => Some(at.with_timezone(&chrono::Local).format("%Y-%m-%d").to_string()),
        Err(_) => day(raw).map(str::to_owned),
    }
}

/// The stored dates, by game key (`YYYY-MM-DD`), without adding any.
pub fn load(paths: &DataPaths) -> HashMap<String, String> {
    json_store::read::<AddedFile>(&paths.added()).map(|f| f.added.into_iter().collect()).unwrap_or_default()
}

/// The dates of every game, giving one to the games that had none: the day
/// the store says the account got it, else its first play, else today. A
/// store's day also replaces a later one saved before (the day Heronite first
/// saw the game). Written back when any changed; a file that cannot be
/// written still gives the dates.
pub fn sync(paths: &DataPaths, games: &[std::sync::Arc<CollectionGame>]) -> HashMap<String, String> {
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    sync_on(paths, games, &today)
}

fn sync_on(paths: &DataPaths, games: &[std::sync::Arc<CollectionGame>], today: &str) -> HashMap<String, String> {
    let file: AddedFile = json_store::read(&paths.added()).unwrap_or_default();
    let mut dates: HashMap<String, String> = file.added.into_iter().collect();
    let changed: Vec<(String, String)> = games
        .iter()
        .filter_map(|g| {
            let acquired = acquired_day(g);
            match dates.get(&g.key) {
                None => Some((g.key.clone(), acquired.unwrap_or_else(|| first_day(g, today)))),
                Some(saved) => acquired.filter(|a| a < saved).map(|a| (g.key.clone(), a)),
            }
        })
        .collect();
    if !changed.is_empty() {
        if let Err(err) = record(paths, &changed) {
            log::warn!("saving the dates games were added: {err:#}");
        }
        dates.extend(changed);
    }
    dates
}

/// Sets the day each `(game key, YYYY-MM-DD)` was added: a game brought over
/// from another launcher keeps the day it was added there.
pub fn set(paths: &DataPaths, dates: &[(String, String)]) -> Result<()> {
    if dates.is_empty() {
        return Ok(());
    }
    json_store::update::<AddedFile, _>(&paths.added(), |file| {
        for (key, date) in dates.iter().filter(|(_, d)| day(d) == Some(d.as_str())) {
            file.added.insert(key.clone(), date.clone());
        }
        Ok(())
    })
}

/// Forgets the day each of `keys` was added: the next [`sync`] gives the game
/// one again (its first play, else that day). Undoes a [`set`] for a game
/// that had none.
pub fn unset(paths: &DataPaths, keys: &[String]) -> Result<()> {
    if keys.is_empty() {
        return Ok(());
    }
    json_store::update::<AddedFile, _>(&paths.added(), |file| {
        for key in keys {
            file.added.shift_remove(key);
        }
        Ok(())
    })
}

/// Saves each date unless the file already has the same or an earlier one.
fn record(paths: &DataPaths, dates: &[(String, String)]) -> Result<()> {
    json_store::update::<AddedFile, _>(&paths.added(), |file| {
        for (key, date) in dates {
            if file.added.get(key).is_none_or(|saved| date < saved) {
                file.added.insert(key.clone(), date.clone());
            }
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::tests_support::game;

    #[test]
    fn new_games_get_their_first_play_or_today_and_keep_it() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let played = game("p", "Played", |s| {
            s.first_played = Some("2025-12-24T22:00:00.000Z".into());
            s.last_played = Some("2026-03-01T10:00:00.000Z".into());
        });
        let games = vec![played, game("n", "Never", |_| {})];
        assert!(load(&paths).is_empty());
        let dates = sync_on(&paths, &games, "2026-10-17");
        assert_eq!(load(&paths), dates);
        assert_eq!(dates["sideload_p"], "2025-12-24");
        assert_eq!(dates["sideload_n"], "2026-10-17");
        let dates = sync_on(&paths, &games, "2027-01-01");
        assert_eq!(dates["sideload_n"], "2026-10-17");
        assert_eq!(day("2026-1-5"), None);
    }

    #[test]
    fn the_store_purchase_day_wins_over_the_first_play_and_a_later_saved_day() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let bought = |key: &str, acquired: &str| {
            game(key, key, |s| {
                s.first_played = Some("2025-12-24T12:00:00.000Z".into());
                s.acquired = Some(acquired.into());
            })
        };
        set(&paths, &[("sideload_old".into(), "2026-10-17".into()), ("sideload_kept".into(), "2018-01-01".into())]).unwrap();
        let games = vec![
            bought("new", "2019-04-19T12:00:00.000Z"),
            bought("old", "2021-06-01T12:00:00Z"),
            bought("kept", "2021-06-01T12:00:00Z"),
            bought("day", "2020-02-03"),
            bought("junk", "soon"),
        ];
        let dates = sync_on(&paths, &games, "2026-12-21");
        assert_eq!(dates["sideload_new"], "2019-04-19");
        assert_eq!(dates["sideload_old"], "2021-06-01", "the day Heronite first saw it gives way");
        assert_eq!(dates["sideload_kept"], "2018-01-01", "an earlier day stays");
        assert_eq!(dates["sideload_day"], "2020-02-03");
        assert_eq!(dates["sideload_junk"], "2025-12-24", "no purchase day: the first play");
        assert_eq!(load(&paths), dates);
    }
}
