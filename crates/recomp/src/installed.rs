use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::Result;
use heronite_data::{json_store, DataPaths};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::{Os, Recomp, Ref, Source};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Brought {
    pub launcher: Source,
    pub data: PathBuf,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix: Option<PathBuf>,
    /// True once Heronite took over the folder via an in-place update.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub handed_over: bool,
}

impl Brought {
    pub fn key(&self) -> String {
        Ref { source: self.launcher, id: self.id.clone() }.key()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Installed {
    pub app_name: String,
    #[serde(flatten)]
    pub from: Ref,
    pub name: String,
    #[serde(default)]
    pub repo: String,
    pub os: Os,
    pub version: String,
    /// Catalog-listed version at install time when Quiver served a newer verified build.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub listed: String,
    #[serde(default)]
    pub file: String,
    #[serde(default)]
    pub sha256: String,
    pub folder: PathBuf,
    pub program: PathBuf,
    #[serde(default)]
    pub installed: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wine: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub offered: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brought: Option<Brought>,
    /// Set by [`list`] when `program` is missing on disk.
    #[serde(skip)]
    pub broken: bool,
    #[serde(flatten)]
    pub rest: Map<String, Value>,
}

impl Installed {
    pub fn game_key(&self) -> String {
        format!("sideload_{}", self.app_name)
    }

    /// Original launcher that still owns this install (`None` if installed by or handed over to Heronite).
    pub fn kept_by(&self) -> Option<&Brought> {
        self.brought.as_ref().filter(|b| !b.handed_over)
    }
}

/// All records (including uninstalled), skipping entries unreadable by this version.
pub fn all(paths: &DataPaths) -> Vec<Installed> {
    let doc = json_store::read_value(&paths.recomps()).unwrap_or_default();
    let list = doc.get("recomps").and_then(Value::as_array).cloned().unwrap_or_default();
    list.into_iter().filter_map(|r| serde_json::from_value(r).ok()).collect()
}

/// Currently installed recomps still present in the sideload library.
pub fn list(paths: &DataPaths) -> Vec<Installed> {
    let records = all(paths);
    if records.is_empty() {
        return records;
    }
    let library = json_store::read_value(&paths.sideload_library()).unwrap_or_default();
    let games = library.get("games").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let here: HashSet<&str> = games.iter().filter(|g| g["is_installed"] == json!(true)).filter_map(|g| g["app_name"].as_str()).collect();
    let installed = records.iter().filter(|r| r.installed && here.contains(r.app_name.as_str()));
    installed.map(|r| Installed { broken: !r.program.is_file(), ..r.clone() }).collect()
}

pub fn of_game(paths: &DataPaths, app_name: &str) -> Option<Installed> {
    all(paths).into_iter().find(|r| r.app_name == app_name)
}

pub(crate) fn of_recomp(paths: &DataPaths, recomp: &Recomp) -> Option<Installed> {
    all(paths).into_iter().rfind(|r| recomp.is(&r.from))
}

fn update(paths: &DataPaths, app_name: &str, change: impl Fn(&mut Value), new: Option<Value>) -> Result<()> {
    json_store::update_value(&paths.recomps(), |doc| {
        let list = json_store::list_mut(doc, "recomps");
        match list.iter_mut().find(|r| r["appName"].as_str() == Some(app_name)) {
            Some(record) => change(record),
            None => list.extend(new),
        }
        Ok(())
    })
}

pub(crate) fn save(paths: &DataPaths, record: &Installed) -> Result<()> {
    let value = serde_json::to_value(record)?;
    update(paths, &record.app_name, |r| *r = value.clone(), Some(value.clone()))
}

pub(crate) fn mark_removed(paths: &DataPaths, app_name: &str) -> Result<()> {
    update(paths, app_name, |r| r["installed"] = json!(false), None)
}

pub fn mark_offered(paths: &DataPaths, app_name: &str, version: &str) -> Result<()> {
    update(paths, app_name, |r| r["offered"] = json!(version), None)
}

static BUSY: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub(crate) fn is_same(a: &Path, b: &Path) -> bool {
    if cfg!(windows) {
        let key = |p: &Path| heronite_data::scan_hidden::path_key(&p.to_string_lossy());
        key(a) == key(b)
    } else {
        a == b
    }
}

fn same(folder: &Path) -> String {
    folder.to_string_lossy().to_lowercase()
}

// Exclusive in-process lock on a recomp folder during install/remove.
#[derive(Debug)]
pub(crate) struct Claim(PathBuf);

impl Claim {
    pub(crate) fn on(folder: &Path) -> Option<Self> {
        let mut busy = BUSY.lock().unwrap_or_else(|e| e.into_inner());
        if busy.contains(&same(folder)) {
            return None;
        }
        busy.push(same(folder));
        Some(Self(folder.to_path_buf()))
    }

    pub(crate) fn folder(&self) -> &Path {
        &self.0
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        BUSY.lock().unwrap_or_else(|e| e.into_inner()).retain(|b| *b != same(&self.0));
    }
}

pub(crate) fn free_folder(into: &Path, recomp: &Recomp, taken: &[PathBuf]) -> Claim {
    let clean: String =
        recomp.name.chars().map(|c| if c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.' | '\'' | '&') { c } else { ' ' }).collect();
    let words: Vec<&str> = clean.split_whitespace().collect();
    let short: String = words.join(" ").chars().take(80).collect();
    // Windows drops the dots and spaces a name ends with, and `..` is another folder.
    let name = Some(short.trim_matches(['.', ' '])).filter(|n| !n.is_empty()).unwrap_or("Recomp").to_string();
    (1..)
        .map(|n| into.join(if n == 1 { name.clone() } else { format!("{name} ({n})") }))
        .filter(|dir| !taken.iter().any(|t| same(t) == same(dir)) && heronite_emulation::install::download::takes(dir, &recomp.repo))
        .find_map(|dir| Claim::on(&dir))
        .expect("an endless range")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_paths_ignore_case_and_slash_direction() {
        assert!(is_same(Path::new("/games/Party"), Path::new("/games/Party")));
        assert_eq!(is_same(Path::new("/games/Party"), Path::new("/games/party")), cfg!(windows));
        assert_eq!(is_same(Path::new(r"C:\Games\Party\Play.exe"), Path::new("c:/games/Party/play.exe")), cfg!(windows));
        assert!(!is_same(Path::new(r"C:\Games\Party\Play.exe"), Path::new("D:/games/Party/play.exe")));
    }

    #[test]
    fn a_folder_with_something_else_in_it_is_left_alone() {
        let d = tempfile::tempdir().unwrap();
        let recomp = |name: &str| Recomp { name: name.into(), repo: "https://github.com/a/b".into(), ..Default::default() };
        let free = |name: &str, taken: &[PathBuf]| free_folder(d.path(), &recomp(name), taken).folder().to_path_buf();
        assert_eq!(free("Zelda 64: Recompiled", &[]), d.path().join("Zelda 64 Recompiled"));
        for odd in ["../..", ". .. .", "..", " . "] {
            assert_eq!(free(odd, &[]), d.path().join("Recomp"), "{odd}");
        }
        assert_eq!(free(&format!("{}.{}", "a".repeat(79), "b"), &[]), d.path().join("a".repeat(79)));
        std::fs::create_dir_all(d.path().join("Mine")).unwrap();
        assert_eq!(free("Mine", &[]), d.path().join("Mine"));
        std::fs::write(d.path().join("Mine/save"), b"x").unwrap();
        assert_eq!(free("Mine", &[]), d.path().join("Mine (2)"));
        assert_eq!(free("Mine", &[d.path().join("Mine (2)")]), d.path().join("Mine (3)"));
        // Two that are called the same, downloaded at once.
        let first = free_folder(d.path(), &recomp("Mine"), &[]);
        assert_eq!(free("Mine", &[]), d.path().join("Mine (3)"));
        drop(first);
        // Names that Windows takes for the same.
        let _twin = free_folder(d.path(), &recomp("Twin"), &[]);
        assert_eq!(free("TWIN", &[]), d.path().join("TWIN (2)"));
        assert_eq!(free("Other", &[d.path().join("OTHER")]), d.path().join("Other (2)"));
        assert_eq!(free("Mine", &[]), d.path().join("Mine (2)"));
    }

    #[test]
    fn records_keep_what_this_version_does_not_know() {
        let d = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(d.path());
        assert!(all(&paths).is_empty() && list(&paths).is_empty());
        let record = json!({"appName": "g", "source": "quiver", "id": "q1", "name": "G", "os": "linux", "version": "v1",
            "folder": "/r/G", "program": "/r/G/G.AppImage", "installed": true, "later": [1]});
        let doc = json!({"recomps": [{"appName": "z", "source": "tomorrow"}, record], "other": 1});
        json_store::write(&paths.recomps(), &doc).unwrap();
        let g = of_game(&paths, "g").unwrap();
        assert_eq!((g.from.clone(), g.game_key()), (Ref { source: Source::Quiver, id: "q1".into() }, "sideload_g".into()));
        assert!(list(&paths).is_empty(), "not in the library");
        mark_offered(&paths, "g", "v2").unwrap();
        save(&paths, &Installed { version: "v3".into(), ..of_game(&paths, "g").unwrap() }).unwrap();
        mark_removed(&paths, "g").unwrap();
        let doc = json_store::read_value(&paths.recomps()).unwrap();
        assert_eq!(
            (&doc["other"], &doc["recomps"][0]["source"], &doc["recomps"][1]["later"]),
            (&json!(1), &json!("tomorrow"), &json!([1]))
        );
        let g = of_game(&paths, "g").unwrap();
        assert_eq!((g.version.as_str(), g.offered.as_str(), g.installed), ("v3", "v2", false));
    }
}
