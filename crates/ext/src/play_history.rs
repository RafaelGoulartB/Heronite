//! `games.addSessions`: the play history an extension brings for games (a
//! library the user moves from another program, a tracker site): past play
//! sessions, the time played when the sessions are not known, the last play
//! and the day a game joined the library, checked before anything is
//! written. Anything malformed refuses the whole call, naming the game
//! (`game "<key>": session <n>: <why>`). Keys an entry has that are not
//! described here are ignored, as `store.sync` ignores them.

use std::collections::HashSet;

use chrono::{DateTime, Duration, SecondsFormat, Utc};
use serde_json::{json, Map, Value};

use crate::library_host::{HistoryCount, ImportedSession, PlayHistory};
use crate::manifest::shown;

/// The most games one call may name.
pub const MAX_GAMES: usize = 200;
/// The most sessions one game may be given in a call: what Heronite keeps of
/// a game's sessions in all.
pub const MAX_SESSIONS_PER_GAME: usize = heronite_data::models::MAX_SESSIONS_PER_GAME;
/// The most sessions one call may hold.
pub const MAX_SESSIONS: usize = 100_000;
/// The longest session: 7 days.
pub const MAX_SESSION_SECS: u64 = 7 * 24 * 60 * 60;
/// About 19 years of play: more is a mistake.
pub const MAX_PLAYTIME_MINS: u64 = 10_000_000;
const MAX_LABEL: usize = 120;
/// A day of leeway for a clock that runs ahead, as `store.sync`'s `lastPlayed` has.
const MAX_FUTURE_SECS: i64 = 24 * 60 * 60;
/// What the user sees in the extension's undo history when the call names nothing.
pub const DEFAULT_LABEL: &str = "Imported play history";

/// What a call asks: the games with their history, and the undo entry's name.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub games: Vec<PlayHistory>,
    pub label: String,
}

/// Reads `{ games: [{ key, sessions?, playtimeMins?, lastPlayed?, added? }], label? }`.
pub fn request_of(args: &Value) -> Result<Request, String> {
    let shape = "games.addSessions takes { games: [{ key, sessions?, playtimeMins?, lastPlayed?, added? }, ...], label? }";
    let args = args.as_object().ok_or(shape)?;
    let label = match args.get("label") {
        None | Some(Value::Null) => DEFAULT_LABEL.to_owned(),
        Some(Value::String(s)) => heronite_package::id::check_text("label", s, MAX_LABEL, false).map(|()| s.clone())?,
        Some(_) => return Err("label is not a string".into()),
    };
    let list = args.get("games").and_then(Value::as_array).ok_or(shape)?;
    if list.len() > MAX_GAMES {
        return Err(format!("games.addSessions takes at most {MAX_GAMES} games in one call"));
    }
    let mut keys = HashSet::new();
    let mut games = Vec::with_capacity(list.len());
    let mut sessions = 0;
    for game in list {
        let game = game_of(game.as_object().ok_or(shape)?)?;
        if !keys.insert(game.key.clone()) {
            return Err(format!("game \"{}\" is given twice", shown(&game.key)));
        }
        sessions += game.sessions.len();
        if sessions > MAX_SESSIONS {
            return Err(format!("games.addSessions takes at most {MAX_SESSIONS} sessions in one call"));
        }
        games.push(game);
    }
    Ok(Request { games, label })
}

