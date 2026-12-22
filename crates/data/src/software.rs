//! The software tools the user added (OBS, a mod manager, a controller
//! mapper...): `local_library/software.json`. They open from the ☰ menu and,
//! when the user asks for it, are listed in the Collection like games too.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::json_store;
use crate::models::{Extra, GameInfo, InstallInfo, LocalGameMeta, LocalMetaFile};
use crate::paths::DataPaths;

/// `source` and `launchKind` of the tools listed in the Collection.
pub const SOURCE: &str = "software";
pub const LAUNCH_KIND: &str = "software";

/// In a tool's Collection metadata: its [`Launch`].
pub const LAUNCH_KEY: &str = "heroniteSoftware";

/// How a tool starts.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Launch {
    /// The program, script or shortcut file; on Linux also a command on `PATH`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub target: String,
    /// One line, as the user types it.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub arguments: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub working_dir: Option<String>,
    /// The system's own menu entry (a `.lnk` on Windows, a `.desktop` on
    /// Linux), opened instead of `target` while it is there: an update of the
    /// program keeps it right.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
    /// Windows: the id of a Microsoft Store app (`<package family>!<app>`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app_id: Option<String>,
}

impl Launch {
    /// The same for two ways to write the same start.
    pub fn key(&self) -> String {
        if let Some(id) = self.app_id.as_deref().map(str::trim).filter(|id| !id.is_empty()) {
            return format!("app:{}", id.to_lowercase());
        }
        // A `.desktop` file's name is the program's id: the command in it changes with its version.
        match self.entry.as_deref().filter(|e| e.ends_with(".desktop")) {
            Some(entry) => format!("entry:{}", entry.rsplit(['/', '\\']).next().unwrap_or(entry)),
            None => format!("{}|{}", canonical_path(&self.target), self.arguments.trim()),
        }
    }

    /// The id a tool that starts this way gets: `software_<hash>`, also its
    /// app name in the Collection.
    pub fn id(&self) -> String {
        let hash: String = Sha256::digest(self.key().as_bytes()).iter().take(8).map(|b| format!("{b:02x}")).collect();
        format!("{SOURCE}_{hash}")
    }

    pub fn is_empty(&self) -> bool {
        self.target.trim().is_empty() && self.entry.is_none() && self.app_id.is_none()
    }

    /// The [`Launch`] of a tool listed in the Collection.
    pub fn of(meta: &LocalGameMeta) -> Option<Self> {
        serde_json::from_value(meta.extra.get(LAUNCH_KEY)?.clone()).ok()
    }
}

/// A program the user added.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Tool {
    pub id: String,
    pub name: String,
    pub launch: Launch,
    #[serde(flatten)]
    pub extra: Extra,
}

/// `local_library/software.json`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SoftwareFile {
    pub tools: Vec<Tool>,
    /// The tools are listed in the Collection like games, not only in the ☰ menu.
    pub in_library: bool,
    #[serde(flatten)]
    pub extra: Extra,
}

impl SoftwareFile {
    pub fn load(paths: &DataPaths) -> Self {
        json_store::read(&paths.software()).unwrap_or_default()
    }

    /// Changes the file, kept in name order, and returns it as saved.
    pub fn update(paths: &DataPaths, change: impl FnOnce(&mut Self)) -> Result<Self> {
        json_store::update_if_changed::<Self, _>(&paths.software(), |file| {
            change(file);
            file.tools.sort_by_cached_key(|t| (crate::fuzzy::fold(t.name.trim()), t.id.clone()));
            Ok(file.clone())
        })
    }

    pub fn tool(&self, id: &str) -> Option<&Tool> {
        self.tools.iter().find(|t| t.id == id)
    }

    /// Adds a program, or gives back the id of the tool that already starts
    /// the same way.
    pub fn add(&mut self, name: &str, launch: Launch) -> String {
        if let Some(same) = self.tools.iter().find(|t| t.launch.key() == launch.key()) {
            return same.id.clone();
        }
        // An edited tool keeps its id, which may be the one this start gives.
        let base = launch.id();
        let id = std::iter::once(base.clone())
            .chain((2..).map(|n| format!("{base}_{n}")))
            .find(|id| self.tool(id).is_none())
            .unwrap_or_default();
        self.tools.push(Tool { id: id.clone(), name: name.trim().to_string(), launch, ..Default::default() });
        id
    }
}

