//! `games.addSessions`: the play history an extension brings for games. Its sessions go to each game's journal (`local_library/sessions.json`) through the writer the imports of other programs use (`heronite_import::collection::add_sessions`, same rule for what is there already), marked as the extension's (`source` `ext:<id>`) and as this call's ([`IMPORT_KEY`]), so its undo takes back exactly those and never a session Heronite recorded. The time played, the last and first play move as those imports move them (`raise_playtime`); the day a game was added only moves earlier. Each call is one entry of the extension's undo history.

use std::collections::{BTreeMap, HashMap};
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{DateTime, Duration, Local, SecondsFormat, Utc};
use heronite_data::json_store;
use heronite_data::models::{LocalGameSession, SessionsFile, MAX_SESSIONS_PER_GAME};
use heronite_data::JsNum;
use heronite_ext::library_host::{HistoryCount, ImportedSession, PlayHistory};
use heronite_ext::{FieldDelta, UndoEntry};
use heronite_import::collection::{add_sessions, raise_playtime, take_back_sessions, Recorded};
use serde_json::{json, Map, Value};

use super::library_host::AppLibraryHost;

/// The field of an undo entry's change that holds what a call did to a game's play history: `before` its time played, last and first play and day added before the call, `after` those after it, with the game's app name and how many sessions the call added.
pub(super) const PLAYTIME_FIELD: &str = "playtime";

/// The key under which a session an extension added keeps the id of the call that added it (its undo entry's).
const IMPORT_KEY: &str = "heroniteImport";

fn err(e: anyhow::Error) -> String {
    format!("{e:#}")
}

/// The `source` of the sessions `ext_id` adds.
fn source_of(ext_id: &str) -> String {
    format!("{}{ext_id}", heronite_data::sessions::EXT_SOURCE_PREFIX)
}

/// A session as the broker checked it, as the journal keeps it: `source` the extension's, marked with the call's `id`.
fn session_of(s: &ImportedSession, source: &str, id: &str) -> Result<LocalGameSession, String> {
    let start = DateTime::parse_from_rfc3339(&s.started_at).map_err(|e| e.to_string())?.with_timezone(&Utc);
    let mut session = heronite_data::sessions::session_from(start, s.duration_secs, source);
    session.extra.insert(IMPORT_KEY.to_owned(), json!(id));
    Ok(session)
}

/// The day a game was added (`YYYY-MM-DD`, local time) of a time the broker checked.
fn day_of(at: &str) -> Option<String> {
    let at = DateTime::parse_from_rfc3339(at).ok()?.with_timezone(&Local);
    Some(at.format("%Y-%m-%d").to_string())
}

/// What `store/timestamp.json` has of one game, and the day it was added: what a change's `before` and `after` hold.
#[derive(Debug, Clone, PartialEq)]
struct Played {
    total: f64,
    last: String,
    first: String,
    added: Option<String>,
}

impl Played {
    fn read(times: &Value, added: &HashMap<String, String>, app: &str, key: &str) -> Self {
        let entry = times.get(app);
        let text = |k: &str| entry.and_then(|e| e.get(k)).and_then(Value::as_str).unwrap_or_default().to_owned();
        Played {
            total: entry.and_then(|e| e.get("totalPlayed")).and_then(Value::as_f64).unwrap_or(0.0),
            last: text("lastPlayed"),
            first: text("firstPlayed"),
            added: added.get(key).cloned(),
        }
    }

    fn value(&self) -> Map<String, Value> {
        let date = |d: &str| if d.is_empty() { Value::Null } else { json!(d) };
        let mut m = Map::new();
        m.insert("totalPlayed".into(), json!(JsNum(self.total)));
        m.insert("lastPlayed".into(), date(&self.last));
        m.insert("firstPlayed".into(), date(&self.first));
        m.insert("added".into(), self.added.as_deref().map_or(Value::Null, |d| json!(d)));
        m
    }

    fn of(value: &Value) -> Self {
        let text = |k: &str| value.get(k).and_then(Value::as_str).unwrap_or_default().to_owned();
        Played {
            total: value.get("totalPlayed").and_then(Value::as_f64).unwrap_or(0.0),
            last: text("lastPlayed"),
            first: text("firstPlayed"),
            added: value.get("added").and_then(Value::as_str).map(str::to_owned),
        }
    }
}

