use std::collections::{HashMap, HashSet};

use anyhow::Result;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::json_store;
use crate::models::Extra;
use crate::paths::DataPaths;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ActionKind {
    #[default]
    Program,
    /// A shell command run in the game's folder.
    Command,
    /// A web page, file or folder opened with the desktop's default app.
    Open,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Action {
    /// Stable within the game (menus and the palette refer to it).
    pub id: String,
    pub name: String,
    pub kind: ActionKind,
    /// The program's path, the command line, or the address / path to open.
    pub target: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub args: String,
    #[serde(default)]
    pub counts_as_playing: bool,
}

impl Action {
    /// Whether it starts as the game's session.
    pub fn plays(&self) -> bool {
        self.counts_as_playing && self.kind != ActionKind::Open
    }

    /// Whether Play can start it instead of the game's own way: it starts as
    /// the game's session, and here (a command needs Linux's shell).
    pub fn can_be_main(&self) -> bool {
        self.plays() && !(cfg!(windows) && self.kind == ActionKind::Command)
    }
}

/// The game's own way to start (its store, launcher or program) as the
/// game settings show it, and the action Play starts instead of it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaySetup {
    /// The name the user gave the game's own way; empty: "Play".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// Its place among the actions in the menus (`0`: before them all). The
    /// order never picks what Play starts: `main` does.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub at: usize,
    /// The action (its id) Play starts instead; `None`: the game's own way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main: Option<String>,
}

/// How a game's session is told to go on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TrackBy {
    #[default]
    Automatic,
    /// The program Heronite (or Steam) starts, and nothing after it.
    Started,
    /// The program, or any program of the folder, in [`Tracking::target`].
    Chosen,
}

/// What the user says of how to tell the game is running.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Tracking {
    pub by: TrackBy,
    /// Full path of a program or a folder.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub target: String,
    /// Never start a session for this game unless Heronite launched it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub ignore_outside: bool,
}

impl Tracking {
    /// The program or folder to follow, once one is chosen.
    pub fn chosen(&self) -> Option<&str> {
        Some(self.target.trim()).filter(|t| self.by == TrackBy::Chosen && !t.is_empty())
    }
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

impl PlaySetup {
    /// The action Play starts: `main`, while it is one of `actions` that can
    /// stand in for Play. A deleted or changed one gives Play back to the game.
    pub fn main_action<'a>(&self, actions: &'a [Action]) -> Option<&'a Action> {
        let id = self.main.as_deref()?;
        actions.iter().find(|a| a.id == id && a.can_be_main())
    }

    /// The game's own way (`None`) and the actions, in the menus' order.
    pub fn ordered<'a>(&self, actions: &'a [Action]) -> Vec<Option<&'a Action>> {
        let at = self.at.min(actions.len());
        actions[..at].iter().map(Some).chain(std::iter::once(None)).chain(actions[at..].iter().map(Some)).collect()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ActionsFile {
    #[serde(default)]
    games: IndexMap<String, Vec<Value>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    ask_on_play: Vec<String>,
    /// Each game's [`PlaySetup`] that is not the default.
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    play: IndexMap<String, Value>,
    /// Each game's [`Tracking`] that is not automatic.
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    tracking: IndexMap<String, Value>,
    #[serde(flatten)]
    extra: Extra,
}

fn actions_of(list: impl IntoIterator<Item = Value>) -> Vec<Action> {
    list.into_iter()
        .filter_map(|v| serde_json::from_value::<Action>(v).ok())
        .filter(|a| !a.id.is_empty() && !a.target.trim().is_empty())
        .collect()
}

/// Every game's actions by game key, in the order the user gave them.
pub fn load(paths: &DataPaths) -> HashMap<String, Vec<Action>> {
    let file: ActionsFile = json_store::read(&paths.game_actions()).unwrap_or_default();
    file.games.into_iter().map(|(key, list)| (key, actions_of(list))).filter(|(_, list)| !list.is_empty()).collect()
}

