//! Downloads the Ludusavi manifest, caches it, and keeps the local copy up to date.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::model::Manifest;
use crate::resolver::manifest::parse::parse_manifest;
use crate::util::fs::write_atomic;

/// The primary manifest, updated from PCGamingWiki data.
pub const MANIFEST_URL: &str = "https://raw.githubusercontent.com/mtkennerly/ludusavi-manifest/data/data/manifest.yaml";

/// How long a cached manifest is used before checking the server again.
pub const DEFAULT_TTL: Duration = Duration::from_secs(24 * 60 * 60);

const MAX_MANIFEST_BYTES: u64 = 64 * 1024 * 1024;
const FETCH_TIMEOUT: Duration = Duration::from_secs(60);

/// The result of one manifest request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fetched {
    /// A new copy; `etag` is stored for the next conditional request.
    Modified { body: String, etag: Option<String> },
    /// The server confirmed the cached copy is current.
    NotModified,
}

/// Fetches manifest text. Implementations decide how the request is made.
pub trait ManifestFetcher: Send + Sync {
    fn fetch(&self, url: &str, etag: Option<&str>) -> Result<Fetched>;
}

/// Plain HTTPS fetcher with conditional requests.
pub struct HttpManifestFetcher;

impl ManifestFetcher for HttpManifestFetcher {
    fn fetch(&self, url: &str, etag: Option<&str>) -> Result<Fetched> {
        let mut request = agent().get(url);
        if let Some(etag) = etag {
            request = request.header("If-None-Match", etag);
        }
        let mut response = request
            .config()
            .http_status_as_error(false)
            .timeout_global(Some(FETCH_TIMEOUT))
            .build()
            .call()
            .with_context(|| format!("GET {url}"))?;
        match response.status().as_u16() {
            304 => Ok(Fetched::NotModified),
            200 => {
                let etag = response.headers().get("etag").and_then(|value| value.to_str().ok()).map(str::to_string);
                let body = response
                    .body_mut()
                    .with_config()
                    .limit(MAX_MANIFEST_BYTES)
                    .read_to_string()
                    .with_context(|| format!("reading {url}"))?;
                Ok(Fetched::Modified { body, etag })
            }
            other => bail!("GET {url}: HTTP {other}"),
        }
    }
}

fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::Agent::config_builder().timeout_connect(Some(Duration::from_secs(15))).max_redirects(8).user_agent("Heronite").build().into()
    })
}

/// How a cached copy is refreshed.
#[derive(Debug, Clone)]
pub struct RefreshPolicy {
    /// Age after which the server is checked again.
    pub ttl: Duration,
    /// Check the server even when the cached copy is still fresh.
    pub force: bool,
}

impl Default for RefreshPolicy {
    fn default() -> Self {
        Self { ttl: DEFAULT_TTL, force: false }
    }
}

/// Which copy [`ManifestStore::sync`] returned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncSource {
    /// A newly downloaded copy was cached.
    Updated,
    /// The server confirmed the cached copy is current.
    NotModified,
    /// The cached copy is within its refresh interval; no request was made.
    FreshCache,
    /// The refresh failed; the previous cached copy is still returned.
    CachedFallback,
}

/// A manifest ready for lookups, with where it came from.
#[derive(Debug)]
pub struct SyncedManifest {
    pub manifest: Manifest,
    pub source: SyncSource,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ManifestMeta {
    url: String,
    etag: Option<String>,
    fetched_at: DateTime<Utc>,
    sha256: String,
}

/// The manifest files in one folder: the YAML copy and its metadata.
#[derive(Debug, Clone)]
pub struct ManifestStore {
    dir: PathBuf,
}

impl ManifestStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn manifest_path(&self) -> PathBuf {
        self.dir.join("manifest.yaml")
    }

    pub fn meta_path(&self) -> PathBuf {
        self.dir.join("manifest.meta.json")
    }

