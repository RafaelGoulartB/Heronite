//! Store-plugin (library extension) sync types, deterministic app naming, and
//! removed-game tombstone persistence.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use chrono::{DateTime, SecondsFormat, Utc};
use heronite_data::temps::write_atomic;
use parking_lot::Mutex;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::ExtError;

/// Filename storing tombstoned store game IDs inside an extension's data directory.
pub const REMOVED_STORE_GAMES_FILE: &str = "removed.json";

const FNV1A_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const FNV1A_PRIME: u64 = 0x0000_0100_0000_01b3;

fn fnv1a_64(parts: &[&[u8]]) -> u64 {
    let mut hash = FNV1A_OFFSET_BASIS;
    for (idx, part) in parts.iter().enumerate() {
        if idx > 0 {
            hash ^= 0u64;
            hash = hash.wrapping_mul(FNV1A_PRIME);
        }
        for &b in *part {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(FNV1A_PRIME);
        }
    }
    hash
}

/// Deterministic, cross-platform `app_name` for an extension-owned store game.
pub fn ext_store_app_name(store: &str, store_game_id: &str) -> String {
    let store_norm = store.trim().to_ascii_lowercase();
    let hash = fnv1a_64(&[store_norm.as_bytes(), store_game_id.as_bytes()]);
    format!("ext-{store_norm}-{hash:016x}")
}

/// How an extension-provided store game is launched.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum StoreLaunchKind {
    Exec {
        path: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
    },
    Uri {
        uri: String,
    },
    /// A ROM one of the user's emulators starts (`emulators.list` gives the ids).
    Emulator {
        emulator_id: String,
        profile_id: String,
        /// A folder the user granted to the extension.
        handle_id: String,
        /// The ROM's path inside that folder, `/`-separated; it may not be there yet.
        rom_path: String,
        /// Where the ROM is: set by the broker once it checked `rom_path` stays
        /// inside the granted folder, never read from the extension.
        #[serde(skip)]
        rom_file: Option<PathBuf>,
    },
    Steam {
        app_id: u32,
    },
    #[default]
    None,
}

/// How an uninstalled store game can be installed by Heronite.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum InstallPlan {
    Download {
        urls: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dest_subdir: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sha256: Option<String>,
    },
    Script {
        handler: String,
        #[serde(default)]
        args: Value,
    },
    Handoff {
        uri: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    Copy {
        handle_id: String,
        rel: String,
    },
}

/// One game entry reported by a store extension during sync.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreGameEntry {
    pub store_game_id: String,
    pub title: String,
    #[serde(default)]
    pub installed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playtime_mins: Option<u64>,
    /// When the store last saw the game played: read as RFC 3339, kept in the
    /// library's own form (UTC, milliseconds: `2026-11-07T12:00:00.000Z`).
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "last_played")]
    pub last_played: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_url: Option<String>,
    /// `windows`, `linux` or `browser` for an `exec` game; one of the app's
    /// platform ids (`sony_playstation4`) for a game Heronite does not start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    #[serde(default)]
    pub launch: StoreLaunchKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_plan: Option<InstallPlan>,
    #[serde(default)]
    pub extra: BTreeMap<String, Value>,
}

impl StoreGameEntry {
    /// Deterministic `ext-<store>-<hex16>` app name for this entry.
    pub fn app_name(&self, store: &str) -> String {
        ext_store_app_name(store, &self.store_game_id)
    }
}

/// A day of leeway for a store whose clock runs ahead: a date later than that
/// would stay the game's last play until it is really played past it.
const MAX_FUTURE_SECS: i64 = 24 * 60 * 60;

/// `lastPlayed` of a [`StoreGameEntry`]: a date and time that is not in the future, in UTC.
fn last_played<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let Some(text) = Option::<String>::deserialize(d)? else { return Ok(None) };
    let shown = crate::manifest::shown(&text);
    let at = DateTime::parse_from_rfc3339(text.trim())
        .map_err(|_| serde::de::Error::custom(format!("lastPlayed \"{shown}\" is not a date and time such as 2026-11-07T12:00:00.000Z")))?
        .with_timezone(&Utc);
    if (at - Utc::now()).num_seconds() > MAX_FUTURE_SECS {
        return Err(serde::de::Error::custom(format!("lastPlayed \"{shown}\" is in the future")));
    }
    Ok(Some(at.to_rfc3339_opts(SecondsFormat::Millis, true)))
}

/// Summary of what a `sync_store_games` call applied.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreSyncReport {
    pub added: usize,
    pub updated: usize,
    pub skipped_removed: usize,
    pub removed: usize,
    /// `emulator` games written as not playable: the user has no such emulator or profile.
    #[serde(default)]
    pub not_playable: Vec<NotPlayable>,
    /// The `storeGameId`s of `emulator` games given as `installed` whose ROM is not in
    /// the folder: written as not installed.
    #[serde(default)]
    pub missing_rom: Vec<String>,
}

/// An entry of [`StoreSyncReport::not_playable`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotPlayable {
    pub store_game_id: String,
    /// What the user does not have: `emulator` or `profile`.
    pub missing: String,
    /// The same in a sentence, for a log.
    pub message: String,
}

