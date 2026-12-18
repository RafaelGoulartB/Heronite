pub mod api;
pub mod entry;
pub mod install;
pub mod prefs;
pub mod sync;

pub use api::{Client, Dialect, Error};
pub use entry::Entry;
pub use sync::{sync, Report};

#[cfg(test)]
mod tests;
