//! Discover the active save folder locally. Even a failed sync-saves invocation can
//! change the cached folder or delete the originals before returning a result.

mod location;
mod manifest;
mod pack;
mod storage;

use std::path::Path;

use anyhow::{anyhow, ensure, Context, Result};
use heronite_data::{json_store, DataPaths};
use heronite_i18n::tr;
use heronite_launch::cloud::{self, Game, Outcome, Request};
use heronite_launch::settings::{load_game_settings, GlobalSettings};
use heronite_launch::SystemProbe;
use serde_json::Value;

pub use location::{detect_path, launch_path, DETECTED_PATH};

const LIMIT: std::time::Duration = std::time::Duration::from_secs(45);

struct Filters {
    include: Vec<glob::Pattern>,
    exclude: Vec<glob::Pattern>,
}

impl Filters {
    fn parse(attrs: &Value) -> Result<Self> {
        let patterns = |name: &str| -> Result<Vec<glob::Pattern>> {
            let Some(attr) = attrs.get(name) else { return Ok(Vec::new()) };
            let value = attr["value"].as_str().context("Invalid Epic save filter")?;
            value
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| Ok(glob::Pattern::new(&s.replace('\\', "/").to_lowercase())?))
                .collect()
        };
        Ok(Self { include: patterns("CloudIncludeList")?, exclude: patterns("CloudExcludeList")? })
    }

    // Legendary's SaveGameHelper accepts a directory prefix, a literal suffix, or a wildcard.
    fn accepts(&self, path: &str) -> bool {
        // Epic's Windows games use these same filters on NTFS and under Wine.
        let path = path.to_lowercase();
        let matches = |pattern: &glob::Pattern| {
            let text = pattern.as_str();
            (text.ends_with('/') && path.starts_with(text)) || path.ends_with(text) || pattern.matches(&path)
        };
        if path.ends_with('/') {
            // Do not prune the parents of a matching file just because the include list
            // contains file patterns. Only a directory exclusion can prune a subtree.
            return !self.exclude.iter().any(|p| p.as_str().ends_with('/') && path.starts_with(p.as_str()));
        }
        (self.include.is_empty() || self.include.iter().any(matches)) && !self.exclude.iter().any(matches)
    }
}

fn metadata(paths: &DataPaths, app: &str) -> Result<Value> {
    let doc = json_store::read_value(&crate::library::metadata_dir(paths).join(format!("{app}.json")))?;
    let attrs = &doc["metadata"]["customAttributes"];
    ensure!(attrs["CloudSaveFolder"]["value"].as_str().is_some_and(|s| !s.is_empty()), tr!("This game has no cloud saves"));
    Ok(attrs.clone())
}

pub fn sync(paths: &DataPaths, app: &str, path: &str, request: &Request) -> Result<Outcome> {
    ensure!(cloud::valid_component(app) && !app.starts_with('-'), "Invalid Epic game id");
    ensure!(!path.trim().is_empty(), tr!("No path provided."));
    let attrs = metadata(paths, app)?;
    let filters = Filters::parse(&attrs)?;
    let settings = load_game_settings(paths, app, &GlobalSettings::load(paths), &SystemProbe);
    let root = Path::new(path);
    location::check_prefix(root, &settings)?;
    let account = crate::user::read_user_info(paths).ok_or_else(|| anyhow!(tr!("You are not logged in to Epic Games")))?.account_id;
    location::check_account(root, &attrs, &account)?;
    let scope =
        cloud::fingerprint(&(&attrs["CloudIncludeList"], &attrs["CloudExcludeList"], &attrs["CloudSaveFolder"], &settings.wine_prefix))?;
    let check = || {
        (request.check)()?;
        ensure!(
            crate::user::read_user_info(paths).is_some_and(|u| u.account_id == account) && metadata(paths, app)? == attrs,
            "Epic account or save filters changed"
        );
        Ok(())
    };
    let request = Request { check: &check, ..*request };
    // Respect a hand-picked folder, but do not use an obsolete detected
    // location after the player waited on a comparison.
    let follows_template = location::follows_template(paths, app, path)?;
    let game = Game {
        paths,
        runner: "legendary",
        app,
        account: &account,
        scope: &scope,
        folders: [("saves".into(), root.to_owned())].into(),
        locations_current: &|| !follows_template || detect_path(paths, app).is_ok_and(|p| p.as_deref() == Some(path)),
        include: &|name| filters.accepts(name),
    };
    game.run(&request, || storage::connect(paths, app, &account, &attrs))
}

/// Whether the game supports cloud saves (the library's `cloud_save_enabled`).
pub fn supported(data_paths: &DataPaths, app_name: &str) -> bool {
    let lib = json_store::read_value(&data_paths.legendary_library()).unwrap_or(Value::Null);
    lib.get("library")
        .and_then(Value::as_array)
        .and_then(|l| l.iter().find(|g| g.get("app_name").and_then(Value::as_str) == Some(app_name)))
        .and_then(|g| g.get("cloud_save_enabled"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn filters_apply_windows_case_rules_on_both_platforms_and_accept_empty_attributes() {
        let filters = Filters::parse(&json!({
            "CloudIncludeList": {"value":"*.Sav, Profile\\,slot.DAT,"},
            "CloudExcludeList": {"value":"Temp/,Skip.sav"}
        }))
        .unwrap();
        for file in ["SLOT.SAV", "PROFILE/1/data", "other/SLOT.dat", "parent/"] {
            assert!(filters.accepts(file), "{file}");
        }
        for file in ["TEMP/", "TEMP/slot.sav", "profile/skip.SAV", "other/cache.log"] {
            assert!(!filters.accepts(file), "{file}");
        }
        let all = Filters::parse(&json!({"CloudIncludeList":{"value":""}, "CloudExcludeList":{"value":" "}})).unwrap();
        assert!(all.accepts("save.bin"));
    }
}
