//! Recording what was played, exactly like Heronite does when a game exits: `store/timestamp.json`,
//! `local_library/sessions.json` and `store/config.json` -> `games.recent`.

use anyhow::Result;
use chrono::{DateTime, SecondsFormat, Utc};
use heronite_data::json_store;
use heronite_data::models::{LocalGameSession, SessionsFile, AWAY_SECONDS_KEY, MAX_SESSIONS_PER_GAME};
use heronite_data::status::{promote_played, PlayedGame, SetStatusExtras};
use heronite_data::{DataPaths, JsNum};
use serde_json::{json, Map, Value};

/// Sessions shorter than this are not stored (playtime is still counted).
pub const MIN_SESSION_SECONDS: i64 = 5;

/// JavaScript's `Date.prototype.toISOString()`: `2026-10-07T12:00:00.123Z`.
pub fn iso(dt: DateTime<Utc>) -> String {
    dt.to_rfc3339_opts(SecondsFormat::Millis, true)
}

#[derive(Debug, Clone)]
pub struct PlayRecord {
    pub app_name: String,
    pub title: String,
    /// The game's runner, for the overlay entry its status needs.
    pub runner: String,
    pub started_at: DateTime<Utc>,
    pub ended_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecordOutcome {
    pub elapsed_seconds: i64,
    /// Whether a row was added to `sessions.json` (false if < 5 s or duplicate).
    pub session_recorded: bool,
    /// New `totalPlayed`, minutes.
    pub total_played_minutes: i64,
}

fn entry_mut<'a>(root: &'a mut Value, app_name: &str) -> &'a mut Map<String, Value> {
    if !root.is_object() {
        *root = Value::Object(Map::new());
    }
    let map = root.as_object_mut().unwrap();
    let entry = map.entry(app_name.to_string()).or_insert_with(|| Value::Object(Map::new()));
    if !entry.is_object() {
        *entry = Value::Object(Map::new());
    }
    entry.as_object_mut().unwrap()
}

/// Launch-time bookkeeping: `firstPlayed` if the game has no entry yet.
pub fn mark_started(paths: &DataPaths, app_name: &str, started_at: DateTime<Utc>) -> Result<()> {
    json_store::update_value(&paths.timestamps(), |root| {
        let exists = root.as_object().map(|m| m.contains_key(app_name)).unwrap_or(false);
        if !exists {
            entry_mut(root, app_name).insert("firstPlayed".into(), Value::String(iso(started_at)));
        }
        Ok(())
    })
}

/// Updates `lastPlayed` / `totalPlayed` in `store/timestamp.json`.
pub fn update_timestamps(paths: &DataPaths, rec: &PlayRecord) -> Result<i64> {
    update_timestamps_with_base(paths, rec, &mut Base::default(), std::time::Duration::ZERO)
}

#[derive(Debug, Clone, Copy, Default)]
struct Base {
    total: Option<f64>,
    away: Option<f64>,
    /// `totalPlayed` as this session last read or wrote it.
    left_at: Option<f64>,
    /// Another PC's or Steam's total, once one was ahead: a later correction of this session's time
    /// does not go below it, which would read as an edit by hand and lower it on every PC.
    floor: f64,
}

impl Base {
    /// The total before a session that has `minutes` so far, when the file says `stored`. What
    /// changed there meanwhile holds: another PC's or Steam's time is ahead of ours, and may count
    /// part of this session already; an edit by hand made it smaller.
    fn before_session(&self, stored: f64, minutes: f64) -> f64 {
        let Some(total) = self.total else { return stored };
        match self.left_at {
            // Also when it is ahead: time found to be in the background since is taken back.
            Some(left) if stored == left => total,
            Some(left) if stored < left => total + stored - left,
            _ if stored > total + minutes => stored - minutes,
            _ => total,
        }
    }
}

fn played_ms(rec: &PlayRecord, away: std::time::Duration) -> i64 {
    ((rec.ended_at - rec.started_at).num_milliseconds() - away.as_millis() as i64).max(0)
}

