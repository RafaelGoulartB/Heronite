//! What an extension published under `[[data]]` keys with `sync = true`, kept
//! on disk (`<data_dir>/synced.json`) so it survives a restart, and so what
//! came from another PC (`heronite-sync`) is not lost: published data is
//! otherwise memory only ([`crate::data_store::ExtDataStore`]).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use heronite_data::temps::write_atomic;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ExtError;

/// The file inside the extension's data folder.
pub const SYNCED_FILE: &str = "synced.json";

/// The synced values of one extension.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SyncedData {
    #[serde(default)]
    pub global: BTreeMap<String, Value>,
    #[serde(default)]
    pub games: BTreeMap<String, BTreeMap<String, Value>>,
}

/// `<data_dir>/synced.json`, read once and rewritten atomically on change.
pub struct SyncedStore {
    file: PathBuf,
    data: Mutex<SyncedData>,
}

impl SyncedStore {
    pub fn open(data_dir: &Path) -> Self {
        let file = data_dir.join(SYNCED_FILE);
        let data = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        Self { file, data: Mutex::new(data) }
    }

    /// A copy of everything kept.
    pub fn snapshot(&self) -> SyncedData {
        self.data.lock().clone()
    }

    fn save(&self, data: &SyncedData) -> Result<(), ExtError> {
        if let Some(dir) = self.file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = serde_json::to_string_pretty(data).map_err(|e| ExtError::Io(e.to_string()))?;
        write_atomic(&self.file, text.as_bytes(), Some(0o600))?;
        Ok(())
    }

    /// Keeps global `key` as `value` (`null` forgets it).
    pub fn set_global(&self, key: &str, value: &Value) -> Result<(), ExtError> {
        self.apply(&[(key, value)], &[], &[])
    }

    /// Keeps `key` of game `game_key` as `value` (`null` forgets it).
    pub fn set_game(&self, game_key: &str, key: &str, value: &Value) -> Result<(), ExtError> {
        self.apply(&[], &[(game_key, key, value)], &[])
    }

    /// Keeps the global values `global` and the game values `games` (`null`
    /// forgets one), and forgets each key of `replace` for every game `games`
    /// does not give it: one save for all of it, none when nothing changed.
    /// When the save fails, what is kept stays as it was.
    pub fn apply(&self, global: &[(&str, &Value)], games: &[(&str, &str, &Value)], replace: &[&str]) -> Result<(), ExtError> {
        let mut data = self.data.lock();
        let mut undo: Vec<Undo> = Vec::new();
        for &(key, value) in global {
            let before = if value.is_null() { data.global.remove(key) } else { data.global.insert(key.to_owned(), value.clone()) };
            if before.as_ref() != Some(value) && !(before.is_none() && value.is_null()) {
                undo.push(Undo::Global(key.to_owned(), before));
            }
        }
        for &(game_key, key, value) in games {
            let before = put_game(&mut data, game_key, key, value);
            if before.as_ref() != Some(value) && !(before.is_none() && value.is_null()) {
                undo.push(Undo::Game(game_key.to_owned(), key.to_owned(), before));
            }
        }
        if !replace.is_empty() {
            let given: std::collections::BTreeSet<(&str, &str)> = games.iter().map(|&(g, k, _)| (g, k)).collect();
            let stale: Vec<(String, String)> = data
                .games
                .iter()
                .flat_map(|(g, values)| values.keys().map(move |k| (g, k)))
                .filter(|(g, k)| replace.contains(&k.as_str()) && !given.contains(&(g.as_str(), k.as_str())))
                .map(|(g, k)| (g.clone(), k.clone()))
                .collect();
            for (game_key, key) in stale {
                let before = put_game(&mut data, &game_key, &key, &Value::Null);
                undo.push(Undo::Game(game_key, key, before));
            }
        }
        if undo.is_empty() {
            return Ok(());
        }
        if let Err(e) = self.save(&data) {
            for step in undo.into_iter().rev() {
                match step {
                    Undo::Global(key, Some(v)) => {
                        data.global.insert(key, v);
                    }
                    Undo::Global(key, None) => {
                        data.global.remove(&key);
                    }
                    Undo::Game(game_key, key, before) => {
                        put_game(&mut data, &game_key, &key, before.as_ref().unwrap_or(&Value::Null));
                    }
                }
            }
            return Err(e);
        }
        Ok(())
    }
}

