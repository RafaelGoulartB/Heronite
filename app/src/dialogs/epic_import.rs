use gpui_kit::*;
use heronite_data::json_store;
use heronite_data::DataPaths;
use heronite_i18n::tr;
use serde_json::Value;

use super::store_import::{ImportPicker, ImportSource};

#[derive(Clone, Copy)]
pub struct EpicLibrary;

impl ImportSource for EpicLibrary {
    const ID: &'static str = "epic";
    const CONSOLE_ID: &'static str = "console-epic-import";

    fn row_id(self) -> &'static str {
        "epic"
    }

    fn search_text(self) -> String {
        tr!("Search your Epic games").into()
    }

    fn importable(self, paths: &DataPaths) -> Vec<Value> {
        let doc = json_store::read_value(&paths.legendary_library()).unwrap_or(Value::Null);
        let mut list = doc.get("library").and_then(Value::as_array).cloned().unwrap_or_default();
        list.retain(|g| !g.get("is_installed").and_then(Value::as_bool).unwrap_or(false));
        list
    }
}

pub type EpicImportPicker = ImportPicker<EpicLibrary>;

impl EpicImportPicker {
    pub fn new(data_paths: DataPaths, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::of_source(data_paths, EpicLibrary, window, cx)
    }
}