fn update_timestamps_with_base(paths: &DataPaths, rec: &PlayRecord, base: &mut Base, away: std::time::Duration) -> Result<i64> {
    let known = *base;
    let (total, used) = json_store::update_value(&paths.timestamps(), |root| {
        let entry = entry_mut(root, &rec.app_name);
        if !entry.contains_key("firstPlayed") && entry.is_empty() {
            entry.insert("firstPlayed".into(), Value::String(iso(rec.started_at)));
        }
        entry.insert("lastPlayed".into(), Value::String(iso(rec.ended_at)));
        let number = |key: &str| entry.get(key).and_then(Value::as_f64).unwrap_or(0.0);
        let away_before = known.away.unwrap_or_else(|| number(AWAY_SECONDS_KEY));
        let session_minutes = played_ms(rec, away) as f64 / 1000.0 / 60.0;
        let stored = number("totalPlayed");
        let previous = known.before_session(stored, session_minutes);
        let floor = match known.left_at {
            Some(left) if stored > left => stored,
            Some(left) if stored < left => 0.0,
            _ => known.floor,
        };
        let total = (session_minutes + previous).floor().max(floor) as i64;
        entry.insert("totalPlayed".into(), json!(total));
        // Only games that ever ran in the background have the field.
        let away_total = (away_before + away.as_secs() as f64).floor() as i64;
        if away_total > 0 {
            entry.insert(AWAY_SECONDS_KEY.into(), json!(away_total));
        }
        Ok((total, Base { total: Some(previous), away: Some(away_before), left_at: Some(total as f64), floor }))
    })?;
    *base = used;
    Ok(total)
}

/// Stores a running (or just ended) session: the entry with the same `startedAt` from this app is
/// updated in place, otherwise it is added.
pub fn upsert_session(paths: &DataPaths, app_name: &str, session: LocalGameSession) -> Result<bool> {
    json_store::update::<SessionsFile, _>(&paths.sessions(), |doc| {
        let list = doc.sessions.entry(app_name.to_string()).or_default();
        if let Some(existing) = list.iter_mut().find(|s| s.source == session.source && s.started_at == session.started_at) {
            if existing.ended_at == session.ended_at && existing.elapsed_seconds.get() == session.elapsed_seconds.get() {
                return Ok(false);
            }
            existing.ended_at = session.ended_at;
            existing.elapsed_seconds = session.elapsed_seconds;
            return Ok(true);
        }
        let key = |s: &LocalGameSession| format!("{}:{}", s.started_at, s.elapsed_seconds.get());
        let new_key = key(&session);
        if list.iter().any(|s| key(s) == new_key) {
            return Ok(false);
        }
        list.push(session);
        if list.len() > MAX_SESSIONS_PER_GAME {
            list.sort_by(|a, b| b.started_at.cmp(&a.started_at));
            list.truncate(MAX_SESSIONS_PER_GAME);
        }
        Ok(true)
    })
}

/// `addRecentGame`: the game goes to the front of `games.recent`.
pub fn add_recent_game(paths: &DataPaths, app_name: &str, title: &str) -> Result<()> {
    json_store::update_value(&paths.store_config(), |root| {
        if !root.is_object() {
            *root = Value::Object(Map::new());
        }
        let map = root.as_object_mut().unwrap();
        let games = map.entry("games").or_insert_with(|| Value::Object(Map::new()));
        if !games.is_object() {
            *games = Value::Object(Map::new());
        }
        let games = games.as_object_mut().unwrap();
        let recent = games.entry("recent").or_insert_with(|| Value::Array(Vec::new()));
        if !recent.is_array() {
            *recent = Value::Array(Vec::new());
        }
        let list = recent.as_array_mut().unwrap();
        // Entries without an appName are dropped, like Heroic's filter does.
        list.retain(|g| g.get("appName").and_then(Value::as_str).map(|a| !a.is_empty() && a != app_name).unwrap_or(false));
        list.insert(0, json!({ "appName": app_name, "title": title }));
        Ok(())
    })
}

/// Everything Heronite does after a game exits.
pub fn record_play(paths: &DataPaths, rec: &PlayRecord, min_session_seconds: i64) -> Result<RecordOutcome> {
    Checkpointer::default().write(paths, rec, min_session_seconds)
}

/// Writes the progress of one session, any number of times, and finally its end.
#[derive(Debug, Default)]
pub struct Checkpointer {
    base: Base,
    away: std::time::Duration,
    recent_done: bool,
    promoted: bool,
    /// The game was started outside Heronite.
    outside: bool,
}

impl Checkpointer {
    /// Picks a session up where another run of the app left it (see [`Self::base_total`],
    /// [`Self::left_at`] and [`Self::has_written`]).
    pub fn resume(base_total: Option<f64>, base_away: Option<f64>, left_at: Option<f64>, written: bool) -> Self {
        let base = Base { total: base_total, away: base_away, left_at, floor: 0.0 };
        Self { base, away: Default::default(), recent_done: written, ..Default::default() }
    }

