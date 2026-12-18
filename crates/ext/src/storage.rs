//! Per-extension persistent storage, settings/secrets routing, and undo journal.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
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
/// Names of the secrets and cookie sessions an extension made, inside `<data_dir>`.
pub const SECRET_REGISTRY_FILE: &str = "secrets.json";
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

#[derive(Debug, Default, Serialize, Deserialize)]
struct RegistryData {
    #[serde(default)]
    secrets: BTreeSet<String>,
    #[serde(default)]
    sessions: BTreeSet<String>,
}

/// The names (never the values) of the keyring secrets and sealed cookie
/// sessions an extension wrote, kept in `<data_dir>/secrets.json`.
pub struct SecretRegistry {
    file: PathBuf,
    known_sessions: Mutex<BTreeSet<String>>,
}

static REGISTRY_WRITE: Mutex<()> = Mutex::new(());

impl SecretRegistry {
    pub fn open(data_dir: &Path) -> Self {
        let file = data_dir.join(SECRET_REGISTRY_FILE);
        let known = Self::read(&file).sessions;
        Self { file, known_sessions: Mutex::new(known) }
    }

    fn read(file: &Path) -> RegistryData {
        std::fs::read_to_string(file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    fn change(&self, f: impl FnOnce(&mut RegistryData) -> bool) -> Result<(), ExtError> {
        let _one = REGISTRY_WRITE.lock();
        let mut data = Self::read(&self.file);
        if !f(&mut data) {
            return Ok(());
        }
        if let Some(dir) = self.file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = serde_json::to_string_pretty(&data).map_err(|e| ExtError::Io(e.to_string()))?;
        write_atomic(&self.file, text.as_bytes(), Some(0o600))?;
        Ok(())
    }

    /// Notes that secret `key` was written.
    pub fn add_secret(&self, key: &str) -> Result<(), ExtError> {
        self.change(|d| d.secrets.insert(key.to_owned()))
    }

    /// Notes that secret `key` was deleted.
    pub fn remove_secret(&self, key: &str) -> Result<(), ExtError> {
        self.change(|d| d.secrets.remove(key))
    }

    /// Notes that cookie session `id` may hold sealed cookies.
    pub fn add_session(&self, id: &str) -> Result<(), ExtError> {
        if !self.known_sessions.lock().insert(id.to_owned()) {
            return Ok(());
        }
        self.change(|d| d.sessions.insert(id.to_owned()))
    }

    /// Every secret name noted.
    pub fn secrets(&self) -> Vec<String> {
        Self::read(&self.file).secrets.into_iter().collect()
    }

    /// Every cookie session id noted.
    pub fn sessions(&self) -> Vec<String> {
        Self::read(&self.file).sessions.into_iter().collect()
    }
}

/// Settings and secrets store for one extension.
pub struct ExtSettingsStore {
    ext_id: String,
    file: PathBuf,
    secrets: Arc<dyn SecretBackend>,
    values: Mutex<BTreeMap<String, Value>>,
    registry: SecretRegistry,
}

impl ExtSettingsStore {
    pub fn open(ext_id: impl Into<String>, data_dir: &Path, secrets: Arc<dyn SecretBackend>) -> Self {
        let ext_id = ext_id.into();
        let file = data_dir.join(SETTINGS_FILE);
        let values: BTreeMap<String, Value> =
            std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        Self { ext_id, file, secrets, values: Mutex::new(values), registry: SecretRegistry::open(data_dir) }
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

    /// Returns all non-secret settings merged with schema defaults.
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

    /// Writes a setting value.
    pub fn set(&self, schema: &SettingsSchema, key: &str, value: Value) -> Result<(), ExtError> {
        let field =
            schema.field(key).ok_or_else(|| ExtError::Permission(format!("unknown setting \"{}\"", crate::manifest::shown(key))))?;
        if !field.kind.has_value() {
            return Err(ExtError::Permission(format!("setting \"{key}\" does not store a value")));
        }
        crate::schema::check_value(field, &value)?;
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
        // Noted first: a secret stored and not noted could never be forgotten.
        self.registry.add_secret(key)?;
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
        let _ = self.registry.remove_secret(key);
        Ok(())
    }

    /// Deletes every secret of the extension: the ones `schema` declares and
    /// every one it wrote with `ctx.secrets.set` ([`SecretRegistry`]), for a
    /// clean uninstall.
    pub fn delete_all_secrets(&self, schema: &SettingsSchema) -> Result<(), ExtError> {
        let mut keys: BTreeSet<String> = schema.secret_keys().into_iter().map(str::to_owned).collect();
        keys.extend(self.registry.secrets());
        let mut failed = Vec::new();
        for key in &keys {
            if self.delete_secret(key).is_err() {
                failed.push(key.clone());
            }
        }
        if failed.is_empty() {
            Ok(())
        } else {
            Err(ExtError::Store(format!("could not delete the secrets {}", failed.join(", "))))
        }
    }

    /// The names of the secrets the extension wrote (never their values).
    pub fn registered_secrets(&self) -> Vec<String> {
        self.registry.secrets()
    }
}

/// A single reversible field mutation within an extension batch write.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FieldDelta {
    pub game_key: String,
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
    /// Shared with whoever lists them: Settings draws them, and a deep copy of each on every frame would cost.
    entries: Mutex<VecDeque<Arc<UndoEntry>>>,
}

impl UndoJournal {
    /// Opens `<local_library_ext_dir>/<id>/undo.json` (creates parent dirs on save).
    pub fn open(local_library_ext_dir: &Path, ext_id: &str) -> Self {
        let file = local_library_ext_dir.join(ext_id).join(UNDO_FILE);
        let stored: Vec<UndoEntry> = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        let skip = stored.len().saturating_sub(MAX_UNDO_ENTRIES);
        let entries = stored.into_iter().skip(skip).map(Arc::new).collect();
        Self { file, entries: Mutex::new(entries) }
    }

    fn save_locked(&self, entries: &VecDeque<Arc<UndoEntry>>) -> Result<(), ExtError> {
        if let Some(dir) = self.file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let list: Vec<&UndoEntry> = entries.iter().map(|e| &**e).collect();
        let text = serde_json::to_string_pretty(&list).map_err(|e| ExtError::Io(e.to_string()))?;
        write_atomic(&self.file, text.as_bytes(), Some(0o600))?;
        Ok(())
    }

    /// Appends `entry`, dropping the oldest entry if more than [`MAX_UNDO_ENTRIES`] exist.
    pub fn push(&self, entry: UndoEntry) -> Result<(), ExtError> {
        let mut entries = self.entries.lock();
        if entries.len() >= MAX_UNDO_ENTRIES {
            entries.pop_front();
        }
        entries.push_back(Arc::new(entry));
        self.save_locked(&entries)
    }

    /// Returns the most recent batch without removing it.
    pub fn latest(&self) -> Option<UndoEntry> {
        self.entries.lock().back().map(|e| UndoEntry::clone(e))
    }

    /// Pops and returns the most recent batch (persisting the updated journal).
    pub fn pop_latest(&self) -> Result<Option<UndoEntry>, ExtError> {
        let mut entries = self.entries.lock();
        let popped = entries.pop_back();
        if popped.is_some() {
            self.save_locked(&entries)?;
        }
        Ok(popped.map(Arc::unwrap_or_clone))
    }

    /// The persisted undo entries (oldest to newest), shared: nothing is copied.
    pub fn list(&self) -> Vec<Arc<UndoEntry>> {
        self.entries.lock().iter().cloned().collect()
    }

    /// How many entries there are.
    pub fn len(&self) -> usize {
        self.entries.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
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

        let big = json!("x".repeat(600));
        assert!(matches!(kv.set("too_big", &big), Err(ExtError::Quota(_))));
        assert_eq!(kv.get("too_big").unwrap(), None);
        assert_eq!(kv.get("cursor").unwrap(), Some(json!("abc")));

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

        assert_eq!(
            backend.load(EXT_SECRET_SERVICE, "aniki-helper:steamKey").unwrap().as_deref(),
            Some(b"0123456789ABCDEF0123456789ABCDEF".as_slice())
        );
        assert_eq!(store.get_secret("steamKey").unwrap().as_deref(), Some("0123456789ABCDEF0123456789ABCDEF"));
        assert!(store.has_secret("steamKey").unwrap());

        let raw_json = std::fs::read_to_string(dir.path().join(SETTINGS_FILE)).unwrap();
        assert!(!raw_json.contains("0123456789ABCDEF"), "secret leaked into settings.json");
        assert!(!raw_json.contains("steamKey"), "secret key leaked into settings.json");
        let view = store.all_for_view(&m.settings);
        assert!(!view.contains_key("steamKey"), "secret must never be exposed to view()");
        assert_eq!(view.get("months"), Some(&json!(6)));
        assert_eq!(view.get("accentFrom"), Some(&json!("vibrant")), "default included in view");
        assert!(matches!(store.get(&m.settings, "steamKey"), Err(ExtError::Permission(_))));
    }

    fn settings_store(toml: &str) -> (tempfile::TempDir, crate::manifest::Manifest, ExtSettingsStore) {
        let dir = tempfile::tempdir().unwrap();
        let m = parse(toml).unwrap();
        let store = ExtSettingsStore::open(&m.id, dir.path(), Arc::new(MemorySecretBackend::new()));
        (dir, m, store)
    }

    #[test]
    fn the_secret_registry_remembers_names_never_values() {
        let (dir, m, store) = settings_store(crate::fixtures::ANIKI_HELPER);
        store.set_secret("adhoc", "value-that-must-not-be-written").unwrap();
        store.set(&m.settings, "steamKey", json!("0123456789ABCDEF0123456789ABCDEF")).unwrap();
        let raw = std::fs::read_to_string(dir.path().join(SECRET_REGISTRY_FILE)).unwrap();
        assert!(raw.contains("adhoc") && raw.contains("steamKey"));
        assert!(!raw.contains("must-not-be-written") && !raw.contains("0123456789"));
        let backend = Arc::new(MemorySecretBackend::new());
        let reopened = ExtSettingsStore::open(&m.id, dir.path(), backend.clone());
        reopened.set_secret("adhoc", "x").unwrap();
        assert_eq!(reopened.registered_secrets(), ["adhoc", "steamKey"]);
        reopened.delete_all_secrets(&m.settings).unwrap();
        assert!(!reopened.has_secret("adhoc").unwrap());
        assert!(reopened.registered_secrets().is_empty());
        let registry = SecretRegistry::open(dir.path());
        registry.add_session("web").unwrap();
        assert_eq!(registry.sessions(), ["web"]);
    }
}