/// A value as it was before a change, to put back when the save fails.
enum Undo {
    Global(String, Option<Value>),
    Game(String, String, Option<Value>),
}

/// Sets (`null` removes) `key` of game `game_key`, dropping a game left
/// empty; answers what was there.
fn put_game(data: &mut SyncedData, game_key: &str, key: &str, value: &Value) -> Option<Value> {
    if value.is_null() {
        let map = data.games.get_mut(game_key)?;
        let before = map.remove(key);
        if map.is_empty() {
            data.games.remove(game_key);
        }
        before
    } else {
        data.games.entry(game_key.to_owned()).or_default().insert(key.to_owned(), value.clone())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn values_survive_a_restart_and_null_forgets() {
        let dir = tempfile::tempdir().unwrap();
        let store = SyncedStore::open(dir.path());
        store.set_global("stats.month_h", &json!(42)).unwrap();
        store.set_game("steam:1", "rank", &json!("S")).unwrap();
        store.set_game("steam:2", "rank", &json!("A")).unwrap();
        store.set_game("steam:2", "rank", &Value::Null).unwrap();
        let again = SyncedStore::open(dir.path()).snapshot();
        assert_eq!(again.global["stats.month_h"], json!(42));
        assert_eq!(again.games["steam:1"]["rank"], json!("S"));
        assert!(!again.games.contains_key("steam:2"), "an empty game is dropped");
        store.set_global("stats.month_h", &Value::Null).unwrap();
        assert!(SyncedStore::open(dir.path()).snapshot().global.is_empty());
    }

    #[test]
    fn a_batch_is_kept_with_one_save_and_replace_forgets_the_games_it_does_not_name() {
        let dir = tempfile::tempdir().unwrap();
        let store = SyncedStore::open(dir.path());
        for game in ["steam:1", "steam:2", "steam:3"] {
            store.set_game(game, "rank", &json!("S")).unwrap();
            store.set_game(game, "note", &json!("kept")).unwrap();
        }
        let (a, b) = (json!("A"), json!(7));
        store.apply(&[("month_h", &b)], &[("steam:1", "rank", &a)], &["rank"]).unwrap();
        let again = SyncedStore::open(dir.path()).snapshot();
        assert_eq!(again.global["month_h"], json!(7));
        assert_eq!(again.games["steam:1"]["rank"], json!("A"));
        assert!(!again.games["steam:2"].contains_key("rank") && !again.games["steam:3"].contains_key("rank"));
        assert_eq!(again.games["steam:3"]["note"], json!("kept"));
    }

    #[test]
    fn what_is_kept_stays_as_it_was_when_the_save_fails() {
        let dir = tempfile::tempdir().unwrap();
        let store = SyncedStore::open(dir.path());
        store.set_global("month_h", &json!(1)).unwrap();
        store.set_game("steam:1", "rank", &json!("S")).unwrap();
        // A folder where the file goes: the save fails.
        std::fs::remove_file(dir.path().join(SYNCED_FILE)).unwrap();
        std::fs::create_dir(dir.path().join(SYNCED_FILE)).unwrap();
        let before = store.snapshot();
        assert!(store.set_global("month_h", &json!(2)).is_err());
        assert!(store.apply(&[("other", &json!(true))], &[("steam:2", "rank", &json!("A"))], &["rank"]).is_err());
        assert_eq!(store.snapshot(), before);
        assert!(store.set_game("steam:1", "rank", &json!("S")).is_ok(), "an unchanged value is not saved");
    }
}