/// What one game of a call adds up to: its time played (the total given, else its sessions'), its last play and its first.
fn raise_of(app: &str, h: &PlayHistory) -> Option<(String, u64, Option<String>, Option<String>)> {
    let secs: u64 = h.sessions.iter().map(|s| s.duration_secs).sum();
    let minutes = h.playtime_mins.unwrap_or(0).max((secs as f64 / 60.0).round() as u64);
    let end = |s: &ImportedSession| {
        let start = DateTime::parse_from_rfc3339(&s.started_at).ok()?.with_timezone(&Utc);
        Some((start + Duration::seconds(s.duration_secs as i64)).to_rfc3339_opts(SecondsFormat::Millis, true))
    };
    let last = h.sessions.iter().filter_map(end).chain(h.last_played.clone()).max();
    let first = h.sessions.iter().map(|s| s.started_at.clone()).min();
    (minutes > 0 || last.is_some()).then(|| (app.to_owned(), minutes, last, first))
}

impl AppLibraryHost {
    /// Writes the play history `ext_id` brings for each game, after checking every game: one that would hold more sessions than Heronite keeps refuses the whole call. Gives the undo entry (one change per game it changed), the counts of each game, and whether the time played or last play of any changed.
    pub(super) fn write_history(
        &self,
        ext_id: &str,
        label: &str,
        games: Vec<PlayHistory>,
    ) -> Result<(UndoEntry, Vec<HistoryCount>, bool), String> {
        let created_at = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
        let id = format!("{created_at:x}{nanos:08x}");
        let source = source_of(ext_id);
        let journal: SessionsFile = json_store::read(&self.paths.sessions()).map_err(err)?;
        let mut planned = Vec::with_capacity(games.len());
        for h in games {
            let g = self.game(&h.key)?;
            let have = journal.sessions.get(&g.app_name).map(Vec::as_slice).unwrap_or_default();
            let sessions = h.sessions.iter().map(|s| session_of(s, &source, &id)).collect::<Result<Vec<_>, _>>()?;
            let recorded = Recorded::of(have);
            let new = sessions.iter().filter(|s| !recorded.has(s)).count();
            if new > 0 && have.len() + new > MAX_SESSIONS_PER_GAME {
                return Err(format!(
                    "game \"{}\": it would have more than {MAX_SESSIONS_PER_GAME} play sessions, the most Heronite keeps for a game (it has {})",
                    h.key,
                    have.len()
                ));
            }
            planned.push((g, h, sessions));
        }

        let times = json_store::read_value(&self.paths.timestamps()).map_err(err)?;
        let added_days = heronite_data::added::load(&self.paths);
        let before: Vec<Played> = planned.iter().map(|(g, ..)| Played::read(&times, &added_days, &g.app_name, &g.key)).collect();

        let new: BTreeMap<String, Vec<LocalGameSession>> =
            planned.iter().filter(|(.., s)| !s.is_empty()).map(|(g, _, s)| (g.app_name.clone(), s.clone())).collect();
        let added = if new.is_empty() { BTreeMap::new() } else { add_sessions(&self.paths, &new).map_err(err)? };
        let apps: Vec<String> = added.iter().filter(|(_, n)| **n > 0).map(|(app, _)| app.clone()).collect();
        let take_back = |e: String| {
            if let Err(undo) = take_back_sessions(&self.paths, &apps, |s| marked(s, &source, &id)) {
                log::warn!("extension {ext_id}: the sessions of a failed import stay: {undo:#}");
            }
            e
        };
        let raises: Vec<_> = planned.iter().filter_map(|(g, h, _)| raise_of(&g.app_name, h)).collect();
        raise_playtime(&self.paths, &raises).map_err(|e| take_back(err(e)))?;
        let earlier: Vec<(String, String)> = planned
            .iter()
            .filter_map(|(g, h, _)| Some((g.key.clone(), day_of(h.added.as_deref()?)?)))
            .filter(|(key, day)| added_days.get(key).is_none_or(|now| day < now))
            .collect();
        heronite_data::added::set(&self.paths, &earlier).map_err(|e| take_back(err(e)))?;

        let times = json_store::read_value(&self.paths.timestamps()).map_err(err)?;
        let added_days = heronite_data::added::load(&self.paths);
        let (mut deltas, mut counts, mut played) = (Vec::new(), Vec::new(), false);
        for ((g, h, _), before) in planned.iter().zip(before) {
            let after = Played::read(&times, &added_days, &g.app_name, &g.key);
            let n = added.get(&g.app_name).copied().unwrap_or(0);
            counts.push(HistoryCount {
                key: g.key.clone(),
                added: n,
                skipped: h.sessions.len() - n,
                playtime_mins: after.total.max(0.0).round() as u64,
            });
            if n == 0 && after == before {
                continue;
            }
            if after.total != before.total || after.last != before.last {
                self.note_write(ext_id, &g.key, PLAYTIME_FIELD);
                played = true;
            }
            let mut record = after.value();
            record.insert("appName".into(), json!(g.app_name));
            record.insert("sessions".into(), json!(n));
            deltas.push(FieldDelta {
                game_key: g.key.clone(),
                field: PLAYTIME_FIELD.into(),
                before: Value::Object(before.value()),
                after: Value::Object(record),
            });
        }
        let entry = UndoEntry { id, ext_id: ext_id.to_owned(), label: label.to_owned(), created_at, changes: deltas };
        Ok((entry, counts, played))
    }

