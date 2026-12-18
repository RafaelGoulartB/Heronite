//! The local copy: one file per game in `local_library/achievements/<runner>/`
//! plus `index.json`, the counts of every game (for lists that must not
//! open a file per game).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

use anyhow::Result;
use chrono::{DateTime, Utc};
use heronite_data::json_store;
use heronite_data::paths::DataPaths;
use serde::{de, Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use crate::model::{GameAchievements, Source};

/// A game's file: the app name with anything that is not safe in a file
/// name replaced.
pub fn game_file(paths: &DataPaths, runner: &str, app_name: &str) -> PathBuf {
    let safe = |s: &str| -> String {
        s.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') { c } else { '_' }).collect()
    };
    paths.achievements_dir().join(safe(runner)).join(format!("{}.json", safe(app_name)))
}

fn index_file(paths: &DataPaths) -> PathBuf {
    paths.achievements_dir().join("index.json")
}

/// The copy of a game (empty when there is none or it cannot be read).
pub fn read(paths: &DataPaths, runner: &str, app_name: &str) -> GameAchievements {
    let file = game_file(paths, runner, app_name);
    if !file.exists() {
        return GameAchievements::default();
    }
    json_store::read(&file).unwrap_or_else(|e| {
        log::warn!("achievements of {runner}_{app_name}: {e:#}");
        GameAchievements::default()
    })
}

/// Held by every [`update`], so a refresh, an extension's import and the
/// user's removal of it never write over one another's change.
static UPDATES: Mutex<()> = Mutex::new(());

/// Reads a game's copy, lets `change` change it, and writes it back (with
/// its line of the index) when it changed; one update at a time. Gives the
/// copy as written and what `change` answered.
pub fn update<R>(
    paths: &DataPaths,
    runner: &str,
    app_name: &str,
    order: &[Source],
    change: impl FnOnce(&mut GameAchievements) -> R,
) -> Result<(GameAchievements, R)> {
    let _one_at_a_time = UPDATES.lock().unwrap_or_else(|e| e.into_inner());
    let before = read(paths, runner, app_name);
    let mut game = before.clone();
    let answer = change(&mut game);
    if game != before {
        write(paths, runner, app_name, &game, order)?;
    }
    Ok((game, answer))
}

/// A game of [`update_all`]: its runner and app name, and the order its sets are shown in.
#[derive(Debug, Clone, Copy)]
pub struct GameRef<'a> {
    pub runner: &'a str,
    pub app_name: &'a str,
    pub order: &'a [Source],
}

/// [`update`] of several games as one: `change` sees every game's copy, in
/// the order of `games`; each copy it changed is written, and the index once
/// for all of them. Gives what `change` answered.
pub fn update_all<R>(paths: &DataPaths, games: &[GameRef<'_>], change: impl FnOnce(&mut [GameAchievements]) -> R) -> Result<R> {
    let _one_at_a_time = UPDATES.lock().unwrap_or_else(|e| e.into_inner());
    let before: Vec<GameAchievements> = games.iter().map(|g| read(paths, g.runner, g.app_name)).collect();
    let mut copies = before.clone();
    let answer = change(&mut copies);
    let mut lines = Vec::new();
    let mut failed = Ok(());
    for ((g, copy), old) in games.iter().zip(&copies).zip(&before) {
        if copy == old {
            continue;
        }
        if let Err(e) = write_copy(paths, g.runner, g.app_name, copy) {
            failed = Err(e);
            break;
        }
        lines.push((format!("{}_{}", g.runner, g.app_name), Summary::of(copy, g.order)));
    }
    // The copies written so far are in the index even when a later one failed.
    set_index_lines(paths, lines)?;
    failed.map(|()| answer)
}

/// Writes a game's copy and its line of the index.
pub fn write(paths: &DataPaths, runner: &str, app_name: &str, game: &GameAchievements, order: &[Source]) -> Result<()> {
    write_copy(paths, runner, app_name, game)?;
    set_index_lines(paths, vec![(format!("{runner}_{app_name}"), Summary::of(game, order))])
}

fn write_copy(paths: &DataPaths, runner: &str, app_name: &str, game: &GameAchievements) -> Result<()> {
    let file = game_file(paths, runner, app_name);
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    json_store::write(&file, game)
}

/// Puts each `(runner_appName, counts)` in the index (`None`: the game has none), in one write.
fn set_index_lines(paths: &DataPaths, lines: Vec<(String, Option<Summary>)>) -> Result<()> {
    if lines.is_empty() {
        return Ok(());
    }
    json_store::update_if_changed(&index_file(paths), |index: &mut Index| {
        for (key, summary) in lines {
            match summary {
                Some(s) => {
                    // This version's view of the game replaces a newer one's.
                    index.unknown.remove(&key);
                    index.games.insert(key, s);
                }
                None => {
                    index.games.remove(&key);
                }
            };
        }
        Ok(())
    })
}

/// The counts of a game, as the index keeps them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub source: Source,
    pub total: usize,
    pub unlocked: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub points: Option<(u32, u32)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_unlocked_at: Option<DateTime<Utc>>,
}

