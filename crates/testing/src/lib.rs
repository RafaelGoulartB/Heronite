//! Helpers for the other crates' tests, and the pinned features that let all
//! of them share one build of each dependency (`scripts/test-features.py`).

mod alone;
pub mod fake_steam;
mod fake_tool;

pub use alone::alone;
pub use fake_tool::{fake_tool_program, FakeTool, Reply};
