use anyhow::Result;
use serde_json::{json, Value};

use crate::json_store;
use crate::paths::AppPaths;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScreenshotPrefs {
    pub compress_lossless: bool,
}

impl ScreenshotPrefs {
    /// Loads the options; a missing or invalid file gives the defaults.
    pub fn load(paths: &AppPaths) -> Self {
        let value = json_store::read_value(&paths.screenshot_prefs()).unwrap_or(Value::Null);
        Self { compress_lossless: value.get("compressLossless").and_then(Value::as_bool).unwrap_or(false) }
    }

    /// Writes the options atomically, keeping keys this struct does not model.
    pub fn save(&self, paths: &AppPaths) -> Result<()> {
        json_store::update_value(&paths.screenshot_prefs(), |doc| {
            if !doc.is_object() {
                *doc = json!({});
            }
            doc["compressLossless"] = json!(self.compress_lossless);
            Ok(())
        })
    }
}
