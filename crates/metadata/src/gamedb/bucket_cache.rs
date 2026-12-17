//! Bounded process-local reuse of the catalogue's parsed title buckets.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use super::{Bucket, MISS_FRESH};

const MAX_BUCKETS: usize = 32;
const MAX_BYTES: usize = 32 * 1024 * 1024;
// The fetched JSON is bounded separately; the pretty-printed disk copy can
// be larger. Never allocate an arbitrarily large replacement cache file.
const MAX_DISK_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
struct DiskStamp {
    modified: SystemTime,
    len: u64,
}

impl DiskStamp {
    fn read(path: &Path) -> Option<Self> {
        let meta = path.metadata().ok()?;
        Some(Self { modified: meta.modified().ok()?, len: meta.len() })
    }

    fn remaining(self) -> Option<Duration> {
        let remaining = MISS_FRESH.checked_sub(self.modified.elapsed().ok()?)?;
        (!remaining.is_zero()).then_some(remaining)
    }
}

struct Entry {
    path: PathBuf,
    stamp: Option<DiskStamp>,
    expires: Instant,
    rows: Arc<Bucket>,
    bytes: usize,
}

pub(super) struct BucketCache {
    entries: VecDeque<Entry>,
    bytes: usize,
    max_entries: usize,
    max_bytes: usize,
}

impl Default for BucketCache {
    fn default() -> Self {
        Self { entries: VecDeque::new(), bytes: 0, max_entries: MAX_BUCKETS, max_bytes: MAX_BYTES }
    }
}

fn estimated_bytes(rows: &Bucket) -> usize {
    // Allow generously for the map's node allocations and spare slots as well as each String's
    // allocation.
    rows.values().fold(256usize, |total, row| total.saturating_add(128 + row.name.capacity()))
}

impl BucketCache {
    fn take(&mut self, path: &Path) -> Option<Entry> {
        let index = self.entries.iter().position(|entry| entry.path == path)?;
        self.entries.remove(index)
    }

    fn get(&mut self, path: &Path, stamp: Option<DiskStamp>, now: Instant) -> Option<Arc<Bucket>> {
        let entry = self.take(path)?;
        if entry.stamp != stamp || now >= entry.expires {
            self.bytes -= entry.bytes;
            return None;
        }
        let rows = Arc::clone(&entry.rows);
        self.entries.push_back(entry);
        Some(rows)
    }

    fn remember(&mut self, path: PathBuf, stamp: Option<DiskStamp>, expires: Instant, rows: Bucket) -> Arc<Bucket> {
        if let Some(old) = self.take(&path) {
            self.bytes -= old.bytes;
        }
        let bytes = estimated_bytes(&rows);
        let rows = Arc::new(rows);
        if bytes > self.max_bytes || self.max_entries == 0 {
            return rows;
        }
        while self.entries.len() >= self.max_entries || self.bytes.saturating_add(bytes) > self.max_bytes {
            let Some(old) = self.entries.pop_front() else { break };
            self.bytes -= old.bytes;
        }
        self.entries.push_back(Entry { path, stamp, expires, rows: Arc::clone(&rows), bytes });
        self.bytes += bytes;
        rows
    }

    pub(super) fn cached(&mut self, path: &Path) -> Option<Arc<Bucket>> {
        let now = Instant::now();
        let stamp = DiskStamp::read(path);
        if let Some(rows) = self.get(path, stamp, now) {
            return Some(rows);
        }
        let stamp = stamp?;
        if stamp.len > MAX_DISK_BYTES {
            return None;
        }
        let expires = now + stamp.remaining()?;
        let rows = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
        Some(self.remember(path.to_owned(), Some(stamp), expires, rows))
    }

    pub(super) fn fetched(&mut self, path: PathBuf, rows: Bucket) -> Arc<Bucket> {
        let stamp = DiskStamp::read(&path);
        self.remember(path, stamp, Instant::now() + MISS_FRESH, rows)
    }

    pub(super) fn clear(&mut self) {
        self.entries.clear();
        self.bytes = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gamedb::BucketHit;

    fn bucket(name: &str) -> Bucket {
        [(1, BucketHit { name: name.into() })].into()
    }

    #[test]
    fn a_warm_bucket_reuses_the_same_parsed_allocation_and_not_a_replaced_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bu.json");
        std::fs::write(&path, serde_json::to_vec(&bucket("First game")).unwrap()).unwrap();
        let mut cache = BucketCache::default();
        let cold = cache.cached(&path).unwrap();
        let warm = cache.cached(&path).unwrap();
        assert!(Arc::ptr_eq(&cold, &warm), "a warm lookup returns the original parsed map, not another deserialization");

        std::fs::write(&path, serde_json::to_vec(&bucket("Replacement game title")).unwrap()).unwrap();
        let replaced = cache.cached(&path).unwrap();
        assert!(!Arc::ptr_eq(&warm, &replaced));
        assert_eq!(replaced[&1].name, "Replacement game title");
        std::fs::remove_file(&path).unwrap();
        assert!(cache.cached(&path).is_none(), "clearing the disk cache clears its warm copy");
    }

    #[test]
    fn lru_and_memory_limits_include_localized_buckets() {
        let plain = PathBuf::from("buckets/de.json");
        let localized = PathBuf::from("buckets/localized/eu/de.json");
        let other = PathBuf::from("buckets/ot.json");
        let now = Instant::now();
        let expires = now + MISS_FRESH;
        let mut cache = BucketCache { max_entries: 2, max_bytes: 1024, ..Default::default() };
        cache.remember(plain.clone(), None, expires, bucket("English"));
        cache.remember(localized.clone(), None, expires, bucket("Localized"));
        assert_eq!(cache.get(&plain, None, now).unwrap()[&1].name, "English");
        cache.remember(other.clone(), None, expires, bucket("Other"));
        assert!(cache.get(&localized, None, now).is_none(), "the least recently used bucket was evicted");
        assert!(cache.get(&plain, None, now).is_some());
        assert_eq!(cache.entries.len(), 2);
        assert!(cache.bytes <= cache.max_bytes);

        let oversized = PathBuf::from("buckets/hu.json");
        let rows = cache.remember(oversized.clone(), None, expires, bucket(&"x".repeat(4096)));
        assert_eq!(rows.len(), 1, "an oversized bucket remains available for this lookup");
        assert!(cache.get(&oversized, None, now).is_none(), "oversized buckets are not retained");
        assert!(cache.bytes <= cache.max_bytes);

        let mut cache = BucketCache { max_entries: 20, max_bytes: 600, ..Default::default() };
        cache.remember(plain.clone(), None, expires, bucket("English"));
        cache.remember(other.clone(), None, expires, bucket("Other"));
        assert!(cache.get(&plain, None, now).is_none());
        assert!(cache.get(&other, None, now).is_some());
        assert!(cache.bytes <= cache.max_bytes);
    }
}
