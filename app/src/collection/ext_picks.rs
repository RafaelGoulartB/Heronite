use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use gpui_kit::*;
use heronite_data::ui_state::{ExtSlotPrefs, UiState, EXT_SORT_LISTED};
use heronite_ext::library_views::FilterKind;
use heronite_ext::manifest::{DataType, Manifest};

use super::ext_views::is_ext_id;
use super::CollectionView;
use crate::ui::hui::{self, contribution_slot, Contribution};

#[derive(Default)]
pub(super) struct Contributed {
    collections: HashSet<String>,
    /// Allowed values per filter (`None` = any value allowed).
    filters: HashMap<String, Option<Vec<String>>>,
    sorts: HashSet<String>,
    /// `ext:<id>.` prefixes whose manifest failed to parse; keep their picks intact.
    unread: Vec<String>,
}

impl Contributed {
    pub fn of<'a>(installed: impl IntoIterator<Item = (&'a str, Option<&'a Manifest>)>, prefs: &BTreeMap<String, ExtSlotPrefs>) -> Self {
        let on = |kind: Contribution, ext: &str, local: &str| {
            let (slot, id) = contribution_slot(kind, ext, local);
            (!prefs.get(slot).is_some_and(|p| p.hidden.contains(&id))).then_some(id)
        };
        let mut out = Self::default();
        for (ext, manifest) in installed {
            let Some(m) = manifest else {
                out.unread.push(contribution_slot(Contribution::Collection, ext, "").1);
                continue;
            };
            out.collections.extend(m.contributes.collections.iter().filter_map(|c| on(Contribution::Collection, &m.id, &c.id)));
            for f in &m.contributes.filters {
                let Some(key) = m.data_key(&f.from).filter(|k| FilterKind::of(k.kind).is_some()) else { continue };
                let values = match key.kind {
                    DataType::Bool => Some(vec!["true".to_owned()]),
                    DataType::Enum => Some(key.values.clone()),
                    _ => None,
                };
                if let Some(id) = on(Contribution::Filter, &m.id, &f.id) {
                    out.filters.insert(id, values);
                }
            }
            let sorts = m.contributes.sorts.iter().filter(|s| m.data_key(&s.from).is_some());
            out.sorts.extend(sorts.filter_map(|s| on(Contribution::Sort, &m.id, &s.id)));
        }
        out
    }

    fn unread(&self, id: &str) -> bool {
        self.unread.iter().any(|prefix| id.starts_with(prefix.as_str()))
    }

    pub fn keeps_collection(&self, id: &str) -> bool {
        self.collections.contains(id) || self.unread(id)
    }

    fn keeps_filter(&self, id: &str, value: &str) -> bool {
        match self.filters.get(id) {
            Some(Some(values)) => values.iter().any(|v| v == value),
            Some(None) => true,
            None => self.unread(id),
        }
    }

    fn keeps_sort(&self, id: &str) -> bool {
        id == EXT_SORT_LISTED || self.sorts.contains(id) || self.unread(id)
    }
}

pub(super) fn prune_picks(ui: &mut UiState, known: &Contributed) -> bool {
    let collections = ui.prune_smart_groups(|id| !is_ext_id(id) || known.keeps_collection(id));
    let rest = ui.prune_ext(|id, value| known.keeps_filter(id, value), |id| known.keeps_sort(id));
    collections || rest
}

impl CollectionView {
    pub(super) fn sync_ext_picks(&mut self, cx: &mut Context<Self>) {
        let Some(service) = crate::services::extensions::extensions_started(cx) else { return };
        let service = service.read(cx);
        // Off for the run (no manager) or still being read: nothing is known
        // to be gone.
        let settled = !service.disabled() && !service.loading();
        let mut print = DefaultHasher::new();
        (settled, hui::slots::generation()).hash(&mut print);
        if settled {
            for e in service.installed() {
                (&e.id, e.manifest.as_ref().map(|m| Arc::as_ptr(m) as usize)).hash(&mut print);
            }
        }
        let print = Some(print.finish());
        if print == self.ext_picks_from {
            return;
        }
        self.ext_picks_from = print;
        self.ext_contributed = settled
            .then(|| Contributed::of(service.installed().iter().map(|e| (e.id.as_str(), e.manifest.as_deref())), &hui::slots::prefs()));
        if self.ext_contributed.as_ref().is_some_and(|known| prune_picks(&mut self.ui, known)) {
            // Not written from `render`: saved shortly after.
            self.ui_dirty = true;
        }
    }

