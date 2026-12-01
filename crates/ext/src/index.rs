//! `extensions/index.json`: a list of general extensions.
//!
//! ```json
//! {
//!   "type": "extensions",
//!   "version": 1,
//!   "name": "Heronite add-ons",
//!   "revoked": [{ "id": "acme-rss", "versions": ["1.0.0"], "reason": "leaks a key" }],
//!   "extensions": [{
//!     "id": "custom-importer", "name": "Custom Importer", "version": "1.0.0", "api": 1,
//!     "author": "Someone", "description": "...", "license": "MIT",
//!     "os": ["linux", "windows"],
//!     "hosts": ["api.example.org"],
//!     "permissionsDigest": "<sha256>",
//!     "riskSummary": { "level": "high", "items": [{ "level": "high", "title": "Reads a folder you choose" }] },
//!     "package": { "url": "https://...", "sha256": "...", "size": 1234 }
//!   }]
//! }
//! ```
//!
//! An entry names its `package` (one `.heronite-ext` zip) or its `files`
//! (path → file, `extension.toml` and the modules), not both. The list is
//! read strictly (`type`, ids, versions, addresses, digests); an entry
//! that is wrong is left out with a warning, so one bad entry does not
//! take the gallery down. `revoked` is the kill switch: a version it names
//! is neither installed nor started.

use std::collections::BTreeMap;

use heronite_package::id::{https_url, is_sha256, valid_id};
use heronite_package::lists::IndexFile;
use heronite_package::net::HostRule;
use heronite_package::revocation::RevokedEntry;
use serde::{Deserialize, Serialize};

use crate::manifest::{Os, API_VERSION, MANIFEST_FILE};
use crate::package::{MAX_ARCHIVE, MAX_SCRIPTS};
use crate::permissions::RiskLevel;
use crate::ExtError;

/// The `type` of a list of general extensions.
pub const INDEX_TYPE: &str = "extensions";
/// The largest list read.
pub const MAX_INDEX_BYTES: u64 = 4 * 1024 * 1024;
const MAX_ENTRIES: usize = 2000;

/// The risk an entry declares, shown before anything is downloaded (the
/// installer shows the manifest's own summary once it has it).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RiskSummary {
    pub level: Option<RiskLevel>,
    #[serde(default)]
    pub items: Vec<RiskSummaryItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RiskSummaryItem {
    pub level: RiskLevel,
    pub title: String,
}

/// Where an entry's files are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntryFiles {
    /// One `.heronite-ext` zip.
    Package(IndexFile),
    /// Each file (path → file).
    Files(BTreeMap<String, IndexFile>),
}

/// One extension of a list, checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexEntry {
    pub id: String,
    pub name: String,
    pub version: semver::Version,
    pub api: u32,
    pub author: String,
    pub description: String,
    pub license: Option<String>,
    pub homepage: Option<String>,
    pub repo: Option<String>,
    /// Empty: every system.
    pub os: Vec<Os>,
    /// Its public hosts, as its manifest writes them.
    pub hosts: Vec<String>,
    /// [`crate::permissions::permissions_digest`] of its manifest.
    pub permissions_digest: String,
    pub risk_summary: RiskSummary,
    pub files: EntryFiles,
}

impl IndexEntry {
    /// Whether this build can run it here: its contract and its systems.
    pub fn runs_here(&self) -> bool {
        self.api <= API_VERSION && (self.os.is_empty() || Os::current().is_some_and(|os| self.os.contains(&os)))
    }
}

/// A list, read and checked.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Index {
    pub name: Option<String>,
    pub entries: Vec<IndexEntry>,
    pub revoked: Vec<RevokedEntry>,
    /// Entries left out, and why.
    pub warnings: Vec<String>,
}

impl Index {
    pub fn get(&self, id: &str) -> Option<&IndexEntry> {
        self.entries.iter().find(|e| e.id == id)
    }

    /// The entry of `revoked` that revokes `version` of `id`.
    pub fn revocation(&self, id: &str, version: &str) -> Option<&RevokedEntry> {
        heronite_package::revocation::revoked(&self.revoked, id, version)
    }
}

