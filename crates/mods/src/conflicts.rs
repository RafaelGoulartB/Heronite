//! Which enabled mod wins each file: the later mod of the load order does.

#[cfg(test)]
mod archive_tests;
mod archives;

use std::collections::{BTreeSet, HashMap, HashSet};

use crate::catalog::InstalledMod as InstalledGroup;
use crate::fluffy::{self, loose, paks};
use crate::games::{self, KnownGame};
use crate::model::ModList;
use crate::order::LayerId;
use crate::paths::GameDirs;

/// Count distinct installed mods, keeping overrides within a mod separate.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ConflictCounts {
    pub mods_overridden: usize,
    pub overriding_mods: usize,
    pub layers_overridden: usize,
    pub overriding_layers: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModConflicts<Id = String> {
    pub counts: ConflictCounts,
    /// Entries this one wins files from, and how many files, most files first.
    pub overrides: Vec<(Id, usize)>,
    /// PAKs in this row sharing internal assets with another layer.
    pub pak_files: BTreeSet<String>,
    /// Entries that win files from this one.
    pub overridden_by: Vec<(Id, usize)>,
    /// Every file of this entry is won by a later entry.
    pub fully_overridden: bool,
    /// Indices in Conflicts.files, so large writer chains are stored once.
    pub files: Vec<usize>,
    pub overwritten: usize,
}