/// One game's `{ key, sessions?, playtimeMins?, lastPlayed?, added? }`.
fn game_of(game: &Map<String, Value>) -> Result<PlayHistory, String> {
    let key = match game.get("key") {
        Some(Value::String(k)) if !k.trim().is_empty() => k.clone(),
        _ => return Err("each game needs its \"key\"".into()),
    };
    let named = |e: String| format!("game \"{}\": {e}", shown(&key));
    let none = Vec::new();
    let list = match game.get("sessions") {
        None | Some(Value::Null) => &none,
        Some(Value::Array(list)) => list,
        Some(_) => return Err(named("sessions is a list of { startedAt, durationSecs }".into())),
    };
    if list.len() > MAX_SESSIONS_PER_GAME {
        return Err(named(format!("a game takes at most {MAX_SESSIONS_PER_GAME} sessions")));
    }
    let now = Utc::now();
    let mut sessions = Vec::with_capacity(list.len());
    for (i, entry) in list.iter().enumerate() {
        let (start, secs) = session_of(entry, now).map_err(|e| named(format!("session {}: {e}", i + 1)))?;
        sessions.push((i, start, secs));
    }
    // Two sessions of one game at once count its time twice.
    sessions.sort_by_key(|(_, start, _)| *start);
    for pair in sessions.windows(2) {
        let ((a, a_start, a_secs), (b, b_start, _)) = (pair[0], pair[1]);
        if b_start < a_start + Duration::seconds(a_secs as i64) {
            let (first, second) = if a < b { (a, b) } else { (b, a) };
            return Err(named(format!("session {}: it overlaps session {}", second + 1, first + 1)));
        }
    }
    let playtime_mins = match game.get("playtimeMins") {
        None | Some(Value::Null) => None,
        Some(m) => match m.as_u64().filter(|m| *m <= MAX_PLAYTIME_MINS) {
            Some(m) => Some(m),
            None => return Err(named(format!("playtimeMins is a whole number of minutes, at most {MAX_PLAYTIME_MINS}"))),
        },
    };
    let last_played = past_time(game, "lastPlayed", now).map_err(named)?;
    let added = past_time(game, "added", now).map_err(named)?;
    if sessions.is_empty() && playtime_mins.is_none() && last_played.is_none() && added.is_none() {
        return Err(named("it gives no sessions, playtimeMins, lastPlayed or added".into()));
    }
    let sessions = sessions.into_iter().map(|(_, start, secs)| ImportedSession { started_at: utc(start), duration_secs: secs }).collect();
    Ok(PlayHistory { key, sessions, playtime_mins, last_played, added })
}

/// A session's start and length in seconds.
fn session_of(entry: &Value, now: DateTime<Utc>) -> Result<(DateTime<Utc>, u64), String> {
    let entry = entry.as_object().ok_or("it is not an object { startedAt, durationSecs }")?;
    let start = match entry.get("startedAt") {
        Some(Value::String(at)) => time_of("startedAt", at)?,
        None | Some(Value::Null) => return Err("startedAt is missing".into()),
        Some(_) => return Err("startedAt is not a date and time such as 2023-11-04T19:02:00Z".into()),
    };
    let secs = match entry.get("durationSecs") {
        Some(d) => d.as_u64().filter(|d| (1..=MAX_SESSION_SECS).contains(d)),
        None => return Err("durationSecs is missing".into()),
    }
    .ok_or_else(|| format!("durationSecs is a whole number of seconds from 1 to {MAX_SESSION_SECS} (7 days)"))?;
    if (start - now).num_seconds() > MAX_FUTURE_SECS {
        return Err("it starts in the future".into());
    }
    if (start + Duration::seconds(secs as i64) - now).num_seconds() > MAX_FUTURE_SECS {
        return Err("it ends in the future".into());
    }
    Ok((start, secs))
}

/// The time `key` of `game` in UTC, as the journal writes times; refused in the future.
fn past_time(game: &Map<String, Value>, key: &str, now: DateTime<Utc>) -> Result<Option<String>, String> {
    let at = match game.get(key) {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(at)) => time_of(key, at)?,
        Some(_) => return Err(format!("{key} is not a date and time such as 2024-06-01T21:00:00Z")),
    };
    if (at - now).num_seconds() > MAX_FUTURE_SECS {
        return Err(format!("{key} is in the future"));
    }
    Ok(Some(utc(at)))
}

fn time_of(key: &str, text: &str) -> Result<DateTime<Utc>, String> {
    DateTime::parse_from_rfc3339(text.trim())
        .map(|t| t.with_timezone(&Utc))
        .map_err(|_| format!("{key} \"{}\" is not a date and time such as 2023-11-04T19:02:00Z", shown(text)))
}

