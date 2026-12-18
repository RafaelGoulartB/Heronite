//! The order sources are asked in, for every field.

use heronite_data::models::MetadataSettings;
use heronite_data::settings::{added_sources, default_field_priority, ALL_FIELDS, STORE_MEDIA};
use heronite_data::source_prefs::{is_field_customised, is_field_on, is_on};
use indexmap::IndexMap;

use super::{SourceDescriptor, SourceKind, SourceRegistry};

impl SourceRegistry {
    fn registered_ids(&self) -> impl Iterator<Item = &str> {
        self.descriptors().map(|d| d.id.as_str())
    }

    /// Every source id in the user's order: the saved `sourceOrder` (with the
    /// ids this build does not know, in place), then the registered ones it
    /// lacks, in registry order.
    pub fn order(&self, m: &MetadataSettings) -> Vec<String> {
        let mut out = m.source_order.clone();
        for id in self.registered_ids() {
            if !out.iter().any(|o| o == id) {
                out.push(id.to_owned());
            }
        }
        out
    }

    /// Whether the user moved a registered source away from the registry's order.
    pub fn is_order_customised(&self, m: &MetadataSettings) -> bool {
        let order = self.order(m);
        !order.iter().filter(|id| self.get(id).is_some()).map(String::as_str).eq(self.registered_ids())
    }

    /// The registered sources of `kind` in the user's order.
    pub fn ordered(&self, m: &MetadataSettings, kind: SourceKind) -> Vec<&SourceDescriptor> {
        self.order(m).iter().filter_map(|id| self.get(id)).filter(|d| d.kind == kind).collect()
    }

    fn extensions_for(&self, m: &MetadataSettings, field: &str) -> Vec<String> {
        self.order(m)
            .into_iter()
            .filter(|id| self.has_lookup(id) && self.get(id).is_some_and(|d| d.extension.is_some() && d.provides(field)))
            .collect()
    }

    fn with_extensions(&self, m: &MetadataSettings, field: &str, mut list: Vec<String>) -> Vec<String> {
        for id in self.extensions_for(m, field) {
            if !list.contains(&id) {
                list.push(id);
            }
        }
        list
    }

    /// The order of `field` when the user did not set one (see the module docs).
    pub fn base_order(&self, m: &MetadataSettings, field: &str) -> Vec<String> {
        if !self.is_order_customised(m) {
            return self.with_extensions(m, field, default_field_priority(field));
        }
        let default = default_field_priority(field);
        let joins = |d: &SourceDescriptor| d.kind != SourceKind::Pictures || d.extension.is_some() || default.contains(&d.id);
        let mut list: Vec<String> = self
            .order(m)
            .into_iter()
            .filter(|id| self.has_lookup(id) && self.get(id).is_some_and(|d| d.provides(field) && joins(d)))
            .collect();
        if field == STORE_MEDIA {
            if let Some(at) = list.iter().position(|id| id == "steam") {
                let steam = list.remove(at);
                list.insert(0, steam);
            }
        }
        list
    }

    fn field_list(&self, m: &MetadataSettings, field: &str) -> Vec<String> {
        match m.field_priority.get(field) {
            Some(list) if is_field_customised(m, field) => {
                let mut list = list.clone();
                let default = default_field_priority(field);
                for id in added_sources(field).into_iter().filter(|id| default.iter().any(|d| d == id)) {
                    if !list.iter().any(|l| l == id) {
                        list.push(id.to_string());
                    }
                }
                // IGDB was already a source, but its community rating only
                // joined this field after earlier custom priorities existed.
                if field == heronite_data::reviews::COMMUNITY_RATINGS
                    && default.iter().any(|id| id == "igdb")
                    && !list.iter().any(|id| id == "igdb")
                {
                    list.push("igdb".into());
                }
                self.with_extensions(m, field, list)
            }
            _ => self.base_order(m, field),
        }
    }

    /// The sources the merge takes `field` from, first to last. An id this
    /// build does not know stays in a list the user set (it never answers).
    pub fn field_order(&self, m: &MetadataSettings, field: &str) -> Vec<String> {
        let mut list = self.field_list(m, field);
        list.retain(|id| is_on(m, id) && is_field_on(m, id, field));
        list
    }

    /// [`Self::field_order`] of every `ALL_FIELDS` entry.
    pub fn field_orders(&self, m: &MetadataSettings) -> IndexMap<String, Vec<String>> {
        ALL_FIELDS.iter().map(|f| (f.to_string(), self.field_order(m, f))).collect()
    }

