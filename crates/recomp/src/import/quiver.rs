//! Quiver Launcher's `installs.json`, with the folder it installs into from `apps-folder.json`.

mod v3;

use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;

use super::{first_dir, Entry};
use crate::{Os, Ref, Source};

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

pub(super) fn read(data: &Path) -> Vec<Entry> {
    let apps: AppsFolder = super::json(&data.join("apps-folder.json"));
    let apps = if apps.path.is_empty() { data.join("apps") } else { data.join(apps.path) };
    let installs: BTreeMap<String, serde_json::Value> = super::json(&data.join("installs.json"));
    let current = installs.into_iter().filter_map(|(id, install)| entry(id, serde_json::from_value(install).ok()?, data, &apps));
    current.chain(v3::read(data)).collect()
}

fn entry(id: String, install: Install, data: &Path, apps: &Path) -> Option<Entry> {
    let named = |name: &Option<String>| name.clone().filter(|n| !n.trim().is_empty());
    if install.installer.is_some() || install.setup || (install.folder.is_empty() && install.dir.is_none()) {
        return None;
    }
    let folder = apps.join(named(&install.dir).unwrap_or_else(|| install.folder.clone()));
    let prefix = match named(&install.launch.prefix) {
        Some(prefix) => first_dir([(folder.join(&prefix), folder.join(prefix))]),
        None => first_dir([(data.join("proton").join(&install.folder), data.join("proton").join(&install.folder))]),
    };
    let program = named(&install.program).map(|p| apps.join(p)).or_else(|| named(&install.launch.executable).map(|p| folder.join(p)));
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
