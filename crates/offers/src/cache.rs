//! A TTL'd on-disk JSON cache: values are stored with the time they were
//! saved and read back only while younger than the caller's TTL. Writes are
//! atomic (write to `<path>.tmp`, rename over `path`).
//!
//! Synchronous port of the cache helpers in Irori's
//! `crates/extras/src/util.rs` (https://github.com/irori-app/irori),
//! GPL-3.0-only, the same license as this workspace.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

pub(crate) fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[derive(Serialize, Deserialize)]
struct CacheEntry<T> {
    /// Unix seconds when the value was stored.
    saved_at: u64,
    value: T,
}

/// Read a cached value that is younger than `ttl`. `None` when the file is
/// missing, unreadable or stale.
pub(crate) fn cache_read<T: DeserializeOwned>(path: &Path, ttl: Duration) -> Option<T> {
    let bytes = std::fs::read(path).ok()?;
    let entry: CacheEntry<T> = match serde_json::from_slice(&bytes) {
        Ok(e) => e,
        Err(e) => {
            log::debug!("discarding unreadable cache {}: {e}", path.display());
            return None;
        }
    };
    let age = unix_now().saturating_sub(entry.saved_at);
    (age <= ttl.as_secs()).then_some(entry.value)
}

/// Store a value in the cache file at `path`, stamped with the current time.
pub(crate) fn cache_write<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let entry = CacheEntry { saved_at: unix_now(), value };
    write_atomic(path, &serde_json::to_vec(&entry)?)
}

/// Write `bytes` to `<path>.tmp`, then rename it over `path`. The parent
/// directory is created. The temporary file is removed on failure.
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    let tmp = tmp_path(path);
    if let Err(e) = std::fs::write(&tmp, bytes) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e).with_context(|| format!("writing {}", tmp.display()));
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e).with_context(|| format!("replacing {}", path.display()));
    }
    Ok(())
}

fn tmp_path(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(".tmp");
    PathBuf::from(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_roundtrip_and_expiry() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub/value.json");
        assert_eq!(cache_read::<Vec<String>>(&path, Duration::from_secs(3600)), None);

        cache_write(&path, &vec!["a".to_string(), "b".to_string()]).unwrap();
        assert_eq!(cache_read::<Vec<String>>(&path, Duration::from_secs(3600)), Some(vec!["a".to_string(), "b".to_string()]));

        // The same file with an ancient stamp reads as expired.
        std::fs::write(&path, "{\"saved_at\":1,\"value\":[\"x\"]}").unwrap();
        assert_eq!(cache_read::<Vec<String>>(&path, Duration::from_secs(3600)), None);

        // Garbage is discarded, not an error.
        std::fs::write(&path, b"not json").unwrap();
        assert_eq!(cache_read::<Vec<String>>(&path, Duration::from_secs(3600)), None);
    }
}
