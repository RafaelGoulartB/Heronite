//! Which enabled mod wins each file: the later mod of the load order does.

#[cfg(test)]
mod archive_tests;
mod archives;

use std::collections::{BTreeSet, HashMap, HashSet};

use crate::fluffy::{self, loose, paks, InstalledGroup};
use crate::games::{self, KnownGame};
use crate::model::ModList;
use crate::order::LayerId;
use crate::paths::GameDirs;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModConflicts<Id = String> {
    /// Entries this one wins files from, and how many files, most files first.
    pub overrides: Vec<(Id, usize)>,
    /// PAKs in this row sharing internal assets with another layer.
    pub pak_files: BTreeSet<String>,
    /// Entries that win files from this one.
    pub overridden_by: Vec<(Id, usize)>,
    /// Every file of this entry is won by a later entry.
    pub fully_overridden: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Conflicts {
    /// Reported during the same scan, for effective layers only.
    pub loader_warning: Option<loose::Warning>,
    pub compatibility_warnings: Vec<String>,
    /// One entry per enabled mod.
    pub per_mod: HashMap<String, ModConflicts>,
    /// Conflicts between a group's active files and downloads outside the group.
    pub per_group: HashMap<String, ModConflicts>,
    /// One entry per applied layer, including conflicts within a download.
    pub per_layer: HashMap<LayerId, ModConflicts<LayerId>>,
}

#[derive(Default)]
struct FileOwners {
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
    let layers = crate::fluffy::enabled_layers(list);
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
    let mut layer_groups = HashMap::<(&str, Option<usize>), Vec<usize>>::new();
    for group in fluffy::installed_groups(list, true).into_iter().filter(|group| !group.is_standalone(list)) {
        let index = groups.len();
        groups.push((group.id(), ConflictStats::default()));
        match group {
            InstalledGroup::Downloads(downloads) => {
                for (_, entry) in downloads {
                    for layer in fluffy::layers(entry) {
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
    for (position, layer) in layers.iter().enumerate() {
        let renumber = known.is_some_and(|p| p.paks.is_some()) && paks::automatic(layer.entry);
        layout.walk(layer, &layer.path(dirs), |_, rel, is_file| {
            // Numbered filenames differ, but assets inside can still conflict.
            if renumber && is_file && paks::is_pak(rel) {
                numbered.push((position, rel.to_string()));
                return;
            }
            if !needs_loader && is_file && known.is_some_and(|game| loose::needs_loader(game, rel)) {
                needs_loader = true;
            }
            let writers = &mut owners.entry(rel.to_lowercase()).or_default().layers;
            if writers.last() != Some(&position) {
                writers.push(position);
            }
        });
    }

    let forced = list.force_pak_mods && known.and_then(|g| g.paks).is_some_and(games::PakLayout::supports_directory);
    let mut scan = archives::scan(&layers, dirs, game_dir, forced, numbered, &owners);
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
    let mut peers = HashSet::new();
    let loose_files = owners.values().map(|file| (&file.layers, 1));
    let packed_files = scan.files.iter().map(|(layers, &count)| (layers, count));
    for (writers, count) in loose_files.chain(packed_files) {
        for (i, &lower) in writers.iter().enumerate() {
            let higher = &writers[i + 1..];
            layer_stats[lower].files += count;
            layer_stats[lower].lost += count * usize::from(!higher.is_empty());
            for &upper in higher {
                *layer_stats[upper].overrides.entry(lower as u32).or_default() += count;
                *layer_stats[lower].overridden_by.entry(upper as u32).or_default() += count;
            }
        }
        who.clear();
        file_groups.clear();
        for &position in writers.iter().rev() {
            let archive = layer_archives[position];
            if !who.iter().any(|&(id, _)| id == archive) {
                who.push((archive, position));
            }
            for &group in memberships[position] {
                if !file_groups.iter().any(|&(id, _)| id == group) {
                    file_groups.push((group, position));
                }
            }
        }
        for &(group, last) in &file_groups {
            let stats = &mut groups[group].1;
            stats.files += count;
            let mut lost_to_outsider = false;
            peers.clear();
            // An archive may contribute options to several collections. For
            // this collection, consider each archive's last outside writer.
            for &position in writers.iter().rev().filter(|&&position| !memberships[position].contains(&group)) {
                let peer = layer_archives[position];
                if !peers.insert(peer) {
                    continue;
                }
                if position < last {
                    *stats.overrides.entry(peer).or_default() += count;
                } else {
                    *stats.overridden_by.entry(peer).or_default() += count;
                    lost_to_outsider = true;
                }
            }
            stats.lost += count * usize::from(lost_to_outsider);
        }
        for (k, &(w, _)) in who.iter().enumerate() {
            counts[w as usize] += count;
            if k > 0 {
                lost[w as usize] += count;
            }
            for &(l, _) in &who[k + 1..] {
                *over[w as usize].entry(l).or_default() += count;
                *under[l as usize].entry(w).or_default() += count;
            }
        }
    }

    let named = |m: &HashMap<u32, usize>| {
        let mut v: Vec<(String, usize)> = m.iter().map(|(&i, &n)| (mods[i as usize].to_string(), n)).collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        v
    };
    let per_mod = mods
        .iter()
        .enumerate()
        .map(|(i, id)| {
            let c = ModConflicts {
                pak_files: std::mem::take(&mut mod_paks[i]),
                overrides: named(&over[i]),
                overridden_by: named(&under[i]),
                fully_overridden: counts[i] > 0 && lost[i] == counts[i],
            };
            (id.to_string(), c)
        })
        .collect();
    let per_group = groups
        .into_iter()
        .zip(group_paks)
        .map(|((id, stats), pak_files)| {
            let c = ModConflicts {
                pak_files,
                overrides: named(&stats.overrides),
                overridden_by: named(&stats.overridden_by),
                fully_overridden: stats.files > 0 && stats.lost == stats.files,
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
    let per_layer = layer_ids
        .iter()
        .cloned()
        .zip(layer_stats)
        .enumerate()
        .map(|(position, (id, stats))| {
            (
                id,
                ModConflicts {
                    pak_files: scan.conflicting.remove(&position).unwrap_or_default(),
                    overrides: layer_peers(stats.overrides),
                    overridden_by: layer_peers(stats.overridden_by),
                    fully_overridden: stats.files > 0 && stats.lost == stats.files,
                },
            )
        })
        .collect();
    let loader_warning = match (known, game_dir) {
        (Some(game), Some(dir)) if list.active && needs_loader => loose::warning(game, dir, dirs, &layers),
        _ => None,
    };
    Conflicts { per_mod, per_group, per_layer, loader_warning, compatibility_warnings: scan.warnings }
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
        list.mods[1].fluffy = Some(vec![part("Base", "Costumes", true), part("Helmet", "Armor", true)]);
        list.mods[2].fluffy = Some(vec![part("Addon", "Costumes", true), part("Off", "Costumes", false)]);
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

        let groups = fluffy::installed_groups(&list, true);
        let costumes = groups.iter().find(|group| group.name() == "Costumes").unwrap().id();
        let armor = groups.iter().find(|group| group.name() == "Armor").unwrap().id();
        let conflicts = compute(&dirs, &list);
        assert_eq!(conflicts.per_group[&costumes].overrides, [("earlier".to_string(), 1)]);
        assert_eq!(conflicts.per_group[&costumes].overridden_by, [("later".to_string(), 1)]);
        assert!(!conflicts.per_group[&costumes].fully_overridden);
        assert_eq!(conflicts.per_group[&armor].overridden_by, [("later".to_string(), 1)]);
        assert!(conflicts.per_group[&armor].fully_overridden);
        assert!(conflicts.per_mod["addon"].overrides.iter().any(|(id, _)| id == "base"));

        list.paused_groups.insert(costumes.clone());
        let conflicts = compute(&dirs, &list);
        assert_eq!(conflicts.per_group[&costumes], ModConflicts::default());
        assert!(conflicts.per_group[&armor].fully_overridden);
    }

    #[test]
    fn separate_menus_from_the_same_archive_can_override_each_other() {
        let (_t, dirs, mut list) = setup(&[("pack", true, &[])]);
        list.mods[0].fluffy = Some(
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
        let id = |name| fluffy::installed_groups(&list, true).into_iter().find(|group| group.name() == name).unwrap().id();
        let conflicts = compute(&dirs, &list);
        assert_eq!(conflicts.per_group[&id("First")].overridden_by, [("pack".into(), 1)]);
        assert!(conflicts.per_group[&id("First")].fully_overridden);
        assert_eq!(conflicts.per_group[&id("Second")].overrides, [("pack".into(), 1)]);
        assert!(conflicts.per_mod["pack"].overrides.is_empty());
        let layers: Vec<_> = fluffy::enabled_layers(&list).into_iter().map(|layer| layer.id()).collect();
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
