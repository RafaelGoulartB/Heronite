//! Quiver Launcher's `installs.json`, with the folder it installs into from `apps-folder.json`.

mod portable;
mod v3;

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use serde::Deserialize;

use super::{first_dir, Entry};
use crate::{Os, Ref, Source};

pub(super) use portable::link_command;

#[derive(Default, Deserialize)]
#[serde(default)]
struct AppsFolder {
    path: String,
}

/// Times in milliseconds since 1970.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Install {
    version: String,
    /// Its folder in the one Quiver installs into, unless `dir` says where it is.
    folder: String,
    dir: Option<String>,
    /// The programs the catalogue names, by name or pattern.
    executables: Vec<String>,
    /// A program the player picked.
    program: Option<String>,
    launch: Launch,
    /// A Windows build on Linux.
    wine: bool,
    /// A Windows installer put it where it is, and is what updates it.
    installer: Option<String>,
    setup: bool,
    checksum: String,
    filename: String,
    installed_at: f64,
    updated_at: f64,
    last_played: f64,
    /// Seconds.
    play_time: f64,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Launch {
    executable: Option<String>,
    prefix: Option<String>,
}

/// The folders to look for Quiver's libraries in, the first to be believed first: `installed` is that
/// of an installed Quiver 4, `installed_3` that of Quiver 3, `link` is [`link_command`] and `log`
/// what the updater of Quiver 3 wrote.
pub(super) fn libraries(installed: Option<PathBuf>, installed_3: Option<PathBuf>, link: Option<&str>, log: &str) -> Vec<PathBuf> {
    let ran_from = portable::ran_from(log);
    // Installing Quiver takes the links from a portable copy, and uninstalling it leaves its library
    // behind: while a portable copy has the links, no other Quiver 4 is installed.
    let in_use = link.and_then(portable::registered);
    let portable = ran_from.iter().filter_map(|root| portable::library(root));
    // An install adopted by Quiver 4 can still be in the old library. Prefer the new record.
    in_use.into_iter().chain(installed).chain(portable).chain(ran_from.iter().cloned()).chain(installed_3).collect()
}

/// `path` of one of Quiver's files. A portable copy writes `./Apps` for what is in its own folder.
fn resolve(base: &Path, path: &str) -> PathBuf {
    if Path::new(path).is_absolute() {
        return path.into();
    }
    let mut out = PathBuf::new();
    for part in base.join(path).components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            part => out.push(part),
        }
    }
    out
}

pub(super) fn read(data: &Path) -> Vec<Entry> {
    let apps: AppsFolder = super::json(&data.join("apps-folder.json"));
    let base = portable::root(data).unwrap_or(data);
    let apps = if apps.path.is_empty() { data.join("apps") } else { resolve(base, &apps.path) };
    let installs: BTreeMap<String, serde_json::Value> = super::json(&data.join("installs.json"));
    let current = installs.into_iter().filter_map(|(id, install)| entry(id, serde_json::from_value(install).ok()?, data, &apps));
    current.chain(v3::read(data)).collect()
}

fn entry(id: String, install: Install, data: &Path, apps: &Path) -> Option<Entry> {
    let named = |name: &Option<String>| name.clone().filter(|n| !n.trim().is_empty());
    if install.installer.is_some() || install.setup || (install.folder.is_empty() && install.dir.is_none()) {
        return None;
    }
    let portable = portable::root(data);
    let base = portable.unwrap_or(apps);
    let folder = named(&install.dir).map_or_else(|| apps.join(&install.folder), |dir| resolve(base, &dir));
    // Relative to the game's folder, unless a portable copy says `./`, or `/` for its drive.
    let launch = |path: String| match (portable, Path::new(&path).components().next()) {
        (Some(root), Some(Component::CurDir | Component::ParentDir | Component::RootDir)) => resolve(root, &path),
        _ => folder.join(path),
    };
    let prefix = match named(&install.launch.prefix).map(launch) {
        Some(prefix) => first_dir([(prefix.clone(), prefix)]),
        None => first_dir([(data.join("proton").join(&install.folder), data.join("proton").join(&install.folder))]),
    };
    let program = named(&install.program).map(|p| resolve(base, &p)).or_else(|| named(&install.launch.executable).map(launch));
    let seconds = |ms: f64| (ms / 1000.) as i64;
    // One the player added is named by its repository: `github:owner/name`.
    let repo = id.split_once(':').filter(|(server, _)| *server == "github").map(|(_, repo)| format!("https://github.com/{repo}"));
    Some(Entry {
        reference: repo.is_none().then(|| Ref { source: Source::Quiver, id: id.clone() }),
        id,
        repo: repo.unwrap_or_default(),
        // Quiver keeps emulators and tools too: what is no recomp of a catalogue has no name here.
        name: String::new(),
        game: String::new(),
        version: install.version,
        os: if install.wine { Os::Windows } else { Os::THIS },
        program,
        programs: install.executables,
        folder,
        asset: install.filename,
        sha256: install.checksum.strip_prefix("sha256:").unwrap_or_default().to_ascii_lowercase(),
        files: None,
        at: seconds(install.installed_at.max(install.updated_at)),
        prefix: prefix.filter(|_| install.wine),
        played: install.play_time.max(0.) as u64,
        last_played: seconds(install.last_played),
        sessions: Vec::new(),
    })
}
