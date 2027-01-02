use std::collections::HashMap;
use std::sync::Arc;

use heronite_data::json_store;
use heronite_data::DataPaths;
use heronite_launch::epic_launcher::installs::Sources;
use serde_json::Value;

use super::{GameFlags, Stats};

/// The library file's `GameInfo` of one game.
pub fn library_entry(data_paths: &DataPaths, app_name: &str) -> Option<Value> {
    let doc = json_store::read_value(&data_paths.legendary_library()).ok()?;
    doc.get("library")?.as_array()?.iter().find(|g| g.get("app_name").and_then(Value::as_str) == Some(app_name)).cloned()
}

/// Owned (without DLC) and installed counts from the library file.
pub(super) fn read_stats(data_paths: &DataPaths) -> Stats {
    // The list to read is that of the launcher in use now.
    heronite_launch::epic_launcher::available();
    read_stats_from(data_paths, Sources::detect().as_ref())
}

pub(super) fn read_stats_from(data_paths: &DataPaths, sources: Option<&Sources>) -> Stats {
    let doc = json_store::read_value(&data_paths.legendary_library()).unwrap_or(Value::Null);
    let list = doc.get("library").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let launcher = sources.map(Sources::read);
    let mut stats = Stats { has_epic_journal: sources.is_some_and(|s| s.journal.is_some()), ..Default::default() };
    let mut flags = HashMap::new();
    for g in list {
        if let Some(app) = g.get("app_name").and_then(Value::as_str) {
            let has_dlcs = g.get("dlcList").and_then(Value::as_array).is_some_and(|l| !l.is_empty());
            let third_party = g.get("thirdPartyManagedApp").and_then(Value::as_str).is_some_and(|s| !s.is_empty());
            let folder = g.pointer("/install/install_path").and_then(Value::as_str);
            let epic_install = folder.and_then(|path| launcher.as_ref()?.registration(app, path));
            flags.insert(app.to_string(), GameFlags { has_dlcs, third_party, epic_install });
        }
        let is_dlc = g.pointer("/install/is_dlc").and_then(Value::as_bool).unwrap_or(false);
        if is_dlc {
            continue;
        }
        stats.owned += 1;
        if g.get("is_installed").and_then(Value::as_bool).unwrap_or(false) {
            stats.installed += 1;
        }
    }
    stats.flags = Arc::new(flags);
    stats
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn launcher_adoption_changes_the_menu_without_a_new_game_in_the_catalog() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        let journal = dir.path().join("installations.jsonl");
        let sources = Sources { journal: Some(journal.clone()), ..Default::default() };
        let folder = dir.path().join("Existing");
        std::fs::create_dir(&folder).unwrap();
        let game = json!({"app_name": "Example", "is_installed": true, "install": {"install_path": folder}});
        json_store::write(&paths.legendary_library(), &json!({"library": [game]})).unwrap();
        let entry = json!({"installationId": "1", "artifactId":"Example", "dir": folder, "complete":true, "platform":"Windows"});
        for (data, expected) in
            [(json!({"version":1, "entries": 0}), false), (entry, true), (json!({"installationId":"1", "deleted":true}), false)]
        {
            std::fs::write(&journal, data.to_string()).unwrap();
            let stats = read_stats_from(&paths, Some(&sources));
            assert_eq!((stats.owned, stats.installed), (1, 1));
            assert_eq!(stats.flags["Example"].uninstall_in_epic(), expected);
        }
    }
}