/// The games whose Play asks how to play (keys).
pub fn load_ask_on_play(paths: &DataPaths) -> HashSet<String> {
    let file: ActionsFile = json_store::read(&paths.game_actions()).unwrap_or_default();
    file.ask_on_play.into_iter().collect()
}

/// Whether Play of the game under `key` asks how to play.
pub fn set_ask_on_play(paths: &DataPaths, key: &str, on: bool) -> Result<()> {
    json_store::update::<ActionsFile, _>(&paths.game_actions(), |file| {
        file.ask_on_play.retain(|k| k != key);
        if on {
            file.ask_on_play.push(key.to_owned());
        }
        Ok(())
    })
}

/// Every game's [`PlaySetup`] that is not the default, by game key.
pub fn load_play(paths: &DataPaths) -> HashMap<String, PlaySetup> {
    let file: ActionsFile = json_store::read(&paths.game_actions()).unwrap_or_default();
    file.play
        .into_iter()
        .filter_map(|(key, v)| serde_json::from_value::<PlaySetup>(v).ok().map(|p| (key, p)))
        .filter(|(_, p)| *p != PlaySetup::default())
        .collect()
}

/// How the game under `key` is told to be running.
pub fn tracking_of(paths: &DataPaths, key: &str) -> Tracking {
    let file: ActionsFile = json_store::read(&paths.game_actions()).unwrap_or_default();
    file.tracking.get(key).and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default()
}

/// Read once when indexing installed games, even in a library with thousands of ROMs.
pub fn load_tracking(paths: &DataPaths) -> HashMap<String, Tracking> {
    let file: ActionsFile = json_store::read(&paths.game_actions()).unwrap_or_default();
    file.tracking.into_iter().filter_map(|(key, v)| Some((key, serde_json::from_value(v).ok()?))).collect()
}

/// Sets how the game under `key` is told to be running.
pub fn set_tracking(paths: &DataPaths, key: &str, tracking: &Tracking) -> Result<()> {
    json_store::update::<ActionsFile, _>(&paths.game_actions(), |file| {
        if tracking.by == TrackBy::Automatic && !tracking.ignore_outside {
            file.tracking.shift_remove(key);
        } else {
            file.tracking.insert(key.to_owned(), serde_json::to_value(tracking)?);
        }
        Ok(())
    })
}

/// The action Play of the game under `key` starts instead of the game's own way.
pub fn main_of(paths: &DataPaths, key: &str) -> Option<Action> {
    let file: ActionsFile = json_store::read(&paths.game_actions()).unwrap_or_default();
    let play: PlaySetup = file.play.get(key).and_then(|v| serde_json::from_value(v.clone()).ok())?;
    let actions = actions_of(file.games.get(key).cloned().unwrap_or_default());
    play.main_action(&actions).cloned()
}

/// Replaces a game's actions (`[]` removes the game from the file).
pub fn save(paths: &DataPaths, key: &str, actions: &[Action]) -> Result<()> {
    json_store::update::<ActionsFile, _>(&paths.game_actions(), |file| put_actions(file, key, actions))
}

/// Replaces a game's actions and its [`PlaySetup`] in one write.
pub fn save_with_play(paths: &DataPaths, key: &str, actions: &[Action], play: &PlaySetup) -> Result<()> {
    json_store::update::<ActionsFile, _>(&paths.game_actions(), |file| {
        put_actions(file, key, actions)?;
        put_play(file, key, play)
    })
}

/// Replaces a game's [`PlaySetup`] (the default removes it from the file).
pub fn set_play(paths: &DataPaths, key: &str, play: &PlaySetup) -> Result<()> {
    json_store::update::<ActionsFile, _>(&paths.game_actions(), |file| put_play(file, key, play))
}

fn put_actions(file: &mut ActionsFile, key: &str, actions: &[Action]) -> Result<()> {
    if actions.is_empty() {
        file.games.shift_remove(key);
    } else {
        let list = actions.iter().map(serde_json::to_value).collect::<Result<Vec<_>, _>>()?;
        file.games.insert(key.to_owned(), list);
    }
    Ok(())
}