    /// Reads and validates the cached manifest without touching the network.
    pub fn load_cached(&self) -> Option<Manifest> {
        self.load_cached_with_meta().map(|(manifest, _)| manifest)
    }

    /// Returns a usable manifest, downloading it when missing, stale, or `policy.force` is set.
    /// A failed or invalid download keeps the current cached copy when there is one.
    pub fn sync(&self, fetcher: &dyn ManifestFetcher, now: DateTime<Utc>, policy: &RefreshPolicy) -> Result<SyncedManifest> {
        let cached = self.load_cached_with_meta();
        if let Some((manifest, meta)) = &cached {
            if !policy.force && is_fresh(meta, now, policy.ttl) {
                return Ok(SyncedManifest { manifest: manifest.clone(), source: SyncSource::FreshCache });
            }
        }

        let etag = cached.as_ref().and_then(|(_, meta)| meta.etag.clone());
        match fetcher.fetch(MANIFEST_URL, etag.as_deref()) {
            Ok(Fetched::Modified { body, etag }) => {
                let manifest = match parse_manifest(&body) {
                    Ok(manifest) => manifest,
                    Err(error) => {
                        if let Some((manifest, _)) = cached {
                            log::warn!("manifest download is invalid, keeping cached copy: {error}");
                            return Ok(SyncedManifest { manifest, source: SyncSource::CachedFallback });
                        }
                        return Err(anyhow::Error::new(error).context("downloaded manifest is invalid"));
                    }
                };
                let meta = ManifestMeta { url: MANIFEST_URL.to_string(), etag, fetched_at: now, sha256: sha256_hex(body.as_bytes()) };
                write_atomic(&self.manifest_path(), body.as_bytes()).context("writing cached manifest")?;
                write_atomic(&self.meta_path(), encode_meta(&meta)?.as_bytes()).context("writing manifest metadata")?;
                Ok(SyncedManifest { manifest, source: SyncSource::Updated })
            }
            Ok(Fetched::NotModified) => {
                let Some((manifest, mut meta)) = cached else {
                    bail!("manifest server returned 304 but no cached copy is usable");
                };
                meta.fetched_at = now;
                write_atomic(&self.meta_path(), encode_meta(&meta)?.as_bytes()).context("writing manifest metadata")?;
                Ok(SyncedManifest { manifest, source: SyncSource::NotModified })
            }
            Err(error) => {
                if let Some((manifest, _)) = cached {
                    log::warn!("manifest refresh failed, keeping cached copy: {error:#}");
                    return Ok(SyncedManifest { manifest, source: SyncSource::CachedFallback });
                }
                Err(error.context("downloading manifest"))
            }
        }
    }

    fn load_cached_with_meta(&self) -> Option<(Manifest, ManifestMeta)> {
        let meta_text = std::fs::read_to_string(self.meta_path()).ok()?;
        let meta: ManifestMeta = serde_json::from_str(&meta_text).ok()?;
        if meta.url != MANIFEST_URL {
            return None;
        }
        let body = std::fs::read(self.manifest_path()).ok()?;
        if sha256_hex(&body) != meta.sha256 {
            log::warn!("cached manifest does not match its metadata hash");
            return None;
        }
        let text = String::from_utf8(body).ok()?;
        match parse_manifest(&text) {
            Ok(manifest) => Some((manifest, meta)),
            Err(error) => {
                log::warn!("cached manifest is invalid: {error}");
                None
            }
        }
    }
}

fn encode_meta(meta: &ManifestMeta) -> Result<String> {
    serde_json::to_string_pretty(meta).context("encoding manifest metadata")
}