    /// Undoes what the call `entry_id` of `ext_id` did to the play history of the games of `changes`: takes out the sessions it added (only those: marked as its own), takes its raise off the time played (what was played since stays), and puts back the last and first play and the day added where they are still what it made them.
    pub(super) fn revert_history(&self, ext_id: &str, entry_id: &str, changes: &[&FieldDelta]) -> Result<(), String> {
        if changes.is_empty() {
            return Ok(());
        }
        let source = source_of(ext_id);
        let app_of = |d: &FieldDelta| d.after.get("appName").and_then(Value::as_str).map(str::to_owned);
        let apps: Vec<String> = changes.iter().filter_map(|d| app_of(d)).collect();
        take_back_sessions(&self.paths, &apps, |s| marked(s, &source, entry_id)).map_err(err)?;

        let moved: Vec<String> = json_store::update_value_if_changed(&self.paths.timestamps(), |root| {
            let mut moved = Vec::new();
            for d in changes {
                let Some(app) = app_of(d) else { continue };
                let Some(entry) = root.get_mut(&app).and_then(Value::as_object_mut) else { continue };
                let (before, after) = (Played::of(&d.before), Played::of(&d.after));
                let now = Played::of(&Value::Object(entry.clone()));
                if after.total > before.total {
                    // What was played since the import stays.
                    let total = (now.total - (after.total - before.total)).max(before.total);
                    if total != now.total {
                        entry.insert("totalPlayed".into(), json!(JsNum(total)));
                        moved.push(d.game_key.clone());
                    }
                }
                if before.last != after.last && now.last == after.last {
                    entry.insert("lastPlayed".into(), json!(before.last));
                    moved.push(d.game_key.clone());
                }
                if before.first != after.first && now.first == after.first {
                    entry.insert("firstPlayed".into(), json!(before.first));
                }
            }
            Ok(moved)
        })
        .map_err(err)?;

        let days = heronite_data::added::load(&self.paths);
        let (mut back, mut forget) = (Vec::new(), Vec::new());
        for d in changes {
            let (before, after) = (Played::of(&d.before), Played::of(&d.after));
            if before.added == after.added || days.get(&d.game_key) != after.added.as_ref() {
                continue;
            }
            match before.added {
                Some(day) => back.push((d.game_key.clone(), day)),
                None => forget.push(d.game_key.clone()),
            }
        }
        heronite_data::added::set(&self.paths, &back).map_err(err)?;
        heronite_data::added::unset(&self.paths, &forget).map_err(err)?;
        for key in &moved {
            self.note_write(ext_id, key, PLAYTIME_FIELD);
        }
        Ok(())
    }
}

