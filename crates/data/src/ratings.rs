//! The user's own ratings (`local_library/ratings.json`), one per game, `1..=100`.
//!
//! One star is 20 points and half a star 10, so a grade out of 100 and stars are the same rating
//! written in two ways ([`Scale`]). The file holds stars with decimals (87 is `4.35`): a version
//! that only knows whole stars rounds them.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::Result;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::json_store;
use crate::models::Extra;
use crate::num::JsNum;
use crate::paths::{AppPaths, DataPaths};
use crate::text::decimal;

const POINTS_PER_STAR: f64 = 20.;
pub const MAX: u8 = 100;

/// `stars` as a rating; `None` for none (zero, or not a number).
pub fn from_stars(stars: f64) -> Option<u8> {
    let points = (stars * POINTS_PER_STAR).round();
    (points >= 1.).then_some(points.min(f64::from(MAX)) as u8)
}

/// A rating in stars, with decimals (87 is 4.35).
pub fn stars(rating: u8) -> f64 {
    f64::from(rating.min(MAX)) / POINTS_PER_STAR
}

/// The half stars drawn for a rating: the nearest, `1..=10`; `0` for none.
pub fn half_stars(rating: u8) -> u8 {
    if rating == 0 {
        return 0;
    }
    ((rating.min(MAX) + 5) / 10).max(1)
}

/// The whole stars of a rating, for what only counts those: the nearest, `1..=5`.
pub fn whole_stars(rating: u8) -> u8 {
    (stars(rating).round() as u8).max(1)
}

/// How ratings are shown and given, everywhere in the app. The ratings themselves do not change.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Scale {
    /// Five stars, by halves.
    #[default]
    Stars,
    /// A number out of 100.
    Hundred,
}

const SCALE_KEY: &str = "ratingScale";

impl Scale {
    pub const ALL: [Scale; 2] = [Scale::Stars, Scale::Hundred];

    fn as_str(self) -> &'static str {
        match self {
            Self::Stars => "stars",
            Self::Hundred => "100",
        }
    }

    /// The choice in `appearance.json`.
    pub fn load(paths: &AppPaths) -> Self {
        let saved = json_store::read_value(&paths.appearance()).ok();
        let saved = saved.as_ref().and_then(|v| v.get(SCALE_KEY)).and_then(Value::as_str);
        Self::ALL.into_iter().find(|s| Some(s.as_str()) == saved).unwrap_or_default()
    }

    /// Writes the choice, keeping the other keys of the file.
    pub fn save(self, paths: &AppPaths) -> Result<()> {
        json_store::update_value(&paths.appearance(), |doc| {
            if !doc.is_object() {
                *doc = Value::Object(Default::default());
            }
            doc.as_object_mut().expect("object").insert(SCALE_KEY.into(), Value::from(self.as_str()));
            Ok(())
        })
    }

    /// `rating` in this scale: "4.5" stars, or "87".
    pub fn text(self, rating: u8) -> String {
        match self {
            Self::Stars => decimal(f64::from(half_stars(rating)) / 2., 1),
            Self::Hundred => rating.min(MAX).to_string(),
        }
    }

    /// `rating` where only its number is seen: "4.5 ★", or "87".
    pub fn label(self, rating: u8) -> String {
        match self {
            Self::Stars => format!("{} \u{2605}", self.text(rating)),
            Self::Hundred => self.text(rating),
        }
    }

    /// The section of ratings `rating` is listed under: its key (they sort by it, the best has
    /// the biggest) and its label.
    pub fn section(self, rating: u8) -> (String, String) {
        match self {
            Self::Stars => {
                let halves = half_stars(rating);
                let from = halves - halves % 2;
                let label = match from {
                    0 => self.label(10),
                    10 => self.label(MAX),
                    _ => format!("{}\u{2013}{} \u{2605}", from / 2, decimal(f64::from(from + 1) / 2., 1)),
                };
                (format!("stars{}", from / 2), label)
            }
            Self::Hundred => {
                let from = rating.min(90) / 10 * 10;
                let to = if from == 90 { MAX } else { from + 9 };
                (format!("points{from:03}"), format!("{}\u{2013}{to}", from.max(1)))
            }
        }
    }
}

static HUNDRED: AtomicBool = AtomicBool::new(false);

/// The scale in use.
pub fn scale() -> Scale {
    if HUNDRED.load(Ordering::Relaxed) {
        Scale::Hundred
    } else {
        Scale::Stars
    }
}

pub fn set_scale(scale: Scale) {
    HUNDRED.store(scale == Scale::Hundred, Ordering::Relaxed);
}

/// Values stay raw JSON so an odd entry never blocks the others.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct RatingsFile {
    #[serde(default)]
    ratings: IndexMap<String, Value>,
    #[serde(flatten)]
    extra: Extra,
}

fn read(value: &Value) -> Option<u8> {
    from_stars(value.as_f64()?)
}

/// `rating` as the file holds it.
pub fn stored(rating: u8) -> Value {
    serde_json::to_value(JsNum(stars(rating))).unwrap_or(Value::Null)
}

/// All ratings by game key, each `1..=100`. A missing or broken file gives an empty map.
pub fn load(paths: &DataPaths) -> HashMap<String, u8> {
    let file: RatingsFile = json_store::read(&paths.ratings()).unwrap_or_default();
    file.ratings.into_iter().filter_map(|(key, stars)| Some((key, read(&stars)?))).collect()
}

