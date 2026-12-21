//! The user's MangoHud: its settings file (Settings → MangoHud edits the one MangoHud reads for
//! every game) and getting MangoHud installed.

pub mod check;
pub mod conf;
pub mod install;
pub mod params;
pub mod steam;

pub use conf::{user_config_path, Conf};
