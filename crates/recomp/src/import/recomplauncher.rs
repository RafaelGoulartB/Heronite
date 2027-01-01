//! RecompLauncher's `library.json`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::{first_dir, Entry};
use crate::{Os, Ref, Source};

#[derive(Default, Deserialize)]
#[serde(default)]
struct Library {
    installed: BTreeMap<String, serde_json::Value>,
}

/// Times in seconds since 1970.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Installed {
    name: String,
    game: String,
    /// `owner/name`, or `server/owner/name` on a developer's own server. Empty for a folder the player added.
    repo: String,
    tag: String,
    version: String,
    path: PathBuf,
    /// The program, relative to `path`.
    exe: Option<PathBuf>,
    asset: String,
    sha256: String,
    installed_at: i64,
    updated_at: i64,
    played_secs: u64,
    last_played: i64,
    files: Vec<PathBuf>,
    /// When each play started, and its seconds.
    sessions: Vec<(i64, u64)>,
    /// A Windows build on Linux.
    proton: bool,
}

/// The project's page. A GitHub owner has no dot in its name: a server does.
fn address(repo: &str) -> String {
    match repo.split_once('/') {
        Some((first, _)) if first.contains('.') => format!("https://{repo}"),
        Some(_) => format!("https://github.com/{repo}"),
        None => String::new(),
    }
}

pub(super) fn read(data: &Path) -> Vec<Entry> {
    let library: Library = super::json(&data.join("library.json"));
    let games = library.installed.into_iter();
    games.filter_map(|(id, game)| Some(entry(id, serde_json::from_value(game).ok()?, data))).collect()
}

fn entry(id: String, game: Installed, data: &Path) -> Entry {
    // Every Windows game runs in one prefix, Proton's or Wine's.
    let proton = data.join("proton");
    let prefix = first_dir([(proton.join("pfx/drive_c"), proton.clone()), (proton.join("wine/drive_c"), proton.join("wine"))]);
    Entry {
        reference: Some(Ref { source: Source::RecompLauncher, id: id.clone() }),
        id,
        repo: address(&game.repo),
        name: game.name,
        game: game.game,
        version: if game.tag.is_empty() { game.version } else { game.tag },
        os: if game.proton { Os::Windows } else { Os::THIS },
        program: game.exe.filter(|exe| !exe.as_os_str().is_empty()).map(|exe| game.path.join(exe)),
        programs: Vec::new(),
        folder: game.path,
        asset: game.asset,
        sha256: game.sha256.to_ascii_lowercase(),
        files: Some(
            game.files.iter().map(|f| f.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/")).collect(),
        ),
        at: game.installed_at.max(game.updated_at),
        prefix: prefix.filter(|_| game.proton),
        played: game.played_secs,
        last_played: game.last_played,
        sessions: game.sessions,
    }
}
