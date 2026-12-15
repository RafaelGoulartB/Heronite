//! GOG through the `gogdl` CLI and GOG's web APIs.

pub mod cmd;
pub mod galaxy;
pub mod info;
pub mod installed;
pub mod library;
pub mod ops;
pub mod playtime;
pub mod saves;
pub mod setup;
pub mod updates;
pub mod user;

mod api;
mod disk;
mod gamesdb;
mod lang;
mod moves;