/// Rates each game, in one write. `None` or `Some(0)` removes its rating.
pub fn set<'a>(paths: &DataPaths, ratings: impl IntoIterator<Item = (&'a str, Option<u8>)>) -> Result<()> {
    json_store::update::<RatingsFile, _>(&paths.ratings(), |file| {
        for (key, rating) in ratings {
            match rating.filter(|r| *r > 0) {
                Some(r) => {
                    file.ratings.insert(key.to_owned(), stored(r));
                }
                None => {
                    file.ratings.shift_remove(key);
                }
            }
        }
        Ok(())
    })
}

/// Rates each `(key, rating)` whose game has no rating yet, in one write
/// (none when nothing changes); `0` is skipped. A rating the user gave stays.
pub fn set_unrated(paths: &DataPaths, ratings: &[(String, u8)]) -> Result<()> {
    if ratings.iter().all(|(_, r)| *r == 0) {
        return Ok(());
    }
    json_store::update_if_changed::<RatingsFile, _>(&paths.ratings(), |file| {
        for (key, rating) in ratings.iter().filter(|(_, r)| *r > 0) {
            if file.ratings.get(key).and_then(read).is_none() {
                file.ratings.insert(key.clone(), stored(*rating));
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
    fn a_star_is_twenty_points_and_every_rating_survives_the_file() {
        assert_eq!((from_stars(5.), from_stars(4.5), from_stars(0.5), from_stars(4.35)), (Some(100), Some(90), Some(10), Some(87)));
        assert_eq!((from_stars(0.), from_stars(-1.), from_stars(f64::NAN), from_stars(99.)), (None, None, None, Some(100)));
        for rating in 1..=MAX {
            assert_eq!(read(&stored(rating)), Some(rating), "{rating}");
        }
        assert_eq!((stored(80).to_string(), stored(87).to_string()), ("4".into(), "4.35".into()));
        let halves = [1, 14, 15, 45, 87, 94, 95, 100].map(half_stars);
        assert_eq!(halves, [1, 1, 2, 5, 9, 9, 10, 10]);
        assert_eq!([1, 49, 50, 87, 100].map(whole_stars), [1, 2, 3, 4, 5]);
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
    fn whole_stars_of_an_older_version_read_as_points() {
        let (_dir, paths) = paths();
        std::fs::create_dir_all(paths.local_library()).unwrap();
        std::fs::write(paths.ratings(), r#"{"ratings":{"a":0,"b":3,"c":99,"d":"x"}}"#).unwrap();
        let map = load(&paths);
        assert_eq!(map.len(), 2);
        assert_eq!((map["b"], map["c"]), (60, 100));
    }

    #[test]
    fn unknown_fields_survive_a_write() {
        let (_dir, paths) = paths();
        std::fs::create_dir_all(paths.local_library()).unwrap();
        std::fs::write(paths.ratings(), r#"{"version":2,"ratings":{"a":1,"c":2}}"#).unwrap();
        set(&paths, [("b", Some(90)), ("c", None)]).unwrap();
        let v = json_store::read_value(&paths.ratings()).unwrap();
        assert_eq!(v["version"], 2);
        assert_eq!(v["ratings"], serde_json::json!({"a": 1, "b": 4.5}));
        set_unrated(&paths, &[("a".into(), 87), ("d".into(), 87), ("e".into(), 0)]).unwrap();
        let map = load(&paths);
        assert_eq!((map["a"], map["d"], map.len()), (20, 87, 3), "a rating given stays");
    }

    #[test]
    fn each_scale_writes_and_splits_ratings_its_own_way() {
        let (stars, hundred) = (Scale::Stars, Scale::Hundred);
        assert_eq!((stars.label(87), stars.label(100), hundred.label(87)), ("4.5 ★".into(), "5 ★".into(), "87".into()));
        let labels = |scale: Scale, ratings: &[u8]| ratings.iter().map(|r| scale.section(*r).1).collect::<Vec<_>>();
        assert_eq!(labels(stars, &[100, 90, 80, 20, 10]), ["5 ★", "4–4.5 ★", "4–4.5 ★", "1–1.5 ★", "0.5 ★"]);
        assert_eq!(labels(hundred, &[100, 90, 89, 10, 5]), ["90–100", "90–100", "80–89", "10–19", "1–9"]);
        let keys: Vec<String> = [5, 10, 89, 100].iter().map(|r| hundred.section(*r).0).collect();
        assert!(keys.is_sorted());
    }

    #[test]
    fn the_scale_is_kept_beside_the_other_choices() {
        let dir = tempfile::tempdir().unwrap();
        let p = AppPaths { config: dir.path().join("cfg"), cache: dir.path().join("cache") };
        assert_eq!(Scale::load(&p), Scale::Stars);
        std::fs::create_dir_all(&p.config).unwrap();
        std::fs::write(p.appearance(), r#"{"language":"fr"}"#).unwrap();
        Scale::Hundred.save(&p).unwrap();
        assert_eq!(Scale::load(&p), Scale::Hundred);
        assert_eq!(json_store::read_value(&p.appearance()).unwrap()["language"], "fr");
    }
}
