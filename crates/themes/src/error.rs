/// A problem with a theme's package, its files or where it comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThemeError {
    NotAPackage(String),
    TooLarge(String),
    UnexpectedFile(String),
    UnsafePath(String),
    MissingFile(String),
    Manifest(String),
    Layout(String),
    Asset(String),
    NewerApi(u32),
    NeedsConfirmation { installed: String, offered: String },
    NotInstalled(String),
    Io(String),
    Download(String),
    Checksum(String),
    NotAsListed(String),
    Changed,
}

impl std::fmt::Display for ThemeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotAPackage(m) => write!(f, "not a theme package: {m}"),
            Self::TooLarge(m) => write!(f, "too large: {m}"),
            Self::UnexpectedFile(m) => write!(f, "unexpected file: {m}"),
            Self::UnsafePath(m) => write!(f, "unsafe path: {m}"),
            Self::MissingFile(m) => write!(f, "missing file: {m}"),
            Self::Manifest(m) => write!(f, "theme.toml: {m}"),
            Self::Layout(m) => write!(f, "layout: {m}"),
            Self::Asset(m) => write!(f, "{m}"),
            Self::NewerApi(n) => {
                write!(f, "made for a newer Heronite (theme contract {n}; this build supports {})", crate::manifest::API_VERSION)
            }
            Self::NeedsConfirmation { installed, offered } => {
                write!(f, "version {installed} is installed; installing {offered} needs confirming")
            }
            Self::NotInstalled(id) => write!(f, "no theme \"{id}\" is installed"),
            Self::Io(m) => write!(f, "could not read or write the theme: {m}"),
            Self::Download(m) => write!(f, "could not download: {m}"),
            Self::Checksum(m) => write!(f, "{m} is not the file the list names (SHA-256 or size differs)"),
            Self::NotAsListed(m) => write!(f, "not what the list says: {m}"),
            Self::Changed => write!(f, "the package changed after it was shown (SHA-256 differs)"),
        }
    }
}

impl std::error::Error for ThemeError {}

impl From<heronite_package::ArchiveError> for ThemeError {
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

impl From<std::io::Error> for ThemeError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e.to_string())
    }
}
