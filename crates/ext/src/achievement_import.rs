//! `games.setAchievements`: the achievements an extension brings for games
//! no source of Heronite's knows them for (a program the user moves from, a
//! tracker site), checked before anything is written. Every text is checked
//! as a HUI text is; anything malformed refuses the whole call, naming the
//! achievement (`achievement "<id>": <why>`). Keys an entry has that are not
//! described here are ignored, as `store.sync` ignores them.
//!
//! `games.updateAchievements`: unlocks and progress of the achievements it
//! imported, while a game is played, checked by the same rules.

use std::collections::HashSet;

use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{json, Map, Value};

use crate::library_host::{AchievementImport, AchievementUpdate, ImportCount, ImportedAchievement};
use crate::manifest::shown;

/// The most achievements one game may be given.
pub const MAX_ACHIEVEMENTS: usize = 2_000;
/// The most games one call may name (`{ games: [...] }`).
pub const MAX_GAMES: usize = 200;
/// The most achievements one `games.updateAchievements` call may change.
pub const MAX_UPDATES: usize = 200;
const MAX_ID: usize = 128;
const MAX_NAME: usize = 120;
const MAX_DESCRIPTION: usize = 500;
const MAX_LABEL: usize = 120;
/// A day of leeway for a clock that runs ahead, as `store.sync`'s `lastPlayed` has.
const MAX_FUTURE_SECS: i64 = 24 * 60 * 60;
/// What the user sees in the extension's undo history when the call names nothing.
pub const DEFAULT_LABEL: &str = "Imported achievements";

/// What a call asks: the games with their achievements, and whether it named
/// them as a list (`{ games }`), which its answer follows.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub games: Vec<AchievementImport>,
    pub bulk: bool,
    pub label: String,
}

/// Reads `{ key, achievements, label? }` or `{ games: [{ key, achievements }], label? }`.
pub fn request_of(args: &Value) -> Result<Request, String> {
    let shape = "games.setAchievements takes { key, achievements } or { games: [{ key, achievements }, ...] }";
    let args = args.as_object().ok_or(shape)?;
    let label = match args.get("label") {
        None | Some(Value::Null) => DEFAULT_LABEL.to_owned(),
        Some(Value::String(s)) => heronite_package::id::check_text("label", s, MAX_LABEL, false).map(|()| s.clone())?,
        Some(_) => return Err("label is not a string".into()),
    };
    let (games, bulk) = match (args.get("games"), args.get("key")) {
        (Some(_), Some(_)) => return Err(shape.into()),
        (Some(list), None) => {
            let list = list.as_array().ok_or(shape)?;
            if list.len() > MAX_GAMES {
                return Err(format!("games.setAchievements takes at most {MAX_GAMES} games in one call"));
            }
            let mut keys = HashSet::new();
            let mut games = Vec::with_capacity(list.len());
            for game in list {
                let game = game_of(game.as_object().ok_or(shape)?, true)?;
                if !keys.insert(game.key.clone()) {
                    return Err(format!("game \"{}\" is given twice", shown(&game.key)));
                }
                games.push(game);
            }
            (games, true)
        }
        (None, _) => (vec![game_of(args, false)?], false),
    };
    Ok(Request { games, bulk, label })
}

/// One game's `{ key, achievements }`; in a list, an error names the game too.
fn game_of(game: &Map<String, Value>, named: bool) -> Result<AchievementImport, String> {
    let key = match game.get("key") {
        Some(Value::String(k)) if !k.trim().is_empty() => k.clone(),
        _ => return Err("each game needs its \"key\"".into()),
    };
    let named = |e: String| if named { format!("game \"{}\": {e}", shown(&key)) } else { e };
    let list = game
        .get("achievements")
        .and_then(Value::as_array)
        .ok_or_else(|| named("achievements is a list (an empty one removes them)".into()))?;
    if list.len() > MAX_ACHIEVEMENTS {
        return Err(named(format!("a game takes at most {MAX_ACHIEVEMENTS} achievements")));
    }
    let mut ids = HashSet::new();
    let mut achievements = Vec::with_capacity(list.len());
    for (i, entry) in list.iter().enumerate() {
        let a = achievement_of(i, entry).map_err(named)?;
        if !ids.insert(a.id.clone()) {
            return Err(named(format!("achievement \"{}\": the list has it twice", shown(&a.id))));
        }
        achievements.push(a);
    }
    Ok(AchievementImport { key, achievements })
}

