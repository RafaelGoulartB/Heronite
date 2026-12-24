use serde_json::{json, Value};

use super::*;
use crate::local::LocalGame;

struct Pc {
    me: DeviceInfo,
    play_only: bool,
    local: LocalLibrary,
    ledger: Ledger,
    own: Option<DeviceFile>,
}

impl Pc {
    fn new(id: &str) -> Self {
        Pc {
            me: DeviceInfo { id: id.into(), name: id.into(), os: "linux".into(), app_version: String::new() },
            play_only: false,
            local: Default::default(),
            ledger: Default::default(),
            own: None,
        }
    }

    fn add(&mut self, key: &str) -> &mut LocalGame {
        let (runner, app_name) = key.split_once('_').unwrap();
        self.local.games.entry(key.into()).or_insert_with(|| LocalGame {
            runner: runner.into(),
            app_name: app_name.into(),
            title: app_name.into(),
            ..Default::default()
        })
    }

    fn game(&mut self, key: &str) -> &mut LocalGame {
        self.local.games.get_mut(key).unwrap()
    }

    fn set(&mut self, key: &str, field: Field, value: Value) {
        self.game(key).values.insert(field, value);
    }

    fn get(&self, key: &str, field: Field) -> Value {
        self.local.games[key].value(field)
    }

    fn rate(&mut self, key: &str, score: Value) {
        self.set(key, Field::Rating, stars_of(&score));
        self.set(key, Field::Score, score);
    }

    /// As a version that only knows whole stars does.
    fn rate_in_stars(&mut self, key: &str, stars: Value) {
        self.set(key, Field::Rating, stars);
        self.game(key).values.remove(&Field::Score);
        self.ledger.games.values_mut().for_each(|g| drop(g.fields.remove("score")));
    }

    fn play(&mut self, key: &str, started_at: &str, minutes: u64) {
        let g = self.game(key);
        g.sessions.push(session(started_at, minutes));
        g.playtime.minutes += minutes;
        g.playtime.first_played.get_or_insert_with(|| started_at.into());
        g.playtime.last_played = Some(started_at.into());
    }

    fn sync(&mut self, others: &[&Pc], now: &str) -> Summary {
        let remotes: Vec<DeviceFile> = others.iter().filter_map(|p| p.own.clone()).collect();
        let out = merge(&self.local, std::mem::take(&mut self.ledger), &remotes, &self.me, now, !self.play_only);
        for c in &out.changes.fields {
            let g = self.local.games.get_mut(&c.key).unwrap();
            g.values.insert(c.field, c.value.clone());
            // `local::read` makes both of the one rating the data folder has.
            if c.field == Field::Score {
                g.values.insert(Field::Rating, stars_of(&c.value));
            }
        }
        for c in &out.changes.categories {
            let g = self.local.games.values_mut().find(|g| g.app_name == c.app_name).unwrap();
            if c.on {
                g.categories.insert(c.category.clone());
            } else {
                g.categories.remove(&c.category);
            }
        }
        for c in out.changes.groups.iter().filter(|c| crate::local::storable_group(&c.id, &c.value)) {
            if c.value.is_null() {
                self.local.groups.remove(&c.id);
            } else {
                self.local.groups.insert(c.id.clone(), c.value.clone());
            }
        }
        for c in &out.changes.ext_game_fields {
            let g = self.local.games.get_mut(&c.game_key).unwrap();
            if c.value.is_null() {
                g.ext_fields.remove(&c.key);
            } else {
                g.ext_fields.insert(c.key.clone(), c.value.clone());
            }
        }
        for c in &out.changes.ext {
            if c.value.is_null() {
                self.local.ext.remove(&c.key);
            } else {
                self.local.ext.insert(c.key.clone(), c.value.clone());
            }
        }
        for g in self.local.games.values_mut() {
            if let Some(new) = out.changes.sessions.get(&g.app_name) {
                g.sessions.extend(new.iter().cloned());
            }
            if let Some(p) = out.changes.playtime.get(&g.app_name) {
                g.playtime = Playtime { lowered: None, ..p.clone() };
            }
        }
        self.ledger = out.ledger;
        self.own = Some(out.own);
        out.summary
    }

