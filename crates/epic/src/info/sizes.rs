//! A tag selects all matching files. Tags can overlap, and even disjoint
//! files may reference the same compressed chunks.

use std::collections::{BTreeMap, HashSet};

use anyhow::{ensure, Context, Result};
use heronite_data::DataPaths;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{CacheStore, Cancel, InstallInfo, Legendary};

/// Files with the same set of tags are always installed together.
#[derive(Deserialize, Serialize)]
struct Group {
    tags: Vec<String>,
    disk: u64,
    #[serde(skip)]
    download: f64,
}

pub struct ComponentSizes {
    groups: Vec<Group>,
    full: (u64, u64),
    pub estimated_download: bool,
}

impl InstallInfo {
    /// A game without selectable components needs only the manifest totals.
    pub fn whole_game(&self) -> ComponentSizes {
        ComponentSizes { groups: Vec::new(), full: self.full_size(), estimated_download: false }
    }

    /// Use the tag tables alone unless they count some files more than once.
    /// In that case keep only the grouped sizes, keyed to this exact build.
    pub fn component_sizes(&self, paths: &DataPaths, app: &str, platform: &str) -> Result<ComponentSizes> {
        self.component_sizes_with(paths, app, platform, || Legendary::locate(paths)?.list_files(app, platform, &Cancel::new()))
    }

    pub(crate) fn component_sizes_with(
        &self,
        paths: &DataPaths,
        app: &str,
        platform: &str,
        list: impl FnOnce() -> Result<Vec<u8>>,
    ) -> Result<ComponentSizes> {
        ComponentSizes::new(self, || self.file_groups(paths, app, platform, list))
    }

    fn file_groups(&self, paths: &DataPaths, app: &str, platform: &str, list: impl FnOnce() -> Result<Vec<u8>>) -> Result<Vec<Group>> {
        let cache = CacheStore::install_info(paths);
        let key = format!("files:{platform}:{app}");
        let manifest = &self.0["manifest"];
        let build = manifest["build_id"].as_str().filter(|id| !id.is_empty());
        let cached = build
            .and_then(|id| cache.get_stale(&key).filter(|doc| doc["build"] == id))
            .and_then(|mut doc| serde_json::from_value::<Vec<Group>>(doc["groups"].take()).ok());
        if let Some(groups) = cached.filter(|groups| groups.iter().map(|g| g.disk).sum::<u64>() == self.full_size().1) {
            return Ok(groups);
        }
        #[derive(Deserialize)]
        struct File {
            install_tags: Vec<String>,
            file_size: u64,
        }
        let files: Vec<File> = serde_json::from_slice(&list()?)?;
        // The game may have updated between the two calls.
        let count_changed = manifest["num_files"].as_u64().is_some_and(|n| n != files.len() as u64);
        let mut totals = BTreeMap::<Vec<String>, u64>::new();
        for File { mut install_tags, file_size } in files {
            if install_tags.is_empty() {
                install_tags.push(String::new());
            }
            install_tags.sort_unstable();
            install_tags.dedup();
            *totals.entry(install_tags).or_default() += file_size;
        }
        if count_changed || totals.values().sum::<u64>() != self.full_size().1 {
            // Refresh the old info on the next attempt instead of failing for its whole TTL.
            let _ = cache.delete(app);
            anyhow::bail!("manifest changed for {app}");
        }
        let groups: Vec<_> = totals.into_iter().map(|(tags, disk)| Group { tags, disk, download: 0. }).collect();
        if let Some(id) = build {
            let _ = cache.set(&key, json!({"build":id,"groups":groups}));
        }
        Ok(groups)
    }
}

impl ComponentSizes {
    fn new(info: &InstallInfo, files: impl FnOnce() -> Result<Vec<Group>>) -> Result<Self> {
        let manifest = &info.0["manifest"];
        let full = info.full_size();
        let sizes = |key: &str| -> Result<BTreeMap<&str, u64>> {
            manifest[key]
                .as_array()
                .context("missing tag sizes")?
                .iter()
                .map(|r| Ok((r["tag"].as_str().context("missing tag")?, r["size"].as_u64().context("missing tag size")?)))
                .collect()
        };
        let disk = sizes("tag_disk_size")?;
        let download = sizes("tag_download_size")?;
        ensure!(full.0 > 0 && full.1 > 0 && disk.keys().eq(download.keys()) && !disk.is_empty(), "incomplete tag sizes");
        if let Some(tags) = manifest["install_tags"].as_array() {
            ensure!(tags.iter().all(|t| t.as_str().is_some_and(|s| disk.contains_key(s))), "missing tag sizes");
        }
        let disk_sum = disk.values().sum::<u64>();
        ensure!(disk_sum >= full.1, "incomplete file sizes");
        let overlap = disk_sum > full.1;
        let estimated_download = overlap || download.values().sum::<u64>() > full.0;
        let groups = if overlap {
            let mut groups = files()?;
            // list-files has no chunk IDs. Estimate each group's compressed
            // bytes from its tags' compression ratios, then account for
            // chunks shared across groups using the known manifest total.
            for g in &mut groups {
                let mut ratio = 0.;
                for tag in &g.tags {
                    let bytes = *disk.get(tag.as_str()).context("unknown file tag")?;
                    ratio += download[tag.as_str()] as f64 / bytes.max(1) as f64;
                }
                g.download = g.disk as f64 * ratio / g.tags.len() as f64;
            }
            let sum = groups.iter().map(|g| g.download).sum::<f64>();
            ensure!(sum > 0., "missing compressed sizes");
            for g in &mut groups {
                g.download *= full.0 as f64 / sum;
            }
            groups
        } else {
            disk.into_iter().map(|(tag, disk)| Group { tags: vec![tag.into()], disk, download: download[tag] as f64 }).collect()
        };
        Ok(Self { groups, full, estimated_download })
    }

