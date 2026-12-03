//! itch.io through butler, itch's own command-line tool (the one the itch
//! app runs). Everything here is blocking: call it from worker threads.
//!
//! * [`butler`]: downloading butler and talking to `butler daemon`
//!   (JSON-RPC over a local TCP connection), with butler's database in
//!   `itch_config/butler.db`.
//! * [`db`]: what that database holds, read without butler: the signed-in
//!   account, the games it owns and the installed ones (caves) with the
//!   program butler found in each.
//! * [`user`]: signing in with an API key and out.
//! * [`library`]: `store_cache/itch_library.json`, the games the Collection
//!   shows.
//! * [`ops`]: install and update (as a download queue job), the update
//!   check and uninstall.
//!
//! butler writes its database itself; nothing here writes to it.

pub mod butler;
pub mod db;
pub mod library;
pub mod ops;
pub mod user;