    /// Active filter count excluding picks from extensions not currently running.
    pub(super) fn filters_on(&self) -> usize {
        let idle_groups = self.ui.smart_groups.iter().filter(|id| is_ext_id(id) && self.ext_views.collection(id).is_none()).count();
        let idle_filters = self.ui.ext_filters.keys().filter(|id| self.ext_views.filter(id).is_none()).count();
        self.ui.active_filters().saturating_sub(idle_groups + idle_filters)
    }

    pub(super) fn keeps_group_pick(&self, id: &str) -> bool {
        if is_ext_id(id) {
            self.ext_contributed.as_ref().is_none_or(|known| known.keeps_collection(id))
        } else {
            self.smart_groups.get(id).is_some()
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use heronite_data::ui_state::{ExtSlotPrefs, UiState};

    use super::{prune_picks, Contributed};
    use crate::collection::ext_views::tests::library_views;
    use crate::ui::hui::{contribution_slot, Contribution};

    const EXT: &str = "capability-test";

    fn id(kind: Contribution, local: &str) -> String {
        contribution_slot(kind, EXT, local).1
    }

    fn picked() -> UiState {
        let mut ui = UiState::default();
        ui.toggle_smart_group(&id(Contribution::Collection, "plan"));
        ui.toggle_smart_group("g1");
        ui.set_ext_filter(&id(Contribution::Filter, "handheld"), Some("verified"));
        ui.set_ext_filter(&id(Contribution::Filter, "deal"), Some("a text no game has now"));
        ui.ext_sort = Some(id(Contribution::Sort, "hours"));
        ui.saved_views = vec![heronite_data::ui_state::SavedView::new("Handheld", ui.view_filters())];
        ui
    }

    #[test]
    fn an_installed_extensions_picks_stay_whether_it_runs_or_not() {
        let (manifests, _) = library_views();
        let installed = Contributed::of([(EXT, Some(&*manifests[0]))], &BTreeMap::new());
        let mut ui = picked();
        assert!(!prune_picks(&mut ui, &installed), "running, turned off or stopped after errors: it is installed");
        assert_eq!(ui, picked());

        ui.set_ext_filter(&id(Contribution::Filter, "coop"), Some("maybe"));
        assert!(prune_picks(&mut ui, &installed), "a value a switch does not have goes");
        assert!(!ui.ext_filters.contains_key(&id(Contribution::Filter, "coop")));
        assert!(ui.ext_filters.contains_key(&id(Contribution::Filter, "deal")), "a status's texts change as it publishes");

        let damaged = Contributed::of([(EXT, None)], &BTreeMap::new());
        let mut ui = picked();
        assert!(!prune_picks(&mut ui, &damaged), "what a manifest that does not read contributes is unknown");
    }

    #[test]
    fn the_picks_of_a_removed_extension_are_dropped() {
        let mut ui = picked();
        assert!(prune_picks(&mut ui, &Contributed::of([], &BTreeMap::new())));
        assert_eq!(ui.smart_groups.iter().collect::<Vec<_>>(), ["g1"], "a smart group is not the extension's to drop");
        assert!(ui.ext_filters.is_empty() && ui.ext_sort.is_none());
        let saved = &ui.saved_views[0].filters;
        assert!(saved.ext_filters.is_empty() && saved.ext_sort.is_none() && saved.smart_groups.len() == 1, "nor in the saved views");
    }

    #[test]
    fn what_the_user_switched_off_loses_its_pick() {
        let (manifests, _) = library_views();
        let (plan, hours) = (id(Contribution::Collection, "plan"), id(Contribution::Sort, "hours"));
        let off = BTreeMap::from([
            (contribution_slot(Contribution::Collection, "", "").0.to_owned(), ExtSlotPrefs { hidden: vec![plan], order: Vec::new() }),
            (contribution_slot(Contribution::Sort, "", "").0.to_owned(), ExtSlotPrefs { hidden: vec![hours], order: Vec::new() }),
        ]);
        let mut ui = picked();
        assert!(prune_picks(&mut ui, &Contributed::of([(EXT, Some(&*manifests[0]))], &off)));
        assert_eq!(ui.smart_groups.iter().collect::<Vec<_>>(), ["g1"]);
        assert!(ui.ext_sort.is_none());
        assert_eq!(ui.ext_filters.len(), 2, "the filters stay on");
    }
}