fn put_play(file: &mut ActionsFile, key: &str, play: &PlaySetup) -> Result<()> {
    if *play == PlaySetup::default() {
        file.play.shift_remove(key);
    } else {
        file.play.insert(key.to_owned(), serde_json::to_value(play)?);
    }
    Ok(())
}

/// Gives each game `(key, actions, ask on play)` its actions, and asks on
/// its Play when `ask on play`, unless it has actions already (the user's
/// stay, and so does whether its Play asks). One write for all of them, none
/// when nothing changed.
pub fn add_missing(paths: &DataPaths, games: &[(String, Vec<Action>, bool)]) -> Result<()> {
    if games.iter().all(|(_, actions, _)| actions.is_empty()) {
        return Ok(());
    }
    json_store::update_if_changed::<ActionsFile, _>(&paths.game_actions(), |file| {
        for (key, actions, ask) in games.iter().filter(|(_, actions, _)| !actions.is_empty()) {
            if file.games.get(key).is_some_and(|list| !actions_of(list.iter().cloned()).is_empty()) {
                continue;
            }
            let list = actions.iter().map(serde_json::to_value).collect::<Result<Vec<_>, _>>()?;
            file.games.insert(key.clone(), list);
            if *ask && !file.ask_on_play.contains(key) {
                file.ask_on_play.push(key.clone());
            }
        }
        Ok(())
    })
}

