//! The running extensions' collections, filters and sort orders as
//! commands of the palette, beside the View menu's (`sources::view_entries`).

use heronite_data::ui_state::{UiState, EXT_SORT_LISTED};
use heronite_i18n::{tr, trn};

use super::sources::{Act, Entry, Kind, ViewCmd};
use crate::collection::ext_views::{ExtOrder, ExtViews};
use crate::icons::Icon;

pub(super) fn entries(ui: &UiState, views: &ExtViews) -> Vec<Entry> {
    let mut v = Vec::new();
    let cmd = |c: ViewCmd, id: String, title: &str, sub: &str, icon: Icon, kw: &str| {
        Entry::new(Kind::Action, Act::View(c), id, title, sub, icon, &format!("extension extensao {kw}"))
    };
    for c in views.collections.iter().filter(|c| c.offered) {
        let title = if ui.smart_groups.contains(&c.id) {
            tr!("Remove filter {kind}: {value}", kind = c.ext_name, value = c.label)
        } else {
            tr!("Filter {kind}: {value}", kind = c.ext_name, value = c.label)
        };
        v.push(cmd(
            ViewCmd::SmartCategory(c.id.clone()),
            format!("view:{}", c.id),
            &title,
            &trn!(c.count, "{n} game", "{n} games"),
            c.icon,
            "collection list filter colecao lista filtro",
        ));
    }
    for f in views.filters.iter().filter(|f| f.offered) {
        let picked = ui.ext_filters.get(&f.id);
        for c in &f.choices {
            let on = picked == Some(&c.value);
            // A switch reads "Extension: Label"; a choice "Label: Value".
            let (kind, value) = if f.switch { (f.ext_name.as_str(), f.label.as_str()) } else { (f.label.as_str(), c.label.as_str()) };
            let title = if on {
                tr!("Remove filter {kind}: {value}", kind = kind, value = value)
            } else {
                tr!("Filter {kind}: {value}", kind = kind, value = value)
            };
            let mut e = cmd(
                ViewCmd::ExtFilter(f.id.clone(), Some(c.value.clone())),
                format!("view:{}:{}", f.id, c.value),
                &title,
                &trn!(c.count, "{n} game", "{n} games"),
                Icon::Tune,
                &format!("filter filtro {}", f.ext_name),
            );
            e.search_only = true;
            v.push(e);
        }
    }
    let current = views.order(ui);
    if views.listed(ui).is_some() {
        let mut e = cmd(
            ViewCmd::ExtSort(EXT_SORT_LISTED.to_owned()),
            "view:sort:listed".into(),
            tr!("Sort as listed"),
            tr!("Order of the Collection list"),
            Icon::ViewList,
            "order sort list listed ordenar lista",
        );
        if matches!(current, Some(ExtOrder::Listed(_))) {
            e.disable(tr!("Current order"));
        }
        v.push(e);
    }
    for s in views.sorts.iter().filter(|s| s.offered) {
        let mut e = cmd(
            ViewCmd::ExtSort(s.id.clone()),
            format!("view:sort:{}", s.id),
            &tr!("Sort by {name}", name = s.label),
            tr!("Order of the Collection list"),
            Icon::Tune,
            &format!("order view list sort ordenar visualizacao lista {}", s.ext_name),
        );
        if matches!(current, Some(ExtOrder::By(by)) if by.id == s.id) {
            e.disable(tr!("Current order"));
        }
        v.push(e);
    }
    v
}

#[cfg(test)]
mod tests {
    use super::entries;
    use crate::collection::ext_views::tests::{library_views, views_of};
    use heronite_data::ui_state::UiState;

    #[test]
    fn the_palette_offers_each_collection_choice_and_sort_order() {
        let views = views_of(&library_views());
        let mut ui = UiState::default();
        let titles = |ui: &UiState| entries(ui, &views).into_iter().map(|e| e.title.to_string()).collect::<Vec<_>>();
        let all = titles(&ui);
        assert!(all.contains(&"Filter Capability Test: Backlog plan".to_owned()), "{all:?}");
        assert!(all.contains(&"Filter Handheld: Verified".to_owned()), "{all:?}");
        assert!(all.contains(&"Filter Capability Test: Co-op".to_owned()), "{all:?}");
        assert!(all.contains(&"Sort by Hours to beat".to_owned()), "{all:?}");
        assert!(!all.iter().any(|t| t == "Sort as listed"), "only while its collection is the one picked");
        ui.smart_groups.insert("ext:capability-test.plan".into());
        ui.set_ext_filter("ext:capability-test.handheld", Some("verified"));
        let picked = titles(&ui);
        assert!(picked.contains(&"Remove filter Capability Test: Backlog plan".to_owned()));
        assert!(picked.contains(&"Remove filter Handheld: Verified".to_owned()));
        assert!(picked.contains(&"Sort as listed".to_owned()));
    }
}
