//! Saved selections and layer orders for the installed mods of one game.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::model::ModList;
use crate::order::{self, LayerId};

/// A game's complete layer order and the selections that participate in it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Loadout {
    pub name: String,
    pub mods: BTreeMap<String, Selection>,
    /// Includes disabled and paused components. Legacy loadouts have no order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub layer_order: Vec<LayerId>,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub paused_groups: BTreeSet<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Selection {
    pub enabled: bool,
    pub parts: Vec<String>,
}

impl Loadout {
    pub fn capture(name: String, list: &ModList) -> Self {
        let mods = list
            .mods
            .iter()
            .map(|m| {
                let mut parts: Vec<_> = m.components.iter().flatten().filter(|part| part.enabled).collect();
                parts.sort_by_key(|part| part.priority);
                let parts = parts.into_iter().map(|part| part.key.clone()).collect();
                (m.id.clone(), Selection { enabled: m.enabled, parts })
            })
            .collect();
        Self { name, mods, layer_order: order::installed_ids(list), paused_groups: list.paused_groups.clone() }
    }

    pub fn apply(&self, list: &mut ModList) {
        list.paused_groups.clone_from(&self.paused_groups);
        if !self.layer_order.is_empty() {
            list.layer_order.clone_from(&self.layer_order);
        }
        // Use the normal install rules for missing, duplicate or new slots.
        // Freeze a legacy order before changing any component priorities.
        order::reconcile(list);
        for entry in &mut list.mods {
            let state = self.mods.get(&entry.id);
            entry.enabled = state.is_some_and(|s| s.enabled);
            for part in entry.components.iter_mut().flatten() {
                let priority = state.and_then(|s| s.parts.iter().position(|key| key == &part.key));
                part.enabled = !part.dummy && priority.is_some();
                part.priority = priority.map_or(0, |index| index as u64 + 1);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ModEntry, ModSource};

    #[test]
    fn local_mod_loadouts_round_trip_without_changing_download_order() {
        let mut list = ModList::new("local", "Local game");
        list.mods = ["file-first", "file-second"]
            .into_iter()
            .map(|id| ModEntry { id: id.into(), source: ModSource::File, enabled: id == "file-first", ..Default::default() })
            .collect();
        list.loadouts.push(Loadout::capture("First".into(), &list));

        list.mods.reverse();
        list.get_mut("file-first").unwrap().enabled = false;
        list.get_mut("file-second").unwrap().enabled = true;
        let mut list: ModList = serde_json::from_str(&serde_json::to_string(&list).unwrap()).unwrap();
        list.loadouts[0].clone().apply(&mut list);
        assert_eq!(list.enabled().map(|entry| entry.id.as_str()).collect::<Vec<_>>(), ["file-first"]);
        assert_eq!(list.mods.iter().map(|entry| entry.id.as_str()).collect::<Vec<_>>(), ["file-second", "file-first"]);
        assert_eq!(list.layer_order.iter().map(|l| l.mod_id.as_str()).collect::<Vec<_>>(), ["file-first", "file-second"]);
    }
}