/// A new id, unique among `taken`.
pub fn new_id(taken: &[Action]) -> String {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let mut n = (nanos % 0xffff_ffff) as u64;
    loop {
        let id = format!("{n:08x}");
        if !taken.iter().any(|a| a.id == id) {
            return id;
        }
        n = n.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths() -> (tempfile::TempDir, DataPaths) {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        (dir, paths)
    }

    fn action(id: &str, kind: ActionKind, target: &str) -> Action {
        Action { id: id.into(), name: format!("A {id}"), kind, target: target.into(), ..Default::default() }
    }

    #[test]
    fn odd_entries_are_dropped_and_other_fields_kept() {
        let (_d, p) = paths();
        std::fs::create_dir_all(p.game_actions().parent().unwrap()).unwrap();
        std::fs::write(
            p.game_actions(),
            r#"{"games":{"g":[{"id":"1","name":"Ok","kind":"command","target":"./run.sh"},{"id":"2","kind":"nope","target":"x"},{"id":"","name":"x","kind":"open","target":"y"},"junk"]},"note":1}"#,
        )
        .unwrap();
        let read = load(&p);
        assert_eq!(read["g"], [action("1", ActionKind::Command, "./run.sh").with_name("Ok")]);
        save(&p, "h", &[action("9", ActionKind::Open, "/x")]).unwrap();
        let raw: Value = serde_json::from_str(&std::fs::read_to_string(p.game_actions()).unwrap()).unwrap();
        assert_eq!(raw["note"], 1);
    }

    #[test]
    fn how_a_game_is_tracked_is_kept_unless_automatic() {
        let (_d, p) = paths();
        assert_eq!(tracking_of(&p, "g"), Tracking::default());
        let chosen = Tracking { by: TrackBy::Chosen, target: "/games/w3/witcher3.exe".into(), ..Default::default() };
        set_tracking(&p, "g", &chosen).unwrap();
        save(&p, "g", &[action("1", ActionKind::Open, "/x")]).unwrap();
        assert_eq!(tracking_of(&p, "g"), chosen);
        assert_eq!(chosen.chosen(), Some("/games/w3/witcher3.exe"));
        assert_eq!(Tracking { by: TrackBy::Chosen, target: " ".into(), ..Default::default() }.chosen(), None);
        let ignored = Tracking { ignore_outside: true, ..Default::default() };
        set_tracking(&p, "g", &ignored).unwrap();
        assert_eq!(load_tracking(&p).get("g"), Some(&ignored));
        assert_eq!(tracking_of(&p, "g"), ignored);
        set_tracking(&p, "g", &Tracking { by: TrackBy::Automatic, target: "x".into(), ..Default::default() }).unwrap();
        let raw = std::fs::read_to_string(p.game_actions()).unwrap();
        assert!(!raw.contains("tracking") && raw.contains("games"), "{raw}");
    }

    #[test]
    fn missing_actions_are_added_in_one_write_and_the_users_stay() {
        let (_d, p) = paths();
        let mine = vec![action("m", ActionKind::Open, "https://mine.example")];
        save(&p, "a", &mine).unwrap();
        let playing = Action { counts_as_playing: true, ..action("1", ActionKind::Program, "/g/alt.exe") };
        let theirs = vec![playing.clone(), action("2", ActionKind::Open, "https://wiki.example")];
        let games = [
            ("a".to_string(), theirs.clone(), true),
            ("b".to_string(), theirs.clone(), true),
            ("c".to_string(), vec![action("3", ActionKind::Open, "/x")], false),
            ("d".to_string(), Vec::new(), true),
        ];
        add_missing(&p, &games).unwrap();
        let read = load(&p);
        assert_eq!(read["a"], mine, "the user's stay");
        assert_eq!(read["b"], theirs);
        assert_eq!(read["c"], [action("3", ActionKind::Open, "/x")]);
        assert!(!read.contains_key("d"));
        assert_eq!(load_ask_on_play(&p), HashSet::from(["b".to_string()]), "only a game given its actions now asks");

        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(86_400);
        std::fs::File::options().write(true).open(p.game_actions()).unwrap().set_modified(old).unwrap();
        add_missing(&p, &games).unwrap();
        assert_eq!(json_store::mtime(&p.game_actions()), Some(old));
        add_missing(&p, &[]).unwrap();
    }

    #[test]
    fn play_setup_is_kept_apart_and_names_a_main_that_still_plays() {
        let (_d, p) = paths();
        let alt = Action { counts_as_playing: true, ..action("alt", ActionKind::Program, "/g/alt.exe") };
        let tool = action("tool", ActionKind::Program, "/g/tool.exe");
        let list = vec![alt.clone(), tool.clone()];
        let play = PlaySetup { name: "Steam".into(), at: 1, main: Some("alt".into()) };
        save_with_play(&p, "g", &list, &play).unwrap();
        assert_eq!(load(&p)["g"], list, "the actions read as before");
        assert_eq!(load_play(&p)["g"], play);
        assert_eq!(main_of(&p, "g"), Some(alt.clone()));

        // A main that no longer plays, or is gone, gives Play back to the game.
        assert_eq!(PlaySetup { main: Some("tool".into()), ..Default::default() }.main_action(&list), None);
        assert_eq!(PlaySetup { main: Some("gone".into()), ..Default::default() }.main_action(&list), None);

        // The default is not written; saving the actions alone keeps it.
        save(&p, "g", std::slice::from_ref(&tool)).unwrap();
        assert_eq!(load_play(&p)["g"], play);
        assert_eq!(main_of(&p, "g"), None);
        set_play(&p, "g", &PlaySetup::default()).unwrap();
        assert!(load_play(&p).is_empty());
        let raw: Value = serde_json::from_str(&std::fs::read_to_string(p.game_actions()).unwrap()).unwrap();
        assert!(raw.get("play").is_none());
    }

    #[test]
    fn the_games_own_way_takes_its_place_among_the_actions() {
        let list = [action("a", ActionKind::Open, "/a"), action("b", ActionKind::Open, "/b")];
        let ids = |at: usize| {
            PlaySetup { at, ..Default::default() }
                .ordered(&list)
                .into_iter()
                .map(|w| w.map_or("play", |a| a.id.as_str()))
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(0), ["play", "a", "b"]);
        assert_eq!(ids(1), ["a", "play", "b"]);
        assert_eq!(ids(9), ["a", "b", "play"], "past the end: last");
    }

    impl Action {
        fn with_name(mut self, name: &str) -> Self {
            self.name = name.into();
            self
        }
    }
}