#[derive(Deserialize)]
struct RawIndex {
    #[serde(rename = "type")]
    kind: Option<String>,
    #[serde(default)]
    version: Option<u64>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    revoked: Vec<serde_json::Value>,
    #[serde(default)]
    extensions: Vec<serde_json::Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawEntry {
    id: String,
    name: String,
    version: String,
    api: u32,
    author: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    license: Option<String>,
    #[serde(default)]
    homepage: Option<String>,
    #[serde(default)]
    repo: Option<String>,
    #[serde(default)]
    os: Vec<Os>,
    #[serde(default)]
    hosts: Vec<String>,
    #[serde(alias = "permissions_digest")]
    permissions_digest: String,
    #[serde(default, alias = "risk_summary")]
    risk_summary: RiskSummary,
    #[serde(default)]
    package: Option<IndexFile>,
    #[serde(default)]
    files: Option<BTreeMap<String, IndexFile>>,
}

fn invalid(msg: impl Into<String>) -> ExtError {
    ExtError::Index(msg.into())
}

/// Reads a list.
pub fn parse(text: &str) -> Result<Index, ExtError> {
    if text.len() as u64 > MAX_INDEX_BYTES {
        return Err(invalid(format!("larger than {MAX_INDEX_BYTES} bytes")));
    }
    let raw: RawIndex = serde_json::from_str(text).map_err(|e| invalid(format!("not a list: {e}")))?;
    if raw.kind.as_deref() != Some(INDEX_TYPE) {
        return Err(invalid(format!("its type is not \"{INDEX_TYPE}\"")));
    }
    if raw.version.is_some_and(|v| v != 1) {
        return Err(invalid("a list version this build does not read"));
    }
    if raw.extensions.len() > MAX_ENTRIES {
        return Err(invalid(format!("more than {MAX_ENTRIES} entries")));
    }
    let name = raw.name.map(|n| heronite_package::id::one_line(n.trim())).filter(|n| !n.is_empty() && n.chars().count() <= 60);
    let mut warnings = Vec::new();
    let mut revoked = Vec::new();
    for (i, r) in raw.revoked.into_iter().enumerate() {
        match serde_json::from_value::<RevokedEntry>(r) {
            Ok(r) if valid_id(&r.id) => revoked.push(r),
            _ => warnings.push(format!("revoked entry {} is not an id with versions", i + 1)),
        }
    }
    let mut entries: Vec<IndexEntry> = Vec::new();
    for (i, value) in raw.extensions.into_iter().enumerate() {
        let at = value.get("id").and_then(|v| v.as_str()).map_or_else(|| format!("entry {}", i + 1), heronite_package::id::one_line);
        match entry(value) {
            Ok(e) if entries.iter().any(|x| x.id == e.id) => warnings.push(format!("{at}: given twice (the first is kept)")),
            Ok(e) => entries.push(e),
            Err(e) => warnings.push(format!("{at}: {e}")),
        }
    }
    Ok(Index { name, entries, revoked, warnings })
}

fn located(at: &str, file: IndexFile, max: u64) -> Result<IndexFile, String> {
    let url = file.url.trim().to_owned();
    if !https_url(&url) {
        return Err(format!("{at}.url is not an https address"));
    }
    let sha256 = file.sha256.trim().to_ascii_lowercase();
    if !is_sha256(&sha256) {
        return Err(format!("{at}.sha256 is not a SHA-256 in hex"));
    }
    if file.size == 0 || file.size > max {
        return Err(format!("{at} is {} bytes; it may be 1 to {max}", file.size));
    }
    Ok(IndexFile { url, sha256, size: file.size })
}

fn entry(value: serde_json::Value) -> Result<IndexEntry, String> {
    let raw: RawEntry = serde_json::from_value(value).map_err(|e| e.to_string())?;
    let id = raw.id.trim().to_owned();
    if !valid_id(&id) {
        return Err("the id must be 2 to 40 lowercase letters, digits and single dashes".into());
    }
    let text = |field: &str, v: &str, max: usize| -> Result<String, String> {
        let v = v.trim();
        heronite_package::id::check_text(field, v, max, false)?;
        Ok(v.to_owned())
    };
    let version = semver::Version::parse(raw.version.trim()).map_err(|e| format!("version: {e}"))?;
    if raw.api == 0 {
        return Err("api must be 1 or more".into());
    }
    let url_opt = |field: &str, v: Option<String>| -> Result<Option<String>, String> {
        match v.map(|v| v.trim().to_owned()) {
            Some(v) if https_url(&v) => Ok(Some(v)),
            Some(_) => Err(format!("{field} is not an https address")),
            None => Ok(None),
        }
    };
    let digest = raw.permissions_digest.trim().to_ascii_lowercase();
    if !is_sha256(&digest) {
        return Err("permissionsDigest is not a SHA-256 in hex".into());
    }
    if raw.hosts.len() > 16 {
        return Err("hosts lists more than 16 hosts".into());
    }
    let hosts = raw.hosts.iter().map(|h| HostRule::parse(h).map(|r| r.text())).collect::<Result<Vec<_>, _>>()?;
    let mut risk = raw.risk_summary;
    risk.items.truncate(32);
    for item in &mut risk.items {
        item.title = heronite_package::id::one_line(&item.title.chars().take(120).collect::<String>());
    }
    let files = match (raw.package, raw.files) {
        (Some(_), Some(_)) => return Err("package and files: an entry names one of them".into()),
        (Some(p), None) => EntryFiles::Package(located("package", p, MAX_ARCHIVE)?),
        (None, Some(files)) => {
            if !files.contains_key(MANIFEST_FILE) {
                return Err(format!("files.{MANIFEST_FILE} is missing"));
            }
            if files.len() > 64 {
                return Err("files lists more than 64 files".into());
            }
            let mut out = BTreeMap::new();
            for (path, file) in files {
                heronite_ext_runtime::loader::check_path(&path)?;
                let ok = path == MANIFEST_FILE || heronite_ext_runtime::loader::is_module_path(&path);
                if !ok {
                    return Err(format!("files.{path}: only {MANIFEST_FILE} and modules are listed"));
                }
                let max = if path == MANIFEST_FILE { 64 * 1024 } else { MAX_SCRIPTS };
                out.insert(path.clone(), located(&format!("files.{path}"), file, max)?);
            }
            EntryFiles::Files(out)
        }
        (None, None) => return Err("neither package nor files".into()),
    };
    Ok(IndexEntry {
        name: text("name", &raw.name, 40)?,
        version,
        api: raw.api,
        author: text("author", &raw.author, 80)?,
        description: if raw.description.trim().is_empty() { String::new() } else { text("description", &raw.description, 300)? },
        license: raw.license.map(|l| text("license", &l, 64)).transpose()?,
        homepage: url_opt("homepage", raw.homepage)?,
        repo: url_opt("repo", raw.repo)?,
        os: raw.os,
        hosts,
        permissions_digest: digest,
        risk_summary: risk,
        files,
        id,
    })
}

#[cfg(test)]
#[path = "index_tests.rs"]
mod tests;
