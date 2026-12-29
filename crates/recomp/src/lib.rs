//! Native console recompilation catalog, installation, and updates (all operations block).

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
