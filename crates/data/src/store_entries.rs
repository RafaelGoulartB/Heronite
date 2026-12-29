//! The Collection entries (sideload library and metadata) of the games a store client starts.

use std::collections::{BTreeSet, HashSet};
use std::path::Path;

use anyhow::Result;
use serde_json::{json, Map, Value};

use crate::json_store;
use crate::models::{GameInfo, InstallInfo, LocalMetaFile};
use crate::paths::DataPaths;

/// The sideload entry of a Windows game its client starts.
pub fn windows_entry(app: &str, title: &str, installed: bool, folder: Option<&Path>) -> GameInfo {
    let mut info = GameInfo {
        runner: "sideload".into(),
        app_name: app.to_string(),
        title: title.to_string(),
        is_installed: installed,
        is_linux_native: Some(false),
        install: InstallInfo {
            executable: Some(String::new()),
            platform: Some("windows".into()),
            install_path: folder.map(|f| f.to_string_lossy().into_owned()),
            is_dlc: Some(false),
            ..Default::default()
        },
        ..Default::default()
    };
    info.rest.insert("canRunOffline".into(), Value::Bool(true));
    info
}

/// Sets on an existing sideload entry what the client may have changed.
fn refresh(entry: &mut Map<String, Value>, fresh: &GameInfo) {
    entry.insert("title".into(), json!(fresh.title));
    entry.insert("is_installed".into(), json!(true));
    entry.insert("is_linux_native".into(), json!(false));
    let install = entry.entry("install").or_insert_with(|| json!({}));
    json_store::object_mut(install);
    // A folder the client no longer names (a drive that is not mounted) is
    // kept, for the games that start from it.
    if let Some(path) = &fresh.install.install_path {
        install["install_path"] = json!(path);
    }
    install["platform"] = json!("windows");
    install["executable"] = json!("");
}

/// Writes the installed games `fresh` to the sideload library and marks as
/// not installed the ones of `ours` that are not in it and that `gone` names.
/// Returns how many were added; `changed` gets the entries that were there
/// already and changed.
pub fn sync<T>(
    paths: &DataPaths,
    fresh: &[(GameInfo, T)],
    ours: &HashSet<String>,
    gone: impl Fn(&str) -> bool,
    changed: &mut BTreeSet<String>,
) -> Result<usize> {
    let mut added = 0;
    // A client without games has nothing to put in the file (or to take out).
    let nothing = fresh.is_empty() && ours.is_empty();
    json_store::update_value_if_changed(&paths.sideload_library(), |doc| {
        if nothing {
            return Ok(());
        }
        let list = json_store::list_mut(doc, "games");
        let mut seen = HashSet::new();
        for item in list.iter_mut() {
            let Some(obj) = item.as_object_mut() else { continue };
            let Some(app) = obj.get("app_name").and_then(Value::as_str).map(str::to_owned) else { continue };
            if let Some((info, _)) = fresh.iter().find(|(i, _)| i.app_name == app) {
                seen.insert(app.clone());
                let before = obj.clone();
                refresh(obj, info);
                if *obj != before {
                    changed.insert(app);
                }
            } else if ours.contains(&app) && gone(&app) && obj.get("is_installed") != Some(&json!(false)) {
                obj.insert("is_installed".into(), json!(false));
                changed.insert(app);
            }
        }
        for (info, _) in fresh.iter().filter(|(i, _)| !seen.contains(&i.app_name)) {
            list.push(serde_json::to_value(info)?);
            added += 1;
            changed.remove(&info.app_name);
        }
        Ok(())
    })?;
    Ok(added)
}

/// Takes every entry whose metadata names `source` out of the Collection
/// (their play time, sessions and journal stay in their own files and are
/// there again if they come back). How many were removed.
pub fn remove_source(paths: &DataPaths, source: &str) -> Result<usize> {
    let mut gone = HashSet::new();
    json_store::update::<LocalMetaFile, _>(&paths.local_meta(), |file| {
        file.games.retain(|app, m| {
            let ours = m.source == source;
            if ours {
                gone.insert(app.clone());
            }
            !ours
        });
        Ok(())
    })?;
    if gone.is_empty() {
        return Ok(0);
    }
    json_store::update_value(&paths.sideload_library(), |doc| {
        if let Some(list) = doc.get_mut("games").and_then(Value::as_array_mut) {
            list.retain(|g| !g.get("app_name").and_then(Value::as_str).is_some_and(|a| gone.contains(a)));
        }
        Ok(())
    })?;
    Ok(gone.len())
}