impl<Id> ModConflicts<Id> {
    pub fn has_conflicts(&self) -> bool {
        !self.overrides.is_empty() || !self.overridden_by.is_empty() || !self.pak_files.is_empty() || !self.files.is_empty()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConflictFile {
    pub path: String,
    pub layers: Vec<LayerId>,
    pub overwrite: Option<Write>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Write {
    File,
    Deleted,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Conflicts {
    pub files: Vec<ConflictFile>,
    /// Reported during the same scan, for effective layers only.
    pub loader_warning: Option<loose::Warning>,
    pub compatibility_warnings: Vec<String>,
    /// Raw archive-to-archive stats. A download may span several installed mods.
    pub per_mod: HashMap<String, ModConflicts>,
    /// Conflicts between installed mods. Standalone rows use their package ID.
    pub per_group: HashMap<String, ModConflicts>,
    /// Installed-mod conflicts restricted to one package in a multi-package mod.
    pub per_package: HashMap<String, HashMap<String, ModConflicts>>,
    /// One entry per applied layer, including conflicts within a download.
    pub per_layer: HashMap<LayerId, ModConflicts<LayerId>>,
}

impl Conflicts {
    /// Single-package mods already have the exact report for that package.
    pub fn package(&self, group: &str, package: &str) -> Option<&ModConflicts> {
        match self.per_package.get(group) {
            Some(packages) => packages.get(package),
            None => self.per_group.get(group),
        }
    }
}

#[derive(Default)]
struct FileOwners {
    path: String,
    written: Option<Write>,
    // Keep true layer positions until we can find the last writer from
    // each archive and group for this particular file.
    layers: Vec<usize>,
}

#[derive(Default)]
struct ConflictStats {
    overrides: HashMap<u32, usize>,
    overridden_by: HashMap<u32, usize>,
    files: usize,
    lost: usize,
    layers_overridden: HashSet<usize>,
    overriding_layers: HashSet<usize>,
}

impl ConflictStats {
    fn counts(&self) -> ConflictCounts {
        ConflictCounts {
            mods_overridden: self.overrides.len(),
            overriding_mods: self.overridden_by.len(),
            layers_overridden: self.layers_overridden.len(),
            overriding_layers: self.overriding_layers.len(),
        }
    }

    // Writers are sorted from highest to lowest priority, once per installed mod.
    fn record(&mut self, writers: &[usize], rank: usize, count: usize, masked: bool) {
        self.files += count;
        if masked || rank > 0 {
            self.lost += count;
        }
        for &higher in &writers[..rank] {
            *self.overridden_by.entry(higher as u32).or_default() += count;
        }
        for &lower in &writers[rank + 1..] {
            *self.overrides.entry(lower as u32).or_default() += count;
        }
    }
}

/// Compares the files of the enabled mods (paths compared ignoring case, as
/// the game would see them).
pub fn compute(dirs: &GameDirs, list: &ModList) -> Conflicts {
    compute_for(dirs, list, games::find(None, &list.title), loose::Layout::Original, None)
}

/// Use the resolved game profile even when the user renamed a Steam game.
pub fn compute_for(
    dirs: &GameDirs,
    list: &ModList,
    known: Option<&KnownGame>,
    layout: loose::Layout,
    game_dir: Option<&std::path::Path>,
) -> Conflicts {
    let mut needs_loader = false;
    let layers = crate::layers::enabled_layers(list);
    let mut mods = Vec::new();
    let mut archives = HashMap::new();
    let layer_archives: Vec<_> = layers
        .iter()
        .map(|layer| {
            let id = layer.entry.id.as_str();
            *archives.entry(id).or_insert_with(|| {
                let index = mods.len();
                mods.push(id);
                index as u32
            })
        })
        .collect();
    let mut groups = Vec::new();
    let mut split = Vec::new();
    let mut layer_groups = HashMap::<(&str, Option<usize>), Vec<usize>>::new();
    for group in crate::catalog::installed_mods(list) {
        let index = groups.len();
        let members = group.members();
        let id = if group.is_standalone(list) { members[0].1.id.clone() } else { group.id() };
        split.push(members.len() > 1);
        groups.push((id, ConflictStats::default()));
        match group {
            InstalledGroup::Downloads(downloads) => {
                for (_, entry) in downloads {
                    for layer in crate::layers::layers(entry) {
                        layer_groups.entry((entry.id.as_str(), layer.part.map(|(i, _)| i))).or_default().push(index);
                    }
                }
            }
            InstalledGroup::Fluffy { options, .. } => {
                for row in options.rows {
                    layer_groups.entry((row.entry.id.as_str(), Some(row.index))).or_default().push(index);
                }
            }
        }
    }
    // Lower-cased path to the mods that have it, in load order.
    let mut owners: HashMap<String, FileOwners> = HashMap::new();
    let memberships: Vec<_> = layers
        .iter()
        .map(|layer| layer_groups.get(&(layer.entry.id.as_str(), layer.part.map(|(i, _)| i))).map_or(&[][..], Vec::as_slice))
        .collect();
    let mut numbered = Vec::new();
    let roots: Vec<_> = layers.iter().map(|layer| layer.path(dirs)).collect();
    use crate::deployment::Planner;
    let planner = crate::providers::planner(known, layout, &layers, list.force_pak_mods);
    let projection = game_dir.map(|dir| planner.resolve(dir, &roots, &dirs.overwrite())).transpose();
    // Without a game directory we can still preview store-specific loose paths.
    let fallback = if matches!(&projection, Ok(Some(_))) { loose::Layout::Original } else { layout };
    let mut packed_paths = HashMap::new();
    for (position, layer) in layers.iter().enumerate() {
        let renumber = known.is_some_and(|p| p.paks.is_some()) && paks::automatic(layer.entry);
        let planned = projection.as_ref().ok().and_then(Option::as_ref).and_then(|plan| plan.get(&position));
        fallback.walk(layer, &roots[position], |source, rel, is_file| {
            let rel = planned.and_then(|plan| plan.get(source)).map_or(rel, String::as_str);
            // Numbered filenames differ, but assets inside can still conflict.
            if renumber && is_file && paks::is_pak(rel) {
                numbered.push((position, source.to_string()));
                if planned.is_some() {
                    packed_paths.insert(rel.to_lowercase(), position);
                }
                return;
            }
            if !needs_loader && is_file && known.is_some_and(|game| loose::needs_loader(game, rel)) {
                needs_loader = true;
            }
            let file = owners.entry(rel.to_lowercase()).or_default();
            file.path = rel.to_string();
            let writers = &mut file.layers;
            if writers.last() != Some(&position) {
                writers.push(position);
            }
        });
    }

    // Linux deletion markers can mask an entire directory. Ignore internal
    // overlay bookkeeping and record the actual path the player sees.
    let mut deleted = HashSet::new();
    crate::fsutil::walk_files(&dirs.overwrite(), &mut |rel, meta| {
        let (dir, name) = rel.rsplit_once('/').unwrap_or(("", rel));
        if name.starts_with(".wh..wh.") {
            return;
        }
        if crate::overwrite::is_whiteout(rel, meta) {
            let name = name.strip_prefix(".wh.").unwrap_or(name);
            deleted.insert(if dir.is_empty() { name.to_lowercase() } else { format!("{dir}/{name}").to_lowercase() });
        } else if let Some(file) = owners.get_mut(&rel.to_lowercase()) {
            file.written = Some(Write::File);
        }
    });
    if !deleted.is_empty() {
        for (path, position) in packed_paths {
            if deleted.contains(&path) {
                owners.insert(path.clone(), FileOwners { path, layers: vec![position], written: Some(Write::Deleted) });
            }
        }
        for (path, file) in &mut owners {
            if deleted.contains(path) || path.match_indices('/').any(|(i, _)| deleted.contains(&path[..i])) {
                file.written = Some(Write::Deleted);
            }
        }
    }
    let forced = list.force_pak_mods && known.and_then(|g| g.paks).is_some_and(|p| p.directory);
    let mut scan = archives::scan(&layers, dirs, game_dir, forced, numbered, &owners);
    if let Err(error) = projection {
        scan.warnings.push(error);
    }
    if let Some((game, dir)) = known.zip(game_dir) {
        if list.active && !layers.is_empty() && fluffy::game_build::changed(game, dirs, dir) {
            scan.warnings.insert(
                0,
                heronite_i18n::tr!(
                    "Game files changed since the last modded launch. Check that your mods and loader support the current game version."
                )
                .into(),
            );
        }
    }
    let mut mod_paks = vec![BTreeSet::new(); mods.len()];
    let mut group_paks = vec![BTreeSet::new(); groups.len()];
    for (&position, names) in &scan.conflicting {
        mod_paks[layer_archives[position] as usize].extend(names.iter().cloned());
        for &group in memberships[position] {
            group_paks[group].extend(names.iter().cloned());
        }
    }

    let mut over: Vec<HashMap<u32, usize>> = vec![HashMap::new(); mods.len()];
    let mut under: Vec<HashMap<u32, usize>> = vec![HashMap::new(); mods.len()];
    let mut counts = vec![0usize; mods.len()];
    let mut lost = vec![0usize; mods.len()];
    let mut layer_stats: Vec<_> = layers.iter().map(|_| ConflictStats::default()).collect();
    let mut who = Vec::new();
    let mut file_groups = Vec::new();
    let mut file_packages = Vec::new();
    let mut package_stats = HashMap::<(usize, u32), ConflictStats>::new();
    let loose_files = owners.values().map(|file| (&file.layers, 1, file.written.is_some()));
    let packed_files = scan.files.iter().map(|(layers, &count)| (layers, count, false));
    for (writers, count, masked) in loose_files.chain(packed_files) {
        for (i, &lower) in writers.iter().enumerate() {
            let higher = &writers[i + 1..];
            layer_stats[lower].files += count;
            layer_stats[lower].lost += count * usize::from(masked || !higher.is_empty());
            for &upper in higher {
                *layer_stats[upper].overrides.entry(lower as u32).or_default() += count;
                *layer_stats[lower].overridden_by.entry(upper as u32).or_default() += count;
            }
        }
        who.clear();
        file_groups.clear();
        file_packages.clear();
        for &position in writers.iter().rev() {
            let archive = layer_archives[position];
            if !who.iter().any(|&(id, _)| id == archive) {
                who.push((archive, position));
            }
            for &group in memberships[position] {
                let rank = file_groups.iter().position(|&id| id == group).unwrap_or_else(|| {
                    file_groups.push(group);
                    file_groups.len() - 1
                });
                if split[group] && !file_packages.contains(&(rank, archive)) {
                    file_packages.push((rank, archive));
                }
            }
        }
        // Each logical mod appears once, ordered by its last writer for this
        // path. Interleaved packages must not inflate a mod's badge count.
        let internal = file_groups.len() == 1 && writers.len() > 1;
        for (rank, &group) in file_groups.iter().enumerate() {
            groups[group].1.record(&file_groups, rank, count, masked);
            if internal {
                groups[group].1.layers_overridden.extend(&writers[..writers.len() - 1]);
            }
        }
        // Compare the same mods on just this package's paths. Siblings can
        // mask a whole package without counting as another installed mod.
        for &(rank, archive) in &file_packages {
            let stats = package_stats.entry((file_groups[rank], archive)).or_default();
            stats.record(&file_groups, rank, count, masked || who[0].0 != archive);
            if internal {
                let (winning_archive, winner) = who[0];
                if archive == winning_archive {
                    stats.layers_overridden.extend(&writers[..writers.len() - 1]);
                } else {
                    stats.overriding_layers.insert(winner);
                }
            }
        }
        for (k, &(w, _)) in who.iter().enumerate() {
            counts[w as usize] += count;
            if masked || k > 0 {
                lost[w as usize] += count;
            }
            for &(l, _) in &who[k + 1..] {
                *over[w as usize].entry(l).or_default() += count;
                *under[l as usize].entry(w).or_default() += count;
            }
        }
    }

    let named = |m: &HashMap<u32, usize>, ids: &[&str]| {
        let mut v: Vec<(String, usize)> = m.iter().map(|(&i, &n)| (ids[i as usize].to_string(), n)).collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        v
    };
    let mut per_mod: HashMap<_, _> = mods
        .iter()
        .enumerate()
        .map(|(i, id)| {
            let c = ModConflicts {
                counts: ConflictCounts { mods_overridden: over[i].len(), overriding_mods: under[i].len(), ..Default::default() },
                pak_files: std::mem::take(&mut mod_paks[i]),
                overrides: named(&over[i], &mods),
                overridden_by: named(&under[i], &mods),
                fully_overridden: counts[i] > 0 && lost[i] == counts[i],
                files: vec![],
                overwritten: 0,
            };
            (id.to_string(), c)
        })
        .collect();
    let group_ids: Vec<_> = groups.iter().map(|g| g.0.clone()).collect();
    let group_names: Vec<_> = group_ids.iter().map(String::as_str).collect();
    let mut per_package = HashMap::<String, HashMap<String, ModConflicts>>::new();
    for (group, &multiple) in split.iter().enumerate() {
        if multiple {
            per_package.insert(group_ids[group].clone(), HashMap::new());
        }
    }
    for ((group, archive), stats) in package_stats {
        let details = ModConflicts {
            counts: stats.counts(),
            overrides: named(&stats.overrides, &group_names),
            overridden_by: named(&stats.overridden_by, &group_names),
            fully_overridden: stats.lost == stats.files,
            ..Default::default()
        };
        per_package.entry(group_ids[group].clone()).or_default().insert(mods[archive as usize].to_owned(), details);
    }
    for (&position, names) in &scan.conflicting {
        for &group in memberships[position] {
            if let Some(package) = per_package.get_mut(&group_ids[group]).and_then(|m| m.get_mut(&layers[position].entry.id)) {
                package.pak_files.extend(names.iter().cloned());
            }
        }
    }
    let mut per_group: HashMap<_, _> = groups
        .into_iter()
        .zip(group_paks)
        .map(|((id, stats), pak_files)| {
            let c = ModConflicts {
                counts: stats.counts(),
                pak_files,
                overrides: named(&stats.overrides, &group_names),
                overridden_by: named(&stats.overridden_by, &group_names),
                fully_overridden: stats.files > 0 && stats.lost == stats.files,
                files: vec![],
                overwritten: 0,
            };
            (id, c)
        })
        .collect();
    let layer_ids: Vec<_> = layers.iter().map(|layer| layer.id()).collect();
    let layer_peers = |peers: HashMap<u32, usize>| {
        let mut peers: Vec<_> = peers.into_iter().collect();
        peers.sort_by_key(|&(position, n)| (std::cmp::Reverse(n), position));
        peers.into_iter().map(|(position, n)| (layer_ids[position as usize].clone(), n)).collect()
    };
    let mut per_layer: HashMap<_, _> = layer_ids
        .iter()
        .cloned()
        .zip(layer_stats)
        .enumerate()
        .map(|(position, (id, stats))| {
            // Layer peers are needed individually for the file inspector, but
            // several of them may belong to just one other installed mod.
            let count = |peers: &HashMap<u32, usize>| {
                let mut mods = HashSet::new();
                let mut internal = 0;
                for &peer in peers.keys() {
                    let owners = memberships[peer as usize];
                    if owners.iter().all(|g| memberships[position].contains(g)) {
                        internal += 1;
                    } else {
                        mods.extend(owners.iter().copied().filter(|g| !memberships[position].contains(g)));
                    }
                }
                (mods.len(), internal)
            };
            let (mods_overridden, layers_overridden) = count(&stats.overrides);
            let (overriding_mods, overriding_layers) = count(&stats.overridden_by);
            (
                id,
                ModConflicts {
                    counts: ConflictCounts { mods_overridden, overriding_mods, layers_overridden, overriding_layers },
                    pak_files: scan.conflicting.remove(&position).unwrap_or_default(),
                    overrides: layer_peers(stats.overrides),
                    overridden_by: layer_peers(stats.overridden_by),
                    fully_overridden: stats.files > 0 && stats.lost == stats.files,
                    files: vec![],
                    overwritten: 0,
                },
            )
        })
        .collect();
    let loader_warning = match (known, game_dir) {
        (Some(game), Some(dir)) if list.active && needs_loader => loose::warning(game, dir, dirs, &layers),
        _ => None,
    };
    let mut files = Vec::new();
    let mut paths: Vec<_> = owners.into_values().filter(|file| file.written.is_some() || file.layers.len() > 1).collect();
    paths.extend(scan.overlaps.into_iter().map(|(layers, names)| FileOwners {
        path: names.into_iter().collect::<Vec<_>>().join(" ↔ "),
        layers,
        written: None,
    }));
    paths.sort_by(|a, b| a.path.cmp(&b.path));
    for file in paths {
        let index = files.len();
        let mut packages = HashSet::new();
        let mut touched = HashSet::new();
        for &i in &file.layers {
            let layer = per_layer.get_mut(&layer_ids[i]).unwrap();
            layer.files.push(index);
            layer.overwritten += usize::from(file.written.is_some());
            packages.insert(layers[i].entry.id.as_str());
            for &group in memberships[i] {
                touched.insert(group);
                if let Some(package) = per_package.get_mut(&group_ids[group]).and_then(|m| m.get_mut(&layers[i].entry.id)) {
                    if package.files.last() != Some(&index) {
                        package.files.push(index);
                        package.overwritten += usize::from(file.written.is_some());
                    }
                }
            }
        }
        for id in packages {
            let entry = per_mod.get_mut(id).unwrap();
            entry.files.push(index);
            entry.overwritten += usize::from(file.written.is_some());
        }
        for group in touched {
            let entry = per_group.get_mut(&group_ids[group]).unwrap();
            entry.files.push(index);
            entry.overwritten += usize::from(file.written.is_some());
        }
        files.push(ConflictFile {
            path: file.path,
            layers: file.layers.iter().map(|&i| layer_ids[i].clone()).collect(),
            overwrite: file.written,
        });
    }
    Conflicts { files, per_mod, per_group, per_package, per_layer, loader_warning, compatibility_warnings: scan.warnings }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ModEntry;
    use crate::paths::ModsRoot;
    use std::fs;

    pub(super) fn setup(mods: &[(&str, bool, &[&str])]) -> (tempfile::TempDir, GameDirs, ModList) {
        let t = tempfile::tempdir().unwrap();
        let dirs = ModsRoot::at(t.path()).game("g");
        let mut list = ModList::new("g", "G");
        for (id, enabled, files) in mods {
            for f in *files {
                let p = dirs.mod_dir(id).join(f);
                fs::create_dir_all(p.parent().unwrap()).unwrap();
                fs::write(p, id).unwrap();
            }
            fs::create_dir_all(dirs.mod_dir(id)).unwrap();
            list.mods.push(ModEntry { id: id.to_string(), enabled: *enabled, ..Default::default() });
        }
        (t, dirs, list)
    }

    #[test]
    fn writes_and_deletions_explain_the_effective_winner() {
        let (_t, dirs, list) = setup(&[("a", true, &["Data/Config.ini", "Data/Old/cache"]), ("b", true, &["Data/Config.ini"])]);
        fs::create_dir_all(dirs.overwrite().join("data")).unwrap();
        fs::write(dirs.overwrite().join("data/config.INI"), "game").unwrap();
        fs::write(dirs.overwrite().join("data/.wh.old"), "").unwrap();
        let result = compute(&dirs, &list);
        assert_eq!(result.files.len(), 2);
        assert_eq!(result.files[0].overwrite, Some(Write::File));
        assert_eq!(result.files[1].overwrite, Some(Write::Deleted));
        assert_eq!(result.files[0].layers.iter().map(|id| id.mod_id.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(result.per_mod["a"].overwritten, 2);
        assert!(result.per_mod["b"].fully_overridden);
    }

    #[test]
    fn the_later_mod_wins_ignoring_case() {
        let (_t, dirs, list) = setup(&[
            ("a", true, &["Data/x.esp", "Data/Textures/t.dds", "Data/only-a.txt"]),
            ("b", true, &["data/textures/T.DDS", "Data/x.esp"]),
            ("off", false, &["Data/x.esp"]),
            ("c", true, &["Data/x.esp"]),
        ]);
        let c = compute(&dirs, &list);
        assert_eq!(c.per_mod.len(), 3, "disabled mods are left out");
        let a = &c.per_mod["a"];
        assert_eq!(a.overridden_by, [("b".to_string(), 2), ("c".to_string(), 1)]);
        assert!(a.overrides.is_empty() && !a.fully_overridden, "only-a.txt is still its own");
        let b = &c.per_mod["b"];
        assert_eq!((b.overrides.clone(), b.overridden_by.clone()), (vec![("a".to_string(), 2)], vec![("c".to_string(), 1)]));
        assert!(!b.fully_overridden);
        let c_ = &c.per_mod["c"];
        assert_eq!(c_.overrides, [("a".to_string(), 1), ("b".to_string(), 1)]);
        assert!(c_.overridden_by.is_empty() && !c_.fully_overridden);
    }

    #[test]
    fn a_mod_whose_files_are_all_taken_is_fully_overridden() {
        let (_t, dirs, list) = setup(&[("a", true, &["f1", "d/f2"]), ("b", true, &["F1", "D/F2", "extra"]), ("empty", true, &[])]);
        let c = compute(&dirs, &list);
        assert!(c.per_mod["a"].fully_overridden);
        assert!(!c.per_mod["b"].fully_overridden);
        assert!(!c.per_mod["empty"].fully_overridden);
    }

    #[test]
    fn fluffy_menus_count_only_their_active_files_against_outside_downloads() {
        let (_t, dirs, mut list) = setup(&[
            ("earlier", true, &["shared", "disabled"]),
            ("base", true, &[]),
            ("addon", true, &[]),
            ("later", true, &["lost", "helmet"]),
        ]);
        let part = |name: &str, bundle: &str, enabled| fluffy::Part {
            name: name.into(),
            bundle: Some(bundle.into()),
            enabled,
            ..Default::default()
        };
        list.mods[1].components = Some(vec![part("Base", "Costumes", true), part("Helmet", "Armor", true)]);
        list.mods[2].components = Some(vec![part("Addon", "Costumes", true), part("Off", "Costumes", false)]);
        for (id, index, files) in [
            ("base", 0, &["shared", "internal"][..]),
            ("base", 1, &["helmet"]),
            ("addon", 0, &["SHARED", "lost", "internal"]),
            ("addon", 1, &["disabled"]),
        ] {
            let path = fluffy::part_dir(&dirs.mod_dir(id), index).join("files");
            fs::create_dir_all(&path).unwrap();
            for file in files {
                fs::write(path.join(file), id).unwrap();
            }
        }

        let groups = crate::catalog::installed_mods(&list);
        let costumes = groups.iter().find(|group| group.name() == "Costumes").unwrap().id();
        let armor = groups.iter().find(|group| group.name() == "Armor").unwrap().id();
        let conflicts = compute(&dirs, &list);
        assert_eq!(conflicts.per_group[&costumes].overrides, [("earlier".to_string(), 1)]);
        assert_eq!(conflicts.per_group[&costumes].overridden_by, [("later".to_string(), 1)]);
        assert!(!conflicts.per_group[&costumes].fully_overridden);
        assert_eq!(conflicts.per_group[&armor].overridden_by, [("later".to_string(), 1)]);
        assert!(conflicts.per_group[&armor].fully_overridden);
        assert!(conflicts.per_mod["addon"].overrides.iter().any(|(id, _)| id == "base"));
        let base = conflicts.package(&costumes, "base").unwrap();
        let addon = conflicts.package(&costumes, "addon").unwrap();
        assert!(base.overridden_by.is_empty(), "exclude sibling packages and the other menu's helmet");
        assert!(base.fully_overridden, "a sibling still wins both files");
        assert_eq!(base.files.len(), 2);
        assert_eq!(addon.overridden_by, [("later".to_string(), 1)]);
        assert_eq!(addon.overrides, [("earlier".to_string(), 1)]);
        assert_eq!(conflicts.package(&armor, "base"), Some(&conflicts.per_group[&armor]));

        list.paused_groups.insert(costumes.clone());
        let conflicts = compute(&dirs, &list);
        assert_eq!(conflicts.per_group[&costumes], ModConflicts::default());
        assert!(conflicts.per_group[&armor].fully_overridden);
    }

    #[test]
    fn package_badges_count_external_mods_instead_of_individual_downloads() {
        let (_t, dirs, mut list) = setup(&[
            ("physics", true, &["coat", "hair", "other"]),
            ("extra", true, &["helm"]),
            ("base", true, &["coat"]),
            ("patch", true, &["hair"]),
            ("second", true, &["coat"]),
            ("third", true, &["hair"]),
        ]);
        for (index, entry) in list.mods.iter_mut().enumerate().take(4) {
            entry.source = crate::ModSource::Nexus { domain: "game".into(), mod_id: 1 + index as u64 / 2, file_id: index as u64 + 1 };
        }
        let report = compute(&dirs, &list);
        let group = "nexus-project-game-1";
        let physics = report.package(group, "physics").unwrap();
        assert_eq!(report.per_mod["physics"].overridden_by.len(), 4);
        assert_eq!(physics.overridden_by.len(), 3);
        assert_eq!(physics.overridden_by, report.per_group[group].overridden_by);
        assert!(!physics.fully_overridden);
        assert!(!report.package(group, "extra").unwrap().has_conflicts());
        assert_eq!(report.package("nexus-project-game-2", "base").unwrap().overrides, [(group.to_owned(), 1)]);
    }

    #[test]
    fn badge_counts_separate_sibling_layers_and_deduplicate_external_mods() {
        let (_t, dirs, mut list) = setup(&[
            ("base", true, &["coat", "helm", "hair"]),
            ("patch", true, &["coat", "helm", "trim"]),
            ("other", true, &["hair", "trim"]),
        ]);
        for (i, entry) in list.mods.iter_mut().take(2).enumerate() {
            entry.source = crate::ModSource::Nexus { domain: "game".into(), mod_id: 1, file_id: i as u64 + 1 };
        }
        let report = compute(&dirs, &list);
        let group = "nexus-project-game-1";
        let counts = report.per_group[group].counts;
        assert_eq!(counts, ConflictCounts { layers_overridden: 1, overriding_mods: 1, ..Default::default() });
        let base = report.package(group, "base").unwrap();
        assert!(base.fully_overridden);
        assert_eq!(base.counts.overriding_layers, 1);
        assert_eq!(base.counts.overriding_mods, 1);
        assert_eq!(report.package(group, "patch").unwrap().counts, counts);
        let layer = |id: &str| report.per_layer[&LayerId { mod_id: id.into(), option: None }].counts;
        assert_eq!(layer("other").mods_overridden, 1);
        assert_eq!(layer("base"), base.counts);
        assert_eq!(layer("patch"), counts);
        list.mods[2].enabled = false;
        let internal = compute(&dirs, &list);
        assert_eq!(internal.per_group[group].counts, ConflictCounts { layers_overridden: 1, ..Default::default() });
    }

    #[test]
    fn interleaved_downloads_count_as_one_mod_per_direction() {
        let (_t, dirs, mut list) =
            setup(&[("base", true, &["coat", "helm"]), ("target", true, &["coat", "helm"]), ("patch", true, &["coat"])]);
        for index in [0, 2] {
            list.mods[index].source = crate::ModSource::Nexus { domain: "game".into(), mod_id: 21, file_id: index as u64 + 1 };
        }
        let project = crate::catalog::installed_mods(&list).into_iter().find(|group| group.members().len() == 2).unwrap().id();
        let conflicts = compute(&dirs, &list);
        let target = &conflicts.per_group["target"];
        assert_eq!(target.overrides, [(project.clone(), 1)]);
        assert_eq!(target.overridden_by, [(project, 1)]);
    }

    #[test]
    fn separate_menus_from_the_same_archive_can_override_each_other() {
        let (_t, dirs, mut list) = setup(&[("pack", true, &[])]);
        list.mods[0].components = Some(
            ["First", "Second"]
                .into_iter()
                .map(|name| fluffy::Part {
                    key: name.into(),
                    name: name.into(),
                    bundle: Some(name.into()),
                    enabled: true,
                    ..Default::default()
                })
                .collect(),
        );
        for index in 0..2 {
            let path = fluffy::part_dir(&dirs.mod_dir("pack"), index).join("files");
            fs::create_dir_all(&path).unwrap();
            fs::write(path.join("shared"), "").unwrap();
        }
        let id = |name| crate::catalog::installed_mods(&list).into_iter().find(|group| group.name() == name).unwrap().id();
        let conflicts = compute(&dirs, &list);
        assert_eq!(conflicts.per_group[&id("First")].overridden_by, [(id("Second"), 1)]);
        assert!(conflicts.per_group[&id("First")].fully_overridden);
        assert_eq!(conflicts.per_group[&id("Second")].overrides, [(id("First"), 1)]);
        assert!(conflicts.per_mod["pack"].overrides.is_empty());
        let layers: Vec<_> = crate::layers::enabled_layers(&list).into_iter().map(|layer| layer.id()).collect();
        let (first, second) = (&layers[0], &layers[1]);
        assert_eq!(conflicts.per_layer[first].overridden_by, [(second.clone(), 1)]);
        assert!(conflicts.per_layer[first].fully_overridden);
        assert_eq!(conflicts.per_layer[second].overrides, [(first.clone(), 1)]);

        assert!(crate::order::move_layers(&mut list, std::slice::from_ref(first), std::slice::from_ref(second), true));
        let reordered = compute(&dirs, &list);
        assert_eq!(reordered.per_layer[first].overrides, [(second.clone(), 1)]);
        assert_eq!(reordered.per_layer[second].overridden_by, [(first.clone(), 1)]);
    }
}
