//! Why something about a general extension failed.

use std::time::Duration;

/// A problem with a general extension: its package, its manifest, where it
/// is installed, a list, or its process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtError {
    Manifest(String),
    NewerApi(u32),
    Package(String),
    Permission(String),
    Store(String),
    NotInstalled(String),
    Index(String),
    Download(String),
    Checksum(String),
    NotAsListed(String),
    Revoked { id: String, version: String, reason: String },
    Runtime(String),
    Script(String),
    Stuck(String),
    Memory(String),
    Stopped(String),
    Backoff(Duration),
    Hui(String),
    Quota(String),
    Io(String),
}

impl std::fmt::Display for ExtError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Manifest(m) => write!(f, "extension.toml: {m}"),
            Self::NewerApi(n) => {
                write!(f, "made for a newer Heronite (contract version {n}; this build supports {})", crate::manifest::API_VERSION)
            }
            Self::Package(m) => write!(f, "package: {m}"),
            Self::Permission(m) => write!(f, "permission: {m}"),
            Self::Store(m) => write!(f, "installed extensions: {m}"),
            Self::NotInstalled(id) => write!(f, "no extension \"{id}\" is installed"),
            Self::Index(m) => write!(f, "extension list: {m}"),
            Self::Download(m) => write!(f, "could not download: {m}"),
            Self::Checksum(m) => write!(f, "{m} is not the file the list names (size or SHA-256 differs)"),
            Self::NotAsListed(m) => write!(f, "not what the list says: {m}"),
            Self::Revoked { id, version, reason } if reason.is_empty() => write!(f, "{id} {version} was revoked by its list"),
            Self::Revoked { id, version, reason } => write!(f, "{id} {version} was revoked by its list: {reason}"),
            Self::Runtime(m) => write!(f, "extension process: {m}"),
            Self::Script(m) => write!(f, "script: {m}"),
            Self::Stuck(m) => write!(f, "stopped answering and was killed: {m}"),
            Self::Memory(m) => write!(f, "used too much memory and was killed: {m}"),
            Self::Stopped(m) => write!(f, "stopped after failing too often: {m}"),
            Self::Backoff(d) => write!(f, "failed lately; tried again in {} s", d.as_secs().max(1)),
            Self::Hui(m) => write!(f, "hui: {m}"),
            Self::Quota(m) => write!(f, "quota exceeded: {m}"),
            Self::Io(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for ExtError {}

impl From<heronite_package::ArchiveError> for ExtError {
    fn from(e: heronite_package::ArchiveError) -> Self {
        Self::Package(e.to_string())
    }
}

impl From<std::io::Error> for ExtError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e.to_string())
    }
}