/// Persisted set of user-removed store game IDs (`<data_dir>/removed.json`) so
/// explicitly deleted store games do not reappear on subsequent syncs.
pub struct RemovedStoreGames {
    file: PathBuf,
    ids: Mutex<BTreeSet<String>>,
}

impl RemovedStoreGames {
    pub fn open(data_dir: &Path) -> Self {
        let file = data_dir.join(REMOVED_STORE_GAMES_FILE);
        let ids: BTreeSet<String> = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        Self { file, ids: Mutex::new(ids) }
    }

    fn save_locked(&self, ids: &BTreeSet<String>) -> Result<(), ExtError> {
        if let Some(dir) = self.file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = serde_json::to_string_pretty(ids).map_err(|e| ExtError::Io(e.to_string()))?;
        write_atomic(&self.file, text.as_bytes(), Some(0o600))?;
        Ok(())
    }

    pub fn mark_removed(&self, store_game_id: &str) -> Result<bool, ExtError> {
        let mut ids = self.ids.lock();
        let inserted = ids.insert(store_game_id.to_owned());
        if inserted {
            self.save_locked(&ids)?;
        }
        Ok(inserted)
    }

    pub fn restore(&self, store_game_id: &str) -> Result<bool, ExtError> {
        let mut ids = self.ids.lock();
        let removed = ids.remove(store_game_id);
        if removed {
            self.save_locked(&ids)?;
        }
        Ok(removed)
    }

    pub fn is_removed(&self, store_game_id: &str) -> bool {
        self.ids.lock().contains(store_game_id)
    }

    pub fn all(&self) -> BTreeSet<String> {
        self.ids.lock().clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ext_store_app_name_is_deterministic_and_collision_resistant() {
        let a1 = ext_store_app_name("romm", "42");
        let a2 = ext_store_app_name("ROMM", "42");
        let b = ext_store_app_name("romm", "43");
        let c = ext_store_app_name("itch", "42");

        assert_eq!(a1, a2);
        assert!(a1.starts_with("ext-romm-"));
        assert_eq!(a1.len(), "ext-romm-".len() + 16);
        assert_ne!(a1, b);
        assert_ne!(a1, c);
        assert_ne!(ext_store_app_name("ab", "c"), ext_store_app_name("a", "bc"));
    }

    #[test]
    fn last_played_is_a_date_in_the_library_form() {
        let entry = |last: Value| {
            serde_json::from_value::<StoreGameEntry>(serde_json::json!({ "storeGameId": "1", "title": "A", "lastPlayed": last }))
        };
        assert_eq!(entry(Value::Null).unwrap().last_played, None);
        assert_eq!(entry("2026-11-07T12:00:00Z".into()).unwrap().last_played.as_deref(), Some("2026-11-07T12:00:00.000Z"));
        assert_eq!(entry("2026-11-07T14:30:00.5+02:00".into()).unwrap().last_played.as_deref(), Some("2026-11-07T12:30:00.500Z"));
        let e = entry("yesterday".into()).unwrap_err().to_string();
        assert!(e.contains("lastPlayed \"yesterday\" is not a date and time"), "{e}");
        assert!(entry("2026-11-07".into()).is_err(), "a date needs its time");
        assert!(entry(1_700_000_000.into()).is_err());
        assert!(entry("2999-01-01T00:00:00Z".into()).unwrap_err().to_string().contains("in the future"));
        let absent: StoreGameEntry = serde_json::from_value(serde_json::json!({ "storeGameId": "1", "title": "A" })).unwrap();
        assert_eq!(absent.last_played, None);
    }

    #[test]
    fn an_emulator_launch_names_its_profile_and_folder_and_never_its_file() {
        let launch = |v: Value| serde_json::from_value::<StoreLaunchKind>(v);
        let got = launch(serde_json::json!({ "kind": "emulator", "emulator_id": "e", "profile_id": "p", "handle_id": "h",
            "rom_path": "a.sfc", "rom_file": "/etc/passwd" }))
        .unwrap();
        let StoreLaunchKind::Emulator { profile_id, rom_file, .. } = got else { panic!() };
        assert_eq!((profile_id.as_str(), rom_file), ("p", None), "only the broker sets the file");
        assert!(launch(serde_json::json!({ "kind": "emulator", "emulator_id": "e", "handle_id": "h", "rom_path": "a" })).is_err());
        assert!(launch(serde_json::json!({ "kind": "emulator", "emulator_id": "e", "profile_id": "p", "rom_path": "/a" })).is_err());
    }

    #[test]
    fn removed_store_games_persists_across_restarts() {
        let dir = tempfile::tempdir().unwrap();
        let store = RemovedStoreGames::open(dir.path());
        assert!(store.mark_removed("rom-101").unwrap());
        assert!(!store.mark_removed("rom-101").unwrap());
        assert!(store.is_removed("rom-101"));

        let reloaded = RemovedStoreGames::open(dir.path());
        assert!(reloaded.is_removed("rom-101"));
        assert!(reloaded.restore("rom-101").unwrap());
        assert!(!RemovedStoreGames::open(dir.path()).is_removed("rom-101"));
    }
}
