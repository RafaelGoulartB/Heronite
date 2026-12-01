//! What an extension published under `[[data]]` keys with `sync = true`, kept
//! on disk (`<data_dir>/synced.json`) so it survives a restart, and so what
//! came from another PC (`heronite-sync`) is not lost: published data is
//! otherwise memory only ([`crate::data_store::ExtDataStore`]).
//!
//! Only values the manifest marks `sync` are ever written here.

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
    /// Global keys (`stats.month_h`).
    #[serde(default)]
    pub global: BTreeMap<String, Value>,
    /// Game keys, then per-game keys.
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
        let mut data = self.data.lock();
        let mut next = data.clone();
        if value.is_null() {
            next.global.remove(key);
        } else {
            next.global.insert(key.to_owned(), value.clone());
        }
        if next != *data {
            self.save(&next)?;
            *data = next;
        }
        Ok(())
    }

    /// Keeps `key` of game `game_key` as `value` (`null` forgets it).
    pub fn set_game(&self, game_key: &str, key: &str, value: &Value) -> Result<(), ExtError> {
        let mut data = self.data.lock();
        let mut next = data.clone();
        if value.is_null() {
            if let Some(map) = next.games.get_mut(game_key) {
                map.remove(key);
                if map.is_empty() {
                    next.games.remove(game_key);
                }
            }
        } else {
            next.games.entry(game_key.to_owned()).or_default().insert(key.to_owned(), value.clone());
        }
        if next != *data {
            self.save(&next)?;
            *data = next;
        }
        Ok(())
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
}
