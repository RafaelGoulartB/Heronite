//! Detect game updates by comparing the original files seen before applying
//! mods. Only record a new baseline after a successful deployment.

use std::fs;
use std::path::Path;
use std::time::UNIX_EPOCH;

use crate::fsutil::entries;
use crate::games::{KnownGame, LooseLoader};
use crate::paths::{GameDirs, ModsRoot};

const FILE: &str = ".mod-game-build.json";

pub(crate) fn snapshot(game: &KnownGame, dirs: &GameDirs, dir: &Path) -> Option<Vec<u8>> {
    let world = game.loader == LooseLoader::World;
    if !world && game.paks.is_none() {
        return None;
    }
    // Numbered PAKs in a live mount or a stale deployment are not updates.
    let root = ModsRoot::at(dirs.root().parent()?.to_path_buf());
    if crate::deployment::in_use(&root, dir) {
        return None;
    }
    let mut files = Vec::new();
    for (name, folder) in entries(dir) {
        let lower = name.to_ascii_lowercase();
        let relevant = if world { lower == "monsterhunterworld.exe" } else { lower.starts_with("re_chunk_") && lower.ends_with(".pak") };
        if folder || !relevant {
            continue;
        }
        let meta = fs::metadata(dir.join(&name)).ok()?;
        let modified = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs();
        files.push((lower, meta.len(), modified));
    }
    if files.is_empty() {
        return None;
    }
    files.sort_unstable();
    serde_json::to_vec(&files).ok()
}

pub(crate) fn changed(game: &KnownGame, dirs: &GameDirs, dir: &Path) -> bool {
    let Ok(previous) = fs::read(dirs.root().join(FILE)) else { return false };
    snapshot(game, dirs, dir).is_some_and(|current| current != previous)
}

pub(crate) fn record(dirs: &GameDirs, snapshot: &[u8]) {
    if let Err(err) = heronite_data::temps::write_atomic(&dirs.root().join(FILE), snapshot, Some(0o644)) {
        log::warn!("mods: could not record game build: {err}");
    }
}
