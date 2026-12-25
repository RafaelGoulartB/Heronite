//! Types shared by the save location resolver and the backup store.

pub mod game;
pub mod manifest;

pub use game::GameRef;
pub use manifest::{FileConstraint, FileEntry, GameEntry, Manifest, ManifestError, RegistryConstraint, RegistryEntry};
