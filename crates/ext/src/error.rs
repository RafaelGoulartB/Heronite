//! Why something about a general extension failed. The interface words
//! each case; the text is detail for the author (and the log).

use std::time::Duration;

/// A problem with a general extension: its package, its manifest, where it
/// is installed, a list, or its process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtError {
    /// `extension.toml` is wrong; the text says where.
    Manifest(String),
    /// It is written for a newer contract than this build speaks.
    NewerApi(u32),
    /// The package (folder or `.heronite-ext` zip) cannot be read, has a
    /// file it may not have, a path that leaves it, or is too large.
    Package(String),
    /// It asks for something it may not, or a grant is not what it says.
    Permission(String),
    /// Writing or reading the installed extensions failed, or an installed
    /// one is not what was installed.
    Store(String),
    /// No extension with this id is installed (or registered).
    NotInstalled(String),
    /// A list (`extensions/index.json`) cannot be read or is wrong.
    Index(String),
    /// A file of a list's entry could not be downloaded.
    Download(String),
    /// A downloaded file is not the one its list names (size or SHA-256).
    Checksum(String),
    /// The package is not what its list's entry says.
    NotAsListed(String),
    /// A list revoked this version of the extension: it is neither
    /// installed nor started.
    Revoked {
        id: String,
        version: String,
        reason: String,
    },
    /// Its process could not start, ended, or a request did not finish in
    /// time.
    Runtime(String),
    /// Its script threw, or went over its turn budget.
    Script(String),
    /// Its process stopped answering (no heartbeat after its turn budget
    /// and the grace) and was killed.
    Stuck(String),
    /// Its process used more memory than it may and was killed.
    Memory(String),
    /// It failed too often in a row and is stopped until the user enables
    /// it again; the text is the last failure.
    Stopped(String),
    /// It failed lately and is not started again before this much time.
    Backoff(Duration),
    /// A HUI declarative surface document failed validation.
    Hui(String),
    /// An extension exceeded its storage or data quota.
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
