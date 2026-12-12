//! GameDB's native store index: every Steam and GOG uid the catalogue links,
//! sharded by the first byte of the uid's SHA-256. It names a game's record
//! directly, without downloading the large title buckets. A uid the complete
//! index lacks is on no record, so no title search can verify it either.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{value::RawValue, Value};
use sha2::{Digest, Sha256};

use super::{root, save, Gate, OwnId, MAX_CANDIDATES, MISS_FRESH};
use crate::sources::SourceContext;

/// How long a supported manifest with valid requested-store coverage is believed.
const RECHECK: Duration = Duration::from_secs(24 * 60 * 60);
// Remember damaged shards briefly without treating them as week-long discoveries.
const RETRY: Duration = Duration::from_secs(30);

// Local cache version, not the wire schema. Previously a missing `partial`
// was deserialized as false and written back; even a fresh old manifest may
// therefore claim completeness it never had, as may shards fetched with it.
pub(super) fn cache_dir(ctx: &SourceContext<'_>) -> PathBuf {
    root(ctx).join("store-index-v2")
}

#[derive(Deserialize, Serialize)]
struct Manifest {
    schema_version: u32,
    shards_per_store: u32,
    shard_algorithm: String,
    partial: bool,
    // Keep each store's raw value independently. Malformed coverage for one
    // must not invalidate the other, and duplicate fields may not be hidden
    // by a lossy JSON Value conversion.
    stores: Entries<Box<RawValue>>,
}

#[derive(Deserialize)]
struct Coverage {
    external_game_source_id: u32,
    uid_count: u64,
}

impl Manifest {
    fn supported(&self) -> bool {
        self.schema_version == 1 && self.shards_per_store == 256 && self.shard_algorithm == "uid-sha256-first-byte-hex" && !self.partial
    }

    fn covers(&self, store: Store) -> bool {
        self.stores
            .0
            .get(store.name())
            .and_then(Option::as_ref)
            .and_then(|value| serde_json::from_str::<Coverage>(value.get()).ok())
            .is_some_and(|coverage| coverage.external_game_source_id == store.source() && coverage.uid_count > 0)
    }
}

#[derive(Clone, Copy)]
enum Store {
    Steam,
    Gog,
}

impl Store {
    fn name(self) -> &'static str {
        match self {
            Self::Steam => "steam",
            Self::Gog => "gog",
        }
    }

    fn source(self) -> u32 {
        match self {
            Self::Steam => 1,
            Self::Gog => 5,
        }
    }

    fn valid_uid(self, uid: &str) -> bool {
        let max = match self {
            Self::Steam => u64::from(u32::MAX),
            Self::Gog => u64::MAX,
        };
        !uid.starts_with('0') && uid.bytes().all(|b| b.is_ascii_digit()) && uid.parse::<u64>().is_ok_and(|id| (1..=max).contains(&id))
    }
}

/// Duplicate JSON keys cannot be interpreted as a last-wins subset. Keep
/// the key but mark its value invalid, including when written to disk.
#[derive(Serialize)]
#[serde(transparent)]
struct Entries<T>(BTreeMap<String, Option<T>>);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Entries<T> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        struct EntriesVisitor<T>(std::marker::PhantomData<T>);
        impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for EntriesVisitor<T> {
            type Value = Entries<T>;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a map of unique keys to index entries")
            }
            fn visit_map<M: serde::de::MapAccess<'de>>(self, mut map: M) -> std::result::Result<Entries<T>, M::Error> {
                let mut rows = BTreeMap::new();
                while let Some((key, entry)) = map.next_entry::<String, T>()? {
                    match rows.entry(key) {
                        std::collections::btree_map::Entry::Vacant(slot) => {
                            slot.insert(Some(entry));
                        }
                        std::collections::btree_map::Entry::Occupied(mut slot) => {
                            slot.insert(None);
                        }
                    }
                }
                Ok(Entries(rows))
            }
        }
        deserializer.deserialize_map(EntriesVisitor(std::marker::PhantomData))
    }
}

type Shard = Entries<Value>;

pub(super) enum Indexed {
    /// The catalogue records that list this uid.
    Ids(Vec<u64>),
    /// The complete index has no record for this uid.
    Absent,
    /// No usable index: the title buckets are searched instead.
    Unknown,
    /// A present UID cannot be verified completely.
    Invalid,
}

fn shard_of(uid: &str) -> String {
    format!("{:02x}", Sha256::digest(uid.as_bytes())[0])
}