    /// Match Legendary's any-tag filter, including untagged files. SDL
    /// entries for a different build have no matching files and cost nothing.
    pub fn size_for(&self, tags: &[String]) -> (u64, u64) {
        if tags.is_empty() || self.groups.is_empty() {
            return self.full;
        }
        let mut selected: HashSet<_> = tags.iter().map(String::as_str).collect();
        selected.insert("");
        let mut disk = 0;
        let mut download = 0.;
        for group in &self.groups {
            if group.tags.iter().any(|tag| selected.contains(tag.as_str())) {
                disk += group.disk;
                download += group.download;
            }
        }
        if disk == self.full.1 {
            return self.full;
        }
        ((download.round() as u64).min(self.full.0), disk)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd::testing::{fake_tool, legendary_of, Reply};

    #[test]
    fn a_file_with_several_matching_tags_counts_once_and_is_cached_per_build() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        let mut info = InstallInfo(json!({"manifest": {
            "build_id":"one", "download_size":50, "disk_size":100, "num_files":6,
            "tag_disk_size":[{"tag":"","size":8},{"tag":"core","size":56},{"tag":"shared","size":20},{"tag":"hd","size":40}],
            "tag_download_size":[{"tag":"","size":4},{"tag":"core","size":28},{"tag":"shared","size":10},{"tag":"hd","size":20}]
        }}));
        let files = json!([
            {"install_tags":[],"file_size":4},
            {"install_tags":["core"],"file_size":32},
            {"install_tags":["core","shared"],"file_size":12},
            {"install_tags":["shared","core"],"file_size":8},
            {"install_tags":["","core"],"file_size":4},
            {"install_tags":["hd"],"file_size":40}
        ]);
        let tool = fake_tool(dir.path()).on(&["list-files"], Reply::new().out(&files.to_string()));
        let lg = legendary_of(&tool, dir.path());
        let load =
            |info: &InstallInfo| info.component_sizes_with(&paths, "game", "Windows", || lg.list_files("game", "Windows", &Cancel::new()));
        let sizes = load(&info).unwrap();
        assert!(sizes.estimated_download);
        assert_eq!(sizes.groups.len(), 5);
        assert_eq!(sizes.size_for(&["core".into(), "shared".into()]), (30, 60));
        assert_eq!(sizes.size_for(&["core".into()]), (30, 60));
        assert_eq!(sizes.size_for(&["shared".into()]), (14, 28));
        assert_eq!(sizes.size_for(&[String::new()]), (4, 8));
        assert_eq!(sizes.size_for(&["core".into(), "hd".into()]), (50, 100));
        assert_eq!(load(&info).unwrap().size_for(&["core".into()]), (30, 60));
        assert_eq!(tool.calls(), ["list-files game --platform Windows --json"]);
        info.0["manifest"]["build_id"] = json!("two");
        info.0["manifest"]["num_files"] = json!(7);
        let cache = CacheStore::install_info(&paths);
        cache.set("game", info.0.clone()).unwrap();
        assert!(load(&info).is_err());
        assert!(cache.get("game").is_none());
        assert_eq!(tool.calls().len(), 2);
    }

    #[test]
    fn shared_chunks_do_not_require_a_file_lookup_or_inflate_the_full_selection() {
        let mut info = InstallInfo(json!({"manifest": {
            "download_size":50, "disk_size":90, "install_tags":["","game","hd"],
            "tag_disk_size":[{"tag":"","size":2},{"tag":"game","size":30},{"tag":"hd","size":58}],
            "tag_download_size":[{"tag":"","size":3},{"tag":"game","size":20},{"tag":"hd","size":29}]
        }}));
        let load = |i: &InstallInfo| ComponentSizes::new(i, || panic!("disjoint files"));
        let sizes = load(&info).unwrap();
        assert!(sizes.estimated_download);
        assert_eq!(sizes.size_for(&["game".into()]), (23, 32));
        assert_eq!(sizes.size_for(&["game".into(), "hd".into()]), (50, 90));
        info.0["manifest"]["tag_download_size"][1]["size"] = serde_json::Value::Null;
        assert!(load(&info).is_err());
        let plain = InstallInfo(json!({"manifest":{"install_tags":[""],"download_size":4,"disk_size":6}}));
        assert!(!plain.has_install_tags());
        assert_eq!(plain.whole_game().size_for(&[]), (4, 6));
    }
}
