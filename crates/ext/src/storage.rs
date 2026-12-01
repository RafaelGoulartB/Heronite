//! Per-extension persistent storage, settings/secrets routing, and undo journal:
//!
//! - [`ExtKvStore`]: SQLite KV store (`<data_dir>/kv.sqlite`) backing global keys
//!   (`ctx.storage`), per-game keys (`ctx.store.game(key)`), and external game IDs
//!   (`ctx.ids`), with strict quota enforcement (default 5 MiB, max 50 MiB).
//! - [`ExtSettingsStore`]: reads/writes non-secret settings atomically in
//!   `<data_dir>/settings.json`, while routing every [`FieldKind::Secret`] field
//!   strictly to [`SecretBackend`] (`heronite_platform::secret` under service
//!   `"heronite-ext"`, key `"{ext_id}:{key}"`) — never written to JSON and never
//!   exposed to `view()`.
//! - [`UndoJournal`]: persists the last 5 batch mutations per extension in
//!   `<local_library_ext_dir>/<id>/undo.json` so "Undo last batch" survives restarts.

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use heronite_data::temps::write_atomic;
use parking_lot::Mutex;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::net_broker::{OsSecretBackend, SecretBackend};
use crate::schema::{FieldKind, SettingsSchema};
use crate::ExtError;

/// SQLite filename inside `<data_dir>`.
pub const KV_FILE: &str = "kv.sqlite";
/// Settings filename inside `<data_dir>`.
pub const SETTINGS_FILE: &str = "settings.json";
/// Undo journal filename inside `<local_library_ext_dir>/<id>/`.
pub const UNDO_FILE: &str = "undo.json";
/// OS keyring service name for extension secret settings and `ctx.secrets`.
pub const EXT_SECRET_SERVICE: &str = "heronite-ext";

/// Default KV quota per extension (5 MiB).
pub const DEFAULT_KV_QUOTA_BYTES: usize = 5 * 1024 * 1024;
/// Maximum configurable KV quota per extension (50 MiB).
pub const MAX_KV_QUOTA_BYTES: usize = 50 * 1024 * 1024;
/// Maximum single KV entry size (1 MiB).
pub const MAX_KV_ENTRY_BYTES: usize = 1024 * 1024;
/// Maximum number of batch undo entries persisted per extension.
pub const MAX_UNDO_ENTRIES: usize = 5;

fn now_unix_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn sql_err(e: rusqlite::Error) -> ExtError {
    ExtError::Store(format!("kv sqlite: {e}"))
}

// ---------------------------------------------------------------------------
// ExtKvStore (SQLite per extension: global, per-game, external IDs + quota).

/// SQLite-backed KV store for one extension (`<data_dir>/kv.sqlite`).
pub struct ExtKvStore {
    conn: Mutex<Connection>,
    quota_bytes: usize,
}

