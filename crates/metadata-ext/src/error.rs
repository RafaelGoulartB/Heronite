//! Why a package cannot be inspected, installed or loaded.

/// A problem with an extension's package or files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtensionError {
    NotAPackage(String),
    TooLarge(String),
    UnexpectedFile(String),
    UnsafePath(String),
    MissingFile(String),
    Manifest(String),
    NewerApi(u32),
    IdTaken(String),
    Script(String),
    NotInstalled(String),
    Io(String),
    /// A file of a list's entry could not be downloaded (no answer, or an
    /// error status); the text says which and why.
    Download(String),
    Checksum(String),
    NotAsListed(String),
    Changed,
}

impl std::fmt::Display for ExtensionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotAPackage(m) => write!(f, "not an extension package: {m}"),
            Self::TooLarge(m) => write!(f, "too large: {m}"),
            Self::UnexpectedFile(m) => write!(f, "unexpected file: {m}"),
            Self::UnsafePath(m) => write!(f, "unsafe path: {m}"),
            Self::MissingFile(m) => write!(f, "missing file: {m}"),
            Self::Manifest(m) => write!(f, "source.toml: {m}"),
            Self::NewerApi(n) => {
                write!(f, "made for a newer Heronite (contract version {n}; this build supports {})", crate::manifest::API_VERSION)
            }
            Self::IdTaken(id) => write!(f, "the id \"{id}\" belongs to a built-in source"),
            Self::Script(m) => write!(f, "source.js: {m}"),
            Self::NotInstalled(id) => write!(f, "no extension \"{id}\" is installed"),
            Self::Io(m) => write!(f, "could not write the extension: {m}"),
            Self::Download(m) => write!(f, "could not download: {m}"),
            Self::Checksum(m) => write!(f, "{m} is not the file the list names (SHA-256 differs)"),
            Self::NotAsListed(m) => write!(f, "not what the list says: {m}"),
            Self::Changed => write!(f, "the package changed after it was shown (SHA-256 differs)"),
        }
    }
}

impl std::error::Error for ExtensionError {}

impl From<heronite_package::ArchiveError> for ExtensionError {
    fn from(e: heronite_package::ArchiveError) -> Self {
        use heronite_package::ArchiveError as A;
        match e {
            A::NotAnArchive(m) => Self::NotAPackage(m),
            A::TooLarge(m) => Self::TooLarge(m),
            A::UnexpectedFile(m) => Self::UnexpectedFile(m),
            A::UnsafePath(m) => Self::UnsafePath(m),
        }
    }
}
