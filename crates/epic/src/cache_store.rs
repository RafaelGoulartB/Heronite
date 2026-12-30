//! Heroic's `CacheStore` (`store_cache/<name>.json`): values next to a `__timestamp.<key>` date, expired after a lifespan.

use anyhow::Result;
use heronite_data::json_store;
use heronite_data::store_libraries::Source;
use heronite_data::DataPaths;
use serde_json::{Map, Value};

use crate::util::{js_date_now, parse_js_date};

pub struct CacheStore<'a> {
    data_paths: &'a DataPaths,
    name: &'static str,
    /// Minutes; `None` never expires.
    lifespan: Option<u64>,
}

impl<'a> CacheStore<'a> {
    pub fn new(data_paths: &'a DataPaths, name: &'static str, lifespan_minutes: Option<u64>) -> Self {
        Self { data_paths, name, lifespan: lifespan_minutes }
    }

    /// `installStore` (6 hours).
    pub fn install_info(data_paths: &'a DataPaths) -> Self {
        Self::new(data_paths, "legendary_install_info", Some(60 * 6))
    }

    /// `libraryStore` (never expires).
    pub fn library(data_paths: &'a DataPaths) -> Self {
        Self::new(data_paths, "legendary_library", None)
    }

    /// `gamesOverrideStore` (7 days).
    pub fn games_override(data_paths: &'a DataPaths) -> Self {
        Self::new(data_paths, "legendary_games_override", Some(60 * 24 * 7))
    }

    pub fn path(&self) -> std::path::PathBuf {
        self.data_paths.store_cache(self.name)
    }

    pub fn get(&self, key: &str) -> Option<Value> {
        self.get_at(key, now_secs())
    }

    /// Last known value, for use when a refresh fails offline.
    pub(crate) fn get_stale(&self, key: &str) -> Option<Value> {
        Self::new(self.data_paths, self.name, None).get(key)
    }

    fn get_at(&self, key: &str, now: i64) -> Option<Value> {
        let doc = json_store::read_value(&self.path()).ok()?;
        let value = doc.get(key)?.clone();
        if let Some(minutes) = self.lifespan {
            let stamp = doc.get("__timestamp")?.get(key)?.as_str()?;
            let at = parse_js_date(stamp)?;
            if (now - at) as f64 / 60. > minutes as f64 {
                return None;
            }
        }
        Some(value)
    }

    pub fn set(&self, key: &str, value: Value) -> Result<()> {
        json_store::update_value(&self.path(), |doc| {
            put(doc, key, value);
            Ok(())
        })
    }

    /// A local install, move or repair can rebuild a whole catalogue. With
    /// reading off, only update entries already in the Collection. Check inside
    /// the write lock so an older rebuild cannot undo a removal.
    pub fn set_games(&self, source: Source, key: &str, games: Vec<Value>) -> Result<usize> {
        json_store::update_value(&self.path(), |doc| {
            if !source.enabled(self.data_paths) {
                let Some(Value::Array(known)) = doc.get_mut(key) else { return Ok(0) };
                let mut fresh = std::collections::HashMap::new();
                for game in games {
                    if let Some(app) = game.get("app_name").and_then(Value::as_str) {
                        fresh.insert(app.to_owned(), game);
                    }
                }
                // An incomplete or stale rebuild must not drop a saved game
                // or make an unstamped catalogue visible again.
                for game in known.iter_mut() {
                    if let Some(update) = game.get("app_name").and_then(Value::as_str).and_then(|app| fresh.remove(app)) {
                        *game = update;
                    }
                }
                return Ok(known.len());
            }
            let count = games.len();
            put(doc, key, Value::Array(games));
            Ok(count)
        })
    }

    pub fn delete(&self, key: &str) -> Result<()> {
        json_store::update_value(&self.path(), |doc| {
            if let Some(obj) = doc.as_object_mut() {
                obj.remove(key);
                if let Some(Value::Object(m)) = obj.get_mut("__timestamp") {
                    m.remove(key);
                }
            }
            Ok(())
        })
    }