impl Summary {
    pub fn of(game: &GameAchievements, order: &[Source]) -> Option<Summary> {
        let set = game.primary(order)?;
        Some(Summary {
            source: set.source,
            total: set.total(),
            unlocked: set.unlocked(),
            points: set.points(),
            last_unlocked_at: set.last_unlocked_at(),
        })
    }
}

/// `index.json`: `runner_appName` → counts.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Index {
    pub games: BTreeMap<String, Summary>,
    unknown: Map<String, Value>,
    fields: Map<String, Value>,
}

#[derive(Deserialize)]
struct StoredIndex {
    #[serde(default)]
    games: Map<String, Value>,
    #[serde(flatten)]
    fields: Map<String, Value>,
}

impl<'de> Deserialize<'de> for Index {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let stored = StoredIndex::deserialize(deserializer)?;
        let mut index = Index { fields: stored.fields, ..Default::default() };
        for (key, line) in stored.games {
            if line.get("source").is_some_and(|s| Source::deserialize(s).is_ok()) {
                index.games.insert(key, Summary::deserialize(line).map_err(de::Error::custom)?);
            } else {
                index.unknown.insert(key, line);
            }
        }
        Ok(index)
    }
}

impl Serialize for Index {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        #[serde(untagged)]
        enum Line<'a> {
            Known(&'a Summary),
            Unknown(&'a Value),
        }

        struct Games<'a>(&'a Index);
        impl Serialize for Games<'_> {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                let known = self.0.games.iter().map(|(k, v)| (k, Line::Known(v)));
                let unknown = self.0.unknown.iter().map(|(k, v)| (k, Line::Unknown(v)));
                serializer.collect_map(known.chain(unknown).collect::<BTreeMap<_, _>>())
            }
        }

        #[derive(Serialize)]
        struct Out<'a> {
            games: Games<'a>,
            #[serde(flatten)]
            fields: &'a Map<String, Value>,
        }

        Out { games: Games(self), fields: &self.fields }.serialize(serializer)
    }
}

