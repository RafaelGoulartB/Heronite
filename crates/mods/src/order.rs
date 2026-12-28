//! The game's mod layers in application order, lowest priority first.
//! IDs use the archive ID and the option's relative path in that archive.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::fluffy::{self, InstalledGroup, Layer};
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

pub(crate) fn installed_ids(list: &ModList) -> Vec<LayerId> {
    let mut layers: Vec<_> = list.mods.iter().flat_map(fluffy::layers).collect();
    sort(list, &mut layers);
    layers.into_iter().map(|layer| layer.id()).collect()
}

pub struct BasicRow<'a> {
    pub group: InstalledGroup<'a>,
    pub layers: Vec<LayerId>,
    pub anchors: Vec<LayerId>,
    pub split: bool,
}

/// Place each collection at its first active layer. An inactive row keeps
/// its first installed slot. Dropping next to a collection uses the same
/// active span, so hidden slots cannot pull a drop past unrelated active rows.
pub fn basic_rows(list: &ModList, supported: bool) -> Vec<BasicRow<'_>> {
    let positions: HashMap<_, _> = installed_ids(list).into_iter().enumerate().map(|(i, id)| (id, i)).collect();
    let active: HashMap<_, _> = fluffy::enabled_layers(list).into_iter().enumerate().map(|(i, layer)| (layer.id(), i)).collect();
    let mut rows: Vec<_> = fluffy::installed_groups(list, supported)
        .into_iter()
        .map(|group| {
            let layers = group.layer_ids();
            let active_layers: Vec<_> = layers.iter().filter_map(|id| active.get(id).map(|&position| (id, position))).collect();
            let active_positions = || active_layers.iter().map(|(_, position)| *position);
            let split =
                active_positions().min().zip(active_positions().max()).is_some_and(|(first, last)| last - first + 1 > active_layers.len());
            let anchors =
                if active_layers.is_empty() { layers.clone() } else { active_layers.into_iter().map(|(id, _)| id.clone()).collect() };
            BasicRow { group, layers, anchors, split }
        })
        .collect();
    rows.sort_by_cached_key(|row| row.anchors.iter().filter_map(|id| positions.get(id)).min().copied().unwrap_or(usize::MAX));
    rows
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
    if list.layer_order.is_empty() && list.mods.iter().all(|entry| entry.fluffy.is_none()) {
        // Ordinary mods still store their order in the download list.
        let positions: HashMap<_, _> = rest.iter().enumerate().map(|(i, id)| (id.mod_id.as_str(), i)).collect();
        list.mods.sort_by_key(|entry| positions[entry.id.as_str()]);
    } else {
        list.layer_order = rest.into_iter().cloned().collect();
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fluffy::Part;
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
                fluffy: Some(vec![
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
        fluffy::enabled_layers(list).into_iter().map(|layer| layer.name().to_owned()).collect()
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
        updated.fluffy.as_mut().unwrap().reverse();
        list.put_installed(updated, Some("armor"));
        assert_eq!(active_names(&list), ["Base", "Extras", "External", "Patch"]);
        assert!(!list.layer_order.contains(&base));
        list.remove_entries(&["armor-update".into()]);
        assert_eq!(list.layer_order.len(), 1);
    }

    #[test]
    fn applying_saved_loadouts_preserves_the_current_explicit_order() {
        let mut list = list();
        let [_, _, _, patch, external] = installed_ids(&list).try_into().expect("all five slots");
        assert!(move_layers(&mut list, std::slice::from_ref(&external), std::slice::from_ref(&patch), false));
        list.loadouts.push(Loadout::capture("Full".into(), &list));
        assert!(fluffy::select_part(&mut list, "armor", "Base", false));
        list.loadouts.push(Loadout::capture("No base".into(), &list));

        assert!(move_layers(&mut list, &[external], std::slice::from_ref(&patch), true));
        let current_order = list.layer_order.clone();
        let json = serde_json::to_string(&list).unwrap();
        assert!(json.contains("\"fluffyPresets\""));
        let mut list: ModList = serde_json::from_str(&json).unwrap();
        list.loadouts[0].clone().apply(&mut list);
        assert_eq!(active_names(&list), ["Base", "Extras", "Patch", "External"]);
        assert_eq!(list.layer_order, current_order);
        list.loadouts[1].clone().apply(&mut list);
        assert_eq!(active_names(&list), ["Extras", "Patch", "External"]);
        assert_eq!(list.layer_order, current_order);
    }

    #[test]
    fn moving_a_collection_reunites_only_its_own_options() {
        let mut list = list();
        let rows = basic_rows(&list, true);
        let armor = rows.iter().find(|row| row.group.name() == "Armor").unwrap();
        let external = rows.iter().find(|row| row.group.name() == "External").unwrap();
        assert!(armor.split);
        let block = armor.layers.clone();
        let anchor = external.anchors.clone();
        assert!(move_layers(&mut list, &block, &anchor, true));
        assert_eq!(active_names(&list), ["Extras", "External", "Base", "Patch"]);
        let rows = basic_rows(&list, true);
        assert_eq!(rows.iter().map(|row| row.group.name()).collect::<Vec<_>>(), ["Extras", "External", "Armor"]);
        assert!(!rows[2].split);
    }

    #[test]
    fn ordinary_downloads_keep_their_order_in_the_legacy_list() {
        let mut list = ModList::new("g", "G");
        list.mods = ["a", "b", "c", "d", "e"].into_iter().map(|id| ModEntry { id: id.into(), ..Default::default() }).collect();
        let [a, b, c, d, _] = installed_ids(&list).try_into().expect("five downloads");
        let group = [c.clone(), a];
        let order = |list: &ModList| list.mods.iter().map(|entry| entry.id.as_str()).collect::<String>();
        assert!(move_layers(&mut list, &group, &[d], true));
        assert_eq!(order(&list), "bdace");
        assert!(move_layers(&mut list, &group, std::slice::from_ref(&b), false));
        assert_eq!(order(&list), "acbde");
        assert!(!move_layers(&mut list, &group, &[b], false));
        assert!(!move_layers(&mut list, &group, &[c], true));
        assert!(list.layer_order.is_empty());
    }
}
