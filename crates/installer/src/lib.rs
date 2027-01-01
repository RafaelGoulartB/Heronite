pub mod archive;
pub mod check;
pub mod engine;
pub mod exec;
pub mod files;
pub mod finish;
pub mod fsops;
pub mod pc;
pub mod runners;
pub mod script;
pub mod steps;
pub mod tasks;
pub mod text;
pub mod vars;

pub use check::{check, Check, Issue};
pub use engine::{install, stages, Answer, Event, Failure, Host, Job, Outcome, Question, Resume};
pub use script::{parse, read_file, Script};

// Built into this crate's own test program: a separate one would compile the
// library a second time and link again.
#[cfg(test)]
extern crate self as heronite_installer;
#[cfg(test)]
#[path = "../tests/install_flow.rs"]
mod install_flow;
