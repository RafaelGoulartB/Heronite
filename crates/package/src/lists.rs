//! Lists of extensions, whatever their kind: where a list is read from
//! ([`ListLocation`]), where an installed extension came from ([`Origin`]),
//! a file a list names by address, size and SHA-256 ([`IndexFile`]), and the
//! last good copy of a list kept so a gallery opens offline ([`CachedList`]).
//!
//! What a list holds and how strictly it is read is each kind's own.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::id::sha256_hex;

/// Where a list is read from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListLocation {
    /// An address (read only when `https`).
    Address(String),
    /// An `index.json` on this computer. Its entries' files are beside it
    /// (a folder named by the entry's id, or the entry's zip), never at
    /// their addresses.
    File(PathBuf),
}

impl ListLocation {
    /// A list as it is written (the settings, an install record, an
    /// environment switch): a `file://` address or a path is a file,
    /// anything else with `://` an address. No file is touched.
    pub fn of(text: &str) -> Self {
        let text = text.trim();
        if text.starts_with("file://") {
            if let Some(path) = url::Url::parse(text).ok().and_then(|u| u.to_file_path().ok()) {
                return Self::File(path);
            }
        }
        if text.contains("://") {
            Self::Address(text.to_owned())
        } else {
            Self::File(PathBuf::from(text))
        }
    }

    /// The text the list is known by: how it is shown, kept, and recorded
    /// for what is installed from it. [`Self::of`] reads it back.
    pub fn key(&self) -> String {
        match self {
            Self::Address(url) => url.clone(),
            Self::File(path) => path.display().to_string(),
        }
    }
}

/// Whether the list known by `url` is a file on this computer.
pub fn is_local(url: &str) -> bool {
    matches!(ListLocation::of(url), ListLocation::File(_))
}

/// The host of `url`, for "From example.org"; `url` itself when it has none.
pub fn host_of(url: &str) -> String {
    url::Url::parse(url).ok().and_then(|u| u.host_str().map(str::to_owned)).unwrap_or_else(|| url.to_owned())
}

/// Where an installed extension came from, which decides how the app words
/// what was checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// A file or a folder the user chose: nobody checked it.
    File,
    /// The app's own list: its files are the ones that list names.
    Heronite,
    /// A list the user added (its address).
    List(String),
    /// A list the user removed since.
    GoneList(String),
    /// A list on this computer (its path): a debug build's copy of the
    /// repository's, or one an environment switch names.
    Local(String),
}

/// A file a list names: where it is, and what it must be.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexFile {
    /// An `https` address.
    pub url: String,
    /// Lowercase hex.
    pub sha256: String,
    /// Bytes.
    pub size: u64,
}

impl IndexFile {
    /// Whether `bytes` are this file: its exact size and SHA-256.
    pub fn matches(&self, bytes: &[u8]) -> bool {
        bytes.len() as u64 == self.size && sha256_hex(bytes) == self.sha256
    }
}

/// `<cache>/<hash>.json`: the last good copy of a list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CachedList {
    /// The list's address, checked on reading: a hash shared by two
    /// addresses never gives one the other's copy.
    pub url: String,
    /// Seconds since 1970 (UTC).
    pub read_at: u64,
    /// The list as it came, to be checked again when read.
    pub body: String,
}

impl CachedList {
    /// When it was read.
    pub fn read_time(&self) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(self.read_at)
    }
}

/// The file the copy of the list at `url` is kept in, under `cache_dir`.
pub fn cache_file_path(cache_dir: &Path, url: &str) -> PathBuf {
    cache_dir.join(format!("{}.json", &sha256_hex(url.as_bytes())[..16]))
}

/// The copy kept of the list at `url`, when there is one for that address.
/// Its `body` is not checked: the caller reads it as strictly as a list
/// that just came.
pub fn read_cached_body(cache_dir: &Path, url: &str) -> Option<CachedList> {
    let text = std::fs::read_to_string(cache_file_path(cache_dir, url)).ok()?;
    let cached: CachedList = serde_json::from_str(&text).ok()?;
    (cached.url == url).then_some(cached)
}

/// Keeps `body` as the copy of the list at `url`, read at `read_at`
/// (written atomically).
pub fn write_cached_body(cache_dir: &Path, url: &str, body: &str, read_at: SystemTime) -> anyhow::Result<()> {
    let secs = read_at.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let cached = CachedList { url: url.to_owned(), read_at: secs, body: body.to_owned() };
    let file = cache_file_path(cache_dir, url);
    std::fs::create_dir_all(cache_dir)?;
    heronite_data::temps::write_atomic(&file, serde_json::to_string(&cached)?.as_bytes(), None)?;
    Ok(())
}

/// Forgets the copy kept of the list at `url`.
pub fn delete_cached_body(cache_dir: &Path, url: &str) {
    let _ = std::fs::remove_file(cache_file_path(cache_dir, url));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_is_an_address_or_a_path() {
        assert_eq!(ListLocation::of(" https://a.org/index.json "), ListLocation::Address("https://a.org/index.json".into()));
        assert_eq!(ListLocation::of("/home/me/index.json"), ListLocation::File("/home/me/index.json".into()));
        #[cfg(unix)]
        assert_eq!(ListLocation::of("file:///home/me/index.json"), ListLocation::File("/home/me/index.json".into()));
        let file = ListLocation::File("/x/index.json".into());
        assert_eq!(ListLocation::of(&file.key()), file);
        assert!(is_local("/x/index.json") && !is_local("https://a.org/index.json"));
        assert_eq!(host_of("https://themes.example.org/index.json"), "themes.example.org");
        assert_eq!(host_of("/x/index.json"), "/x/index.json");
    }

    #[test]
    fn an_index_file_is_camel_case_and_checks_bytes() {
        let file = IndexFile { url: "https://a.org/t.zip".into(), sha256: sha256_hex(b"zip"), size: 3 };
        let json = serde_json::to_value(&file).unwrap();
        assert_eq!(json["sha256"], file.sha256.as_str());
        assert_eq!(serde_json::from_value::<IndexFile>(json).unwrap(), file);
        assert!(file.matches(b"zip"));
        assert!(!file.matches(b"zi"));
        assert!(!file.matches(b"zap"));
    }

    #[test]
    fn the_copy_kept_is_read_back_for_its_own_address_only() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("store_cache/extensions/themes");
        let url = "https://themes.example.org/index.json";
        assert_eq!(read_cached_body(&cache, url), None);
        let at = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        write_cached_body(&cache, url, "{\"index\": 1}", at).unwrap();
        let copy = read_cached_body(&cache, url).unwrap();
        assert_eq!((copy.body.as_str(), copy.read_time()), ("{\"index\": 1}", at));
        let on_disk: serde_json::Value = serde_json::from_slice(&std::fs::read(cache_file_path(&cache, url)).unwrap()).unwrap();
        assert_eq!(on_disk["readAt"], 1_700_000_000);
        // Another address whose copy landed in this file is not this list's.
        std::fs::write(cache_file_path(&cache, url), serde_json::to_string(&CachedList { url: "https://x.org".into(), ..copy }).unwrap())
            .unwrap();
        assert_eq!(read_cached_body(&cache, url), None);
        std::fs::write(cache_file_path(&cache, url), "not json").unwrap();
        assert_eq!(read_cached_body(&cache, url), None);
        delete_cached_body(&cache, url);
        assert!(!cache_file_path(&cache, url).exists());
        assert_eq!(cache_file_path(&cache, url).file_name().unwrap().len(), 21, "16 hex digits and .json");
    }
}
