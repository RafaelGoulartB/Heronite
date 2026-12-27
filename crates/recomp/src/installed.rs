//! The recomps Heronite downloaded: which one each game of the library is, which version, and
//! where. One that is uninstalled keeps its record, so installing it again gives the same game its
//! program (and its saves) back.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::Result;
use heronite_data::{json_store, DataPaths};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::{Os, Recomp, Ref, Source};

/// Where a recomp another launcher installed came from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Brought {
    pub launcher: Source,
    /// The launcher's data folder, and its name for the recomp there.
    pub data: PathBuf,
    pub id: String,
    /// The launcher's Wine prefix it runs in: always the launcher's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix: Option<PathBuf>,
    /// The user updated it here: the folder is Heronite's from then on.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub handed_over: bool,
}

impl Brought {
    /// As [`crate::import::Found::key`].
    pub fn key(&self) -> String {
        Ref { source: self.launcher, id: self.id.clone() }.key()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Installed {
    /// Its game in the library (a local one: `sideload_<app_name>`).
    pub app_name: String,
    /// The recomp, in the catalogue its build came from.
    #[serde(flatten)]
    pub from: Ref,
    pub name: String,
    /// The project it comes from ([`Recomp::repo`]).
    #[serde(default)]
    pub repo: String,
    pub os: Os,
    pub version: String,
    /// The version the catalogue's list named when it was downloaded, when Quiver had verified a
    /// newer one by then: that list has no update for it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub listed: String,
    /// The file downloaded, and its SHA-256 when known: a project may replace the file of a version.
    #[serde(default)]
    pub file: String,
    #[serde(default)]
    pub sha256: String,
    /// The folder of its own Heronite downloads it into, and the program there.
    pub folder: PathBuf,
    pub program: PathBuf,
    /// Its files are there; `false` once it was uninstalled.
    #[serde(default)]
    pub installed: bool,
    /// A Windows build of it was installed once: its game has Wine settings, the user's by now.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wine: bool,
    /// The version the user was told of.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub offered: String,
    /// Another launcher installed it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brought: Option<Brought>,
    /// Its program was gone when [`list`] looked: a disk that is not there, or files deleted by hand.
    #[serde(skip)]
    pub broken: bool,
    #[serde(flatten)]
    pub rest: Map<String, Value>,
}

impl Installed {
    /// Its game's key in the Collection.
    pub fn game_key(&self) -> String {
        format!("sideload_{}", self.app_name)
    }

    /// The launcher that still updates it, and whose files its files are.
    pub fn kept_by(&self) -> Option<&Brought> {
        self.brought.as_ref().filter(|b| !b.handed_over)
    }
}

/// Every record, the ones uninstalled too. A record this version cannot read is left out.
pub fn all(paths: &DataPaths) -> Vec<Installed> {
    let doc = json_store::read_value(&paths.recomps()).unwrap_or_default();
    let list = doc.get("recomps").and_then(Value::as_array).cloned().unwrap_or_default();
    list.into_iter().filter_map(|r| serde_json::from_value(r).ok()).collect()
}

/// The recomps installed: those the library still has as installed games.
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

/// The record of the library game `app_name`.
pub fn of_game(paths: &DataPaths, app_name: &str) -> Option<Installed> {
    all(paths).into_iter().find(|r| r.app_name == app_name)
}

/// The record of `recomp`, installed or not; the newest one when there are several.
pub(crate) fn of_recomp(paths: &DataPaths, recomp: &Recomp) -> Option<Installed> {
    all(paths).into_iter().rfind(|r| recomp.is(&r.from))
}

/// Changes the record of the game `app_name` with `change`, or adds `new` when it has none.
fn update(paths: &DataPaths, app_name: &str, change: impl Fn(&mut Value), new: Option<Value>) -> Result<()> {
    json_store::update_value(&paths.recomps(), |doc| {
        if !doc.is_object() {
            *doc = json!({});
        }
        let list = doc.as_object_mut().expect("made an object above").entry("recomps").or_insert_with(|| json!([]));
        if !list.is_array() {
            *list = json!([]);
        }
        let list = list.as_array_mut().expect("made a list above");
        match list.iter_mut().find(|r| r["appName"].as_str() == Some(app_name)) {
            Some(record) => change(record),
            None => list.extend(new),
        }
        Ok(())
    })
}

/// Writes `record` in the place of its game's.
pub(crate) fn save(paths: &DataPaths, record: &Installed) -> Result<()> {
    let value = serde_json::to_value(record)?;
    update(paths, &record.app_name, |r| *r = value.clone(), Some(value.clone()))
}

pub(crate) fn mark_removed(paths: &DataPaths, app_name: &str) -> Result<()> {
    update(paths, app_name, |r| r["installed"] = json!(false), None)
}

/// The user was told that `version` is out: said once.
pub fn mark_offered(paths: &DataPaths, app_name: &str, version: &str) -> Result<()> {
    update(paths, app_name, |r| r["offered"] = json!(version), None)
}

static BUSY: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Windows paths from the folder scanner and a launcher can differ in case and separators.
pub(crate) fn is_same(a: &Path, b: &Path) -> bool {
    if cfg!(windows) {
        let key = |p: &Path| heronite_data::scan_hidden::path_key(&p.to_string_lossy());
        key(a) == key(b)
    } else {
        a == b
    }
}

/// `folder` as told apart from others when one is picked: `Game` and `GAME` may be one on any disk.
fn same(folder: &Path) -> String {
    folder.to_string_lossy().to_lowercase()
}

/// A recomp's folder while something is downloaded into it or deleted from it: nothing else is
/// done there until this is dropped.
#[derive(Debug)]
pub(crate) struct Claim(PathBuf);

impl Claim {
    /// `None`: something else is being done in `folder`.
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

/// The folder a new recomp goes into: `<into>/<its name>`, or the next free one when something
/// else is there, is going there, or is another recomp's (`taken`) even if it is gone now.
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
