//! Save locations from the Ludusavi manifest, and keeping a local copy up to date.

pub mod parse;
pub mod update;

pub use parse::parse_manifest;
pub use update::{
    Fetched, HttpManifestFetcher, ManifestFetcher, ManifestStore, RefreshPolicy, SyncSource, SyncedManifest, DEFAULT_TTL, MANIFEST_URL,
};