    /// Clears the store but the games of the list under `key` whose `app_name` passes `keep` (with the list's date).
    pub fn clear_keeping_games(&self, key: &str, keep: impl Fn(&str) -> bool) -> Result<()> {
        json_store::update_value(&self.path(), |doc| {
            let games: Vec<Value> = match doc.get_mut(key).map(Value::take) {
                Some(Value::Array(list)) => {
                    list.into_iter().filter(|g| g.get("app_name").and_then(Value::as_str).is_some_and(&keep)).collect()
                }
                _ => Vec::new(),
            };
            let stamp = doc.get("__timestamp").and_then(|t| t.get(key)).cloned();
            let mut fresh = Map::new();
            if !games.is_empty() {
                fresh.insert(key.to_string(), Value::Array(games));
                let stamp = stamp.unwrap_or_else(|| Value::String(js_date_now()));
                fresh.insert("__timestamp".into(), Value::Object(Map::from_iter([(key.to_string(), stamp)])));
            }
            *doc = Value::Object(fresh);
            Ok(())
        })
    }

    pub fn sync_installed_games(&self, key: &str, mut refresh: impl FnMut(&str, &mut Value) -> bool) -> Result<()> {
        let path = self.path();
        if !path.exists() {
            return Ok(());
        }
        json_store::update_value_if_changed(&path, |doc| {
            let Some(Value::Array(list)) = doc.get_mut(key) else { return Ok(()) };
            list.retain_mut(|game| {
                let Some(app) = game.get("app_name").and_then(Value::as_str).map(str::to_string) else { return true };
                refresh(&app, game) || game.get("is_installed").and_then(Value::as_bool) != Some(true)
            });
            if list.is_empty() {
                *doc = Value::Object(Map::new());
            }
            Ok(())
        })
    }

    /// `store.clear()`: the file becomes `{}`.
    pub fn clear(&self) -> Result<()> {
        json_store::update_value(&self.path(), |doc| {
            *doc = Value::Object(Map::new());
            Ok(())
        })
    }
}

fn put(doc: &mut Value, key: &str, value: Value) {
    let obj = doc.as_object_mut().expect("object");
    obj.insert(key.to_string(), value);
    let stamps = obj.entry("__timestamp").or_insert_with(|| Value::Object(Map::new()));
    if let Value::Object(m) = stamps {
        m.insert(key.to_string(), Value::String(js_date_now()));
    }
}

fn now_secs() -> i64 {
    chrono::Utc::now().timestamp()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rebuilding_while_reading_is_off_only_updates_existing_entries() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let cache = CacheStore::library(&paths);
        cache.set("library", json!([{"app_name":"kept"}])).unwrap();
        Source::Epic.set_enabled(&paths, false).unwrap();
        let games = || vec![json!({"app_name":"kept","is_installed": true}), json!({"app_name":"new"})];
        assert_eq!(cache.set_games(Source::Epic, "library", games()).unwrap(), 1);
        assert_eq!(cache.get("library").unwrap(), json!([{"app_name":"kept","is_installed":true}]));
        assert_eq!(cache.set_games(Source::Epic, "library", Vec::new()).unwrap(), 1);
        assert_eq!(cache.get("library").unwrap(), json!([{"app_name":"kept","is_installed":true}]));
        cache.clear().unwrap();
        assert_eq!(cache.set_games(Source::Epic, "library", games()).unwrap(), 0);
        assert!(cache.get("library").is_none());
        Source::Epic.set_enabled(&paths, true).unwrap();
        assert_eq!(cache.set_games(Source::Epic, "library", games()).unwrap(), 2);
    }

    #[test]
    fn values_expire_after_the_lifespan() {
        let dir = tempfile::tempdir().unwrap();
        let data_paths = DataPaths::at(dir.path());
        let store = CacheStore::install_info(&data_paths);
        assert!(store.get("a").is_none());
        store.set("a", json!({"manifest": {"download_size": 5}})).unwrap();
        assert_eq!(store.get("a").unwrap()["manifest"]["download_size"], 5);
        assert!(store.get_at("a", now_secs() + 7 * 3600).is_none());
        let raw = std::fs::read_to_string(store.path()).unwrap();
        assert!(raw.contains("\"__timestamp\""), "{raw}");
        store.delete("a").unwrap();
        assert!(store.get("a").is_none());
    }
}