/// `2023-11-04T19:02:00.000Z`: how the journal and `store/timestamp.json` write times.
fn utc(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// The call's answer: `{ games: [{ key, added, skipped, playtimeMins }] }`.
pub fn answer(counts: &[HistoryCount]) -> Value {
    json!({ "games": counts })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(entry: Value) -> Result<PlayHistory, String> {
        let r = request_of(&json!({ "games": [entry] }))?;
        Ok(r.games[0].clone())
    }

    fn with_sessions(sessions: Value) -> Result<PlayHistory, String> {
        game(json!({ "key": "g", "sessions": sessions }))
    }

    fn refused(sessions: Value) -> String {
        with_sessions(sessions).unwrap_err()
    }

    #[test]
    fn a_full_history_is_read_with_each_of_its_fields() {
        let h = game(json!({
            "key": "g",
            "sessions": [
                { "startedAt": "2024-01-02T10:00:00+01:00", "durationSecs": 600, "ignored": true },
                { "startedAt": "2023-11-04T19:02:00Z", "durationSecs": 5400 }
            ],
            "playtimeMins": 7260,
            "lastPlayed": "2024-06-01T21:00:00Z",
            "added": "2023-01-15T12:00:00-03:00"
        }))
        .unwrap();
        assert_eq!(
            h,
            PlayHistory {
                key: "g".into(),
                sessions: vec![
                    ImportedSession { started_at: "2023-11-04T19:02:00.000Z".into(), duration_secs: 5400 },
                    ImportedSession { started_at: "2024-01-02T09:00:00.000Z".into(), duration_secs: 600 },
                ],
                playtime_mins: Some(7260),
                last_played: Some("2024-06-01T21:00:00.000Z".into()),
                added: Some("2023-01-15T15:00:00.000Z".into()),
            }
        );
    }

    #[test]
    fn a_total_alone_is_a_history() {
        let h = game(json!({ "key": "g", "playtimeMins": 0 })).unwrap();
        assert!(h.sessions.is_empty() && h.playtime_mins == Some(0));
    }

    #[test]
    fn a_game_that_gives_nothing_is_refused() {
        assert_eq!(
            game(json!({ "key": "g", "sessions": [] })).unwrap_err(),
            "game \"g\": it gives no sessions, playtimeMins, lastPlayed or added"
        );
    }

    #[test]
    fn a_game_needs_its_key() {
        assert_eq!(game(json!({ "playtimeMins": 5 })).unwrap_err(), "each game needs its \"key\"");
    }

    #[test]
    fn a_session_needs_its_start() {
        assert_eq!(refused(json!([{ "durationSecs": 60 }])), "game \"g\": session 1: startedAt is missing");
    }

    #[test]
    fn a_start_is_a_date_and_time() {
        let e = refused(json!([{ "startedAt": "last spring", "durationSecs": 60 }]));
        assert!(e.starts_with("game \"g\": session 1: startedAt \"last spring\" is not a date and time"), "{e}");
    }

    #[test]
    fn a_session_lasts_at_least_a_second() {
        let e = refused(json!([{ "startedAt": "2024-01-01T00:00:00Z", "durationSecs": 0 }]));
        assert!(e.starts_with("game \"g\": session 1: durationSecs is a whole number of seconds from 1 to 604800"), "{e}");
    }

    #[test]
    fn a_session_lasts_at_most_seven_days() {
        assert!(refused(json!([{ "startedAt": "2024-01-01T00:00:00Z", "durationSecs": 604_801 }])).contains("durationSecs"));
        assert!(with_sessions(json!([{ "startedAt": "2024-01-01T00:00:00Z", "durationSecs": 604_800 }])).is_ok());
    }

    #[test]
    fn a_duration_is_a_whole_number() {
        assert!(refused(json!([{ "startedAt": "2024-01-01T00:00:00Z", "durationSecs": 1.5 }])).contains("whole number of seconds"));
    }

    #[test]
    fn a_session_in_the_future_is_refused() {
        let e = refused(
            json!([{ "startedAt": "2024-01-01T00:00:00Z", "durationSecs": 60 }, { "startedAt": "2999-01-01T00:00:00Z", "durationSecs": 60 }]),
        );
        assert_eq!(e, "game \"g\": session 2: it starts in the future");
        let soon = (Utc::now() + Duration::hours(2)).to_rfc3339();
        assert!(with_sessions(json!([{ "startedAt": soon, "durationSecs": 60 }])).is_ok(), "a clock a little ahead is fine");
    }

    #[test]
    fn a_session_that_ends_in_the_future_is_refused() {
        let start = (Utc::now() + Duration::hours(20)).to_rfc3339();
        assert_eq!(refused(json!([{ "startedAt": start, "durationSecs": 6 * 3600 }])), "game \"g\": session 1: it ends in the future");
    }

    #[test]
    fn two_sessions_of_a_game_at_once_are_refused() {
        let e = refused(json!([
            { "startedAt": "2024-01-01T20:00:00Z", "durationSecs": 3600 },
            { "startedAt": "2024-01-01T10:00:00Z", "durationSecs": 60 },
            { "startedAt": "2024-01-01T20:30:00Z", "durationSecs": 60 }
        ]));
        assert_eq!(e, "game \"g\": session 3: it overlaps session 1");
        let back_to_back = json!([{ "startedAt": "2024-01-01T20:00:00Z", "durationSecs": 3600 }, { "startedAt": "2024-01-01T21:00:00Z", "durationSecs": 60 }]);
        assert!(with_sessions(back_to_back).is_ok(), "one ends as the next starts");
    }

    #[test]
    fn the_sessions_are_a_list() {
        assert_eq!(
            game(json!({ "key": "g", "sessions": {} })).unwrap_err(),
            "game \"g\": sessions is a list of { startedAt, durationSecs }"
        );
    }

    #[test]
    fn a_session_is_an_object() {
        assert_eq!(refused(json!(["2024-01-01T20:00:00Z"])), "game \"g\": session 1: it is not an object { startedAt, durationSecs }");
    }

    #[test]
    fn a_game_takes_at_most_5000_sessions() {
        let many: Vec<Value> = (0..=MAX_SESSIONS_PER_GAME as i64)
            .map(|i| json!({ "startedAt": (DateTime::<Utc>::UNIX_EPOCH + Duration::hours(i)).to_rfc3339(), "durationSecs": 60 }))
            .collect();
        assert_eq!(refused(json!(many)), "game \"g\": a game takes at most 5000 sessions");
    }

    #[test]
    fn a_call_takes_at_most_100000_sessions() {
        let sessions: Vec<Value> = (0..MAX_SESSIONS_PER_GAME as i64)
            .map(|i| json!({ "startedAt": (DateTime::<Utc>::UNIX_EPOCH + Duration::hours(i)).to_rfc3339(), "durationSecs": 60 }))
            .collect();
        let games: Vec<Value> =
            (0..=MAX_SESSIONS / MAX_SESSIONS_PER_GAME).map(|i| json!({ "key": format!("g{i}"), "sessions": sessions })).collect();
        assert_eq!(request_of(&json!({ "games": games })).unwrap_err(), "games.addSessions takes at most 100000 sessions in one call");
    }

    #[test]
    fn a_call_takes_at_most_200_games_each_named_once() {
        let games: Vec<Value> = (0..=MAX_GAMES).map(|i| json!({ "key": format!("g{i}"), "playtimeMins": 1 })).collect();
        assert!(request_of(&json!({ "games": games })).unwrap_err().contains("at most 200 games"));
        let twice = json!({ "games": [{ "key": "g", "playtimeMins": 1 }, { "key": "g", "playtimeMins": 2 }] });
        assert_eq!(request_of(&twice).unwrap_err(), "game \"g\" is given twice");
    }

    #[test]
    fn the_games_are_a_list() {
        assert!(request_of(&json!({ "key": "g", "playtimeMins": 5 })).unwrap_err().starts_with("games.addSessions takes { games"));
    }

    #[test]
    fn a_total_is_a_whole_number_of_minutes() {
        assert!(game(json!({ "key": "g", "playtimeMins": -5 })).unwrap_err().contains("playtimeMins is a whole number of minutes"));
        assert!(game(json!({ "key": "g", "playtimeMins": 90.5 })).unwrap_err().contains("playtimeMins"));
        assert!(game(json!({ "key": "g", "playtimeMins": MAX_PLAYTIME_MINS + 1 })).unwrap_err().contains("at most 10000000"));
    }

    #[test]
    fn the_last_play_is_a_date_and_time_in_the_past() {
        let e = game(json!({ "key": "g", "lastPlayed": "yesterday" })).unwrap_err();
        assert!(e.starts_with("game \"g\": lastPlayed \"yesterday\" is not a date and time"), "{e}");
        assert_eq!(
            game(json!({ "key": "g", "lastPlayed": "2999-01-01T00:00:00Z" })).unwrap_err(),
            "game \"g\": lastPlayed is in the future"
        );
    }

    #[test]
    fn the_day_added_is_a_date_and_time_in_the_past() {
        assert!(game(json!({ "key": "g", "added": 2023 })).unwrap_err().contains("added is not a date and time"));
        assert_eq!(game(json!({ "key": "g", "added": "2999-01-01T00:00:00Z" })).unwrap_err(), "game \"g\": added is in the future");
    }

    #[test]
    fn a_label_is_checked_as_a_surface_text() {
        let r = request_of(&json!({ "games": [] })).unwrap();
        assert_eq!(r.label, DEFAULT_LABEL);
        assert!(request_of(&json!({ "games": [], "label": "a\u{202e}b" })).unwrap_err().contains("invisible formatting characters"));
        assert!(request_of(&json!({ "games": [], "label": "a\nb" })).unwrap_err().contains("line breaks"));
    }

    #[test]
    fn the_answer_lists_each_game() {
        let counts = [HistoryCount { key: "g".into(), added: 12, skipped: 1, playtime_mins: 7260 }];
        assert_eq!(answer(&counts), json!({ "games": [{ "key": "g", "added": 12, "skipped": 1, "playtimeMins": 7260 }] }));
    }
}
