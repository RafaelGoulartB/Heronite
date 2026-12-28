//! The game's mod layers in application order, lowest priority first.
//! IDs use the archive ID and the option's relative path in that archive.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::layers::Layer;
use crate::ModList;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LayerId {
    pub mod_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub option: Option<String>,
}

impl LayerId {
    fn key(&self) -> (&str, Option<&str>) {
        (&self.mod_id, self.option.as_deref())
    }
}

pub(super) fn sort(list: &ModList, layers: &mut [Layer<'_>]) {
    for archive in layers.chunk_by_mut(|a, b| a.entry.id == b.entry.id) {
        archive.sort_by_key(|layer| layer.part.map_or(0, |(_, part)| part.priority));
    }
    if !list.layer_order.is_empty() {
        let positions: HashMap<_, _> = list.layer_order.iter().enumerate().map(|(i, id)| (id.key(), i)).collect();
        // Layers from new downloads stay in their default order at the end.
        layers.sort_by_key(|layer| positions.get(&layer.order_key()).copied().unwrap_or(usize::MAX));
    }
}

pub fn installed_ids(list: &ModList) -> Vec<LayerId> {
    let mut layers: Vec<_> = list.mods.iter().flat_map(crate::layers::layers).collect();
    sort(list, &mut layers);
    layers.into_iter().map(|layer| layer.id()).collect()
}

/// Preserve every surviving slot. Insert new components after their
/// package, or after the last run of the same logical mod. Disabled slots
/// are real anchors too. A download may contribute to several mods.
pub(crate) fn reconcile(list: &mut ModList) {
    let all = installed_ids(list);
    if list.layer_order.is_empty() {
        list.layer_order = all;
        return;
    }
    let mut missing: HashSet<_> = all.iter().collect();
    list.layer_order.retain(|id| missing.remove(id));
    if missing.is_empty() {
        return;
    }
    let owners: HashMap<_, _> = crate::catalog::installed_mods(list)
        .into_iter()
        .enumerate()
        .flat_map(|(n, group)| group.layer_ids().into_iter().map(move |id| (id, n)))
        .collect();
    let mut packages = HashMap::new();
    let mut mods = HashMap::new();
    for (i, id) in list.layer_order.iter().enumerate() {
        packages.insert(id.mod_id.as_str(), i + 1);
        if let Some(owner) = owners.get(id) {
            mods.insert(owner, i + 1);
        }
    }
    let mut insertions = vec![Vec::new(); list.layer_order.len() + 1];
    for id in all.iter().filter(|id| missing.contains(id)) {
        let after = packages
            .get(id.mod_id.as_str())
            .or_else(|| owners.get(id).and_then(|owner| mods.get(owner)))
            .copied()
            .unwrap_or(list.layer_order.len());
        insertions[after].push(id.clone());
    }
    list.layer_order = list
        .layer_order
        .drain(..)
        .enumerate()
        .flat_map(|(i, id)| std::iter::once(id).chain(std::mem::take(&mut insertions[i + 1])))
        .collect();
}

/// Return maximal runs before applying visibility filters. A group can never
/// swallow an unrelated hidden slot. Singletons render as leaves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Mod,
    Package,
    Layer,
}

#[derive(Debug)]
pub struct Run {
    pub level: Level,
    pub name: String,
    pub range: std::ops::Range<usize>,
    pub children: Vec<Run>,
}

pub fn installed_layers(list: &ModList) -> Vec<Layer<'_>> {
    let mut layers: Vec<_> = list.mods.iter().flat_map(crate::layers::layers).collect();
    sort(list, &mut layers);
    layers
}

