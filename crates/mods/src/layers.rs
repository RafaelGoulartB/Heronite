//! File contributions shared by all installers. Only this module resolves
//! requested switches, paused mods and requirements into active layers.
use crate::catalog::{installed_mods, InstalledMod};
use crate::{GameDirs, ModList, Package};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Persisted description of one selectable contribution. Menu-only entries
/// (dummy) have no file tree or load-order slot.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Component {
    /// Archive-relative folder, stable across reinstallations.
    pub key: String,
    pub name: String,
    pub author: Option<String>,
    pub version: Option<String>,
    pub description: Option<String>,
    pub homepage: Option<String>,
    pub categories: Vec<String>,
    pub addon_for: Option<String>,
    pub bundle: Option<String>,
    pub requirements: Vec<String>,
    pub dummy: bool,
    pub enabled: bool,
    #[serde(skip_serializing_if = "menu_priority_is_default")]
    pub menu_priority: i32,
    /// Legacy priority used to initialize lists that predate explicit ordering.
    pub priority: u64,
    pub screenshot: Option<String>,
    pub dll_overrides: Vec<String>,
}

fn menu_priority_is_default(priority: &i32) -> bool {
    *priority == 0
}

/// Preserve the historical storage path so an upgrade never moves payloads.
pub(crate) fn part_dir(mod_dir: &Path, index: usize) -> PathBuf {
    mod_dir.join(".fluffy").join(index.to_string())
}

#[derive(Clone, Copy)]
pub struct Layer<'a> {
    pub entry: &'a Package,
    pub part: Option<(usize, &'a Component)>,
}

impl Layer<'_> {
    pub(super) fn order_key(&self) -> (&str, Option<&str>) {
        (&self.entry.id, self.part.map(|(_, part)| part.key.as_str()))
    }

    pub fn id(&self) -> crate::order::LayerId {
        let (mod_id, option) = self.order_key();
        crate::order::LayerId { mod_id: mod_id.to_string(), option: option.map(str::to_owned) }
    }

    pub fn path(&self, dirs: &GameDirs) -> PathBuf {
        let root = dirs.mod_dir(&self.entry.id);
        self.part.map_or_else(|| root.clone(), |(index, _)| part_dir(&root, index).join("files"))
    }

    pub fn name(&self) -> &str {
        self.part.map_or(&self.entry.name, |(_, part)| &part.name)
    }

    pub fn dll_overrides(&self) -> &[String] {
        self.part.map_or(&self.entry.dll_overrides, |(_, part)| &part.dll_overrides)
    }
}

pub fn layers(entry: &Package) -> impl Iterator<Item = Layer<'_>> {
    let plain = entry.components.is_none().then_some(Layer { entry, part: None });
    plain.into_iter().chain(
        entry.components.iter().flatten().enumerate().filter(|(_, part)| !part.dummy).map(move |part| Layer { entry, part: Some(part) }),
    )
}

/// Change explicit selections without moving their slots. Group pauses and
/// unsatisfied dependencies still gate the effective result.
pub fn set_enabled(list: &mut ModList, ids: &HashSet<crate::order::LayerId>, on: bool) -> bool {
    let mut changed = false;
    for id in ids {
        let Some(package) = list.get_mut(&id.mod_id) else { continue };
        match (&id.option, &mut package.components) {
            (None, None) => {
                changed |= package.enabled != on;
                package.enabled = on;
            }
            (Some(key), Some(parts)) => {
                if let Some(part) = parts.iter_mut().find(|p| !p.dummy && &p.key == key) {
                    changed |= part.enabled != on || (on && !package.enabled);
                    part.enabled = on;
                    package.enabled |= on;
                }
            }
            _ => {}
        }
    }
    changed
}

/// Resolve requested parts starting with mods that have no unmet dependency.
/// Cycles cannot satisfy themselves. Return the effective overlay order.
pub fn enabled_layers(list: &ModList) -> Vec<Layer<'_>> {
    let mut paused_downloads = HashSet::new();
    let mut paused_parts = HashSet::new();
    if !list.paused_groups.is_empty() {
        for group in installed_mods(list) {
            if list.paused_groups.contains(&group.id()) {
                match group {
                    InstalledMod::Downloads(downloads) => paused_downloads.extend(downloads.into_iter().map(|(_, entry)| &entry.id)),
                    InstalledMod::Fluffy { options, .. } => {
                        paused_parts.extend(options.rows.into_iter().map(|row| (&row.entry.id, row.index)));
                    }
                }
            }
        }
    }
    let candidates: Vec<_> = list
        .mods
        .iter()
        .filter(|entry| entry.enabled && !paused_downloads.contains(&entry.id))
        .flat_map(layers)
        .filter(|layer| layer.part.is_none_or(|(index, part)| part.enabled && !paused_parts.contains(&(&layer.entry.id, index))))
        .collect();
    let mut active = vec![false; candidates.len()];
    let mut names = HashSet::new();
    loop {
        let mut changed = false;
        for (layer, selected) in candidates.iter().zip(&mut active) {
            if !*selected && layer.part.is_none_or(|(_, part)| part.requirements.iter().all(|name| names.contains(&name.to_lowercase()))) {
                names.insert(layer.name().to_lowercase());
                *selected = true;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let mut ordered: Vec<_> = candidates.into_iter().zip(active).filter_map(|(layer, active)| active.then_some(layer)).collect();
    crate::order::sort(list, &mut ordered);
    ordered
}