fn achievement_of(i: usize, entry: &Value) -> Result<ImportedAchievement, String> {
    let entry = entry.as_object().ok_or_else(|| format!("achievement #{} is not an object", i + 1))?;
    let id = match entry.get("id") {
        Some(Value::String(id)) => id,
        None | Some(Value::Null) => return Err(format!("achievement #{}: id is missing", i + 1)),
        Some(_) => return Err(format!("achievement #{}: id is not a string", i + 1)),
    };
    let fail = |why: String| format!("achievement \"{}\": {why}", shown(id));
    heronite_package::id::check_text("id", id, MAX_ID, false).map_err(fail)?;
    let name = match entry.get("name") {
        Some(Value::String(name)) => {
            heronite_package::id::check_text("name", name, MAX_NAME, false).map(|()| name.clone()).map_err(fail)?
        }
        None | Some(Value::Null) => return Err(fail("name is missing".into())),
        Some(_) => return Err(fail("name is not a string".into())),
    };
    let description = match entry.get("description") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(d)) if d.is_empty() => String::new(),
        Some(Value::String(d)) => {
            heronite_package::id::check_text("description", d, MAX_DESCRIPTION, true).map(|()| d.clone()).map_err(fail)?
        }
        Some(_) => return Err(fail("description is not a string".into())),
    };
    let flag = |key: &str| match entry.get(key) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(fail(format!("{key} is true or false"))),
    };
    let (unlocked, hidden) = (flag("unlocked")?, flag("hidden")?);
    let unlocked_at = match entry.get("unlockedAt") {
        None | Some(Value::Null) => None,
        Some(_) if !unlocked => return Err(fail("unlockedAt is given but it is not unlocked".into())),
        Some(Value::String(at)) => Some(unlock_time(at).map_err(fail)?),
        Some(_) => return Err(fail("unlockedAt is not a date and time such as 2024-03-02T20:15:00Z".into())),
    };
    let progress = match entry.get("progress") {
        None | Some(Value::Null) => None,
        Some(p) => Some(progress_of(p).map_err(fail)?),
    };
    let rarity = match entry.get("rarity") {
        None | Some(Value::Null) => None,
        Some(r) => match r.as_f64().filter(|r| r.is_finite() && (0.0..=100.0).contains(r)) {
            Some(r) => Some(r as f32),
            None => return Err(fail("rarity is the share of players that have it, from 0 to 100".into())),
        },
    };
    let grade = one_of(entry, "grade", &["platinum", "gold", "silver", "bronze"]).map_err(fail)?;
    let kind = one_of(entry, "kind", &["progression", "winCondition", "missable"]).map_err(fail)?;
    Ok(ImportedAchievement { id: id.clone(), name, description, unlocked, unlocked_at, hidden, progress, rarity, grade, kind })
}

/// What a `games.updateAchievements` call asks: the changes to the
/// achievements imported for game `key`.
#[derive(Debug, Clone, PartialEq)]
pub struct UpdateRequest {
    pub key: String,
    pub achievements: Vec<AchievementUpdate>,
}

/// Reads `{ key, achievements: [{ id, unlocked?, unlockedAt?, progress? }] }`.
pub fn update_request_of(args: &Value) -> Result<UpdateRequest, String> {
    let shape = "games.updateAchievements takes { key, achievements: [{ id, unlocked?, unlockedAt?, progress? }] }";
    let args = args.as_object().ok_or(shape)?;
    let key = match args.get("key") {
        Some(Value::String(k)) if !k.trim().is_empty() => k.clone(),
        _ => return Err(shape.into()),
    };
    let list = args.get("achievements").and_then(Value::as_array).ok_or(shape)?;
    if list.len() > MAX_UPDATES {
        return Err(format!("games.updateAchievements takes at most {MAX_UPDATES} achievements in one call"));
    }
    let mut ids = HashSet::new();
    let mut achievements = Vec::with_capacity(list.len());
    for (i, entry) in list.iter().enumerate() {
        let a = update_of(i, entry)?;
        if !ids.insert(a.id.clone()) {
            return Err(format!("achievement \"{}\": the list has it twice", shown(&a.id)));
        }
        achievements.push(a);
    }
    Ok(UpdateRequest { key, achievements })
}

