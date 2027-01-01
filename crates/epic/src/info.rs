//! Install information (`legendary info --json`), selective downloads (SDL) and the per-game overrides published by the legendary API.

mod sizes;
pub use sizes::ComponentSizes;

use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use heronite_data::DataPaths;
use heronite_i18n::tr;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::cache_store::CacheStore;
use crate::cmd::{Cancel, Legendary};

/// A DLC the account owns for a game (`game.owned_dlc`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Dlc {
    pub app_name: String,
    pub title: String,
}

/// Parsed view over the output of `legendary info <app> --json`.
#[derive(Debug, Clone)]
pub struct InstallInfo(pub Value);

impl InstallInfo {
    fn manifest_num(&self, key: &str) -> f64 {
        self.0.pointer(&format!("/manifest/{key}")).and_then(Value::as_f64).unwrap_or(0.)
    }

    /// Bytes to download for a fresh install.
    pub fn download_size(&self) -> f64 {
        self.manifest_num("download_size")
    }

    /// Bytes on disk once installed.
    pub fn disk_size(&self) -> f64 {
        self.manifest_num("disk_size")
    }

    pub fn owned_dlc(&self) -> Vec<Dlc> {
        self.0
            .pointer("/game/owned_dlc")
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .filter_map(|d| {
                        Some(Dlc {
                            app_name: d.get("app_name")?.as_str()?.to_string(),
                            title: d.get("title").and_then(Value::as_str).unwrap_or_default().to_string(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn has_install_tags(&self) -> bool {
        let manifest = &self.0["manifest"];
        manifest["install_tags"].as_array().is_some_and(|tags| tags.iter().any(|t| t.as_str().is_some_and(|s| !s.is_empty())))
            || ["tag_download_size", "tag_disk_size"].iter().any(|k| manifest[k].as_array().is_some_and(|rows| !rows.is_empty()))
    }

    /// (Download, disk) bytes for the entire manifest, including optional files.
    pub fn full_size(&self) -> (u64, u64) {
        (self.download_size() as u64, self.disk_size() as u64)
    }

    /// `manifest.prerequisites`: the program (relative to the install folder) and its arguments the game wants run before it starts.
    pub fn prerequisites(&self) -> Option<(String, String)> {
        let pre = self.0.pointer("/manifest/prerequisites")?;
        let path = pre.get("path").and_then(Value::as_str).filter(|p| !p.is_empty())?;
        Some((path.to_string(), pre.get("args").and_then(Value::as_str).unwrap_or_default().to_string()))
    }
}

pub fn cached_install_info(data_paths: &DataPaths, app_name: &str) -> Option<InstallInfo> {
    CacheStore::install_info(data_paths).get(app_name).filter(|c| c.get("manifest").is_some_and(|m| !m.is_null())).map(InstallInfo)
}

/// `getInstallInfo`: the cached info (6 hours) or `legendary info`, retried a few times when the manifest is missing.
pub fn install_info(data_paths: &DataPaths, legendary: &Legendary, app_name: &str, platform: &str) -> Result<InstallInfo> {
    install_info_with_cancel(data_paths, legendary, app_name, platform, &Cancel::new())
}

pub(crate) fn install_info_with_cancel(
    data_paths: &DataPaths,
    legendary: &Legendary,
    app_name: &str,
    platform: &str,
    cancel: &Cancel,
) -> Result<InstallInfo> {
    if let Some(cached) = cached_install_info(data_paths, app_name) {
        log::debug!("Using cached install info for {app_name}");
        return Ok(cached);
    }
    let mut last = String::new();
    for attempt in 1..=3 {
        let out = legendary.run_streaming(&["info", app_name, "--json", "--platform", platform], &[], cancel, |_| {})?;
        if out.aborted || cancel.is_requested() {
            bail!(tr!("Cancelled"));
        }
        match parse_info_output(&out.stdout) {
            Some(info) if info.get("manifest").is_some_and(|m| !m.is_null()) => {
                CacheStore::install_info(data_paths).set(app_name, info.clone())?;
                return Ok(InstallInfo(info));
            }
            _ => {
                last = out.error_lines();
                log::warn!("Install info for {app_name} does not include manifest data (attempt {attempt})");
                if attempt < 3 {
                    std::thread::sleep(Duration::from_millis(700));
                }
            }
        }
    }
    if last.is_empty() {
        bail!(tr!("Failed to get install info for {app_name}", app_name))
    } else {
        bail!(tr!("Failed to get install info for {app_name}: {error}", app_name, error = last))
    }
}

/// The JSON object in `legendary info --json`'s stdout (tolerates log lines before it).
pub fn parse_info_output(stdout: &str) -> Option<Value> {
    let start = stdout.find('{')?;
    serde_json::from_str(stdout[start..].trim()).ok()
}

/// Component the user can pick (selective download).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sdl {
    pub name: String,
    pub description: String,
    pub tags: Vec<String>,
    pub required: bool,
}

/// An empty list lets Legendary use its defaults. With SDL, even a selection
/// with no named tags still explicitly includes the untagged files.
pub fn selected_tags(components: &[(Sdl, bool)]) -> Vec<String> {
    if components.is_empty() {
        return Vec::new();
    }
    let mut tags = vec![String::new()];
    for (component, on) in components {
        if component.required || *on {
            for tag in &component.tags {
                if !tags.contains(tag) {
                    tags.push(tag.clone());
                }
            }
        }
    }
    tags
}

/// Port of `getGameSdl`'s response handling: the `__required` entry goes first.
pub fn parse_sdl(doc: &Value) -> Vec<Sdl> {
    let Some(map) = doc.as_object() else { return Vec::new() };
    let mut out = Vec::new();
    for (key, value) in map {
        // Do not send a partial filter to Legendary if the response lost
        // required tags. An empty selection explicitly excludes tagged files.
        let Some(tags) = value["tags"].as_array() else { return Vec::new() };
        let Some(tags) = tags.iter().map(|t| t.as_str().map(str::to_owned)).collect::<Option<Vec<_>>>() else { return Vec::new() };
        let entry = Sdl {
            name: value.get("name").and_then(Value::as_str).unwrap_or_default().to_string(),
            description: value.get("description").and_then(Value::as_str).unwrap_or_default().to_string(),
            tags,
            required: key == "__required",
        };
        if entry.required {
            out.insert(0, entry);
        } else {
            out.push(entry);
        }
    }
    out
}

const API: &str = "https://heroic.legendary.gl/v1";

fn get_text(url: &str) -> Result<(String, bool)> {
    let agent: ureq::Agent =
        ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(4))).http_status_as_error(false).build().into();
    let mut resp = agent.get(url).call().map_err(|e| anyhow!("{url}: {e}"))?;
    let is_json = resp.headers().get("content-type").and_then(|v| v.to_str().ok()).is_some_and(|v| v.starts_with("application/json"));
    if !resp.status().is_success() {
        bail!("{url}: HTTP {}", resp.status());
    }
    Ok((resp.body_mut().read_to_string().map_err(|e| anyhow!("{url}: {e}"))?, is_json))
}

/// `getGameOverride`: `game_overrides` of the legendary API, cached 7 days.
pub fn game_override(data_paths: &DataPaths) -> Result<Value> {
    load_overrides(data_paths, || {
        let (body, _) = get_text(&format!("{API}/version.json"))?;
        let doc: Value = serde_json::from_str(&body)?;
        doc.get("game_overrides").filter(|v| v.is_object()).cloned().ok_or_else(|| anyhow!("Missing game overrides"))
    })
}

fn load_overrides(data_paths: &DataPaths, fetch: impl FnOnce() -> Result<Value>) -> Result<Value> {
    let cache = CacheStore::games_override(data_paths);
    let key = "gamesOverride";
    if let Some(v) = cache.get(key) {
        return Ok(v);
    }
    let over = match fetch() {
        Ok(v) => v,
        // A saved index still distinguishes unfiltered games from a missing component list.
        Err(err) => return cache.get_stale(key).ok_or(err),
    };
    cache.set(key, over.clone())?;
    Ok(over)
}

/// Refresh the component list when opening the dialog. The overrides index
/// is cached much longer than a manifest and can lag behind new required tags.
pub fn game_sdl(data_paths: &DataPaths, app_name: &str) -> Result<Vec<Sdl>> {
    load_sdl(data_paths, app_name, || {
        let (body, is_json) = get_text(&format!("{API}/sdl/{app_name}.json"))?;
        if !is_json {
            bail!("Unexpected response for {app_name} components");
        }
        Ok(serde_json::from_str(&body)?)
    })
}

fn load_sdl(data_paths: &DataPaths, app_name: &str, fetch: impl FnOnce() -> Result<Value>) -> Result<Vec<Sdl>> {
    let cache = CacheStore::games_override(data_paths);
    let key = format!("sdl:{app_name}");
    let overrides = game_override(data_paths)?;
    let version = &overrides["sdl_config"][app_name];
    if version.is_null() {
        return Ok(Vec::new());
    }
    let fallback = |err: anyhow::Error| {
        log::warn!("Could not refresh components for {app_name}: {err:#}");
        // Reuse the last known list offline, unless a newer version was advertised.
        cache
            .get_stale(&key)
            .filter(|v| v["version"] == *version)
            .map(|v| parse_sdl(&v["components"]))
            .filter(|components| !components.is_empty())
            .ok_or(err)
    };
    let doc = match fetch() {
        Ok(doc) => doc,
        Err(err) => return fallback(err),
    };
    let components = parse_sdl(&doc);
    if components.is_empty() {
        return fallback(anyhow!("No components returned for {app_name}"));
    }
    let _ = cache.set(&key, serde_json::json!({"version": version, "components": doc}));
    Ok(components)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd::testing::{fake_tool, legendary_of, Reply};
    use serde_json::json;

    fn sample() -> Value {
        json!({
            "game": {"app_name": "Calluna", "cloud_saves_supported": true,
                "owned_dlc": [{"app_name": "dlc1", "title": "Expansion"}, {"title": "no app"}]},
            "manifest": {"download_size": 27783660544u64, "disk_size": 45010292103u64,
                "tag_download_size": [{"tag": "voices_de", "count": 3, "size": 100}],
                "tag_disk_size": [{"tag": "voices_de", "count": 3, "size": 150}]}
        })
    }

    #[test]
    fn selective_install_counts_the_base_required_and_shared_tags_once() {
        let i = InstallInfo(json!({"manifest": {
            "download_size": 140, "disk_size": 172,
            "install_tags": ["", "core", "high", "epic"],
            "tag_download_size": [{"tag":"","size":2}, {"tag":"core","size":24}, {"tag":"high","size":34}, {"tag":"epic","size":80}],
            "tag_disk_size": [{"tag":"","size":3}, {"tag":"core","size":28}, {"tag":"high","size":42}, {"tag":"epic","size":99}]
        }}));
        let sdl = parse_sdl(&json!({
            "__required": {"tags":["core", "", "other-build"]},
            "high_assets": {"tags":["high"]},
            "epic_assets": {"tags":["high","epic"]}
        }));
        let mut components: Vec<_> = sdl.into_iter().map(|c| (c, false)).collect();
        assert!(i.has_install_tags());
        let dir = tempfile::tempdir().unwrap();
        let i = i.component_sizes(&DataPaths::at(dir.path()), "game", "Windows").unwrap();
        assert_eq!(i.size_for(&selected_tags(&components)), (26, 31));
        components[1].1 = true;
        assert_eq!(i.size_for(&selected_tags(&components)), (60, 73));
        components[2].1 = true;
        let tags = selected_tags(&components);
        assert_eq!(tags, ["", "core", "other-build", "high", "epic"]);
        assert_eq!(i.size_for(&tags), (140, 172));
        assert_eq!(i.size_for(&["core".into(), "core".into()]), (26, 31));
        assert_eq!(i.size_for(&[String::new()]), (2, 3));
        assert_eq!(i.size_for(&selected_tags(&[])), (140, 172));
    }

    #[test]
    fn an_expired_component_index_is_still_useful_offline() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let cache = CacheStore::games_override(&paths);
        let offline = || Err(anyhow!("offline"));
        assert!(load_overrides(&paths, offline).is_err());
        let index = json!({"sdl_config":{"game":3}});
        // Old Heroic cache entries can lack a usable timestamp.
        heronite_data::json_store::write(&cache.path(), &json!({"gamesOverride":index})).unwrap();
        assert!(cache.get("gamesOverride").is_none());
        assert_eq!(load_overrides(&paths, offline).unwrap(), index);
        assert!(cache.get("gamesOverride").is_none());
    }

    #[test]
    fn components_refresh_even_with_a_cached_index_and_survive_an_outage() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let cache = CacheStore::games_override(&paths);
        cache.set("gamesOverride", json!({"sdl_config": {"A": 2}})).unwrap();
        let offline = || Err(anyhow!("offline"));
        assert!(load_sdl(&paths, "B", || panic!("no components")).unwrap().is_empty());
        assert!(load_sdl(&paths, "A", offline).is_err());
        assert!(load_sdl(&paths, "A", || Ok(json!({"__required":{}, "hd":{"tags":["extra"]}}))).is_err());
        for tag in ["old", "new"] {
            let result = load_sdl(&paths, "A", || Ok(json!({"__required":{"tags":[tag]}}))).unwrap();
            assert_eq!(result[0].tags, [tag]);
        }
        assert_eq!(load_sdl(&paths, "A", offline).unwrap()[0].tags, ["new"]);
        cache.set("gamesOverride", json!({"sdl_config": {"A": 3}})).unwrap();
        assert!(load_sdl(&paths, "A", offline).is_err());
    }

    #[test]
    fn info_is_fetched_once_and_cached() {
        let dir = tempfile::tempdir().unwrap();
        let data_paths = DataPaths::at(dir.path().join("h"));
        let tool = fake_tool(dir.path()).on(&["info", "--json"], Reply::new().out(&sample().to_string()));
        let lg = legendary_of(&tool, dir.path());
        let a = install_info(&data_paths, &lg, "Calluna", "Windows").unwrap();
        assert_eq!(a.download_size(), 27783660544.);
        let b = install_info(&data_paths, &lg, "Calluna", "Windows").unwrap();
        assert_eq!(b.disk_size(), 45010292103.);
        assert_eq!(tool.calls(), ["info Calluna --json --platform Windows"]);
    }

    #[test]
    fn missing_manifest_is_an_error_after_retries() {
        let dir = tempfile::tempdir().unwrap();
        let data_paths = DataPaths::at(dir.path().join("h"));
        let tool = fake_tool(dir.path()).otherwise(Reply::new().out(r#"{"game": {}}"#).err("ERROR: not owned"));
        let err = install_info(&data_paths, &legendary_of(&tool, dir.path()), "x", "Windows").unwrap_err().to_string();
        assert!(err.contains("not owned"), "{err}");
        assert_eq!(tool.calls().len(), 3);
    }
}
