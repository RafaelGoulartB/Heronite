//! Mods of the Collection's games (`docs/MODS.md`): each mod in a folder of
//! its own, the load order in `mods.json`.

pub mod apply;
mod bethesda_ini;
pub mod catalog;
pub mod conflicts;
#[cfg(not(windows))]
pub mod deploy;
pub mod deployment;
pub mod download;
mod file_swap;
pub mod fluffy;
pub mod fomod;
mod fsutil;
pub mod games;
pub mod http;
pub mod install;
pub mod journal_deploy;
pub mod layers;
pub mod layout;
pub mod links;
pub mod loaders;
pub mod loadout;
pub mod model;
pub mod nexus;
pub mod order;
pub mod overwrite;
pub mod paths;
pub mod plugins;
pub use install::providers;
pub mod store;
pub mod support;
pub mod thunderstore;
pub mod tool;

pub use model::*;
pub use paths::{GameDirs, ModsRoot};
