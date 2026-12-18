pub mod catalog;
pub mod manifest;
pub mod restore;
pub mod run;
pub mod snapshot;
pub mod usage;

pub use catalog::{Left, Part, Side};
pub use manifest::{Manifest, Reason, Summary};
pub use snapshot::Info;

use heronite_i18n::tr;

/// Failures the settings page explains in words of its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    InsideData,
    NoData,
    NotAFolder,
    FolderMissing,
    Damaged(String),
    TooNew,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::InsideData => write!(f, "Backup folder cannot be inside the data folder"),
            Error::NoData => write!(f, "Data folder was not found"),
            Error::NotAFolder => write!(f, "Backup path is not a folder"),
            Error::FolderMissing => write!(f, "Backup folder was not found"),
            Error::Damaged(file) => write!(f, "This backup is damaged ({file})"),
            Error::TooNew => write!(f, "This backup was made by a newer version of Heronite"),
        }
    }
}

impl std::error::Error for Error {}

impl Error {
    pub fn localized(&self) -> String {
        match self {
            Error::InsideData => tr!("Backup folder cannot be inside the data folder").into(),
            Error::NoData => tr!("Data folder was not found").into(),
            Error::NotAFolder => tr!("Backup path is not a folder").into(),
            Error::FolderMissing => tr!("Backup folder was not found. Is its drive connected?").into(),
            Error::Damaged(file) => tr!("This backup is damaged ({file})", file),
            Error::TooNew => tr!("This backup was made by a newer version of Heronite").into(),
        }
    }
}

/// The text to show for an error of this crate.
pub fn describe(e: &anyhow::Error) -> String {
    match e.downcast_ref::<Error>() {
        Some(own) => own.localized(),
        None => format!("{e:#}"),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    pub(crate) fn serial() -> std::sync::MutexGuard<'static, ()> {
        static L: std::sync::Mutex<()> = std::sync::Mutex::new(());
        L.lock().unwrap_or_else(|e| e.into_inner())
    }
}
