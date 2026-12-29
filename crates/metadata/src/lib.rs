//! Collection metadata and artwork backend.

pub mod art;
pub mod confidence;
pub mod covers;
pub mod edit;
pub mod ext_art;
mod gamedb;
pub mod hltb;
pub mod http;
pub mod igdb;
pub mod images;
pub mod job;
pub mod launchbox;
pub mod libretro;
pub mod lutris;
pub mod merge;
pub mod picture_size;
pub mod platforms;
pub mod protondb;
pub mod providers;
pub mod record;
pub mod remove;
pub mod review;
pub mod rom_names;
pub mod service;
pub mod sources;
pub mod steam;
pub mod steam_capsules;
pub mod steam_name;
pub mod steam_tags;
pub mod store;
pub mod store_media;
pub mod types;
pub mod util;
pub mod web_images;

pub use http::{Endpoints, Http};
pub use job::*;
pub use providers::{PlayniteGame, PlayniteSource};
pub use record::SourceMatch;
pub use review::{MatchChoice, MatchPick, ReviewEntry, ReviewItem, ReviewReason};
pub use service::MetadataService;
pub use sources::{MetadataSource, SourceContext, SourceDescriptor, SourceGame, SourceKind, SourceRegistry};
pub use types::*;

// Built into this crate's own test program: a separate one would compile the
// library a second time and link again.
#[cfg(test)]
extern crate self as heronite_metadata;
#[cfg(test)]
#[path = "../tests/integration/main.rs"]
mod integration;