    fn sessions(&self, key: &str) -> Vec<String> {
        let mut s: Vec<String> = self.local.games[key].sessions.iter().map(|s| s.started_at.clone()).collect();
        s.sort();
        s
    }
}

fn stars_of(score: &Value) -> Value {
    score.as_u64().map_or(Value::Null, |s| json!(ratings::whole_stars(s as u8)))
}

fn session(started_at: &str, minutes: u64) -> LocalGameSession {
    serde_json::from_value(json!({ "startedAt": started_at, "endedAt": started_at, "elapsedSeconds": minutes * 60, "source": "heroic" }))
        .unwrap()
}

const ELDEN: &str = "sideload_steam_1245620";
const EPIC: &str = "legendary_Fortnite";

fn dual_boot() -> (Pc, Pc) {
    let mut linux = Pc::new("linux");
    linux.add(ELDEN);
    linux.set(ELDEN, Field::Status, json!("playing"));
    linux.set(ELDEN, Field::Favourite, json!(true));
    linux.play(ELDEN, "2026-10-01T20:00:00.000Z", 120);
    linux.add(EPIC);
    linux.set(EPIC, Field::Status, json!("beaten"));
    linux.play(EPIC, "2026-09-01T20:00:00.000Z", 600);
    let mut windows = Pc::new("windows");
    windows.add(ELDEN);
    windows.set(ELDEN, Field::Status, json!("not-played"));
    (linux, windows)
}

#[test]
fn a_new_pc_gets_the_library_without_overwriting_it() {
    let (mut linux, mut windows) = dual_boot();
    linux.sync(&[], "2026-11-01T10:00:00.000Z");
    let s = windows.sync(&[&linux], "2026-11-01T11:00:00.000Z");
    assert_eq!(windows.get(ELDEN, Field::Status), json!("playing"));
    assert_eq!(windows.get(ELDEN, Field::Favourite), json!(true));
    assert_eq!(windows.sessions(ELDEN), ["2026-10-01T20:00:00.000Z"]);
    assert_eq!(windows.local.games[ELDEN].playtime.minutes, 120);
    assert_eq!(s.waiting, 1);
    assert!(!windows.local.games.contains_key(EPIC));

    let s = linux.sync(&[&windows], "2026-11-01T12:00:00.000Z");
    assert_eq!(s, Summary::default());
    assert_eq!(linux.get(ELDEN, Field::Status), json!("playing"));
    assert_eq!(linux.local.games[EPIC].playtime.minutes, 600);
}

#[test]
fn playing_on_windows_shows_up_on_linux() {
    let (mut linux, mut windows) = dual_boot();
    linux.sync(&[], "2026-11-01T10:00:00.000Z");
    windows.sync(&[&linux], "2026-11-01T11:00:00.000Z");

    windows.play(ELDEN, "2026-11-01T20:00:00.000Z", 135);
    windows.set(ELDEN, Field::Status, json!("beaten"));
    windows.sync(&[&linux], "2026-11-01T22:10:00.000Z");

    let s = linux.sync(&[&windows], "2026-11-02T09:00:00.000Z");
    assert_eq!(linux.get(ELDEN, Field::Status), json!("beaten"));
    assert_eq!(linux.sessions(ELDEN), ["2026-10-01T20:00:00.000Z", "2026-11-01T20:00:00.000Z"]);
    assert_eq!(linux.local.games[ELDEN].playtime.minutes, 255);
    assert_eq!(linux.local.games[ELDEN].playtime.last_played.as_deref(), Some("2026-11-01T20:00:00.000Z"));
    assert_eq!((s.fields, s.sessions, s.playtime), (1, 1, 1));

    let own = linux.own.as_ref().unwrap();
    assert_eq!(own.games[ELDEN].sessions.len(), 1);
    assert!(!linux.sync(&[&windows], "2026-11-02T09:05:00.000Z").changed());
    assert!(!windows.sync(&[&linux], "2026-11-02T09:06:00.000Z").changed());
}