fn update_of(i: usize, entry: &Value) -> Result<AchievementUpdate, String> {
    let entry = entry.as_object().ok_or_else(|| format!("achievement #{} is not an object", i + 1))?;
    let id = match entry.get("id") {
        Some(Value::String(id)) => id,
        None | Some(Value::Null) => return Err(format!("achievement #{}: id is missing", i + 1)),
        Some(_) => return Err(format!("achievement #{}: id is not a string", i + 1)),
    };
    let fail = |why: String| format!("achievement \"{}\": {why}", shown(id));
    heronite_package::id::check_text("id", id, MAX_ID, false).map_err(fail)?;
    let unlocked = match entry.get("unlocked") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => return Err(fail("unlocked is true or false".into())),
    };
    let unlocked_at = match entry.get("unlockedAt") {
        None | Some(Value::Null) => None,
        Some(_) if unlocked != Some(true) => return Err(fail("unlockedAt is given but it is not unlocked".into())),
        Some(Value::String(at)) => Some(unlock_time(at).map_err(fail)?),
        Some(_) => return Err(fail("unlockedAt is not a date and time such as 2024-03-02T20:15:00Z".into())),
    };
    let progress = match entry.get("progress") {
        None | Some(Value::Null) => None,
        Some(p) => Some(progress_of(p).map_err(fail)?),
    };
    if unlocked.is_none() && progress.is_none() {
        return Err(fail("gives neither unlocked nor progress".into()));
    }
    Ok(AchievementUpdate { id: id.clone(), unlocked, unlocked_at, progress })
}

/// An unlock's time in UTC, as the library writes times; refused in the future.
fn unlock_time(text: &str) -> Result<String, String> {
    let at = DateTime::parse_from_rfc3339(text.trim())
        .map_err(|_| format!("unlockedAt \"{}\" is not a date and time such as 2024-03-02T20:15:00Z", shown(text)))?
        .with_timezone(&Utc);
    if (at - Utc::now()).num_seconds() > MAX_FUTURE_SECS {
        return Err(format!("unlockedAt \"{}\" is in the future", shown(text)));
    }
    Ok(at.to_rfc3339_opts(SecondsFormat::Secs, true))
}

fn progress_of(p: &Value) -> Result<(u32, u32), String> {
    let shape = "progress is { current, max } in whole numbers";
    let number = |key: &str| p.get(key).and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok()).ok_or(shape);
    let (current, max) = (number("current")?, number("max")?);
    if max == 0 {
        return Err("progress.max is at least 1".into());
    }
    if current > max {
        return Err("progress.current is more than progress.max".into());
    }
    Ok((current, max))
}

fn one_of(entry: &Map<String, Value>, key: &str, allowed: &[&str]) -> Result<Option<String>, String> {
    match entry.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if allowed.contains(&s.as_str()) => Ok(Some(s.clone())),
        Some(_) => Err(format!("{key} is one of {}", allowed.join(", "))),
    }
}