/// `path` written one way: case, slashes, `.` and `..`, `%VARIABLES%` and
/// Windows' `\\?\` do not tell two apart. For comparing, never for opening.
pub fn canonical_path(path: &str) -> String {
    let expanded = expand_environment(path.trim()).replace('/', "\\");
    let lower = expanded.strip_prefix(r"\\?\").unwrap_or(&expanded).to_lowercase();
    let root = if lower.starts_with(r"\\") { r"\\" } else { "" };
    let mut parts: Vec<&str> = Vec::new();
    for part in lower.split('\\').filter(|p| !p.is_empty() && *p != ".") {
        if part == ".." && parts.len() > 1 {
            parts.pop();
        } else {
            parts.push(part);
        }
    }
    format!("{root}{}", parts.join("\\"))
}

fn expand_environment(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    let mut rest = path;
    while let Some((before, after)) = rest.split_once('%') {
        out.push_str(before);
        let Some((name, tail)) = after.split_once('%') else {
            out.push('%');
            rest = after;
            continue;
        };
        match std::env::var(name) {
            Ok(value) if !name.is_empty() => out.push_str(&value),
            _ => out.push_str(&format!("%{name}%")),
        }
        rest = tail;
    }
    out.push_str(rest);
    out
}

/// Makes the Collection list the tools of `software.json` (or none, when the
/// user keeps them in the ☰ menu alone). `cover`: the picture made for a
/// tool's id. What the user set on an entry (its own cover, categories,
/// notes) stays for the next time it is listed. True when something changed.
pub fn sync_library(paths: &DataPaths, cover: impl Fn(&str) -> Option<String>) -> Result<bool> {
    let file = SoftwareFile::load(paths);
    let tools: Vec<&Tool> = if file.in_library { file.tools.iter().collect() } else { Vec::new() };
    let metas: LocalMetaFile = json_store::read(&paths.local_meta())?;
    let ours: BTreeSet<&String> = metas.games.iter().filter(|(_, m)| m.source == SOURCE).map(|(app, _)| app).collect();
    if tools.is_empty() && ours.is_empty() {
        return Ok(false);
    }

    json_store::update_if_changed::<LocalMetaFile, _>(&paths.local_meta(), |metas| {
        for tool in &tools {
            let meta = metas.games.entry(tool.id.clone()).or_default();
            meta.app_name = tool.id.clone();
            meta.runner = "sideload".into();
            meta.source = SOURCE.into();
            meta.launch_kind = LAUNCH_KIND.into();
            meta.title = tool.name.clone();
            meta.extra.insert(LAUNCH_KEY.into(), serde_json::to_value(&tool.launch)?);
        }
        Ok(())
    })?;

    let mut fresh: BTreeMap<&str, Value> = BTreeMap::new();
    for tool in &tools {
        fresh.insert(&tool.id, serde_json::to_value(entry(tool, cover(&tool.id)))?);
    }
    json_store::update_value_if_changed(&paths.sideload_library(), |doc| {
        if !doc.is_object() {
            *doc = json!({});
        }
        let games = doc.as_object_mut().expect("object").entry("games").or_insert_with(|| json!([]));
        if !games.is_array() {
            *games = json!([]);
        }
        let list = games.as_array_mut().expect("array");
        let mut changed = false;
        list.retain_mut(|game| {
            let Some(app) = game.get("app_name").and_then(Value::as_str).map(str::to_owned) else { return true };
            if let Some(entry) = fresh.remove(app.as_str()) {
                changed |= *game != entry;
                *game = entry;
                return true;
            }
            let gone = ours.contains(&app);
            changed |= gone;
            !gone
        });
        changed |= !fresh.is_empty();
        list.extend(std::mem::take(&mut fresh).into_values());
        Ok(changed)
    })
}

fn entry(tool: &Tool, cover: Option<String>) -> GameInfo {
    let mut game = GameInfo {
        runner: "sideload".into(),
        app_name: tool.id.clone(),
        title: tool.name.clone(),
        is_installed: true,
        is_linux_native: Some(!cfg!(windows)),
        // No `executable`: the ways to edit, uninstall and set up a game's program are not for a tool.
        install: InstallInfo {
            executable: Some(String::new()),
            platform: Some(if cfg!(windows) { "windows" } else { "linux" }.into()),
            is_dlc: Some(false),
            ..Default::default()
        },
        art_cover: cover.clone(),
        art_square: cover,
        ..Default::default()
    };
    game.rest.insert("canRunOffline".into(), Value::Bool(true));
    game
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Library;

    fn launch(target: &str) -> Launch {
        Launch { target: target.into(), ..Default::default() }
    }

    fn paths() -> (tempfile::TempDir, DataPaths) {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        (dir, paths)
    }

    #[test]
    fn the_same_start_is_added_once_and_an_edited_tool_keeps_its_id() {
        let mut file = SoftwareFile::default();
        let obs = file.add("OBS Studio", launch(r"C:\Program Files\obs-studio\obs64.exe"));
        assert_eq!(file.add("OBS", launch(r"c:/program files/obs-studio/./OBS64.exe")), obs);
        assert_eq!(file.tools.len(), 1);
        assert_ne!(
            file.add("OBS portable", Launch { arguments: "--portable".into(), ..launch(r"C:\Program Files\obs-studio\obs64.exe") }),
            obs
        );

        file.tools[0].launch.arguments = "--startreplaybuffer".into();
        let again = file.add("OBS Studio", launch(r"C:\Program Files\obs-studio\obs64.exe"));
        assert_eq!(again, format!("{obs}_2"), "the edited one still has the plain id");
    }

    #[test]
    fn paths_compare_without_case_slashes_or_dots() {
        assert_eq!(canonical_path(r"\\?\C:\Games\..\Apps\Tool.exe"), canonical_path("c:/apps/./TOOL.exe"));
        assert_eq!(canonical_path(r"\\server\share\a.exe"), r"\\server\share\a.exe");
        assert_eq!(canonical_path("100%/a"), r"100%\a");
        assert_eq!(canonical_path(r"%NO_SUCH_VARIABLE_HERE%\a"), r"%no_such_variable_here%\a");
    }

    #[test]
    fn the_file_keeps_name_order_and_keys_it_does_not_know() {
        let (_dir, paths) = paths();
        std::fs::create_dir_all(paths.software().parent().unwrap()).unwrap();
        std::fs::write(paths.software(), r#"{"future":7,"tools":[{"id":"a","name":"Vortex","launch":{"target":"v"},"note":"x"}]}"#)
            .unwrap();
        SoftwareFile::update(&paths, |f| {
            f.add("discord", launch("d"));
        })
        .unwrap();
        let file = SoftwareFile::load(&paths);
        assert_eq!(file.tools.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["discord", "Vortex"]);
        assert_eq!(file.extra["future"], 7);
        assert_eq!(file.tools[1].extra["note"], "x");
        assert!(!file.in_library, "the ☰ menu alone at first");
    }

    #[test]
    fn tools_enter_the_collection_only_when_asked_and_leave_it_without_losing_what_the_user_set() {
        let (_dir, paths) = paths();
        let mut id = String::new();
        SoftwareFile::update(&paths, |f| id = f.add("OBS Studio", launch("obs"))).unwrap();
        assert!(!sync_library(&paths, |_| None).unwrap());
        assert!(Library::load(&paths).unwrap().games.is_empty());

        SoftwareFile::update(&paths, |f| f.in_library = true).unwrap();
        assert!(sync_library(&paths, |_| Some("/covers/obs.png".into())).unwrap());
        assert!(!sync_library(&paths, |_| Some("/covers/obs.png".into())).unwrap(), "nothing new to write");
        let key = format!("sideload_{id}");
        {
            let lib = Library::load(&paths).unwrap();
            let game = lib.get(&key).unwrap();
            assert!(game.is_software() && game.installed);
            assert_eq!(game.title, "OBS Studio");
            assert_eq!(Launch::of(game.meta.as_deref().unwrap()).unwrap().target, "obs");
        }

        json_store::update::<LocalMetaFile, _>(&paths.local_meta(), |f| {
            f.games[&id].notes = Some("scenes".into());
            Ok(())
        })
        .unwrap();
        SoftwareFile::update(&paths, |f| f.in_library = false).unwrap();
        assert!(sync_library(&paths, |_| None).unwrap());
        assert!(Library::load(&paths).unwrap().get(&key).is_none());

        SoftwareFile::update(&paths, |f| f.in_library = true).unwrap();
        sync_library(&paths, |_| None).unwrap();
        let lib = Library::load(&paths).unwrap();
        assert_eq!(lib.get(&key).unwrap().meta.as_deref().unwrap().notes.as_deref(), Some("scenes"));
    }

    #[test]
    fn games_of_other_sources_stay_where_they_are() {
        let (_dir, paths) = paths();
        json_store::write(
            &paths.sideload_library(),
            &json!({"games": [{"runner": "sideload", "app_name": "mine", "title": "Mine"}], "other": 1}),
        )
        .unwrap();
        SoftwareFile::update(&paths, |f| {
            f.add("Tool", launch("t"));
            f.in_library = true;
        })
        .unwrap();
        sync_library(&paths, |_| None).unwrap();
        SoftwareFile::update(&paths, |f| f.tools.clear()).unwrap();
        sync_library(&paths, |_| None).unwrap();
        let doc = json_store::read_value(&paths.sideload_library()).unwrap();
        assert_eq!(doc, json!({"games": [{"runner": "sideload", "app_name": "mine", "title": "Mine"}], "other": 1}));
    }
}