    /// The sessions written are of a game started outside Heronite.
    pub fn outside(self, outside: bool) -> Self {
        Self { outside, ..self }
    }

    /// Reads `totalPlayed` now, before the session writes anything, so the base is known (and can
    /// be written down) from the start.
    pub fn begin(&mut self, paths: &DataPaths, app_name: &str) -> Result<()> {
        if self.base.total.is_none() {
            let root = json_store::read_value(&paths.timestamps())?;
            let number = |key: &str| root.get(app_name).and_then(|e| e.get(key)).and_then(Value::as_f64).unwrap_or(0.0);
            let total = Some(number("totalPlayed"));
            self.base = Base { total, away: Some(number(AWAY_SECONDS_KEY)), left_at: total, floor: 0.0 };
        }
        Ok(())
    }

    /// `totalPlayed` before this session, once known.
    pub fn base_total(&self) -> Option<f64> {
        self.base.total
    }

    /// `totalPlayed` as this session last left it, once known.
    pub fn left_at(&self) -> Option<f64> {
        self.base.left_at
    }

    /// `awaySeconds` before this session, once known.
    pub fn base_away(&self) -> Option<f64> {
        self.base.away
    }

    /// The session's time in the background so far, which the next [`Self::write`] leaves out of
    /// the play time: all of it each time, like the session's end.
    pub fn set_away(&mut self, away: std::time::Duration) {
        self.away = away;
    }

    /// A write (a checkpoint) already stored part of this session.
    pub fn has_written(&self) -> bool {
        self.recent_done
    }

    fn promote(&mut self, paths: &DataPaths, rec: &PlayRecord, total: i64) {
        if self.promoted || total <= 0 {
            return;
        }
        let extras = SetStatusExtras { runner: Some(rec.runner.clone()), title: Some(rec.title.clone()), playnite_id: None };
        let game = PlayedGame { app_name: rec.app_name.clone(), minutes: total as u64, extras };
        match promote_played(paths, &[game]) {
            Ok(_) => self.promoted = true,
            Err(e) => log::warn!("marking {} as Played: {e:#}", rec.app_name),
        }
    }

    /// `rec.ended_at` is "now" for a checkpoint and the real end for the last write.
    pub fn write(&mut self, paths: &DataPaths, rec: &PlayRecord, min_session_seconds: i64) -> Result<RecordOutcome> {
        let total = update_timestamps_with_base(paths, rec, &mut self.base, self.away)?;
        self.promote(paths, rec, total);
        let elapsed = played_ms(rec, self.away).div_euclid(1000);
        let mut session_recorded = false;
        if elapsed >= min_session_seconds {
            session_recorded = upsert_session(
                paths,
                &rec.app_name,
                LocalGameSession {
                    started_at: iso(rec.started_at),
                    ended_at: iso(rec.ended_at),
                    elapsed_seconds: JsNum(elapsed as f64),
                    source: if self.outside { heronite_data::sessions::OUTSIDE_SOURCE } else { "heroic" }.into(),
                    game_action_name: None,
                    extra: Default::default(),
                },
            )?;
        }
        if !self.recent_done {
            add_recent_game(paths, &rec.app_name, &rec.title)?;
            self.recent_done = true;
        }
        Ok(RecordOutcome { elapsed_seconds: elapsed, session_recorded, total_played_minutes: total })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, TimeZone};

