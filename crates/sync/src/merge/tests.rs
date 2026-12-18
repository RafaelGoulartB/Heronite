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
            let game = self.local.games.get_mut(&c.key).unwrap();
            game.values.insert(c.field, c.value.clone());
            if c.field == Field::Rating {
                game.my_score = c.my_score;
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
fn precise_scores_sync_even_when_the_legacy_stars_do_not_change() {
    use heronite_data::ratings::MyScore;
    let score = |n, day| MyScore { score: n, scored_at: chrono::NaiveDate::from_ymd_opt(2026, 12, day).unwrap() };
    let (mut linux, mut windows) = dual_boot();
    linux.set(ELDEN, Field::Rating, json!(4));
    linux.game(ELDEN).my_score = Some(score(7, 10));
    linux.sync(&[], "2026-12-10T10:00:00Z");
    windows.sync(&[&linux], "2026-12-10T11:00:00Z");
    assert_eq!(windows.game(ELDEN).my_score, Some(score(7, 10)));

    windows.game(ELDEN).my_score = Some(score(8, 11));
    windows.sync(&[&linux], "2026-12-11T10:00:00Z");
    linux.sync(&[&windows], "2026-12-11T11:00:00Z");
    assert_eq!(linux.game(ELDEN).my_score, Some(score(8, 11)));

    // A legacy client can change or clear a rating without a precise score.
    windows.game(ELDEN).my_score = None;
    windows.sync(&[&linux], "2026-12-12T10:00:00Z");
    linux.sync(&[&windows], "2026-12-12T11:00:00Z");
    assert_eq!(linux.game(ELDEN).my_score, None);
    assert_eq!(linux.get(ELDEN, Field::Rating), json!(4));
    windows.set(ELDEN, Field::Rating, Value::Null);
    windows.sync(&[&linux], "2026-12-13T10:00:00Z");
    linux.sync(&[&windows], "2026-12-13T11:00:00Z");
    assert_eq!(linux.get(ELDEN, Field::Rating), Value::Null);
    assert_eq!(linux.game(ELDEN).my_score, None);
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
