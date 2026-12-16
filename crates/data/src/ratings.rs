//! User ratings (`local_library/ratings.json`), one per game.
//!
//! The legacy `ratings` map stores 1..=5 stars for launcher integrations.
//! The `my_scores` map stores the Collection's 1..=10 score and scored date.
//! Other fields in the file are kept on write.

use std::collections::HashMap;

use anyhow::Result;
use chrono::NaiveDate;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::json_store;
use crate::models::Extra;
use crate::paths::DataPaths;

/// `ratings.json`. Values stay raw JSON so an odd entry never blocks the
/// others; each rating map is validated on read.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct RatingsFile {
    #[serde(default)]
    ratings: IndexMap<String, Value>,
    /// The Collection's newer 10-point personal rating, kept alongside the
    /// legacy 5-star ratings used by launcher imports and integrations.
    #[serde(default)]
    my_scores: IndexMap<String, Value>,
    #[serde(flatten)]
    extra: Extra,
}

/// A personal score on the Collection's 10-point scale and the local day it
/// was set. The separate field preserves older 1..=5 ratings in `ratings`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MyScore {
    pub score: u8,
    pub scored_at: NaiveDate,
}

#[derive(Debug, Deserialize)]
struct StoredMyScore {
    score: u8,
    scored_at: String,
}

fn parse_my_score(value: &Value) -> Option<MyScore> {
    let stored: StoredMyScore = serde_json::from_value(value.clone()).ok()?;
    if stored.score == 0 {
        return None;
    }
    let score = stored.score.clamp(1, 10);
    let scored_at = NaiveDate::parse_from_str(&stored.scored_at, "%Y-%m-%d").ok()?;
    Some(MyScore { score, scored_at })
}

/// `0` for anything that is not a positive number.
fn clamp(value: &Value) -> u8 {
    value.as_f64().map_or(0, |v| v.round().clamp(0., 5.) as u8)
}

/// All ratings by game key, each `1..=5`. A missing or broken file gives an
/// empty map; zeros are dropped.
pub fn load(paths: &DataPaths) -> HashMap<String, u8> {
    let file: RatingsFile = json_store::read(&paths.ratings()).unwrap_or_default();
    let mut ratings: HashMap<String, u8> =
        file.ratings.into_iter().map(|(key, stars)| (key, clamp(&stars))).filter(|(_, stars)| *stars > 0).collect();
    // Keep sorting and older launcher APIs useful: a 10-point score maps to
    // the nearest 1..=5 star value. Its exact value and date remain in
    // `my_scores`.
    for (key, value) in file.my_scores {
        if let Some(score) = parse_my_score(&value) {
            ratings.insert(key, score.score.div_ceil(2));
        }
    }
    ratings
}

/// Personal scores by game key. Invalid entries are ignored independently.
pub fn load_my_scores(paths: &DataPaths) -> HashMap<String, MyScore> {
    let file: RatingsFile = json_store::read(&paths.ratings()).unwrap_or_default();
    file.my_scores.into_iter().filter_map(|(key, value)| parse_my_score(&value).map(|score| (key, score))).collect()
}

/// Sets the rating of a game. `None` or `Some(0)` removes it; other values
/// are clamped to `1..=5`. A different rating replaces any precise personal
/// score whose rounded star value no longer matches.
pub fn set_rating(paths: &DataPaths, key: &str, stars: Option<u8>) -> Result<()> {
    json_store::update::<RatingsFile, _>(&paths.ratings(), |file| {
        let stars = stars.filter(|s| *s > 0).map(|s| s.min(5));
        let personal_stars = file.my_scores.get(key).and_then(parse_my_score).map(|score| score.score.div_ceil(2));
        if personal_stars.is_some() && personal_stars != stars {
            file.my_scores.shift_remove(key);
        }
        match stars {
            Some(s) => {
                file.ratings.insert(key.to_owned(), Value::from(s));
            }
            None => {
                file.ratings.shift_remove(key);
            }
        }
        Ok(())
    })
}

/// Sets the Collection's personal 10-point score. The companion star value
/// keeps the existing rating sort and launcher APIs compatible.
pub fn set_my_score(paths: &DataPaths, key: &str, score: MyScore) -> Result<()> {
    json_store::update::<RatingsFile, _>(&paths.ratings(), |file| {
        let score = MyScore { score: score.score.clamp(1, 10), ..score };
        file.my_scores.insert(key.to_owned(), serde_json::to_value(score)?);
        file.ratings.insert(key.to_owned(), Value::from(score.score.div_ceil(2)));
        Ok(())
    })
}

/// Clears the Collection's personal score and its compatible star value.
pub fn clear_my_score(paths: &DataPaths, key: &str) -> Result<()> {
    json_store::update::<RatingsFile, _>(&paths.ratings(), |file| {
        file.my_scores.shift_remove(key);
        file.ratings.shift_remove(key);
        Ok(())
    })
}