    /// [`Self::field_orders`] for one game.
    pub fn field_orders_led(&self, m: &MetadataSettings, leaders: &[String], title_found: &[String]) -> IndexMap<String, Vec<String>> {
        let mut orders = self.field_orders(m);
        if leaders.is_empty() || title_found.is_empty() || self.is_order_customised(m) {
            return orders;
        }
        for (field, list) in orders.iter_mut() {
            if is_field_customised(m, field) {
                continue;
            }
            for leader in leaders {
                let Some(at) = list.iter().position(|s| s == leader) else { continue };
                match list.iter().position(|s| title_found.contains(s)) {
                    Some(first) if first < at => {
                        let id = list.remove(at);
                        list.insert(first, id);
                    }
                    _ => {}
                }
            }
        }
        orders
    }

    /// The `sourceOrder` to save after moving `id` to place `to` among the
    /// visible sources of its kind (the rows Settings shows); the others
    /// keep their places. Empty when that is the registry's order again.
    /// `None` when `id` is not a visible registered source.
    pub(crate) fn order_after_move(&self, m: &MetadataSettings, id: &str, to: usize) -> Option<Vec<String>> {
        let kind = self.get(id).filter(|d| !d.hidden)?.kind;
        let mut order = self.order(m);
        let slots: Vec<usize> = (0..order.len()).filter(|i| self.get(&order[*i]).is_some_and(|d| d.kind == kind && !d.hidden)).collect();
        let mut group: Vec<String> = slots.iter().map(|i| order[*i].clone()).collect();
        let from = group.iter().position(|g| g == id)?;
        let moved = group.remove(from);
        group.insert(to.min(group.len()), moved);
        for (slot, gid) in slots.into_iter().zip(group) {
            order[slot] = gid;
        }
        let only_registered = order.iter().all(|id| self.get(id).is_some());
        let default = order.iter().map(String::as_str).eq(self.registered_ids());
        Some(if only_registered && default { Vec::new() } else { order })
    }

