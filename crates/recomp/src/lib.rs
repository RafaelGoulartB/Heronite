//! Recomps: console games rebuilt to run natively on a PC, published by their developers on
//! GitHub and listed by community catalogues.
//!
//! [`catalog`] reads the catalogues ([`Source`]) into one list, [`install()`] downloads a build,
//! checks it and adds it to the library as a local game, and [`updates`] compares what is
//! [`installed`] with the list. [`import`] brings in the ones other launchers installed. None of it holds or downloads game files: a recomp asks its player
//! for their own copy of the game.
//!
//! Everything here blocks: run it off the UI thread.

pub mod catalog;
mod files;
pub mod import;
mod install;
pub mod installed;
mod program;
mod release;
pub mod updates;

pub use catalog::consoles::{console_name, console_short};
pub use catalog::{Build, Catalog, File, Os, Recomp, Ref, Source};
pub use install::{install, remove, Outcome};
pub use installed::{Brought, Installed};

pub use heronite_emulation::install::{InstallError, Progress};
