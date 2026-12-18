//! Metadata sources the community writes: an extension is a folder (shared as a zip of it) with a
//! manifest, `source.toml`, and a script, `source.js`.

pub mod engine;
mod error;
pub mod id_pattern;
pub mod index;
pub mod limits;
pub mod lists;
pub mod manifest;
pub mod net;
pub mod package;
pub mod record;
pub mod service;
pub mod source;
pub mod store;

pub use error::ExtensionError;
pub use limits::Limits;
pub use service::{Approval, ExtensionState, ExtensionsExt, InstallAction, InstallOutcome, InstalledExtension, PackageInfo};
