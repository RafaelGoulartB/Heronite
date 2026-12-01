//! Lists of general extensions: reading one ([`read_list`], with its last
//! good copy kept so the gallery opens offline), what installed extensions
//! a list offers a newer version of ([`updates`], with whether the update
//! asks for other permissions before anything is downloaded), which
//! installed ones a list revoked ([`revocations`]), and downloading an
//! entry ([`download`]), every file checked against the list.
//!
//! The network is the caller's ([`ListFetcher`]), so tests and the app's
//! own client plug in; a list on this computer
//! ([`ListLocation::File`]) is read without it, its entries' files from
//! beside it (`<id>.heronite-ext`, or the folder `<id>/`).
//!
//! Everything is blocking: call it from a worker thread.

use std::path::Path;
use std::time::SystemTime;

use heronite_package::lists::{read_cached_body, write_cached_body, IndexFile, ListLocation};
use heronite_package::revocation::RevokedEntry;

use crate::index::{self, EntryFiles, Index, IndexEntry, MAX_INDEX_BYTES};
use crate::package::{self, ExtPackage, PACKAGE_EXTENSION};
use crate::permissions::permissions_digest;
use crate::store::InstallOrigin;
use crate::ExtError;

/// Heronite's own list of general extensions.
pub const HERONITE_LIST: &str = "https://raw.githubusercontent.com/RafaelGoulartB/heronite-addons/main/extensions/index.json";

/// Fetches an address: its body, at most `max_bytes`, or why not.
pub trait ListFetcher {
    fn fetch(&self, url: &str, max_bytes: u64) -> Result<Vec<u8>, String>;
}

impl<F: Fn(&str, u64) -> Result<Vec<u8>, String>> ListFetcher for F {
    fn fetch(&self, url: &str, max_bytes: u64) -> Result<Vec<u8>, String> {
        self(url, max_bytes)
    }
}

/// A list as read now, or as last kept.
#[derive(Debug, Clone)]
pub struct ListCopy {
    /// [`ListLocation::key`].
    pub key: String,
    pub index: Option<Index>,
    /// When the copy was read.
    pub read_at: Option<SystemTime>,
    /// Read from the copy kept offline (the list could not be read now).
    pub from_cache: bool,
    /// Why the list could not be read now.
    pub error: Option<String>,
}

/// Reads the list at `location`. An address is fetched with `fetcher`; its
/// good copy is kept in `cache_dir`, and read back when the list cannot be
/// fetched now. A file is read as it is.
pub fn read_list(fetcher: &dyn ListFetcher, cache_dir: &Path, location: &ListLocation) -> ListCopy {
    let key = location.key();
    match location {
        ListLocation::File(path) => {
            let read = std::fs::read(path).map_err(|e| e.to_string()).and_then(|bytes| {
                if bytes.len() as u64 > MAX_INDEX_BYTES {
                    return Err(format!("larger than {MAX_INDEX_BYTES} bytes"));
                }
                index::parse(&String::from_utf8_lossy(&bytes)).map_err(|e| e.to_string())
            });
            match read {
                Ok(index) => ListCopy { key, index: Some(index), read_at: Some(SystemTime::now()), from_cache: false, error: None },
                Err(e) => ListCopy { key, index: None, read_at: None, from_cache: false, error: Some(e) },
            }
        }
        ListLocation::Address(url) => {
            let now = (|| {
                if !heronite_package::id::https_url(url) {
                    return Err("not an https address".to_owned());
                }
                let bytes = fetcher.fetch(url, MAX_INDEX_BYTES)?;
                if bytes.len() as u64 > MAX_INDEX_BYTES {
                    return Err(format!("larger than {MAX_INDEX_BYTES} bytes"));
                }
                let body = String::from_utf8(bytes).map_err(|_| "not UTF-8 text".to_owned())?;
                let index = index::parse(&body).map_err(|e| e.to_string())?;
                Ok((body, index))
            })();
            match now {
                Ok((body, index)) => {
                    let read_at = SystemTime::now();
                    if let Err(e) = write_cached_body(cache_dir, url, &body, read_at) {
                        log::warn!("extensions: could not keep a copy of {}: {e}", heronite_package::net::shown(url));
                    }
                    ListCopy { key, index: Some(index), read_at: Some(read_at), from_cache: false, error: None }
                }
                Err(e) => {
                    let cached = read_cached_body(cache_dir, url).and_then(|c| index::parse(&c.body).ok().map(|i| (i, c.read_time())));
                    match cached {
                        Some((index, at)) => ListCopy { key, index: Some(index), read_at: Some(at), from_cache: true, error: Some(e) },
                        None => ListCopy { key, index: None, read_at: None, from_cache: false, error: Some(e) },
                    }
                }
            }
        }
    }
}

/// Where an extension installed from the list at `location` is said to have
/// come from ([`InstallRecord::origin`](crate::store::InstallRecord)): a list
/// on this computer is [`InstallOrigin::Local`] (its path), Heronite's own is
/// [`InstallOrigin::Heronite`], any other address [`InstallOrigin::List`].
pub fn install_origin(location: &ListLocation) -> InstallOrigin {
    match location {
        ListLocation::File(path) => InstallOrigin::Local(path.display().to_string()),
        ListLocation::Address(url) if url == HERONITE_LIST => InstallOrigin::Heronite,
        ListLocation::Address(url) => InstallOrigin::List(url.clone()),
    }
}

/// An installed extension, as the update check needs it.
#[derive(Debug, Clone)]
pub struct InstalledVersion {
    pub id: String,
    pub version: semver::Version,
    /// The list it came from ([`ListLocation::key`]); `None` for a file.
    pub list: Option<String>,
    /// [`permissions_digest`] of what the user approved.
    pub permissions_digest: String,
}