impl ExtKvStore {
    /// Opens or creates `<data_dir>/kv.sqlite` with the given byte quota (clamped
    /// to `1..=MAX_KV_QUOTA_BYTES`).
    pub fn open(data_dir: &Path, quota_bytes: usize) -> Result<Self, ExtError> {
        std::fs::create_dir_all(data_dir)?;
        let path = data_dir.join(KV_FILE);
        let conn = Connection::open(&path).map_err(sql_err)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        }
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             CREATE TABLE IF NOT EXISTS global_kv (
                 k TEXT PRIMARY KEY NOT NULL,
                 v TEXT NOT NULL,
                 bytes INTEGER NOT NULL,
                 updated_at INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS game_kv (
                 game_key TEXT NOT NULL,
                 k TEXT NOT NULL,
                 v TEXT NOT NULL,
                 bytes INTEGER NOT NULL,
                 updated_at INTEGER NOT NULL,
                 PRIMARY KEY (game_key, k)
             );
             CREATE TABLE IF NOT EXISTS ext_ids (
                 game_key TEXT NOT NULL,
                 provider TEXT NOT NULL,
                 external_id TEXT NOT NULL,
                 bytes INTEGER NOT NULL,
                 updated_at INTEGER NOT NULL,
                 PRIMARY KEY (game_key, provider)
             );
             CREATE INDEX IF NOT EXISTS idx_ext_ids_lookup ON ext_ids (provider, external_id);",
        )
        .map_err(sql_err)?;
        Ok(Self { conn: Mutex::new(conn), quota_bytes: quota_bytes.clamp(1, MAX_KV_QUOTA_BYTES) })
    }

    pub fn open_default(data_dir: &Path) -> Result<Self, ExtError> {
        Self::open(data_dir, DEFAULT_KV_QUOTA_BYTES)
    }

    pub fn quota_bytes(&self) -> usize {
        self.quota_bytes
    }

    /// Total logical bytes currently stored across global KV, per-game KV, and external IDs.
    pub fn used_bytes(&self) -> Result<usize, ExtError> {
        let conn = self.conn.lock();
        Self::used_bytes_locked(&conn)
    }

    fn used_bytes_locked(conn: &Connection) -> Result<usize, ExtError> {
        let total: i64 = conn
            .query_row(
                "SELECT
                    COALESCE((SELECT SUM(bytes) FROM global_kv), 0)
                  + COALESCE((SELECT SUM(bytes) FROM game_kv), 0)
                  + COALESCE((SELECT SUM(bytes) FROM ext_ids), 0)",
                [],
                |row| row.get(0),
            )
            .map_err(sql_err)?;
        Ok(usize::try_from(total.max(0)).unwrap_or(usize::MAX))
    }

    fn check_quota(&self, conn: &Connection, old_bytes: usize, new_bytes: usize) -> Result<(), ExtError> {
        if new_bytes > MAX_KV_ENTRY_BYTES {
            return Err(ExtError::Quota(format!("KV entry exceeds {MAX_KV_ENTRY_BYTES} byte limit")));
        }
        let current = Self::used_bytes_locked(conn)?;
        let projected = current.saturating_sub(old_bytes).saturating_add(new_bytes);
        if projected > self.quota_bytes {
            return Err(ExtError::Quota(format!("extension storage quota exceeded ({projected} > {} bytes)", self.quota_bytes)));
        }
        Ok(())
    }

    // -- Global KV (`ctx.storage`) --

    pub fn get(&self, key: &str) -> Result<Option<Value>, ExtError> {
        validate_kv_key(key)?;
        let conn = self.conn.lock();
        let raw: Option<String> =
            conn.query_row("SELECT v FROM global_kv WHERE k = ?1", params![key], |r| r.get(0)).optional().map_err(sql_err)?;
        raw.map(|s| serde_json::from_str(&s).map_err(|e| ExtError::Store(e.to_string()))).transpose()
    }

    pub fn set(&self, key: &str, value: &Value) -> Result<(), ExtError> {
        validate_kv_key(key)?;
        let encoded = serde_json::to_string(value).map_err(|e| ExtError::Store(e.to_string()))?;
        let new_bytes = key.len().saturating_add(encoded.len());
        let conn = self.conn.lock();
        let old_bytes: usize = conn
            .query_row("SELECT bytes FROM global_kv WHERE k = ?1", params![key], |r| r.get::<_, i64>(0))
            .optional()
            .map_err(sql_err)?
            .and_then(|n| usize::try_from(n).ok())
            .unwrap_or(0);
        self.check_quota(&conn, old_bytes, new_bytes)?;
        conn.execute(
            "INSERT INTO global_kv (k, v, bytes, updated_at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(k) DO UPDATE SET v = excluded.v, bytes = excluded.bytes, updated_at = excluded.updated_at",
            params![key, encoded, new_bytes as i64, now_unix_secs() as i64],
        )
        .map_err(sql_err)?;
        Ok(())
    }

    pub fn delete(&self, key: &str) -> Result<bool, ExtError> {
        validate_kv_key(key)?;
        let conn = self.conn.lock();
        let changed = conn.execute("DELETE FROM global_kv WHERE k = ?1", params![key]).map_err(sql_err)?;
        Ok(changed > 0)
    }

    pub fn list_keys(&self, prefix: Option<&str>) -> Result<Vec<String>, ExtError> {
        let conn = self.conn.lock();
        let mut out = Vec::new();
        if let Some(p) = prefix {
            let mut stmt = conn.prepare("SELECT k FROM global_kv WHERE k LIKE ?1 ORDER BY k").map_err(sql_err)?;
            let like = format!("{}%", p.replace('%', "\\%").replace('_', "\\_"));
            let rows = stmt.query_map(params![like], |r| r.get::<_, String>(0)).map_err(sql_err)?;
            for row in rows {
                let k = row.map_err(sql_err)?;
                if k.starts_with(p) {
                    out.push(k);
                }
            }
        } else {
            let mut stmt = conn.prepare("SELECT k FROM global_kv ORDER BY k").map_err(sql_err)?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0)).map_err(sql_err)?;
            for row in rows {
                out.push(row.map_err(sql_err)?);
            }
        }
        Ok(out)
    }

    // -- Per-game KV (`ctx.store.game(key)`) --

    pub fn get_game(&self, game_key: &str, key: &str) -> Result<Option<Value>, ExtError> {
        validate_kv_key(game_key)?;
        validate_kv_key(key)?;
        let conn = self.conn.lock();
        let raw: Option<String> = conn
            .query_row("SELECT v FROM game_kv WHERE game_key = ?1 AND k = ?2", params![game_key, key], |r| r.get(0))
            .optional()
            .map_err(sql_err)?;
        raw.map(|s| serde_json::from_str(&s).map_err(|e| ExtError::Store(e.to_string()))).transpose()
    }

    pub fn set_game(&self, game_key: &str, key: &str, value: &Value) -> Result<(), ExtError> {
        validate_kv_key(game_key)?;
        validate_kv_key(key)?;
        let encoded = serde_json::to_string(value).map_err(|e| ExtError::Store(e.to_string()))?;
        let new_bytes = game_key.len().saturating_add(key.len()).saturating_add(encoded.len());
        let conn = self.conn.lock();
        let old_bytes: usize = conn
            .query_row("SELECT bytes FROM game_kv WHERE game_key = ?1 AND k = ?2", params![game_key, key], |r| r.get::<_, i64>(0))
            .optional()
            .map_err(sql_err)?
            .and_then(|n| usize::try_from(n).ok())
            .unwrap_or(0);
        self.check_quota(&conn, old_bytes, new_bytes)?;
        conn.execute(
            "INSERT INTO game_kv (game_key, k, v, bytes, updated_at) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(game_key, k) DO UPDATE SET v = excluded.v, bytes = excluded.bytes, updated_at = excluded.updated_at",
            params![game_key, key, encoded, new_bytes as i64, now_unix_secs() as i64],
        )
        .map_err(sql_err)?;
        Ok(())
    }

    pub fn delete_game(&self, game_key: &str, key: &str) -> Result<bool, ExtError> {
        validate_kv_key(game_key)?;
        validate_kv_key(key)?;
        let conn = self.conn.lock();
        let changed = conn.execute("DELETE FROM game_kv WHERE game_key = ?1 AND k = ?2", params![game_key, key]).map_err(sql_err)?;
        Ok(changed > 0)
    }

    pub fn list_game_entries(&self, game_key: &str) -> Result<BTreeMap<String, Value>, ExtError> {
        validate_kv_key(game_key)?;
        let conn = self.conn.lock();
        let mut stmt = conn.prepare("SELECT k, v FROM game_kv WHERE game_key = ?1 ORDER BY k").map_err(sql_err)?;
        let rows = stmt.query_map(params![game_key], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(sql_err)?;
        let mut out = BTreeMap::new();
        for row in rows {
            let (k, raw) = row.map_err(sql_err)?;
            if let Ok(v) = serde_json::from_str(&raw) {
                out.insert(k, v);
            }
        }
        Ok(out)
    }

    // -- External IDs (`ctx.ids`) --

    pub fn get_external_id(&self, game_key: &str, provider: &str) -> Result<Option<String>, ExtError> {
        validate_kv_key(game_key)?;
        validate_kv_key(provider)?;
        let conn = self.conn.lock();
        conn.query_row("SELECT external_id FROM ext_ids WHERE game_key = ?1 AND provider = ?2", params![game_key, provider], |r| r.get(0))
            .optional()
            .map_err(sql_err)
    }

    pub fn set_external_id(&self, game_key: &str, provider: &str, external_id: &str) -> Result<(), ExtError> {
        validate_kv_key(game_key)?;
        validate_kv_key(provider)?;
        validate_kv_key(external_id)?;
        let new_bytes = game_key.len().saturating_add(provider.len()).saturating_add(external_id.len());
        let conn = self.conn.lock();
        let old_bytes: usize = conn
            .query_row("SELECT bytes FROM ext_ids WHERE game_key = ?1 AND provider = ?2", params![game_key, provider], |r| {
                r.get::<_, i64>(0)
            })
            .optional()
            .map_err(sql_err)?
            .and_then(|n| usize::try_from(n).ok())
            .unwrap_or(0);
        self.check_quota(&conn, old_bytes, new_bytes)?;
        conn.execute(
            "INSERT INTO ext_ids (game_key, provider, external_id, bytes, updated_at) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(game_key, provider) DO UPDATE SET external_id = excluded.external_id, bytes = excluded.bytes, updated_at = excluded.updated_at",
            params![game_key, provider, external_id, new_bytes as i64, now_unix_secs() as i64],
        )
        .map_err(sql_err)?;
        Ok(())
    }

    pub fn delete_external_id(&self, game_key: &str, provider: &str) -> Result<bool, ExtError> {
        validate_kv_key(game_key)?;
        validate_kv_key(provider)?;
        let conn = self.conn.lock();
        let changed =
            conn.execute("DELETE FROM ext_ids WHERE game_key = ?1 AND provider = ?2", params![game_key, provider]).map_err(sql_err)?;
        Ok(changed > 0)
    }

    pub fn find_game_by_external_id(&self, provider: &str, external_id: &str) -> Result<Option<String>, ExtError> {
        validate_kv_key(provider)?;
        validate_kv_key(external_id)?;
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT game_key FROM ext_ids WHERE provider = ?1 AND external_id = ?2 LIMIT 1",
            params![provider, external_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(sql_err)
    }

    pub fn list_external_ids(&self, game_key: &str) -> Result<BTreeMap<String, String>, ExtError> {
        validate_kv_key(game_key)?;
        let conn = self.conn.lock();
        let mut stmt = conn.prepare("SELECT provider, external_id FROM ext_ids WHERE game_key = ?1 ORDER BY provider").map_err(sql_err)?;
        let rows = stmt.query_map(params![game_key], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(sql_err)?;
        let mut out = BTreeMap::new();
        for row in rows {
            let (p, id) = row.map_err(sql_err)?;
            out.insert(p, id);
        }
        Ok(out)
    }
}

fn validate_kv_key(key: &str) -> Result<(), ExtError> {
    if key.is_empty() || key.len() > 256 || key.chars().any(char::is_control) {
        return Err(ExtError::Permission("invalid storage key".into()));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// ExtSettingsStore (atomic JSON for non-secret settings + keyring for secrets).

/// Settings and secrets store for one extension.
///
/// Non-secret settings live in `<data_dir>/settings.json` (atomic 0600 writes).
/// Every [`FieldKind::Secret`] field is routed strictly to [`SecretBackend`] under
/// service `"heronite-ext"` and key `"{ext_id}:{key}"` and is NEVER persisted to
/// `settings.json` or included in [`Self::all_for_view`].
pub struct ExtSettingsStore {
    ext_id: String,
    file: PathBuf,
    secrets: Arc<dyn SecretBackend>,
    values: Mutex<BTreeMap<String, Value>>,
}

impl ExtSettingsStore {
    pub fn open(ext_id: impl Into<String>, data_dir: &Path, secrets: Arc<dyn SecretBackend>) -> Self {
        let ext_id = ext_id.into();
        let file = data_dir.join(SETTINGS_FILE);
        let values: BTreeMap<String, Value> =
            std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        Self { ext_id, file, secrets, values: Mutex::new(values) }
    }

    pub fn open_os(ext_id: impl Into<String>, data_dir: &Path) -> Self {
        Self::open(ext_id, data_dir, Arc::new(OsSecretBackend))
    }

    fn secret_key(&self, key: &str) -> String {
        format!("{}:{key}", self.ext_id)
    }

    fn save_locked(&self, map: &BTreeMap<String, Value>) -> Result<(), ExtError> {
        if let Some(dir) = self.file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = serde_json::to_string_pretty(map).map_err(|e| ExtError::Io(e.to_string()))?;
        write_atomic(&self.file, text.as_bytes(), Some(0o600))?;
        Ok(())
    }

    /// Reads one non-secret setting (falling back to its schema default).
    /// Refuses [`FieldKind::Secret`] fields — callers must use [`Self::get_secret`].
    pub fn get(&self, schema: &SettingsSchema, key: &str) -> Result<Option<Value>, ExtError> {
        if let Some(field) = schema.field(key) {
            if field.kind == FieldKind::Secret {
                return Err(ExtError::Permission(format!("setting \"{key}\" is a secret and cannot be read through settings.get")));
            }
            let stored = self.values.lock().get(key).cloned();
            return Ok(stored.or_else(|| field.default.clone()));
        }
        Ok(self.values.lock().get(key).cloned())
    }

    /// Returns all non-secret settings merged with schema defaults. Guaranteed to
    /// omit every [`FieldKind::Secret`] field (safe for `view()` and UI state).
    pub fn all_for_view(&self, schema: &SettingsSchema) -> BTreeMap<String, Value> {
        let stored = self.values.lock();
        let mut out = BTreeMap::new();
        for field in &schema.fields {
            if field.kind == FieldKind::Secret || !field.kind.has_value() {
                continue;
            }
            if let Some(v) = stored.get(&field.key).cloned().or_else(|| field.default.clone()) {
                out.insert(field.key.clone(), v);
            }
        }
        out
    }

    /// Writes a setting value. If the field is [`FieldKind::Secret`], it is stored
    /// ONLY in the secret backend and scrubbed from `settings.json` if ever present.
    pub fn set(&self, schema: &SettingsSchema, key: &str, value: Value) -> Result<(), ExtError> {
        let field =
            schema.field(key).ok_or_else(|| ExtError::Permission(format!("unknown setting \"{}\"", crate::manifest::shown(key))))?;
        if !field.kind.has_value() {
            return Err(ExtError::Permission(format!("setting \"{key}\" does not store a value")));
        }
        if field.kind == FieldKind::Secret {
            let s = match value {
                Value::Null => {
                    self.delete_secret(key)?;
                    return Ok(());
                }
                Value::String(s) => s,
                _ => return Err(ExtError::Permission(format!("secret setting \"{key}\" must be a string"))),
            };
            self.set_secret(key, &s)?;
            // Ensure no plaintext copy can ever linger in settings.json.
            let mut map = self.values.lock();
            if map.remove(key).is_some() {
                self.save_locked(&map)?;
            }
            return Ok(());
        }

        let mut map = self.values.lock();
        if value.is_null() {
            map.remove(key);
        } else {
            map.insert(key.to_owned(), value);
        }
        self.save_locked(&map)
    }

    /// Stores a secret directly in the OS keyring (`service = "heronite-ext"`, `key = "{ext_id}:{key}"`).
    pub fn set_secret(&self, key: &str, value: &str) -> Result<(), ExtError> {
        validate_kv_key(key)?;
        self.secrets.store(EXT_SECRET_SERVICE, &self.secret_key(key), value.as_bytes())?;
        Ok(())
    }

    /// Loads a secret from the OS keyring (`service = "heronite-ext"`, `key = "{ext_id}:{key}"`).
    pub fn get_secret(&self, key: &str) -> Result<Option<String>, ExtError> {
        validate_kv_key(key)?;
        let bytes = self.secrets.load(EXT_SECRET_SERVICE, &self.secret_key(key))?;
        bytes.map(|b| String::from_utf8(b).map_err(|_| ExtError::Store("stored secret is not valid UTF-8".into()))).transpose()
    }

    /// Returns whether a secret is set without exposing its plaintext value.
    pub fn has_secret(&self, key: &str) -> Result<bool, ExtError> {
        validate_kv_key(key)?;
        Ok(self.secrets.load(EXT_SECRET_SERVICE, &self.secret_key(key))?.is_some())
    }

    /// Deletes a secret from the OS keyring.
    pub fn delete_secret(&self, key: &str) -> Result<(), ExtError> {
        validate_kv_key(key)?;
        self.secrets.delete(EXT_SECRET_SERVICE, &self.secret_key(key))?;
        Ok(())
    }

    /// Deletes every secret declared in `schema` (for clean uninstall).
    pub fn delete_all_secrets(&self, schema: &SettingsSchema) -> Result<(), ExtError> {
        for key in schema.secret_keys() {
            let _ = self.delete_secret(key);
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// UndoJournal (last 5 batch mutations persisted per extension).

/// A single reversible field mutation within an extension batch write.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FieldDelta {
    pub game_key: String,
    /// Field name (`status`, `categories`, `favourite`, `rating`, `notes`, `metadata.<k>`).
    pub field: String,
    pub before: Value,
    pub after: Value,
}

/// One persisted batch mutation that can be undone from Settings → UI & Activity.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UndoEntry {
    pub id: String,
    pub ext_id: String,
    pub label: String,
    pub created_at: u64,
    pub changes: Vec<FieldDelta>,
}

/// Persisted ring of the last [`MAX_UNDO_ENTRIES`] (5) batch mutations for one extension.
pub struct UndoJournal {
    file: PathBuf,
    entries: Mutex<VecDeque<UndoEntry>>,
}

impl UndoJournal {
    /// Opens `<local_library_ext_dir>/<id>/undo.json` (creates parent dirs on save).
    pub fn open(local_library_ext_dir: &Path, ext_id: &str) -> Self {
        let file = local_library_ext_dir.join(ext_id).join(UNDO_FILE);
        let mut entries: VecDeque<UndoEntry> =
            std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        while entries.len() > MAX_UNDO_ENTRIES {
            entries.pop_front();
        }
        Self { file, entries: Mutex::new(entries) }
    }

    fn save_locked(&self, entries: &VecDeque<UndoEntry>) -> Result<(), ExtError> {
        if let Some(dir) = self.file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = serde_json::to_string_pretty(entries).map_err(|e| ExtError::Io(e.to_string()))?;
        write_atomic(&self.file, text.as_bytes(), Some(0o600))?;
        Ok(())
    }

    /// Appends `entry`, dropping the oldest entry if more than [`MAX_UNDO_ENTRIES`] exist.
    pub fn push(&self, entry: UndoEntry) -> Result<(), ExtError> {
        let mut entries = self.entries.lock();
        if entries.len() >= MAX_UNDO_ENTRIES {
            entries.pop_front();
        }
        entries.push_back(entry);
        self.save_locked(&entries)
    }

    /// Returns the most recent batch without removing it.
    pub fn latest(&self) -> Option<UndoEntry> {
        self.entries.lock().back().cloned()
    }

    /// Pops and returns the most recent batch (persisting the updated journal).
    pub fn pop_latest(&self) -> Result<Option<UndoEntry>, ExtError> {
        let mut entries = self.entries.lock();
        let popped = entries.pop_back();
        if popped.is_some() {
            self.save_locked(&entries)?;
        }
        Ok(popped)
    }

    /// Returns all persisted undo entries (oldest to newest).
    pub fn list(&self) -> Vec<UndoEntry> {
        self.entries.lock().iter().cloned().collect()
    }

    pub fn clear(&self) -> Result<(), ExtError> {
        let mut entries = self.entries.lock();
        entries.clear();
        self.save_locked(&entries)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::fixtures::ANIKI_HELPER;
    use crate::manifest::parse;
    use crate::net_broker::MemorySecretBackend;

    #[test]
    fn kv_store_supports_global_game_ids_and_enforces_quota() {
        let dir = tempfile::tempdir().unwrap();
        let kv = ExtKvStore::open(dir.path(), 512).unwrap();

        kv.set("cursor", &json!("abc")).unwrap();
        assert_eq!(kv.get("cursor").unwrap(), Some(json!("abc")));
        assert_eq!(kv.list_keys(Some("cur")).unwrap(), vec!["cursor"]);

        kv.set_game("steam:123", "score", &json!(98)).unwrap();
        assert_eq!(kv.get_game("steam:123", "score").unwrap(), Some(json!(98)));
        assert_eq!(kv.list_game_entries("steam:123").unwrap().get("score"), Some(&json!(98)));

        kv.set_external_id("steam:123", "backloggd", "hades").unwrap();
        assert_eq!(kv.get_external_id("steam:123", "backloggd").unwrap().as_deref(), Some("hades"));
        assert_eq!(kv.find_game_by_external_id("backloggd", "hades").unwrap().as_deref(), Some("steam:123"));

        // Exceeding quota fails cleanly and does not corrupt existing keys.
        let big = json!("x".repeat(600));
        assert!(matches!(kv.set("too_big", &big), Err(ExtError::Quota(_))));
        assert_eq!(kv.get("too_big").unwrap(), None);
        assert_eq!(kv.get("cursor").unwrap(), Some(json!("abc")));

        // Overwriting an existing key replaces its byte usage cleanly.
        kv.set("cursor", &json!("def")).unwrap();
        assert_eq!(kv.get("cursor").unwrap(), Some(json!("def")));
        assert!(kv.delete("cursor").unwrap());
        assert_eq!(kv.get("cursor").unwrap(), None);
    }

    #[test]
    fn settings_store_routes_secrets_to_keyring_and_never_to_json_or_view() {
        let dir = tempfile::tempdir().unwrap();
        let m = parse(ANIKI_HELPER).unwrap();
        let backend = Arc::new(MemorySecretBackend::new());
        let store = ExtSettingsStore::open(&m.id, dir.path(), backend.clone());

        store.set(&m.settings, "months", json!(6)).unwrap();
        store.set(&m.settings, "steamKey", json!("0123456789ABCDEF0123456789ABCDEF")).unwrap();

        // Secret is in the backend under service "heronite-ext" and key "aniki-helper:steamKey".
        assert_eq!(
            backend.load(EXT_SECRET_SERVICE, "aniki-helper:steamKey").unwrap().as_deref(),
            Some(b"0123456789ABCDEF0123456789ABCDEF".as_slice())
        );
        assert_eq!(store.get_secret("steamKey").unwrap().as_deref(), Some("0123456789ABCDEF0123456789ABCDEF"));
        assert!(store.has_secret("steamKey").unwrap());

        // Secret MUST NOT appear in settings.json or all_for_view() or settings.get().
        let raw_json = std::fs::read_to_string(dir.path().join(SETTINGS_FILE)).unwrap();
        assert!(!raw_json.contains("0123456789ABCDEF"), "secret leaked into settings.json");
        assert!(!raw_json.contains("steamKey"), "secret key leaked into settings.json");
        let view = store.all_for_view(&m.settings);
        assert!(!view.contains_key("steamKey"), "secret must never be exposed to view()");
        assert_eq!(view.get("months"), Some(&json!(6)));
        assert_eq!(view.get("accentFrom"), Some(&json!("vibrant")), "default included in view");
        assert!(matches!(store.get(&m.settings, "steamKey"), Err(ExtError::Permission(_))));
    }

    #[test]
    fn undo_journal_persists_five_entry_ring_across_restarts() {
        let dir = tempfile::tempdir().unwrap();
        let journal = UndoJournal::open(dir.path(), "backloggd-status");
        for i in 1..=7 {
            journal
                .push(UndoEntry {
                    id: format!("b{i}"),
                    ext_id: "backloggd-status".into(),
                    label: format!("Batch {i}"),
                    created_at: i as u64,
                    changes: vec![FieldDelta {
                        game_key: format!("g{i}"),
                        field: "status".into(),
                        before: json!("backlog"),
                        after: json!("playing"),
                    }],
                })
                .unwrap();
        }
        // Re-open from disk to verify persistence and 5-entry cap.
        let reloaded = UndoJournal::open(dir.path(), "backloggd-status");
        let ids: Vec<String> = reloaded.list().into_iter().map(|e| e.id).collect();
        assert_eq!(ids, vec!["b3", "b4", "b5", "b6", "b7"]);
        assert_eq!(reloaded.pop_latest().unwrap().unwrap().id, "b7");
        let after_pop = UndoJournal::open(dir.path(), "backloggd-status");
        let ids_after: Vec<String> = after_pop.list().into_iter().map(|e| e.id).collect();
        assert_eq!(ids_after, vec!["b3", "b4", "b5", "b6"]);
    }
}
