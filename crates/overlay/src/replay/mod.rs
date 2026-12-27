//! The replay buffer: while a game launched by the app runs,
//! gpu-screen-recorder keeps its last seconds in memory and saves them when
//! asked (Guide + X, the panel).

pub mod info;
// A Unix socket.
#[cfg(target_os = "linux")]
pub mod ipc;
pub mod plan;
pub mod recorder;
mod routes;
pub mod target;
pub mod trim;

pub use info::{Info, Screen, MIN_VERSION};
pub use plan::{estimate, Encoding, Estimate, Plan};
pub use recorder::{Program, Recorder, State};