    fn t(ms: i64) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 10, 7, 12, 0, 0).unwrap() + Duration::milliseconds(ms)
    }

    fn read(p: &std::path::Path) -> String {
        std::fs::read_to_string(p).unwrap()
    }

    #[test]
    fn first_play_creates_files_in_electron_store_format() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        mark_started(&paths, "g1", t(0)).unwrap();
        assert_eq!(read(&paths.timestamps()), "{\n\t\"g1\": {\n\t\t\"firstPlayed\": \"2026-10-07T12:00:00.000Z\"\n\t}\n}");
        mark_started(&paths, "g1", t(99_000)).unwrap();

        let rec = PlayRecord {
            app_name: "g1".into(),
            title: "Game One".into(),
            runner: "sideload".into(),
            started_at: t(0),
            ended_at: t(90_500),
        };
        let out = record_play(&paths, &rec, MIN_SESSION_SECONDS).unwrap();
        assert_eq!(out, RecordOutcome { elapsed_seconds: 90, session_recorded: true, total_played_minutes: 1 });

        assert_eq!(
            read(&paths.timestamps()),
            "{\n\t\"g1\": {\n\t\t\"firstPlayed\": \"2026-10-07T12:00:00.000Z\",\n\t\t\"lastPlayed\": \"2026-10-07T12:01:30.500Z\",\n\t\t\"totalPlayed\": 1\n\t}\n}"
        );
        let sessions: Value = serde_json::from_str(&read(&paths.sessions())).unwrap();
        assert_eq!(
            sessions["sessions"]["g1"][0],
            json!({"startedAt":"2026-10-07T12:00:00.000Z","endedAt":"2026-10-07T12:01:30.500Z","elapsedSeconds":90,"source":"heroic"})
        );
        let cfg: Value = serde_json::from_str(&read(&paths.store_config())).unwrap();
        assert_eq!(cfg["games"]["recent"], json!([{"appName":"g1","title":"Game One"}]));
    }

    #[test]
    fn total_played_accumulates_fractional_minutes_then_floors() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        std::fs::create_dir_all(paths.timestamps().parent().unwrap()).unwrap();
        std::fs::write(
            paths.timestamps(),
            r#"{"g1":{"firstPlayed":"2025-01-01T00:00:00.000Z","lastPlayed":"2025-01-01T01:00:00.000Z","totalPlayed":200,"other":1},"g2":{"totalPlayed":5}}"#,
        )
        .unwrap();
        let rec =
            PlayRecord { app_name: "g1".into(), title: "x".into(), runner: "sideload".into(), started_at: t(0), ended_at: t(150_000) }; // 2.5 min
        assert_eq!(update_timestamps(&paths, &rec).unwrap(), 202);
        let v: Value = serde_json::from_str(&read(&paths.timestamps())).unwrap();
        assert_eq!(v["g1"]["totalPlayed"], 202);
        assert_eq!(v["g1"]["firstPlayed"], "2025-01-01T00:00:00.000Z");
        assert_eq!(v["g1"]["other"], 1, "unknown fields survive");
        assert_eq!(v["g2"]["totalPlayed"], 5, "other games untouched");
    }

    #[test]
    fn a_resumed_session_is_not_counted_twice() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let rec = |end: i64| PlayRecord {
            app_name: "g".into(),
            title: "G".into(),
            runner: "sideload".into(),
            started_at: t(0),
            ended_at: t(end * 60_000),
        };
        record_play(&paths, &rec(100), 5).unwrap();
        let mut cp = Checkpointer::default();
        cp.begin(&paths, "g").unwrap();
        assert_eq!(cp.base_total(), Some(100.0));
        let next = |end: i64| PlayRecord { started_at: t(200 * 60_000), ended_at: t((200 + end) * 60_000), ..rec(0) };
        cp.write(&paths, &next(30), 5).unwrap();
        let mut again = Checkpointer::resume(cp.base_total(), cp.base_away(), cp.left_at(), cp.has_written());
        assert_eq!(again.write(&paths, &next(45), 5).unwrap().total_played_minutes, 145);
        let doc: SessionsFile = json_store::read(&paths.sessions()).unwrap();
        assert_eq!(doc.sessions["g"].len(), 2, "the row of the session is updated, not added again");
    }

    #[test]
    fn checkpoints_never_double_count() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let original = r#"{"g1":{"firstPlayed":"2025-01-01T00:00:00.000Z","totalPlayed":100}}"#;
        std::fs::create_dir_all(paths.timestamps().parent().unwrap()).unwrap();
        std::fs::write(paths.timestamps(), original).unwrap();
        let at = |end_ms: i64| PlayRecord {
            app_name: "g1".into(),
            title: "G".into(),
            runner: "sideload".into(),
            started_at: t(0),
            ended_at: t(end_ms),
        };
        let mut cp = Checkpointer::default();
        for min in [2, 4, 4, 6] {
            let out = cp.write(&paths, &at(min * 60_000), 5).unwrap();
            assert_eq!(out.total_played_minutes, 100 + min);
        }
        let out = cp.write(&paths, &at(6 * 60_000 + 40_000), 5).unwrap();
        assert_eq!(out.total_played_minutes, 106);
        let v: Value = serde_json::from_str(&read(&paths.timestamps())).unwrap();
        assert_eq!(v["g1"]["totalPlayed"], 106);
        assert_eq!(v["g1"]["lastPlayed"], "2026-10-07T12:06:40.000Z");
        assert_eq!(v["g1"]["firstPlayed"], "2025-01-01T00:00:00.000Z");
        let doc: SessionsFile = json_store::read(&paths.sessions()).unwrap();
        assert_eq!(doc.sessions["g1"].len(), 1);
        assert_eq!(doc.sessions["g1"][0].elapsed_seconds.get(), 400.0);
        assert_eq!(doc.sessions["g1"][0].ended_at, iso(t(400_000)));
        let cfg: Value = serde_json::from_str(&read(&paths.store_config())).unwrap();
        assert_eq!(cfg["games"]["recent"], json!([{"appName":"g1","title":"G"}]));

        let dir2 = tempfile::tempdir().unwrap();
        let p2 = DataPaths::at(dir2.path());
        std::fs::create_dir_all(p2.timestamps().parent().unwrap()).unwrap();
        std::fs::write(p2.timestamps(), original).unwrap();
        assert_eq!(record_play(&p2, &at(400_000), 5).unwrap().total_played_minutes, 106);
    }

    #[test]
    fn a_total_changed_during_the_session_is_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let stored = |total: i64| {
            json_store::update_value(&paths.timestamps(), |root| {
                entry_mut(root, "g").insert("totalPlayed".into(), json!(total));
                Ok(())
            })
            .unwrap();
        };
        let at = |min: i64| PlayRecord {
            app_name: "g".into(),
            title: "G".into(),
            runner: "sideload".into(),
            started_at: t(0),
            ended_at: t(min * 60_000),
        };
        stored(100);
        let mut cp = Checkpointer::default();
        cp.begin(&paths, "g").unwrap();
        let total = |cp: &mut Checkpointer, min: i64| cp.write(&paths, &at(min), 5).unwrap().total_played_minutes;
        assert_eq!(total(&mut cp, 2), 102);
        // Steam's total, which counts this session too, as far as ours or behind it.
        stored(104);
        assert_eq!(total(&mut cp, 4), 104);
        stored(105);
        assert_eq!(total(&mut cp, 6), 106);
        // Another PC's time: what it may hold of this session is never counted twice.
        stored(300);
        assert_eq!(total(&mut cp, 8), 300);
        assert_eq!(total(&mut cp, 10), 302);
        // The game turns out to have been in the background: that much is taken back, but never from
        // the other PC's time.
        cp.set_away(std::time::Duration::from_secs(60));
        assert_eq!(total(&mut cp, 10), 301);
        cp.set_away(std::time::Duration::from_secs(180));
        assert_eq!(total(&mut cp, 10), 300);
        cp.set_away(std::time::Duration::ZERO);
        assert_eq!(total(&mut cp, 10), 302);
        // The next run of the app knows it too, and a total made smaller by hand stays smaller.
        let mut cp = Checkpointer::resume(cp.base_total(), cp.base_away(), cp.left_at(), cp.has_written());
        stored(0);
        assert_eq!(total(&mut cp, 13), 3);
        // Nothing is doubled when the app crashed before it wrote down what it saved, or ran before
        // it wrote that down at all.
        stored(102);
        for left_at in [Some(100.0), None] {
            assert_eq!(total(&mut Checkpointer::resume(Some(100.0), Some(0.0), left_at, true), 4), 104);
            stored(300);
            assert_eq!(total(&mut Checkpointer::resume(Some(100.0), Some(0.0), left_at, true), 4), 300);
            stored(102);
        }
    }

    #[test]
    fn a_crash_after_a_checkpoint_keeps_what_was_written() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let rec =
            PlayRecord { app_name: "g1".into(), title: "G".into(), runner: "sideload".into(), started_at: t(0), ended_at: t(130_000) };
        Checkpointer::default().write(&paths, &rec, 5).unwrap();
        let next = PlayRecord {
            app_name: "g1".into(),
            title: "G".into(),
            runner: "sideload".into(),
            started_at: t(86_400_000),
            ended_at: t(86_400_000 + 60_000),
        };
        let out = Checkpointer::default().write(&paths, &next, 5).unwrap();
        assert_eq!(out.total_played_minutes, 2 + 1);
        let doc: SessionsFile = json_store::read(&paths.sessions()).unwrap();
        assert_eq!(doc.sessions["g1"].len(), 2);
    }
}