/// Whether `s` is a session the call `id` of the extension whose sessions are `source` added.
fn marked(s: &LocalGameSession, source: &str, id: &str) -> bool {
    s.source == source && s.extra.get(IMPORT_KEY).and_then(Value::as_str) == Some(id)
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use futures::channel::mpsc::{unbounded, UnboundedReceiver};
    use heronite_data::library::Library;
    use heronite_data::sideload::{self, SideloadPlatform};
    use heronite_ext::library_host::LibraryHost;

    use super::super::ExtAppAction;
    use super::*;

    const KEY: &str = "sideload_Quail";

    fn host_with_game(dir: &Path) -> (AppLibraryHost, UnboundedReceiver<ExtAppAction>) {
        let paths = heronite_data::DataPaths::at(dir);
        let spec = sideload::SideloadSpec {
            app_name: "Quail".into(),
            title: "Quail Quest".into(),
            executable: "/opt/quail/run".into(),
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

    fn reload(host: &AppLibraryHost) {
        host.set_library(Arc::new(Library::load(&host.paths).unwrap()));
    }

    fn session(start: &str, secs: u64) -> ImportedSession {
        ImportedSession { started_at: start.into(), duration_secs: secs }
    }

    /// Three evenings of 2023, 4 hours in all.
    fn evenings() -> PlayHistory {
        PlayHistory {
            key: KEY.into(),
            sessions: vec![
                session("2023-11-04T19:00:00.000Z", 5400),
                session("2023-11-05T19:00:00.000Z", 3600),
                session("2023-11-06T19:00:00.000Z", 5400),
            ],
            ..Default::default()
        }
    }

    fn total(host: &AppLibraryHost) -> u64 {
        heronite_data::playtime::get_playtime_minutes(&host.paths, "Quail")
    }

    fn starts(host: &AppLibraryHost) -> Vec<(String, String)> {
        let journal: SessionsFile = json_store::read(&host.paths.sessions()).unwrap();
        let mut list: Vec<_> =
            journal.sessions.get("Quail").into_iter().flatten().map(|s| (s.started_at.clone(), s.source.clone())).collect();
        list.sort();
        list
    }

    /// A session Heronite recorded itself, as a game that exits writes it.
    fn played_here(host: &AppLibraryHost, start: &str, secs: i64) {
        let started_at = DateTime::parse_from_rfc3339(start).unwrap().with_timezone(&Utc);
        let rec = heronite_launch::record::PlayRecord {
            app_name: "Quail".into(),
            title: "Quail Quest".into(),
            runner: "sideload".into(),
            started_at,
            ended_at: started_at + Duration::seconds(secs),
        };
        heronite_launch::record::record_play(&host.paths, &rec, heronite_launch::record::MIN_SESSION_SECONDS).unwrap();
    }

    #[test]
    fn imported_sessions_show_in_the_game_s_sessions_and_its_time_played() {
        let dir = tempfile::tempdir().unwrap();
        let (host, mut rx) = host_with_game(dir.path());
        let (entry, counts) = host.add_sessions("migrate", "From my old library", vec![evenings()]).unwrap();
        assert_eq!(counts, [HistoryCount { key: KEY.into(), added: 3, skipped: 0, playtime_mins: 240 }]);
        assert_eq!(
            (entry.label.as_str(), entry.changes.len(), entry.changes[0].field.as_str()),
            ("From my old library", 1, PLAYTIME_FIELD)
        );

        reload(&host);
        let sessions = host.game_sessions(KEY).unwrap();
        let mut got: Vec<_> = sessions.iter().map(|s| (s.started_at.as_str(), s.duration_secs)).collect();
        got.sort();
        assert_eq!(got, [("2023-11-04T19:00:00.000Z", 5400), ("2023-11-05T19:00:00.000Z", 3600), ("2023-11-06T19:00:00.000Z", 5400)]);
        let game = host.get_game(KEY).unwrap().unwrap();
        assert_eq!(game.playtime_mins, Some(240));
        assert_eq!(game.last_played.as_deref(), Some("2023-11-06T20:30:00.000Z"), "the last session's end");
        let g = host.game(KEY).unwrap();
        assert_eq!(g.first_played.as_deref(), Some("2023-11-04T19:00:00.000Z"));
        assert!(starts(&host).iter().all(|(_, source)| source == "ext:migrate"));

        // The library is read again; nothing says a game ran or a session was recorded.
        assert!(matches!(rx.try_recv(), Ok(ExtAppAction::ReloadLibrary)));
        assert!(rx.try_recv().is_err(), "no other action: no session.recorded, game.started or game.stopped");
        assert_eq!(
            host.cause_of(KEY, PLAYTIME_FIELD),
            heronite_ext::EventCause::Ext("migrate".into()),
            "games.changed is not sent back to it"
        );
    }

    #[test]
    fn the_same_import_twice_adds_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (host, _rx) = host_with_game(dir.path());
        host.add_sessions("migrate", "Import", vec![evenings()]).unwrap();
        let (again, counts) = host.add_sessions("migrate", "Import", vec![evenings()]).unwrap();
        assert_eq!(counts, [HistoryCount { key: KEY.into(), added: 0, skipped: 3, playtime_mins: 240 }]);
        assert!(again.changes.is_empty(), "nothing changed: no undo entry");
        assert_eq!(starts(&host).len(), 3);
        assert_eq!(total(&host), 240);
    }

    #[test]
    fn undo_takes_back_exactly_what_the_call_added_and_keeps_heronite_s_own_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let (host, _rx) = host_with_game(dir.path());
        played_here(&host, "2023-11-05T19:30:00.000Z", 1800);
        let (first, _) = host.add_sessions("migrate", "First", vec![evenings()]).unwrap();
        let mut more = evenings();
        more.sessions.push(session("2024-02-01T19:00:00.000Z", 3600));
        let (second, counts) = host.add_sessions("migrate", "Second", vec![more]).unwrap();
        assert_eq!((counts[0].added, counts[0].skipped), (1, 3), "the session played here, overlapping, was skipped the first time too");
        assert_eq!(starts(&host).len(), 4);

        // Played here since the imports: that stays through every undo.
        played_here(&host, "2026-01-10T19:00:00.000Z", 600);
        let mine = |host: &AppLibraryHost| starts(host).into_iter().filter(|(_, s)| s == "heroic").count();
        host.undo_batch("migrate", &second).unwrap();
        assert_eq!(starts(&host).len(), 4, "only the second call's session went");
        host.undo_batch("migrate", &first).unwrap();
        assert_eq!(starts(&host).iter().filter(|(_, s)| s.starts_with("ext:")).count(), 0);
        assert_eq!(mine(&host), 2, "Heronite's own sessions are never removed");
        assert_eq!(total(&host), 40, "the import's raise is taken off, what was played since stays");
        let times = json_store::read_value(&host.paths.timestamps()).unwrap();
        assert!(times["Quail"]["lastPlayed"].as_str().unwrap().starts_with("2026-01-10"), "a later play keeps its date");
        assert_eq!(times["Quail"]["firstPlayed"], "2023-11-05T19:30:00.000Z", "the first play is Heronite's own again");
    }

    #[test]
    fn undo_puts_back_the_dates_it_moved() {
        let dir = tempfile::tempdir().unwrap();
        let (host, _rx) = host_with_game(dir.path());
        heronite_data::added::set(&host.paths, &[(KEY.into(), "2025-05-01".into())]).unwrap();
        let history = PlayHistory { added: Some("2023-01-15T12:00:00.000Z".into()), ..evenings() };
        let (entry, _) = host.add_sessions("migrate", "Import", vec![history]).unwrap();
        assert_eq!(heronite_data::added::load(&host.paths)[KEY], "2023-01-15");
        host.undo_batch("migrate", &entry).unwrap();
        assert_eq!(heronite_data::added::load(&host.paths)[KEY], "2025-05-01");
        let times = json_store::read_value(&host.paths.timestamps()).unwrap();
        assert_eq!((times["Quail"]["totalPlayed"].as_f64(), times["Quail"]["lastPlayed"].as_str()), (Some(0.0), Some("")));
    }

    #[test]
    fn a_total_only_raises_the_time_played_and_the_last_play_only_moves_forwards() {
        let dir = tempfile::tempdir().unwrap();
        let (host, _rx) = host_with_game(dir.path());
        let total_of = |mins: u64, last: &str| PlayHistory {
            key: KEY.into(),
            playtime_mins: Some(mins),
            last_played: Some(last.into()),
            ..Default::default()
        };
        let (_, counts) = host.add_sessions("migrate", "Import", vec![total_of(7260, "2024-06-01T21:00:00.000Z")]).unwrap();
        assert_eq!(counts[0].playtime_mins, 7260);
        let (entry, counts) = host.add_sessions("migrate", "Import", vec![total_of(100, "2023-01-01T00:00:00.000Z")]).unwrap();
        assert_eq!(counts[0].playtime_mins, 7260, "a smaller total never lowers it");
        assert!(entry.changes.is_empty());
        reload(&host);
        assert_eq!(host.game(KEY).unwrap().last_played.as_deref(), Some("2024-06-01T21:00:00.000Z"), "an older date is ignored");
    }

    #[test]
    fn sessions_with_a_total_count_once() {
        let dir = tempfile::tempdir().unwrap();
        let (host, _rx) = host_with_game(dir.path());
        let with_total = |mins| PlayHistory { playtime_mins: Some(mins), ..evenings() };
        let (_, counts) = host.add_sessions("migrate", "Import", vec![with_total(1000)]).unwrap();
        assert_eq!(counts[0].playtime_mins, 1000, "the total, of which the 240 minutes of sessions are known");
        let dir = tempfile::tempdir().unwrap();
        let (host, _rx) = host_with_game(dir.path());
        let (_, counts) = host.add_sessions("migrate", "Import", vec![with_total(60)]).unwrap();
        assert_eq!(counts[0].playtime_mins, 240, "a total below its sessions' is theirs");
    }

    #[test]
    fn the_day_added_only_moves_earlier() {
        let dir = tempfile::tempdir().unwrap();
        let (host, _rx) = host_with_game(dir.path());
        heronite_data::added::set(&host.paths, &[(KEY.into(), "2024-05-01".into())]).unwrap();
        let added = |at: &str| PlayHistory { key: KEY.into(), added: Some(at.into()), ..Default::default() };
        let (entry, _) = host.add_sessions("migrate", "Import", vec![added("2025-01-15T12:00:00.000Z")]).unwrap();
        assert!(entry.changes.is_empty(), "an old game never looks new");
        assert_eq!(heronite_data::added::load(&host.paths)[KEY], "2024-05-01");
        host.add_sessions("migrate", "Import", vec![added("2023-01-15T12:00:00.000Z")]).unwrap();
        assert_eq!(heronite_data::added::load(&host.paths)[KEY], "2023-01-15");
    }

    #[test]
    fn a_game_that_would_hold_too_many_sessions_refuses_the_whole_call() {
        let dir = tempfile::tempdir().unwrap();
        let (host, _rx) = host_with_game(dir.path());
        let many = |from: i64| PlayHistory {
            key: KEY.into(),
            sessions: (0..3000)
                .map(|i| {
                    session(&(DateTime::<Utc>::UNIX_EPOCH + Duration::hours(from + i)).to_rfc3339_opts(SecondsFormat::Millis, true), 60)
                })
                .collect(),
            ..Default::default()
        };
        host.add_sessions("migrate", "Import", vec![many(0)]).unwrap();
        let e = host.add_sessions("migrate", "Import", vec![many(10_000)]).unwrap_err();
        assert_eq!(
            e,
            "game \"sideload_Quail\": it would have more than 5000 play sessions, the most Heronite keeps for a game (it has 3000)"
        );
        assert_eq!(starts(&host).len(), 3000, "nothing of it was written");
    }

    #[test]
    fn a_game_not_in_the_library_refuses_the_whole_call() {
        let dir = tempfile::tempdir().unwrap();
        let (host, _rx) = host_with_game(dir.path());
        let nope = PlayHistory { key: "nope".into(), playtime_mins: Some(5), ..Default::default() };
        assert!(host.add_sessions("migrate", "Import", vec![evenings(), nope]).is_err());
        assert!(starts(&host).is_empty());
    }
}
