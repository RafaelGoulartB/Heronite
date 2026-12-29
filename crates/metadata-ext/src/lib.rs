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

// Built into this crate's own test program: a separate one would compile the
// library a second time and link again.
#[cfg(test)]
extern crate self as heronite_metadata_ext;
#[cfg(test)]
#[path = "../tests/integration/main.rs"]
mod integration;