pub fn hierarchy(list: &ModList, layers: &[Layer<'_>]) -> Vec<Run> {
    let mods = crate::catalog::installed_mods(list);
    let owners: HashMap<_, _> = mods.iter().enumerate().flat_map(|(i, m)| m.layer_ids().into_iter().map(move |id| (id, i))).collect();
    let mut result = Vec::new();
    let mut start = 0;
    let keys: Vec<_> = layers.iter().map(|l| owners.get(&l.id()).copied()).collect();
    for span in keys.chunk_by(|a, b| a.is_some() && a == b) {
        let end = start + span.len();
        let mut packages = Vec::new();
        let mut offset = start;
        for pack in layers[start..end].chunk_by(|a, b| a.entry.id == b.entry.id) {
            let range = offset..offset + pack.len();
            let mut children: Vec<_> = range
                .clone()
                .map(|i| Run { level: Level::Layer, name: layers[i].name().to_owned(), range: i..i + 1, children: vec![] })
                .collect();
            offset = range.end;
            if pack.len() == 1 || pack.len() == span.len() {
                packages.append(&mut children);
            } else {
                packages.push(Run { level: Level::Package, name: pack[0].entry.download_name().to_owned(), range, children });
            }
        }
        if let Some(owner) = span[0].filter(|_| span.len() > 1) {
            result.push(Run { level: Level::Mod, name: mods[owner].name().to_owned(), range: start..end, children: packages });
        } else {
            result.append(&mut packages);
        }
        start = end;
    }
    result
}

/// Move a layer or collection across the stack. A collection moves as a block
/// with its relative order intact. Only layers outside the selection can anchor it.
pub fn move_layers(list: &mut ModList, moving: &[LayerId], target: &[LayerId], after: bool) -> bool {
    let ordered = installed_ids(list);
    let moving: HashSet<_> = moving.iter().collect();
    let target: HashSet<_> = target.iter().collect();
    let (block, mut rest): (Vec<_>, Vec<_>) = ordered.iter().partition(|id| moving.contains(id));
    let anchor = if after { rest.iter().rposition(|id| target.contains(id)) } else { rest.iter().position(|id| target.contains(id)) };
    let Some(anchor) = anchor else { return false };
    let insert = anchor + usize::from(after);
    rest.splice(insert..insert, block);
    if rest.iter().copied().eq(&ordered) {
        return false;
    }
    list.layer_order = rest.into_iter().cloned().collect();
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fluffy::{self, Part};
    use crate::loadout::Loadout;
    use crate::ModEntry;

    fn list() -> ModList {
        let mut list = ModList::new("rise", "Rise");
        let part =
            |name: &str| Part { key: name.into(), name: name.into(), bundle: Some("Armor".into()), enabled: true, ..Default::default() };
        list.mods = vec![
            ModEntry {
                id: "armor".into(),
                enabled: true,
                components: Some(vec![
                    part("Base"),
                    Part { priority: 1, ..part("Patch") },
                    Part { bundle: Some("Extras".into()), ..part("Extras") },
                    Part { requirements: vec!["Unavailable".into()], ..part("Waiting") },
                ]),
                ..Default::default()
            },
            ModEntry { id: "external".into(), name: "External".into(), enabled: true, ..Default::default() },
        ];
        list
    }

    fn active_names(list: &ModList) -> Vec<String> {
        crate::layers::enabled_layers(list).into_iter().map(|layer| layer.name().to_owned()).collect()
    }

    #[test]
    fn explicit_order_keeps_hidden_slots_and_reinstall_matches_option_keys() {
        let mut list = list();
        assert_eq!(active_names(&list), ["Base", "Extras", "Patch", "External"]);
        let [base, _, _, patch, external] = installed_ids(&list).try_into().expect("all five slots");
        assert!(move_layers(&mut list, &[external], std::slice::from_ref(&patch), false));
        assert!(fluffy::select_part(&mut list, "armor", "Base", false));
        let json = serde_json::to_string(&list).unwrap();
        let mut list: ModList = serde_json::from_str(&json).unwrap();
        assert_eq!(active_names(&list), ["Extras", "External", "Patch"]);
        assert!(fluffy::select_part(&mut list, "armor", "Base", true));
        assert_eq!(active_names(&list), ["Base", "Extras", "External", "Patch"]);

        let mut updated = list.get("armor").unwrap().clone();
        updated.id = "armor-update".into();
        updated.components.as_mut().unwrap().reverse();
        list.put_installed(updated, Some("armor"));
        assert_eq!(active_names(&list), ["Base", "Extras", "External", "Patch"]);
        assert!(!list.layer_order.contains(&base));
        list.remove_entries(&["armor-update".into()]);
        assert_eq!(list.layer_order.len(), 1);
    }

    #[test]
    fn saved_loadouts_restore_distinct_orders_including_hidden_slots() {
        let mut list = list();
        let [base, _, waiting, patch, external] = installed_ids(&list).try_into().expect("all five slots");
        assert!(move_layers(&mut list, std::slice::from_ref(&external), std::slice::from_ref(&patch), false));
        let full = list.layer_order.clone();
        list.loadouts.push(Loadout::capture("Full".into(), &list));
        assert!(fluffy::select_part(&mut list, "armor", "Base", false));
        assert!(move_layers(&mut list, &[base, waiting], &[external], true));
        let partial = list.layer_order.clone();
        list.loadouts.push(Loadout::capture("No base".into(), &list));

        let json = serde_json::to_string(&list).unwrap();
        assert!(json.contains("\"fluffyPresets\""));
        let mut list: ModList = serde_json::from_str(&json).unwrap();
        list.loadouts[0].clone().apply(&mut list);
        assert_eq!(active_names(&list), ["Base", "Extras", "External", "Patch"]);
        assert_eq!(list.layer_order, full);
        list.loadouts[1].clone().apply(&mut list);
        assert_eq!(active_names(&list), ["Extras", "External", "Patch"]);
        assert_eq!(list.layer_order, partial);
        assert!(fluffy::select_part(&mut list, "armor", "Base", true));
        assert_eq!(active_names(&list), ["Extras", "External", "Base", "Patch"]);
    }

    #[test]
    fn legacy_loadout_preserves_the_current_manual_order() {
        let mut list = list();
        let legacy: Loadout = serde_json::from_str(r#"{"name":"old","mods":{"armor":{"enabled":true,"parts":["Patch","Base"]}}}"#).unwrap();
        let [base, _, _, patch, _] = installed_ids(&list).try_into().unwrap();
        assert!(move_layers(&mut list, &[base], &[patch], true));
        let before = list.layer_order.clone();
        legacy.apply(&mut list);
        assert_eq!(list.layer_order, before);
        assert_eq!(active_names(&list), ["Patch", "Base"]);
    }

    #[test]
    fn loadouts_reconcile_replaced_removed_and_new_layers() {
        let mut list = list();
        let [_, _, _, patch, external] = installed_ids(&list).try_into().unwrap();
        assert!(move_layers(&mut list, &[external], &[patch], false));
        list.loadouts.push(Loadout::capture("Custom".into(), &list));
        let mut updated = list.mods[0].clone();
        updated.id = "updated".into();
        let parts = updated.components.as_mut().unwrap();
        parts.retain(|p| p.key != "Extras");
        parts.push(Part { key: "New".into(), name: "New".into(), enabled: true, ..Default::default() });
        list.put_installed(updated, Some("armor"));
        list.put_installed(ModEntry { id: "another".into(), enabled: true, ..Default::default() }, None);
        list.layer_order.reverse();
        list.loadouts[0].clone().apply(&mut list);
        assert_eq!(active_names(&list), ["Base", "External", "Patch"]);
        assert_eq!(
            list.layer_order.iter().map(|id| id.option.as_deref().unwrap_or(&id.mod_id)).collect::<Vec<_>>(),
            ["Base", "Waiting", "external", "Patch", "New", "another"]
        );
        assert!(list.layer_order.iter().all(|id| id.mod_id != "armor"));
    }

    #[test]
    fn hidden_slots_split_runs_before_filtering() {
        let mut list = list();
        let [base, extra, waiting, patch, external] = installed_ids(&list).try_into().unwrap();
        list.layer_order = vec![base, waiting, external, patch, extra];
        list.get_mut("external").unwrap().enabled = false;
        let layers = installed_layers(&list);
        let runs = hierarchy(&list, &layers);
        assert_eq!(runs.iter().map(|r| r.range.clone()).collect::<Vec<_>>(), [0..2, 2..3, 3..4, 4..5]);
        assert_eq!(runs[0].level, Level::Mod);
    }

    #[test]
    fn package_and_mod_insertion_preserve_interleaving() {
        let mut list = list();
        let mut b = list.mods[0].clone();
        b.id = "addon".into();
        b.components.as_mut().unwrap().truncate(1);
        reconcile(&mut list);
        list.put_installed(b.clone(), None);
        assert_eq!(list.layer_order[4].mod_id, "addon");
        b.components.as_mut().unwrap().push(Part { key: "new".into(), bundle: Some("Armor".into()), ..Default::default() });
        list.put_installed(b, Some("addon"));
        assert_eq!(list.layer_order[5].option.as_deref(), Some("new"));
        assert_eq!(list.layer_order[6].mod_id, "external");
        let layers = installed_layers(&list);
        assert!(hierarchy(&list, &layers).iter().any(|r| r.children.iter().any(|c| c.level == Level::Package)));
    }

    #[test]
    fn a_package_switch_preserves_opt_out_while_a_standalone_switch_selects_its_only_option() {
        let mut package = list().mods.remove(0);
        let components = package.components.as_mut().unwrap();
        components.truncate(1);
        components[0].enabled = false;
        assert!(package.set_enabled(false, false));
        assert!(package.set_enabled(true, false));
        assert!(!package.components.as_ref().unwrap()[0].enabled);
        assert!(package.set_enabled(true, true));
        assert!(package.components.as_ref().unwrap()[0].enabled);
    }

    #[test]
    fn disabled_package_keeps_its_menu_order_and_locks_only_its_options() {
        let mut list = list();
        reconcile(&mut list);
        let order = list.layer_order.clone();
        let menu =
            |list: &ModList| fluffy::groups(list).into_iter().flat_map(|g| g.rows.into_iter().map(|r| r.part.clone())).collect::<Vec<_>>();
        let before = menu(&list);
        list.mods[0].set_enabled(false, false);
        assert!(!fluffy::select_part(&mut list, "armor", "Base", false));
        assert!(crate::layers::set_enabled(&mut list, &order.iter().cloned().collect(), false));
        assert!(!crate::layers::set_enabled(&mut list, &order[..4].iter().cloned().collect(), true));
        assert!(!list.mods[0].enabled);
        assert_eq!(menu(&list), before);
        list.mods[0].set_enabled(true, false);
        assert_eq!(list.layer_order, order);
        assert_eq!(active_names(&list), ["Base", "Extras", "Patch"]);
    }

    #[test]
    fn bulk_switches_preserve_order_and_unmet_requirements() {
        let mut list = list();
        reconcile(&mut list);
        let before = list.layer_order.clone();
        let selection = before.iter().filter(|id| id.option.as_deref() != Some("Extras")).cloned().collect();
        assert!(crate::layers::set_enabled(&mut list, &selection, false));
        assert_eq!(active_names(&list), ["Extras"]);
        assert!(crate::layers::set_enabled(&mut list, &selection, true));
        assert_eq!(active_names(&list), ["Base", "Extras", "Patch", "External"]);
        assert_eq!(list.layer_order, before);
    }

    #[test]
    fn ordinary_downloads_use_layer_order_too() {
        let mut list = ModList::new("g", "G");
        list.mods = ["a", "b", "c", "d", "e"].into_iter().map(|id| ModEntry { id: id.into(), ..Default::default() }).collect();
        let [a, b, c, d, _] = installed_ids(&list).try_into().expect("five downloads");
        let group = [c.clone(), a];
        let order = |list: &ModList| installed_ids(list).into_iter().map(|id| id.mod_id).collect::<String>();
        assert!(move_layers(&mut list, &group, &[d], true));
        assert_eq!(order(&list), "bdace");
        assert!(move_layers(&mut list, &group, std::slice::from_ref(&b), false));
        assert_eq!(order(&list), "acbde");
        assert!(!move_layers(&mut list, &group, &[b], false));
        assert!(!move_layers(&mut list, &group, &[c], true));
        assert_eq!(list.layer_order.len(), 5);
        assert_eq!(list.mods[0].id, "a");
    }
}