/// Applies synchronized ratings in one write. A legacy star update replaces
/// any previously recorded precise score, even when the stars are unchanged.
pub fn set_synced<'a>(paths: &DataPaths, entries: impl IntoIterator<Item = (&'a str, Option<u8>, Option<MyScore>)>) -> Result<()> {
    json_store::update::<RatingsFile, _>(&paths.ratings(), |file| {
        for (key, stars, precise) in entries {
            match stars.filter(|s| *s > 0) {
                Some(stars) => {
                    let stars = stars.min(5);
                    file.ratings.insert(key.to_owned(), Value::from(stars));
                    match precise.filter(|s| (1..=10).contains(&s.score) && s.score.div_ceil(2) == stars) {
                        Some(score) => {
                            file.my_scores.insert(key.to_owned(), serde_json::to_value(score)?);
                        }
                        None => {
                            file.my_scores.shift_remove(key);
                        }
                    }
                }
                None => {
                    file.ratings.shift_remove(key);
                    file.my_scores.shift_remove(key);
                }
            }
        }
        Ok(())
    })
}

/// Rates each `(key, stars)` whose game has no rating yet, in one write
/// (none when nothing changes). `stars` is clamped to `1..=5`; `0` is
/// skipped. A rating the user gave stays.
pub fn set_unrated(paths: &DataPaths, ratings: &[(String, u8)]) -> Result<()> {
    if ratings.iter().all(|(_, s)| *s == 0) {
        return Ok(());
    }
    json_store::update_if_changed::<RatingsFile, _>(&paths.ratings(), |file| {
        for (key, stars) in ratings.iter().filter(|(_, s)| *s > 0) {
            if file.ratings.get(key).map_or(0, clamp) == 0 {
                file.ratings.insert(key.clone(), Value::from((*stars).min(5)));
            }
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths() -> (tempfile::TempDir, DataPaths) {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        (dir, paths)
    }

    #[test]
    fn missing_or_broken_file_is_empty() {
        let (_dir, paths) = paths();
        assert!(load(&paths).is_empty());
        std::fs::create_dir_all(paths.local_library()).unwrap();
        std::fs::write(paths.ratings(), "{ not json").unwrap();
        assert!(load(&paths).is_empty());
    }

    #[test]
    fn set_and_remove() {
        let (_dir, paths) = paths();
        set_rating(&paths, "sideload_steam_1", Some(4)).unwrap();
        set_rating(&paths, "sideload_steam_2", Some(9)).unwrap();
        set_rating(&paths, "sideload_steam_3", Some(2)).unwrap();
        let map = load(&paths);
        assert_eq!(map["sideload_steam_1"], 4);
        assert_eq!(map["sideload_steam_2"], 5);
        set_rating(&paths, "sideload_steam_1", None).unwrap();
        set_rating(&paths, "sideload_steam_2", Some(0)).unwrap();
        let map = load(&paths);
        assert_eq!(map.len(), 1);
        assert_eq!(map["sideload_steam_3"], 2);
    }

    #[test]
    fn load_clamps_and_drops_zeros() {
        let (_dir, paths) = paths();
        std::fs::create_dir_all(paths.local_library()).unwrap();
        std::fs::write(paths.ratings(), r#"{"ratings":{"a":0,"b":3,"c":99}}"#).unwrap();
        let map = load(&paths);
        assert_eq!(map.len(), 2);
        assert_eq!((map["b"], map["c"]), (3, 5));
    }

    #[test]
    fn only_the_unrated_games_are_rated() {
        let (_dir, paths) = paths();
        std::fs::create_dir_all(paths.local_library()).unwrap();
        std::fs::write(paths.ratings(), r#"{"ratings":{"a":2,"b":0}}"#).unwrap();
        let ratings = [("a".to_string(), 5), ("b".to_string(), 4), ("c".to_string(), 9), ("d".to_string(), 0)];
        set_unrated(&paths, &ratings).unwrap();
        let map = load(&paths);
        assert_eq!((map["a"], map["b"], map["c"]), (2, 4, 5), "the user's rating stays");
        assert!(!map.contains_key("d"));
    }

    #[test]
    fn synced_legacy_stars_replace_precise_scores_and_clear_removes_both() {
        let (_dir, paths) = paths();
        let score = MyScore { score: 7, scored_at: NaiveDate::from_ymd_opt(2026, 12, 10).unwrap() };
        set_synced(&paths, [("a", Some(4), Some(score))]).unwrap();
        assert_eq!(load_my_scores(&paths)["a"], score);
        set_synced(&paths, [("a", Some(4), None)]).unwrap();
        assert!(load_my_scores(&paths).is_empty());
        assert_eq!(load(&paths)["a"], 4);
        set_synced(&paths, [("a", Some(4), Some(score))]).unwrap();
        set_synced(&paths, [("a", None, None)]).unwrap();
        assert!(load(&paths).is_empty());
        assert!(load_my_scores(&paths).is_empty());
    }

    #[test]
    fn unknown_fields_survive_a_write() {
        let (_dir, paths) = paths();
        std::fs::create_dir_all(paths.local_library()).unwrap();
        std::fs::write(paths.ratings(), r#"{"version":2,"ratings":{"a":1}}"#).unwrap();
        set_rating(&paths, "b", Some(5)).unwrap();
        let v = json_store::read_value(&paths.ratings()).unwrap();
        assert_eq!(v["version"], 2);
        assert_eq!(v["ratings"]["a"], 1);
        assert_eq!(v["ratings"]["b"], 5);
    }
}