/// The call's answer: `{ total, unlocked }` for one game, `{ games: [{ key, total, unlocked }] }` for a list.
pub fn answer(counts: &[ImportCount], bulk: bool) -> Value {
    match (bulk, counts) {
        (false, [one]) => json!({ "total": one.total, "unlocked": one.unlocked }),
        _ => json!({ "games": counts }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(entry: Value) -> Result<ImportedAchievement, String> {
        let r = request_of(&json!({ "key": "g", "achievements": [entry] }))?;
        Ok(r.games[0].achievements[0].clone())
    }

    fn refused(entry: Value) -> String {
        one(entry).unwrap_err()
    }

    #[test]
    fn a_full_achievement_is_read_with_each_of_its_fields() {
        let a = one(json!({
            "id": "first-blood", "name": "First blood", "description": "Win a fight", "unlocked": true,
            "unlockedAt": "2024-03-02T21:15:00+01:00", "hidden": true, "progress": { "current": 64, "max": 100 },
            "rarity": 12.5, "grade": "gold", "kind": "winCondition", "icon": "ignored"
        }))
        .unwrap();
        assert_eq!(
            a,
            ImportedAchievement {
                id: "first-blood".into(),
                name: "First blood".into(),
                description: "Win a fight".into(),
                unlocked: true,
                unlocked_at: Some("2024-03-02T20:15:00Z".into()),
                hidden: true,
                progress: Some((64, 100)),
                rarity: Some(12.5),
                grade: Some("gold".into()),
                kind: Some("winCondition".into()),
            }
        );
        let plain = one(json!({ "id": "a", "name": "A", "description": "" })).unwrap();
        assert!(!plain.unlocked && !plain.hidden && plain.description.is_empty() && plain.unlocked_at.is_none());
    }

    #[test]
    fn an_id_is_required() {
        assert_eq!(refused(json!({ "name": "A" })), "achievement #1: id is missing");
    }

    #[test]
    fn an_id_is_at_most_128_characters() {
        assert!(refused(json!({ "id": "x".repeat(129), "name": "A" })).contains("id is longer than 128 characters"));
    }

    #[test]
    fn an_id_is_given_once() {
        let e = request_of(&json!({ "key": "g", "achievements": [{ "id": "a", "name": "A" }, { "id": "a", "name": "B" }] })).unwrap_err();
        assert_eq!(e, "achievement \"a\": the list has it twice");
    }

    #[test]
    fn a_name_is_required() {
        assert_eq!(refused(json!({ "id": "a" })), "achievement \"a\": name is missing");
    }

    #[test]
    fn a_name_is_at_most_120_characters() {
        assert!(refused(json!({ "id": "a", "name": "n".repeat(121) })).contains("name is longer than 120 characters"));
    }

    #[test]
    fn a_description_is_at_most_500_characters() {
        assert!(refused(json!({ "id": "a", "name": "A", "description": "d".repeat(501) })).contains("description is longer than 500"));
    }

    #[test]
    fn a_text_with_invisible_characters_is_refused() {
        assert!(refused(json!({ "id": "a", "name": "A\u{200b}B" })).contains("name has invisible formatting characters"));
    }

    #[test]
    fn a_name_on_more_than_one_line_is_refused() {
        assert!(refused(json!({ "id": "a", "name": "A\nB" })).contains("control characters or line breaks"));
    }

    #[test]
    fn unlocked_is_true_or_false() {
        assert_eq!(refused(json!({ "id": "a", "name": "A", "unlocked": "yes" })), "achievement \"a\": unlocked is true or false");
    }

    #[test]
    fn an_unlock_time_needs_an_unlocked_achievement() {
        let e = refused(json!({ "id": "a", "name": "A", "unlockedAt": "2024-03-02T20:15:00Z" }));
        assert_eq!(e, "achievement \"a\": unlockedAt is given but it is not unlocked");
    }

    #[test]
    fn an_unlock_time_is_a_date_and_time() {
        let e = refused(json!({ "id": "a", "name": "A", "unlocked": true, "unlockedAt": "last spring" }));
        assert!(e.contains("unlockedAt \"last spring\" is not a date and time"), "{e}");
    }

    #[test]
    fn an_unlock_time_more_than_a_day_ahead_is_refused() {
        let e = refused(json!({ "id": "a", "name": "A", "unlocked": true, "unlockedAt": "2999-01-01T00:00:00Z" }));
        assert!(e.ends_with("is in the future"), "{e}");
        let soon = (Utc::now() + chrono::Duration::hours(2)).to_rfc3339();
        assert!(one(json!({ "id": "a", "name": "A", "unlocked": true, "unlockedAt": soon })).is_ok(), "a clock a little ahead is fine");
    }

    #[test]
    fn progress_needs_a_max_of_at_least_one() {
        assert!(refused(json!({ "id": "a", "name": "A", "progress": { "current": 0, "max": 0 } })).ends_with("progress.max is at least 1"));
    }

    #[test]
    fn progress_never_passes_its_max() {
        let e = refused(json!({ "id": "a", "name": "A", "progress": { "current": 5, "max": 4 } }));
        assert!(e.ends_with("progress.current is more than progress.max"));
    }

    #[test]
    fn progress_is_counted_in_whole_numbers() {
        assert!(refused(json!({ "id": "a", "name": "A", "progress": { "current": 1.5, "max": 4 } })).contains("whole numbers"));
    }

    #[test]
    fn rarity_is_a_share_from_0_to_100() {
        assert!(refused(json!({ "id": "a", "name": "A", "rarity": 100.5 })).contains("from 0 to 100"));
    }

    #[test]
    fn a_grade_is_one_of_the_trophy_grades() {
        assert!(refused(json!({ "id": "a", "name": "A", "grade": "diamond" })).contains("grade is one of platinum, gold, silver, bronze"));
    }

    #[test]
    fn a_kind_is_one_of_the_known_kinds() {
        assert!(refused(json!({ "id": "a", "name": "A", "kind": "secret" })).contains("kind is one of progression, winCondition, missable"));
    }

    #[test]
    fn a_game_takes_at_most_2000_achievements() {
        let many: Vec<Value> = (0..=MAX_ACHIEVEMENTS).map(|i| json!({ "id": i.to_string(), "name": "A" })).collect();
        let e = request_of(&json!({ "key": "g", "achievements": many })).unwrap_err();
        assert_eq!(e, "a game takes at most 2000 achievements");
    }

    #[test]
    fn a_call_takes_at_most_200_games_each_named_once() {
        let games: Vec<Value> = (0..=MAX_GAMES).map(|i| json!({ "key": format!("g{i}"), "achievements": [] })).collect();
        assert!(request_of(&json!({ "games": games })).unwrap_err().contains("at most 200 games"));
        let twice = json!({ "games": [{ "key": "g", "achievements": [] }, { "key": "g", "achievements": [] }] });
        assert_eq!(request_of(&twice).unwrap_err(), "game \"g\" is given twice");
    }

    #[test]
    fn in_a_list_an_error_names_the_game() {
        let bad = json!({ "games": [{ "key": "g1", "achievements": [] }, { "key": "g2", "achievements": [{ "id": "a" }] }] });
        assert_eq!(request_of(&bad).unwrap_err(), "game \"g2\": achievement \"a\": name is missing");
    }

    #[test]
    fn the_achievements_are_a_list_and_an_empty_one_is_fine() {
        assert!(request_of(&json!({ "key": "g" })).unwrap_err().contains("achievements is a list"));
        let r = request_of(&json!({ "key": "g", "achievements": [] })).unwrap();
        assert!(r.games[0].achievements.is_empty() && !r.bulk);
        assert_eq!(r.label, DEFAULT_LABEL);
        assert!(request_of(&json!({ "key": "g", "games": [] })).is_err(), "one form or the other");
        assert!(request_of(&json!({ "key": "g", "achievements": [], "label": "a\u{202e}b" })).is_err());
    }

    fn update(entry: Value) -> Result<AchievementUpdate, String> {
        Ok(update_request_of(&json!({ "key": "g", "achievements": [entry] }))?.achievements.remove(0))
    }

    #[test]
    fn an_update_is_read_by_the_rules_of_the_import() {
        let a = update(json!({ "id": "a", "unlocked": true, "unlockedAt": "2024-03-02T21:15:00+01:00", "name": "ignored" })).unwrap();
        assert_eq!(
            a,
            AchievementUpdate { id: "a".into(), unlocked: Some(true), unlocked_at: Some("2024-03-02T20:15:00Z".into()), progress: None }
        );
        let p = update(json!({ "id": "b", "progress": { "current": 80, "max": 100 } })).unwrap();
        assert_eq!((p.unlocked, p.progress), (None, Some((80, 100))));
        assert_eq!(update(json!({ "id": "c", "unlocked": false })).unwrap().unlocked, Some(false));

        assert_eq!(update(json!({ "unlocked": true })).unwrap_err(), "achievement #1: id is missing");
        assert_eq!(update(json!({ "id": "a" })).unwrap_err(), "achievement \"a\": gives neither unlocked nor progress");
        let e = update(json!({ "id": "a", "unlocked": false, "unlockedAt": "2024-03-02T20:15:00Z" })).unwrap_err();
        assert_eq!(e, "achievement \"a\": unlockedAt is given but it is not unlocked");
        assert!(update(json!({ "id": "a", "unlocked": true, "unlockedAt": "2999-01-01T00:00:00Z" }))
            .unwrap_err()
            .ends_with("in the future"));
        assert!(update(json!({ "id": "a", "progress": { "current": 5, "max": 4 } })).unwrap_err().ends_with("more than progress.max"));
        assert!(update(json!({ "id": "a\u{200b}", "unlocked": true })).unwrap_err().contains("invisible"));
    }

    #[test]
    fn an_update_names_one_game_and_at_most_200_achievements_each_once() {
        assert!(update_request_of(&json!({ "achievements": [] })).unwrap_err().contains("takes { key, achievements"));
        assert!(update_request_of(&json!({ "key": "g" })).is_err());
        let many: Vec<Value> = (0..=MAX_UPDATES).map(|i| json!({ "id": i.to_string(), "unlocked": true })).collect();
        assert!(update_request_of(&json!({ "key": "g", "achievements": many })).unwrap_err().contains("at most 200 achievements"));
        let twice =
            json!({ "key": "g", "achievements": [{ "id": "a", "unlocked": true }, { "id": "a", "progress": { "current": 1, "max": 2 } }] });
        assert_eq!(update_request_of(&twice).unwrap_err(), "achievement \"a\": the list has it twice");
        assert!(update_request_of(&json!({ "key": "g", "achievements": [] })).unwrap().achievements.is_empty());
    }

    #[test]
    fn the_answer_has_the_shape_of_the_call() {
        let counts = [ImportCount { key: "g".into(), total: 6, unlocked: 3 }];
        assert_eq!(answer(&counts, false), json!({ "total": 6, "unlocked": 3 }));
        assert_eq!(answer(&counts, true), json!({ "games": [{ "key": "g", "total": 6, "unlocked": 3 }] }));
    }
}