#[test]
fn a_change_made_after_reading_the_other_pc_wins_even_with_a_wrong_clock() {
    let (mut linux, mut windows) = dual_boot();
    linux.sync(&[], "2026-11-01T10:00:00.000Z");
    windows.set(ELDEN, Field::Status, json!("on-hold"));
    windows.sync(&[&linux], "2026-11-01T14:00:00.000Z");
    linux.sync(&[&windows], "2026-11-01T11:00:00.000Z");
    assert_eq!(linux.get(ELDEN, Field::Status), json!("on-hold"));
    linux.set(ELDEN, Field::Status, json!("abandoned"));
    linux.sync(&[&windows], "2026-11-01T11:30:00.000Z");
    windows.sync(&[&linux], "2026-11-01T14:40:00.000Z");
    assert_eq!(windows.get(ELDEN, Field::Status), json!("abandoned"));
}

#[test]
fn a_rating_syncs_to_the_point_and_as_one_change() {
    let (mut linux, mut windows) = dual_boot();
    linux.sync(&[], "2026-12-09T10:00:00Z");
    windows.sync(&[&linux], "2026-12-09T11:00:00Z");
    linux.rate(ELDEN, json!(87));
    linux.sync(&[&windows], "2026-12-10T10:00:00Z");
    assert_eq!(windows.sync(&[&linux], "2026-12-10T11:00:00Z").fields, 1);
    assert_eq!(windows.get(ELDEN, Field::Score), json!(87));

    // The same whole stars: still a change.
    windows.rate(ELDEN, json!(84));
    windows.sync(&[&linux], "2026-12-11T10:00:00Z");
    linux.sync(&[&windows], "2026-12-11T11:00:00Z");
    assert_eq!(linux.get(ELDEN, Field::Score), json!(84));
    assert_eq!(linux.sync(&[&windows], "2026-12-11T12:00:00Z").fields, 0);

    linux.rate(ELDEN, Value::Null);
    linux.sync(&[&windows], "2026-12-12T10:00:00Z");
    windows.sync(&[&linux], "2026-12-12T11:00:00Z");
    assert_eq!(windows.get(ELDEN, Field::Score), Value::Null);
}

#[test]
fn a_rating_goes_to_and_from_a_version_that_only_knows_whole_stars() {
    let (mut linux, mut old) = dual_boot();
    linux.rate(ELDEN, json!(87));
    linux.sync(&[], "2026-12-10T10:00:00Z");
    let sent = &linux.own.as_ref().unwrap().games[ELDEN].fields;
    assert_eq!((&sent["rating"].value, &sent["score"].value), (&json!(4), &json!(87)));

    // The other PC took the 4 stars and publishes them: the score stays.
    old.sync(&[&linux], "2026-12-10T11:00:00Z");
    old.own.as_mut().unwrap().games.get_mut(ELDEN).unwrap().fields.remove("score");
    linux.sync(&[&old], "2026-12-10T12:00:00Z");
    assert_eq!(linux.get(ELDEN, Field::Score), json!(87));

    // It gives other stars: the score follows them.
    old.rate_in_stars(ELDEN, json!(2));
    let ledger = &mut old.ledger.games.get_mut(ELDEN).unwrap().fields;
    let stamp = Stamp { clock: 99, at: "2026-12-11T10:00:00Z".into(), device: "windows".into() };
    ledger.insert("rating".into(), Stamped { value: json!(2), stamp });
    old.own.as_mut().unwrap().games.get_mut(ELDEN).unwrap().fields = ledger.clone();
    linux.sync(&[&old], "2026-12-11T11:00:00Z");
    assert_eq!(linux.get(ELDEN, Field::Score), json!(40));
    assert_eq!(linux.sync(&[&old], "2026-12-11T12:00:00Z").fields, 0, "settled");
}

#[test]
fn a_ledger_of_whole_stars_moves_to_scores_without_losing_a_new_rating() {
    let (mut linux, mut windows) = dual_boot();
    linux.rate(ELDEN, json!(80));
    linux.sync(&[], "2026-12-10T10:00:00Z");
    linux.ledger.games.get_mut(ELDEN).unwrap().fields.remove("score");
    // Rated again by the first version that knows scores, within the same stars.
    linux.rate(ELDEN, json!(87));
    windows.rate(ELDEN, json!(80));
    windows.sync(&[], "2026-12-11T09:00:00Z");
    linux.sync(&[&windows], "2026-12-11T10:00:00Z");
    windows.sync(&[&linux], "2026-12-11T11:00:00Z");
    assert_eq!((linux.get(ELDEN, Field::Score), windows.get(ELDEN, Field::Score)), (json!(87), json!(87)));
}