    /// The `fieldPriority` list to save when the user orders `field` as
    /// `order`: that order, then the sources of the field's current list it
    /// leaves out (the ones that are off now keep their place for later).
    pub(crate) fn field_list_to_save(&self, m: &MetadataSettings, field: &str, order: &[String]) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for id in order.iter().cloned().chain(self.field_list(m, field)) {
            if !out.contains(&id) {
                out.push(id);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use heronite_data::settings::{normalize_metadata, METADATA_FIELDS};
    use heronite_data::source_prefs::{set_field_on, set_on};

    use super::*;

    fn untouched() -> MetadataSettings {
        normalize_metadata(None)
    }

    fn enabled_default(m: &MetadataSettings, field: &str) -> Vec<String> {
        default_field_priority(field).into_iter().filter(|id| is_on(m, id)).collect()
    }

    fn ids(list: &[&SourceDescriptor]) -> Vec<String> {
        list.iter().map(|d| d.id.clone()).collect()
    }

    fn moved(reg: &SourceRegistry, m: &mut MetadataSettings, id: &str, to: usize) {
        m.source_order = reg.order_after_move(m, id, to).unwrap();
        *m = normalize_metadata(Some(m));
    }

    #[test]
    fn untouched_settings_give_todays_default_order_for_every_field() {
        let reg = SourceRegistry::for_tests();
        for m in [untouched(), normalize_metadata(Some(&MetadataSettings::default()))] {
            assert!(!reg.is_order_customised(&m));
            for field in ALL_FIELDS.into_iter().chain([STORE_MEDIA]) {
                assert_eq!(reg.field_order(&m, field), enabled_default(&m, field), "{field}");
                assert_eq!(reg.base_order(&m, field), default_field_priority(field), "{field}");
            }
            let mut merged = m.field_priority.clone();
            merged.shift_remove(STORE_MEDIA);
            for list in merged.values_mut() {
                list.retain(|id| is_on(&m, id));
            }
            assert_eq!(reg.field_orders(&m), merged, "what the merge used before");
        }
        assert_eq!(reg.order(&untouched()), reg.descriptors().map(|d| d.id.clone()).collect::<Vec<_>>());
    }

    #[test]
    fn a_move_shows_in_every_field_the_user_did_not_set() {
        let reg = SourceRegistry::for_tests();
        let mut m = untouched();
        m.field_priority.insert("genres".into(), vec!["steam".into(), "igdb".into()]);
        moved(&reg, &mut m, "lutris", 0);
        assert!(reg.is_order_customised(&m));
        assert_eq!(
            ids(&reg.ordered(&m, SourceKind::Details)),
            ["lutris", "igdb", "steam", "storeReviews", "store", "gog", "epic", "playnite", "launchbox", "gamedb"]
        );
        for field in METADATA_FIELDS {
            let order = reg.field_order(&m, field);
            if field == "genres" {
                assert_eq!(order, ["steam", "igdb", "launchbox"], "a field the user set keeps its order, LaunchBox joins its end");
            } else if reg.get("lutris").unwrap().provides(field) {
                assert_eq!(order.first().map(String::as_str), Some("lutris"), "{field}");
            } else {
                assert!(!order.contains(&"lutris".to_string()), "{field}: lutris does not fill it");
            }
            let base = reg.base_order(&m, field);
            assert!(base.iter().all(|id| reg.has_lookup(id) && reg.get(id).unwrap().provides(field)), "{field}");
        }
        assert_eq!(reg.field_order(&m, "cover"), ["lutris", "igdb", "steam", "store", "playnite", "launchbox", "libretro"]);
        assert_eq!(reg.field_order(&m, "gameModes"), ["igdb", "playnite", "launchbox"]);
        assert_eq!(reg.field_order(&m, "hero"), ["lutris", "igdb", "steam", "store", "playnite", "launchbox"]);
        assert_eq!(reg.field_order(&m, "coverWide"), ["steam", "store", "launchbox", "steamgriddb", "libretro"]);
        assert_eq!(reg.field_order(&m, "coverSquare"), ["launchbox", "steamgriddb", "libretro"]);

        assert_eq!(m.source_order.len(), reg.descriptors().count());
        moved(&reg, &mut m, "lutris", 5);
        assert!(m.source_order.is_empty() && !reg.is_order_customised(&m));
        assert_eq!(reg.field_order(&m, "cover"), enabled_default(&m, "cover"));
        assert!(reg.order_after_move(&m, "playnite", 0).is_none());
        assert!(reg.order_after_move(&m, "elsewhere", 0).is_none());
    }

    #[test]
    fn gamedb_is_off_until_enabled_and_respects_saved_priorities() {
        let reg = SourceRegistry::for_tests();
        let mut m = untouched();
        m.field_priority.insert("series".into(), strings(&["igdb", "playnite"]));
        m.field_priority.insert("releaseDate".into(), strings(&["steam", "igdb"]));
        assert!(!is_field_customised(&m, "series"));
        assert!(is_field_customised(&m, "releaseDate"));
        assert_eq!(reg.field_order(&m, "series"), ["igdb", "playnite"]);
        assert_eq!(reg.field_order(&m, "releaseDate"), ["steam", "igdb", "launchbox"]);
        set_on(&mut m, "gamedb", true);
        assert_eq!(reg.field_order(&m, "series"), ["igdb", "gamedb", "playnite"]);
        assert_eq!(reg.field_order(&m, "releaseDate"), ["steam", "igdb", "launchbox", "gamedb"]);
        set_field_on(&mut m, "gamedb", "series", false);
        assert_eq!(reg.field_order(&m, "series"), ["igdb", "playnite"]);
    }

    #[test]
    fn enabled_gamedb_follows_igdb_except_steam_backgrounds_and_media() {
        let reg = SourceRegistry::for_tests();
        let mut m = untouched();
        set_on(&mut m, "gamedb", true);
        let source = reg.get("gamedb").unwrap();
        for field in ALL_FIELDS.into_iter().chain([STORE_MEDIA]) {
            let list = reg.field_order(&m, field);
            let at = list.iter().position(|id| id == "gamedb");
            assert_eq!(at.is_some(), source.provides(field), "default order for {field}");
            if let Some(at) = at {
                assert_eq!(list.get(at - 1).map(String::as_str), Some(if field == "hero" { "steam" } else { "igdb" }), "{field}");
            }
        }
        assert_eq!(reg.field_order(&m, "hero")[..3], ["igdb", "steam", "gamedb"]);
        assert_eq!(reg.field_order(&m, STORE_MEDIA)[..3], ["steam", "igdb", "gamedb"]);
    }

    fn strings(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }
}
