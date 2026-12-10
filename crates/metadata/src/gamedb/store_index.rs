//! GameDB's native store index: every Steam and GOG uid the catalogue links,
//! sharded by the first byte of the uid's SHA-256. It names a game's record
//! directly, without downloading the large title buckets. A uid the complete
//! index lacks is on no record, so no title search can verify it either.

use std::collections::BTreeMap;
use std::time::Duration;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{fresh, root, save, Gate, OwnId, MISS_FRESH};
use crate::sources::SourceContext;

/// How long the manifest (or its absence) is believed before asking again.
const RECHECK: Duration = Duration::from_secs(24 * 60 * 60);

/// Every field defaults, so a manifest of another layout reads as
/// unsupported (and is remembered) rather than failing every lookup.
#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
struct Manifest {
    schema_version: u32,
    shards_per_store: u32,
    shard_algorithm: String,
    partial: bool,
}

impl Manifest {
    fn supported(&self) -> bool {
        self.schema_version == 1 && self.shards_per_store == 256 && self.shard_algorithm == "uid-sha256-first-byte-hex"
    }
}

type Shard = BTreeMap<String, Vec<u64>>;

pub(super) enum Indexed {
    /// The catalogue records that list this uid.
    Ids(Vec<u64>),
    /// The complete index has no record for this uid.
    Absent,
    /// No usable index: the title buckets are searched instead.
    Unknown,
}

fn shard_of(uid: &str) -> String {
    format!("{:02x}", Sha256::digest(uid.as_bytes())[0])
}

impl Gate {
    /// A missing or unsupported manifest is remembered too (as `null`).
    fn manifest(&mut self, ctx: &SourceContext<'_>) -> Result<Option<Manifest>> {
        let path = root(ctx).join("store-index").join("manifest.json");
        if let Some(known) = fresh::<Option<Manifest>>(&path, RECHECK) {
            return Ok(known);
        }
        let manifest = self.json::<Manifest>(ctx, "/store-index/v1/manifest.json", 64 * 1024)?.filter(Manifest::supported);
        save(&path, &manifest);
        Ok(manifest)
    }

    /// An unreachable index is not a miss: the title buckets (perhaps cached)
    /// are searched as before, and their own errors decide the lookup. So a
    /// failed index request does not start the cooldown the buckets obey.
    pub(super) fn indexed(&mut self, ctx: &SourceContext<'_>, own: OwnId) -> Indexed {
        let blocked = self.blocked;
        self.try_indexed(ctx, own).unwrap_or_else(|e| {
            log::debug!("GameDB store index unavailable: {e:#}");
            self.blocked = blocked;
            Indexed::Unknown
        })
    }

    fn try_indexed(&mut self, ctx: &SourceContext<'_>, own: OwnId) -> Result<Indexed> {
        let Some(manifest) = self.manifest(ctx)? else { return Ok(Indexed::Unknown) };
        let (store, uid) = match own {
            OwnId::Steam(id) => ("steam", id.to_string()),
            OwnId::Gog(id) => ("gog", id.to_string()),
        };
        let shard = shard_of(&uid);
        let path = root(ctx).join("store-index").join(store).join(format!("{shard}.json"));
        let rows: Shard = match fresh(&path, MISS_FRESH) {
            Some(rows) => rows,
            None => match self.json::<Shard>(ctx, &format!("/store-index/v1/{store}/{shard}.json"), 4 * 1024 * 1024)? {
                Some(rows) => {
                    save(&path, &rows);
                    rows
                }
                None => return Ok(Indexed::Unknown),
            },
        };
        Ok(match rows.get(&uid) {
            Some(ids) => Indexed::Ids(ids.iter().copied().filter(|id| *id > 0).collect()),
            None if manifest.partial => Indexed::Unknown,
            None => Indexed::Absent,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::shard_of;

    #[test]
    fn shards_by_the_first_byte_of_the_uid_sha256() {
        // As published: Steam app 292030 is in store-index/v1/steam/97.json.
        assert_eq!(shard_of("292030"), "97");
        assert_eq!(shard_of("620").len(), 2);
    }
}
