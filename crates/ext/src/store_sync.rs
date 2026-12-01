//! Store-plugin (library extension) sync types, deterministic app naming, and
//! removed-game tombstone persistence.
//!
//! Store extensions (`[permissions.library] store = true` + `[library]`) own
//! games under source `ext:<store>`. Each game receives a stable, deterministic
//! `app_name` computed with FNV-1a 64-bit ([`ext_store_app_name`]):
//! `ext-<store>-<hex16>`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use heronite_data::temps::write_atomic;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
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

/// Deterministic, cross-platform `app_name` for an extension-owned store game:
/// `ext-<store>-<hex16>` using stable FNV-1a 64-bit.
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
    Emulator {
        emulator_id: String,
        rom_path: String,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_url: Option<String>,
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

/// Summary of what a `sync_store_games` call applied.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreSyncReport {
    pub added: usize,
    pub updated: usize,
    pub skipped_removed: usize,
    pub removed: usize,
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
        // Boundary separation: ("ab", "c") != ("a", "bc")
        assert_ne!(ext_store_app_name("ab", "c"), ext_store_app_name("a", "bc"));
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
