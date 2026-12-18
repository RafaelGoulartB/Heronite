//! Typed views of the JSON files in the data folder.

pub mod lenient;
mod overlay;
mod settings;
mod stores;

pub use overlay::*;
pub use settings::*;
pub use stores::*;

use serde_json::{Map, Value};

pub type Extra = Map<String, Value>;
