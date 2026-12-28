//! Logical mods are views of installed packages. Never persist a second
//! copy of a package when it contributes to more than one option menu.
use crate::fluffy::{groups, Group, GroupKey};
use crate::layers::{layers, Layer};
use crate::{ModList, Package};
use std::collections::HashSet;

pub type Download<'a> = (usize, &'a Package);

pub enum InstalledMod<'a> {
    Downloads(Vec<Download<'a>>),
    Fluffy { options: Group<'a>, downloads: Vec<Download<'a>> },
}

impl InstalledMod<'_> {
    pub fn layer_ids(&self) -> Vec<crate::order::LayerId> {
        match self {
            InstalledMod::Downloads(files) => files.iter().flat_map(|(_, entry)| layers(entry)).map(|layer| layer.id()).collect(),
            InstalledMod::Fluffy { options, .. } => options
                .rows
                .iter()
                .filter(|row| !row.part.dummy)
                .map(|row| Layer { entry: row.entry, part: Some((row.index, row.part)) }.id())
                .collect(),
        }
    }

    pub fn id(&self) -> String {
        match self {
            InstalledMod::Fluffy { options, .. } => options.id(),
            InstalledMod::Downloads(files) => {
                let first = files[0].1;
                match first.source.nexus_project() {
                    Some((domain, id)) => format!("nexus-project-{domain}-{id}"),
                    None => format!("download-{}", first.id),
                }
            }
        }
    }

    pub fn is_standalone(&self, list: &ModList) -> bool {
        matches!(self, InstalledMod::Downloads(files) if files.len() == 1) && !list.paused_groups.contains(&self.id())
    }

    pub fn members(&self) -> Vec<Download<'_>> {
        match self {
            InstalledMod::Downloads(files) => files.clone(),
            InstalledMod::Fluffy { options, .. } => {
                let mut files: Vec<_> = options.rows.iter().map(|row| (row.position, row.entry)).collect();
                files.sort_by_key(|(position, _)| *position);
                files.dedup_by_key(|(position, _)| *position);
                files
            }
        }
    }

    pub fn name(&self) -> &str {
        match self {
            InstalledMod::Downloads(files) => &files[0].1.name,
            InstalledMod::Fluffy { options, .. } => options.name,
        }
    }
}

/// Author-defined menus take precedence. A file that contributes to several
/// menus has one set of download actions and a toggle in each relevant menu.
pub fn installed_mods(list: &ModList) -> Vec<InstalledMod<'_>> {
    let mut groups = groups(list);
    let mut grouped_positions: HashSet<_> = groups
        .iter()
        .filter(|group| !matches!(group.key, GroupKey::Package(_)) || list.paused_groups.contains(&group.id()))
        .flat_map(|group| group.rows.iter().map(|row| row.position))
        .collect();
    let remaining = list.mods.iter().enumerate().filter(|(position, _)| !grouped_positions.contains(position));
    let mut result: Vec<_> = ModList::group_downloads(remaining, true)
        .into_iter()
        .map(|downloads| (downloads[0].0, InstalledMod::Downloads(downloads)))
        .collect();
    groups.retain(|group| group.rows.iter().any(|row| grouped_positions.contains(&row.position)));
    // Assign file actions to the author-defined menu before any loose options
    // that happen to come from the same archive.
    groups.sort_by_key(|group| matches!(group.key, GroupKey::Package(_)));
    for options in groups {
        let position = options.rows.iter().map(|row| row.position).min().expect("groups have at least one option");
        let mut downloads = options
            .rows
            .iter()
            .filter_map(|row| grouped_positions.remove(&row.position).then_some((row.position, row.entry)))
            .collect::<Vec<_>>();
        downloads.sort_by_key(|(position, _)| *position);
        result.push((position, InstalledMod::Fluffy { options, downloads }));
    }
    result.sort_by_key(|(position, _)| *position);
    result.into_iter().map(|(_, group)| group).collect()
}