// The disk cache is pretty-printed; bound reads too, allowing overhead
// compared with the bounded wire payload.
fn fresh<T: serde::de::DeserializeOwned>(path: &Path, age: Duration, max_bytes: u64) -> Option<T> {
    let file = std::fs::File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    if meta.modified().ok()?.elapsed().ok()? >= age || meta.len() > max_bytes {
        return None;
    }
    let mut body = Vec::new();
    file.take(max_bytes + 1).read_to_end(&mut body).ok()?;
    (body.len() as u64 <= max_bytes).then_some(())?;
    serde_json::from_slice(&body).ok()
}

fn ids(entry: &Option<Value>) -> Option<BTreeSet<u64>> {
    entry.as_ref()?.as_array()?.iter().map(|v| v.as_u64().filter(|id| *id > 0)).collect()
}

impl Shard {
    /// Validate every key and array before trusting the shard as complete.
    /// A bad unrelated entry invalidates completeness and positive shortcuts;
    /// the queried entry is checked separately so it cannot hide ambiguity.
    fn complete(&self, store: Store, shard: &str) -> bool {
        self.0.iter().all(|(key, entry)| {
            store.valid_uid(key)
                && shard_of(key) == shard
                && entry
                    .as_ref()
                    .and_then(Value::as_array)
                    .is_some_and(|ids| !ids.is_empty() && ids.iter().all(|v| v.as_u64().is_some_and(|id| id > 0)))
        })
    }

    fn candidates(&self, uid: &str, complete: bool) -> Indexed {
        let target = self.0.get(uid);
        let candidates = match target {
            Some(entry) => {
                let Some(ids) = ids(entry) else { return Indexed::Invalid };
                if ids.len() > MAX_CANDIDATES {
                    return Indexed::Invalid;
                }
                if ids.is_empty() {
                    return Indexed::Invalid;
                }
                Some(ids.into_iter().collect())
            }
            None => None,
        };
        if complete {
            candidates.map_or(Indexed::Absent, Indexed::Ids)
        } else {
            Indexed::Unknown
        }
    }
}

impl Gate {
    /// Missing and unsupported manifests retain the optional index's recheck interval.
    fn manifest(&mut self, ctx: &SourceContext<'_>) -> Result<Option<Manifest>> {
        let path = cache_dir(ctx).join("manifest.json");
        if let Some(known) = fresh::<Option<Manifest>>(&path, RECHECK, 256 * 1024) {
            return Ok(known.filter(Manifest::supported));
        }
        // Parse the envelope separately so a valid JSON manifest of another
        // layout is still remembered as unsupported, without hiding duplicates.
        let manifest = self
            .json::<Box<RawValue>>(ctx, "/store-index/v1/manifest.json", 64 * 1024)?
            .and_then(|raw| serde_json::from_str::<Manifest>(raw.get()).ok())
            .filter(Manifest::supported);
        save(&path, &manifest);
        Ok(manifest)
    }

    /// An unreachable optional index leaves the title search and its cooldown
    /// behavior unchanged. Invalid target data is distinct from unavailability.
    pub(super) fn indexed(&mut self, ctx: &SourceContext<'_>, own: OwnId) -> Indexed {
        let blocked = self.blocked;
        self.try_indexed(ctx, own).unwrap_or_else(|e| {
            log::debug!("GameDB store index unavailable: {e:#}");
            self.blocked = blocked;
            Indexed::Unknown
        })
    }

    fn try_indexed(&mut self, ctx: &SourceContext<'_>, own: OwnId) -> Result<Indexed> {
        let (store, uid) = match own {
            OwnId::Steam(id) => (Store::Steam, id.to_string()),
            OwnId::Gog(id) => (Store::Gog, id.to_string()),
        };
        if !store.valid_uid(&uid) || !self.manifest(ctx)?.is_some_and(|manifest| manifest.covers(store)) {
            return Ok(Indexed::Unknown);
        }
        let shard = shard_of(&uid);
        let path = cache_dir(ctx).join(store.name()).join(format!("{shard}.json"));
        let cached = fresh::<Shard>(&path, MISS_FRESH, 16 * 1024 * 1024).filter(|rows| {
            rows.complete(store, &shard)
                || path
                    .metadata()
                    .ok()
                    .and_then(|meta| meta.modified().ok())
                    .and_then(|modified| modified.elapsed().ok())
                    .is_some_and(|age| age < RETRY)
        });
        let rows = match cached {
            Some(rows) => rows,
            None => match self.json::<Shard>(ctx, &format!("/store-index/v1/{}/{shard}.json", store.name()), 4 * 1024 * 1024)? {
                Some(rows) => {
                    save(&path, &rows);
                    rows
                }
                None => return Ok(Indexed::Unknown),
            },
        };
        Ok(rows.candidates(&uid, rows.complete(store, &shard)))
    }
}

#[cfg(test)]
#[path = "store_index_tests.rs"]
mod tests;
