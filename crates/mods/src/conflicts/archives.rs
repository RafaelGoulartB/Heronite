//! Feed assets inside numbered PAKs through the same load-order accounting
//! as loose files. Keep mixed PAK/loose overlaps separate: the loader, not
//! the position of the loose layer, determines their priority.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use heronite_i18n::{tr, trn};

use super::FileOwners;
use crate::fluffy::{loose, pak_index, paks};
use crate::layers::Layer;
use crate::paths::GameDirs;

#[derive(Default)]
pub(super) struct Scan {
    // Aggregate assets with the same writers, often thousands per mod.
    pub files: HashMap<Vec<usize>, usize>,
    // Keep archive names per competing chain, never a row for every hash.
    pub overlaps: BTreeMap<Vec<usize>, BTreeSet<String>>,
    pub warnings: Vec<String>,
    pub conflicting: HashMap<usize, BTreeSet<String>>,
}

pub(super) fn scan(
    layers: &[Layer<'_>],
    dirs: &GameDirs,
    game: Option<&Path>,
    forced: bool,
    mut sources: Vec<(usize, String)>,
    loose_files: &HashMap<String, FileOwners>,
) -> Scan {
    let mut scan = Scan::default();
    if sources.is_empty() {
        return scan;
    }
    if let Some(game) = game.filter(|_| forced) {
        let paths: Vec<_> = layers.iter().map(|l| l.path(dirs)).chain([dirs.overwrite()]).collect();
        let roots: Vec<_> = std::iter::once(game).chain(paths.iter().map(PathBuf::as_path)).collect();
        if loose::visible(&roots, "dinput8.dll").is_none() {
            scan.warnings.push(tr!("Force pak_mods is on, but REFramework was not detected. Install a compatible loader or turn off Force pak_mods in the Game tab.").into());
        } else if paks::directory_enabled(&roots) != Ok(true) {
            scan.warnings.push(tr!("Force pak_mods is on, but REFramework’s PAK directory loading is off or unreadable. Check the Alternate PAK Folder setting or turn off Force pak_mods in the Game tab.").into());
        }
    }
    let game_version = game.and_then(pak_index::game_version);
    let mut budget = pak_index::MAX_ENTRIES;
    let mut assets = Vec::new();
    sources.sort_by_cached_key(|(position, name)| (*position, name.to_lowercase()));
    for (index, (position, name)) in sources.iter().enumerate() {
        let layer = layers[*position];
        match pak_index::read(&layer.path(dirs).join(name), &mut budget) {
            Ok((major, ids)) => {
                if let Some(version) = game_version.filter(|v| *v != major) {
                    scan.warnings.push(pak_index::Problem::Version(major, version).message(layer.name(), name));
                }
                assets.extend(ids.into_iter().map(|id| (id, index)));
            }
            Err(e) => {
                // Unknown contents cannot be claimed as fully overridden.
                *scan.files.entry(vec![*position]).or_default() += 1;
                scan.warnings.push(e.message(layer.name(), name));
            }
        }
    }
    if assets.is_empty() {
        return scan;
    }
    assets.sort_unstable();
    assets.dedup();
    let mut mixed = BTreeMap::new();
    for (path, owners) in loose_files {
        if loose::natives(path).is_none() {
            continue;
        }
        let id = pak_index::path_id(path);
        let start = assets.partition_point(|&(asset, _)| asset < id);
        for &(_, index) in assets[start..].iter().take_while(|(asset, _)| *asset == id) {
            let loose = *owners.layers.last().unwrap();
            let (count, example) = mixed.entry((index, loose)).or_insert((0usize, path));
            *count += 1;
            *example = (*example).min(path);
        }
    }
    for ((index, loose), (count, path)) in mixed {
        let (position, file) = &sources[index];
        let packed = layers[*position].name();
        let other = layers[loose].name();
        scan.warnings.push(trn!(
            count,
            "{packed} ({file}) and {other} both supply {path}. The loader determines which copy wins.",
            "{packed} ({file}) and {other} share {n} loose files, including {path}. The loader determines which copy wins.",
            packed,
            file,
            other,
            path
        ));
    }
    // A layer may ship several PAKs with the same asset. It is only one
    // writer for conflict counts, even when multiple filenames are shown.
    let mut writers = Vec::new();
    let mut internal = BTreeSet::new();
    for group in assets.chunk_by(|a, b| a.0 == b.0) {
        writers.clear();
        let mut previous = None;
        for &(_, index) in group {
            let (position, _) = &sources[index];
            if writers.last() != Some(position) {
                writers.push(*position);
            } else if let Some(other) = previous {
                internal.insert((other, index));
            }
            previous = Some(index);
        }
        if writers.len() > 1 {
            let names = scan.overlaps.entry(writers.clone()).or_default();
            for &(_, index) in group {
                let (position, name) = &sources[index];
                if !names.contains(name) {
                    names.insert(name.clone());
                }
                let files = scan.conflicting.entry(*position).or_default();
                if !files.contains(name) {
                    files.insert(name.clone());
                }
            }
        }
        if let Some(count) = scan.files.get_mut(&writers) {
            *count += 1;
        } else {
            scan.files.insert(writers.clone(), 1);
        }
    }
    for (earlier, later) in internal {
        let (position, winner) = &sources[later];
        let other = &sources[earlier].1;
        scan.warnings.push(tr!(
            "{name} — {winner} overrides assets in {other} within the same mod.",
            name = layers[*position].name(),
            winner,
            other
        ));
    }
    scan
}