/// A newer version a list offers.
#[derive(Debug, Clone)]
pub struct Available {
    pub id: String,
    pub list: String,
    pub current: semver::Version,
    pub entry: IndexEntry,
    /// The entry's permissions are not the ones approved: the update waits
    /// for the user (shown before anything is downloaded).
    pub permissions_changed: bool,
}

/// The installed extensions the list they came from offers in a newer
/// version that runs here and is not revoked.
pub fn updates(copies: &[ListCopy], installed: &[InstalledVersion]) -> Vec<Available> {
    let mut out = Vec::new();
    for ext in installed {
        let Some(list) = &ext.list else { continue };
        let Some(index) = copies.iter().find(|c| &c.key == list).and_then(|c| c.index.as_ref()) else { continue };
        let Some(entry) = index.get(&ext.id) else { continue };
        if entry.version <= ext.version || !entry.runs_here() || index.revocation(&entry.id, &entry.version.to_string()).is_some() {
            continue;
        }
        out.push(Available {
            id: ext.id.clone(),
            list: list.clone(),
            current: ext.version.clone(),
            permissions_changed: entry.permissions_digest != ext.permissions_digest,
            entry: entry.clone(),
        });
    }
    out
}

/// Every list's `revoked` entries together.
pub fn all_revoked(copies: &[ListCopy]) -> Vec<RevokedEntry> {
    copies.iter().filter_map(|c| c.index.as_ref()).flat_map(|i| i.revoked.iter().cloned()).collect()
}

/// The installed extensions (id, version) some list revokes, with the
/// entry that does.
pub fn revocations(copies: &[ListCopy], installed: &[(String, String)]) -> Vec<(String, RevokedEntry)> {
    let all = all_revoked(copies);
    installed
        .iter()
        .filter_map(|(id, version)| heronite_package::revocation::revoked(&all, id, version).map(|r| (id.clone(), r.clone())))
        .collect()
}

/// What differs between `file` (what the list says) and `bytes` (what came).
fn checksum_detail(name: &str, file: &IndexFile, bytes: &[u8]) -> String {
    let got = heronite_package::id::sha256_hex(bytes);
    let short = |h: &str| h.chars().take(12).collect::<String>();
    let mut why = Vec::new();
    if bytes.len() as u64 != file.size {
        why.push(format!("the list says {} bytes, it has {}", file.size, bytes.len()));
    }
    if got != file.sha256 {
        why.push(format!("the list says SHA-256 {}…, it is {}…", short(&file.sha256), short(&got)));
    }
    format!("{name} ({})", why.join("; "))
}

fn fetch_checked(fetcher: &dyn ListFetcher, file: &IndexFile, name: &str) -> Result<Vec<u8>, ExtError> {
    let bytes = fetcher.fetch(&file.url, file.size).map_err(|e| ExtError::Download(format!("{name}: {e}")))?;
    if !file.matches(&bytes) {
        return Err(ExtError::Checksum(checksum_detail(name, file, &bytes)));
    }
    Ok(bytes)
}

/// Downloads `entry` of the list at `location` and checks it: every file's
/// size and SHA-256 against the list, then the package as any other, then
/// that it is the extension the entry describes (its id, version and
/// permissions digest). A list on this computer gives its files from
/// beside it.
pub fn download(fetcher: &dyn ListFetcher, location: &ListLocation, entry: &IndexEntry) -> Result<ExtPackage, ExtError> {
    let pkg = match location {
        ListLocation::File(index_path) => {
            let dir = index_path.parent().unwrap_or(Path::new("."));
            let zip = dir.join(format!("{}.{PACKAGE_EXTENSION}", entry.id));
            if zip.is_file() {
                let bytes = std::fs::read(&zip)?;
                if let EntryFiles::Package(file) = &entry.files {
                    if !file.matches(&bytes) {
                        return Err(ExtError::Checksum(checksum_detail(&zip.display().to_string(), file, &bytes)));
                    }
                }
                package::read_zip(&bytes)?
            } else {
                package::read(&dir.join(&entry.id))?
            }
        }
        ListLocation::Address(_) => match &entry.files {
            EntryFiles::Package(file) => package::read_zip(&fetch_checked(fetcher, file, &format!("{}.{PACKAGE_EXTENSION}", entry.id))?)?,
            EntryFiles::Files(files) => {
                let mut got = Vec::new();
                for (path, file) in files {
                    got.push((path.clone(), fetch_checked(fetcher, file, path)?));
                }
                package::from_files(got, None)?
            }
        },
    };
    let m = &pkg.manifest;
    if m.id != entry.id {
        return Err(ExtError::NotAsListed(format!("its id is {}, not {}", m.id, entry.id)));
    }
    if m.version != entry.version {
        return Err(ExtError::NotAsListed(format!("its version is {}, not {}", m.version, entry.version)));
    }
    let digest = permissions_digest(m);
    if digest != entry.permissions_digest {
        return Err(ExtError::NotAsListed(format!(
            "its permissions are not the ones the list shows (the list's digest is {}…, the package's {}…)",
            entry.permissions_digest.chars().take(12).collect::<String>(),
            digest.chars().take(12).collect::<String>()
        )));
    }
    let hosts: Vec<String> = m.permissions.network.hosts.iter().map(|h| h.text()).collect();
    if let Some(extra) = hosts.iter().find(|h| !entry.hosts.contains(h)) {
        return Err(ExtError::NotAsListed(format!(
            "it connects to {extra}, which the list does not show (the list shows: {})",
            if entry.hosts.is_empty() { "no hosts".to_owned() } else { entry.hosts.join(", ") }
        )));
    }
    Ok(pkg)
}

#[cfg(test)]
#[path = "lists_tests.rs"]
mod tests;