fn categories(pc: &Pc, key: &str) -> Vec<String> {
    pc.local.games[key].categories.iter().cloned().collect()
}

#[test]
fn categories_added_on_two_pcs_both_stay() {
    let (mut linux, mut windows) = dual_boot();
    linux.game(ELDEN).categories.insert("Souls".into());
    linux.sync(&[], "2026-11-01T10:00:00.000Z");
    windows.sync(&[&linux], "2026-11-01T11:00:00.000Z");
    assert_eq!(categories(&windows, ELDEN), ["Souls"], "a new PC takes the categories in");

    linux.game(ELDEN).categories.insert("RPG".into());
    linux.sync(&[&windows], "2026-11-02T10:00:00.000Z");
    windows.game(ELDEN).categories.insert("Open world".into());
    let s = windows.sync(&[&linux], "2026-11-02T11:00:00.000Z");
    assert_eq!(s.fields, 1);
    linux.sync(&[&windows], "2026-11-02T12:00:00.000Z");
    for pc in [&linux, &windows] {
        assert_eq!(categories(pc, ELDEN), ["Open world", "RPG", "Souls"]);
    }

    windows.game(ELDEN).categories.remove("Souls");
    windows.sync(&[&linux], "2026-11-03T10:00:00.000Z");
    linux.sync(&[&windows], "2026-11-03T11:00:00.000Z");
    windows.sync(&[&linux], "2026-11-03T12:00:00.000Z");
    for pc in [&linux, &windows] {
        assert_eq!(categories(pc, ELDEN), ["Open world", "RPG"]);
    }
}

/// The time of another PC arrives while a game runs here: the session's next save must not lower the
/// total, which would read as an edit by hand and lower it on every PC.
#[test]
fn a_sync_during_a_session_loses_no_time() {
    use heronite_launch::record::{Checkpointer, PlayRecord};
    let dir = tempfile::tempdir().unwrap();
    let paths = heronite_data::DataPaths::at(dir.path());
    let stored = |pc: &mut Pc| {
        std::fs::create_dir_all(paths.timestamps().parent().unwrap()).unwrap();
        let entry = json!({ "steam_1245620": { "totalPlayed": pc.game(ELDEN).playtime.minutes } });
        std::fs::write(paths.timestamps(), entry.to_string()).unwrap();
    };
    let (mut deck, mut desk) = (Pc::new("deck"), Pc::new("desk"));
    deck.add(ELDEN);
    desk.add(ELDEN);
    deck.play(ELDEN, "2026-10-01T20:00:00.000Z", 100);
    deck.sync(&[&desk], "2026-10-01T22:00:00.000Z");
    desk.sync(&[&deck], "2026-10-01T22:10:00.000Z");
    stored(&mut desk);

    let mut session = Checkpointer::default();
    session.begin(&paths, "steam_1245620").unwrap();
    deck.play(ELDEN, "2026-10-02T20:00:00.000Z", 200);
    deck.sync(&[&desk], "2026-10-02T23:30:00.000Z");
    desk.sync(&[&deck], "2026-10-02T23:40:00.000Z");
    stored(&mut desk);
    let at = |s: &str| s.parse::<chrono::DateTime<chrono::Utc>>().unwrap();
    let record = PlayRecord {
        app_name: "steam_1245620".into(),
        title: "Elden Ring".into(),
        runner: "sideload".into(),
        started_at: at("2026-10-02T23:38:00Z"),
        ended_at: at("2026-10-02T23:42:00Z"),
    };
    desk.game(ELDEN).playtime.minutes = session.write(&paths, &record, 5).unwrap().total_played_minutes as u64;
    desk.sync(&[&deck], "2026-10-02T23:50:00.000Z");
    deck.sync(&[&desk], "2026-10-02T23:55:00.000Z");
    assert_eq!((deck.game(ELDEN).playtime.minutes, desk.game(ELDEN).playtime.minutes), (300, 300));
}
