use anyhow::Result;
use serde_json::{json, Value};

use crate::json_store;
use crate::paths::AppPaths;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QuickLaunchPrefs {
    pub keyboard_accelerator: String,
    pub pause_while_playing: bool,
}

impl QuickLaunchPrefs {
    pub fn load(paths: &AppPaths) -> Self {
        let value = json_store::read_value(&paths.quick_launch_prefs()).unwrap_or(Value::Null);
        let keyboard_accelerator = value.get("keyboardShortcut").and_then(Value::as_str).map(str::trim).unwrap_or_default().to_string();
        let pause_while_playing = value.get("pauseWhilePlaying").and_then(Value::as_bool).unwrap_or(false);
        Self { keyboard_accelerator, pause_while_playing }
    }

    pub fn save(&self, paths: &AppPaths) -> Result<()> {
        json_store::update_value(&paths.quick_launch_prefs(), |doc| {
            if !doc.is_object() {
                *doc = json!({});
            }
            doc["keyboardShortcut"] = json!(self.keyboard_accelerator);
            doc["pauseWhilePlaying"] = json!(self.pause_while_playing);
            Ok(())
        })
    }
}