pub fn read_index(paths: &DataPaths) -> Index {
    json_store::read(&index_file(paths)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::model::{Achievement, AchievementSet};

    #[test]
    fn write_then_read_keeps_the_game_and_its_counts() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        assert_eq!(read(&paths, "gog", "1"), GameAchievements::default());
        let set = AchievementSet {
            source: Source::Gog,
            external_id: "1".into(),
            title: None,
            fetched_at: Utc::now(),
            lang: None,
            groups: Vec::new(),
            unknown: Default::default(),
            achievements: vec![
                Achievement { id: "a".into(), unlocked: true, ..Default::default() },
                Achievement { id: "b".into(), ..Default::default() },
            ],
        };
        let game = GameAchievements { sets: vec![set], ..Default::default() };
        write(&paths, "gog", "1", &game, &[Source::Gog]).unwrap();
        assert_eq!(read(&paths, "gog", "1"), game);
        let s = &read_index(&paths).games["gog_1"];
        assert_eq!((s.source, s.total, s.unlocked), (Source::Gog, 2, 1));

        write(&paths, "gog", "1", &GameAchievements::default(), &[Source::Gog]).unwrap();
        assert!(read_index(&paths).games.is_empty());
    }

    #[test]
    fn several_games_are_updated_with_one_write_of_the_index() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let set = |ids: &[&str]| AchievementSet {
            source: Source::Gog,
            external_id: "1".into(),
            title: None,
            fetched_at: Utc::now(),
            lang: None,
            groups: Vec::new(),
            unknown: Default::default(),
            achievements: ids.iter().map(|id| Achievement { id: (*id).into(), unlocked: true, ..Default::default() }).collect(),
        };
        write(&paths, "gog", "same", &GameAchievements { sets: vec![set(&["s"])], ..Default::default() }, &[Source::Gog]).unwrap();
        let same_file = game_file(&paths, "gog", "same");
        let written_at = std::fs::metadata(&same_file).unwrap().modified().unwrap();
        let order = [Source::Gog];
        let games = [
            GameRef { runner: "gog", app_name: "a", order: &order },
            GameRef { runner: "gog", app_name: "same", order: &order },
            GameRef { runner: "gog", app_name: "b", order: &order },
        ];
        let seen = update_all(&paths, &games, |copies| {
            copies[0].sets.push(set(&["x", "y"]));
            copies[2].sets.push(set(&["z"]));
            copies.iter().map(|c| c.sets.len()).collect::<Vec<_>>()
        })
        .unwrap();
        assert_eq!(seen, [1, 1, 1], "each game's copy, in order");
        let index = read_index(&paths);
        assert_eq!(index.games.keys().collect::<Vec<_>>(), ["gog_a", "gog_b", "gog_same"]);
        assert_eq!((index.games["gog_a"].total, index.games["gog_b"].total), (2, 1));
        assert_eq!(read(&paths, "gog", "b").sets[0].achievements[0].id, "z");
        assert_eq!(std::fs::metadata(&same_file).unwrap().modified().unwrap(), written_at, "an unchanged copy is not written");
    }

    const FROM_A_NEWER_VERSION: &str = r#"{
        "sets": [
            {"source": "gog", "externalId": "1", "fetchedAt": "2026-10-01T10:00:00Z",
             "achievements": [{"id": "a", "name": "A", "description": "", "icon": "", "iconLocked": "", "unlocked": true}]},
            {"source": "future", "externalId": "x", "fetchedAt": "2026-10-02T10:00:00Z",
             "achievements": [{"id": "b", "name": "B", "unlocked": true, "somethingNew": 1}]}
        ],
        "retroGameId": 7,
        "emptyAt": {"epic": "2026-10-03T10:00:00Z", "future2": "2026-10-04T10:00:00Z"},
        "pin": {"folder": "/games/x"}
    }"#;

    fn json_of(file: &Path) -> Value {
        serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap()
    }

    #[test]
    fn a_refresh_keeps_what_it_does_not_know() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let file = game_file(&paths, "gog", "1");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, FROM_A_NEWER_VERSION).unwrap();

        let mut game = read(&paths, "gog", "1");
        game.sets[0].achievements.push(Achievement { id: "c".into(), ..Default::default() });
        game.empty_at.remove(&Source::Epic);
        game.retro_game_id = None;
        write(&paths, "gog", "1", &game, &[Source::Gog]).unwrap();

        let doc = json_of(&file);
        assert_eq!(doc["sets"].as_array().unwrap().len(), 2);
        assert_eq!(doc["sets"][0]["achievements"].as_array().unwrap().len(), 2);
        assert_eq!(doc["sets"][1]["achievements"][0]["somethingNew"], 1);
        assert_eq!(doc["emptyAt"], serde_json::json!({"future2": "2026-10-04T10:00:00Z"}));
        assert_eq!(doc["pin"]["folder"], "/games/x");
        assert!(doc.get("retroGameId").is_none());
        assert_eq!(read(&paths, "gog", "1"), game);
    }
}
