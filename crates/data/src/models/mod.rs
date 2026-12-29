//! Typed views of the JSON files in the data folder.

pub mod lenient;
mod overlay;
mod settings;
mod stores;
mod supported_language;

pub use overlay::*;
pub use settings::*;
pub use stores::*;
pub use supported_language::*;

use serde_json::{Map, Value};

pub type Extra = Map<String, Value>;
