//! Why a theme cannot be inspected, installed, loaded or fetched. The
//! interface words each case; the text is detail for the theme's author.

/// A problem with a theme's package, its files or where it comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThemeError {
    /// Neither a folder nor a zip, or it cannot be read.
    NotAPackage(String),
    /// A file, or the whole package, is over its size limit.
    TooLarge(String),
    /// A file a theme may not have (another name or kind, a link).
    UnexpectedFile(String),
    /// A path that leaves the package (`..`, an absolute path), or that a
    /// system cannot hold.
    UnsafePath(String),
    /// A file the theme needs is missing (`theme.toml`, one it names).
    MissingFile(String),
    /// `theme.toml` is wrong; the text says where.
    Manifest(String),
    /// A layout is wrong: the file and where in it.
    Layout(String),
    /// A picture, an icon or a font is not one a theme may use.
    Asset(String),
    /// Written for a newer theme contract than this build speaks.
    NewerApi(u32),
    /// Installing the same or an older version needs the user to confirm.
    NeedsConfirmation { installed: String, offered: String },
    /// No theme with this id is installed.
    NotInstalled(String),
    /// Reading or writing the data folder failed.
    Io(String),
    /// A file of a list's entry could not be downloaded; the text says
    /// which and why.
    Download(String),
    /// A downloaded file is not the one its list names (SHA-256 or size).
    Checksum(String),
    /// The package is not what its list's entry says.
    NotAsListed(String),
    /// The package found when installing is not the one shown (its SHA-256
    /// differs): the file changed in between.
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