fn is_fresh(meta: &ManifestMeta, now: DateTime<Utc>, ttl: Duration) -> bool {
    let Ok(ttl) = chrono::TimeDelta::from_std(ttl) else {
        return false;
    };
    let age = now.signed_duration_since(meta.fetched_at);
    age >= chrono::TimeDelta::zero() && age < ttl
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    const MINI: &str = "\"Test Game\":\n  steam:\n    id: 1\n  files:\n    \"<home>/saves\":\n      tags:\n        - save\n";
    const MINI_TWO: &str = "\"Test Game\":\n  steam:\n    id: 1\n  files:\n    \"<home>/saves\":\n\"Second Game\":\n  steam:\n    id: 2\n";

    type Call = (String, Option<String>);

    struct FakeFetcher {
        responses: Mutex<VecDeque<Result<Fetched, String>>>,
        calls: Mutex<Vec<Call>>,
    }

    impl FakeFetcher {
        fn new(responses: impl IntoIterator<Item = Result<Fetched, String>>) -> Self {
            Self { responses: Mutex::new(responses.into_iter().collect()), calls: Mutex::new(Vec::new()) }
        }

        fn calls(&self) -> Vec<Call> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl ManifestFetcher for FakeFetcher {
        fn fetch(&self, url: &str, etag: Option<&str>) -> Result<Fetched> {
            self.calls.lock().unwrap().push((url.to_string(), etag.map(str::to_string)));
            let next = self.responses.lock().unwrap().pop_front().expect("unexpected manifest request");
            next.map_err(|message| anyhow::anyhow!(message))
        }
    }

    fn at(text: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(text).unwrap().with_timezone(&Utc)
    }

    fn modified(text: &str, etag: Option<&str>) -> Result<Fetched, String> {
        Ok(Fetched::Modified { body: text.to_string(), etag: etag.map(str::to_string) })
    }

    fn force() -> RefreshPolicy {
        RefreshPolicy { force: true, ..Default::default() }
    }

    fn seed(dir: &Path, fetcher: &FakeFetcher) -> SyncedManifest {
        ManifestStore::new(dir).sync(fetcher, at("2026-12-25T00:00:00Z"), &RefreshPolicy::default()).unwrap()
    }

    #[test]
    fn first_sync_downloads_and_caches_then_ttl_skips_network() {
        let dir = tempfile::tempdir().unwrap();
        let store = ManifestStore::new(dir.path());
        let fetcher = FakeFetcher::new([modified(MINI, Some("\"v1\""))]);

        let synced = seed(dir.path(), &fetcher);
        assert_eq!(synced.source, SyncSource::Updated);
        assert_eq!(synced.manifest.len(), 1);
        assert!(store.manifest_path().is_file());
        assert_eq!(fetcher.calls(), vec![(MANIFEST_URL.to_string(), None)]);

        let fetcher = FakeFetcher::new([]);
        let synced = store.sync(&fetcher, at("2026-12-25T01:00:00Z"), &RefreshPolicy::default()).unwrap();
        assert_eq!(synced.source, SyncSource::FreshCache);
        assert_eq!(synced.manifest.len(), 1);
        assert!(fetcher.calls().is_empty());

        let cached = store.load_cached().unwrap();
        assert_eq!(cached.len(), 1);
    }

    #[test]
    fn expired_cache_revalidates_with_etag_and_304_extends_it() {
        let dir = tempfile::tempdir().unwrap();
        let store = ManifestStore::new(dir.path());
        let fetcher = FakeFetcher::new([modified(MINI, Some("\"v1\""))]);
        seed(dir.path(), &fetcher);

        let fetcher = FakeFetcher::new([Ok(Fetched::NotModified)]);
        let synced = store.sync(&fetcher, at("2026-12-26T00:00:01Z"), &RefreshPolicy::default()).unwrap();
        assert_eq!(synced.source, SyncSource::NotModified);
        assert_eq!(synced.manifest.len(), 1);
        assert_eq!(fetcher.calls(), vec![(MANIFEST_URL.to_string(), Some("\"v1\"".to_string()))]);

        let fetcher = FakeFetcher::new([]);
        let synced = store.sync(&fetcher, at("2026-12-26T23:00:00Z"), &RefreshPolicy::default()).unwrap();
        assert_eq!(synced.source, SyncSource::FreshCache);
        assert!(fetcher.calls().is_empty());
    }

    #[test]
    fn forced_refresh_replaces_the_cached_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let store = ManifestStore::new(dir.path());
        let fetcher = FakeFetcher::new([modified(MINI, Some("\"v1\""))]);
        seed(dir.path(), &fetcher);

        let fetcher = FakeFetcher::new([modified(MINI_TWO, Some("\"v2\""))]);
        let synced = store.sync(&fetcher, at("2026-12-25T00:05:00Z"), &force()).unwrap();
        assert_eq!(synced.source, SyncSource::Updated);
        assert_eq!(synced.manifest.len(), 2);
        assert_eq!(store.load_cached().unwrap().len(), 2);
        assert_eq!(fetcher.calls(), vec![(MANIFEST_URL.to_string(), Some("\"v1\"".to_string()))]);
    }

    #[test]
    fn failed_refresh_keeps_cached_copy_but_no_cache_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let store = ManifestStore::new(dir.path());

        let fetcher = FakeFetcher::new([Err("offline".into())]);
        assert!(store.sync(&fetcher, at("2026-12-25T00:00:00Z"), &RefreshPolicy::default()).is_err());

        let fetcher = FakeFetcher::new([modified(MINI, None)]);
        seed(dir.path(), &fetcher);

        let fetcher = FakeFetcher::new([Err("offline".into())]);
        let synced = store.sync(&fetcher, at("2026-12-25T00:00:00Z"), &force()).unwrap();
        assert_eq!(synced.source, SyncSource::CachedFallback);
        assert_eq!(synced.manifest.len(), 1);
    }

    #[test]
    fn invalid_download_does_not_replace_cached_copy() {
        let dir = tempfile::tempdir().unwrap();
        let store = ManifestStore::new(dir.path());
        let fetcher = FakeFetcher::new([modified(MINI, Some("\"v1\""))]);
        seed(dir.path(), &fetcher);
        let before = std::fs::read(store.manifest_path()).unwrap();

        let fetcher = FakeFetcher::new([modified("\"Broken\": [", Some("\"v2\""))]);
        let synced = store.sync(&fetcher, at("2026-12-25T00:00:00Z"), &force()).unwrap();
        assert_eq!(synced.source, SyncSource::CachedFallback);
        assert_eq!(synced.manifest.len(), 1);
        assert_eq!(std::fs::read(store.manifest_path()).unwrap(), before);

        let dir = tempfile::tempdir().unwrap();
        let store = ManifestStore::new(dir.path());
        let fetcher = FakeFetcher::new([modified("\"Broken\": [", None)]);
        assert!(store.sync(&fetcher, at("2026-12-25T00:00:00Z"), &RefreshPolicy::default()).is_err());
        assert!(!store.manifest_path().exists());
    }

    #[test]
    fn damaged_cache_is_ignored_and_refetched_without_etag() {
        let dir = tempfile::tempdir().unwrap();
        let store = ManifestStore::new(dir.path());
        let fetcher = FakeFetcher::new([modified(MINI, Some("\"v1\""))]);
        seed(dir.path(), &fetcher);

        std::fs::write(store.manifest_path(), b"not the manifest").unwrap();
        assert!(store.load_cached().is_none());

        let fetcher = FakeFetcher::new([modified(MINI_TWO, Some("\"v2\""))]);
        let synced = store.sync(&fetcher, at("2026-12-25T00:10:00Z"), &RefreshPolicy::default()).unwrap();
        assert_eq!(synced.source, SyncSource::Updated);
        assert_eq!(synced.manifest.len(), 2);
        assert_eq!(fetcher.calls(), vec![(MANIFEST_URL.to_string(), None)]);
    }

    #[test]
    fn not_modified_without_a_usable_cache_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let store = ManifestStore::new(dir.path());
        let fetcher = FakeFetcher::new([Ok(Fetched::NotModified)]);
        assert!(store.sync(&fetcher, at("2026-12-25T00:00:00Z"), &RefreshPolicy::default()).is_err());
    }
}
