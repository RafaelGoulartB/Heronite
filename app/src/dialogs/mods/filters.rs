use gpui_kit::base::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;
use heronite_mods::{catalog::InstalledMod, conflicts::Conflicts, ModEntry, ModList};

use super::{render_row::has_choices, reorder::OrderList, ModsPanel};
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{button_sm, card_box, icon_button, ButtonKind};
use crate::ui::fields;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Filter {
    #[default]
    All,
    Enabled,
    Disabled,
    Conflicts,
}

impl Filter {
    pub(super) fn matches_overwrite(self, terms: &[&str], has_writes: bool) -> bool {
        self != Self::Disabled
            && (self != Self::Conflicts || has_writes)
            && terms.iter().all(|term| tr!("Overwrite").to_lowercase().contains(term))
    }

    pub(super) fn matches_layer(self, entry: &ModEntry, label: &str, terms: &[&str], active: bool, conflict: bool) -> bool {
        let visible = match self {
            Self::All => true,
            Self::Enabled => active,
            Self::Disabled => !active,
            Self::Conflicts => conflict,
        };
        visible && terms.iter().all(|term| label.to_lowercase().contains(term) || package_contains(entry, term))
    }

    pub(super) fn matches(self, group: &InstalledMod<'_>, list: &ModList, report: Option<&Conflicts>, terms: &[&str]) -> bool {
        if !terms.iter().all(|term| contains(group, term)) {
            return false;
        }
        if self == Self::All {
            return true;
        }

        // A standalone switch controls its package. A group switch pauses
        // the whole menu without changing the packages underneath it.
        let single = match group {
            InstalledMod::Downloads(files) if group.is_standalone(list) => Some(files[0].1),
            _ => None,
        };
        if self == Self::Conflicts {
            let Some(report) = report else { return false };
            let conflicts = match single {
                Some(m) => report.per_group.get(&m.id).or_else(|| report.per_mod.get(&m.id)),
                None => report.per_group.get(&group.id()),
            };
            return conflicts.is_some_and(|c| c.has_conflicts());
        }
        let on = match single {
            Some(m) => m.enabled && has_choices(m),
            None => !list.paused_groups.contains(&group.id()),
        };
        on == (self == Self::Enabled)
    }
}

fn package_contains(entry: &ModEntry, term: &str) -> bool {
    let matches = |text: &str| text.to_lowercase().contains(term);
    matches(&entry.name)
        || matches(entry.download_name())
        || entry.author.as_deref().is_some_and(matches)
        || entry.archive.as_deref().is_some_and(matches)
}

fn contains(group: &InstalledMod<'_>, term: &str) -> bool {
    let matches = |text: &str| text.to_lowercase().contains(term);
    if matches(group.name()) {
        return true;
    }
    match group {
        InstalledMod::Downloads(files) => files
            .iter()
            .any(|(_, entry)| package_contains(entry, term) || entry.components.iter().flatten().any(|part| matches(&part.name))),
        InstalledMod::Fluffy { options, .. } => {
            // A shared archive can supply several menus. Match only the
            // option names in this menu, and check each package once.
            options.rows.iter().any(|row| matches(&row.part.name)) || group.members().iter().any(|(_, entry)| package_contains(entry, term))
        }
    }
}

pub(super) struct ListFilter {
    pub input: Entity<InputState>,
    pub mode: Filter,
}

impl ListFilter {
    pub fn new(mode: Filter, window: &mut Window, cx: &mut Context<ModsPanel>) -> Self {
        let input = fields::new_input(window, cx, "", tr!("Search mods"));
        cx.subscribe_in(&input, window, |_, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        Self { input, mode }
    }

    pub fn query(&self, cx: &App) -> String {
        self.input.read(cx).value().trim().to_lowercase()
    }

    fn clear(&mut self, window: &mut Window, cx: &mut Context<ModsPanel>) {
        self.mode = Filter::All;
        self.input.update(cx, |input, cx| input.set_value("", window, cx));
        cx.notify();
    }
}

impl ModsPanel {
    fn list_filter(&mut self, list: OrderList) -> &mut ListFilter {
        match list {
            OrderList::Basic => &mut self.installed_filter,
            OrderList::Advanced => &mut self.order_filter,
        }
    }

    pub(super) fn filters(&mut self, list: OrderList, cx: &mut Context<Self>) -> Div {
        let order = list == OrderList::Advanced;
        let prefix = if order { "mods-order" } else { "mods-installed" };
        let current = self.list_filter(list);
        let input = current.input.clone();
        let search = if input.read(cx).value().is_empty() {
            fields::search_box(&input)
        } else {
            let clear = icon_button(format!("{prefix}-clear"), Icon::Close, 14., true).tooltip(crate::ui::tooltip(tr!("Clear"))).on_click(
                cx.listener(move |this, _, window, cx| {
                    this.list_filter(list).input.update(cx, |input, cx| {
                        input.set_value("", window, cx);
                        input.focus(window, cx);
                    });
                    cx.notify();
                }),
            );
            fields::search_box_with(&input, clear.into_any_element())
        };
        let mut buttons = div().flex().flex_wrap().gap(px(5.));
        for (mode, id, label) in [
            (Filter::All, "all", tr!("All")),
            (Filter::Enabled, "enabled", if order { tr!("Active only") } else { tr!("Enabled") }),
            (Filter::Disabled, "disabled", tr!("Disabled")),
            (Filter::Conflicts, "conflicts", if order { tr!("Conflicts only") } else { tr!("Conflicts") }),
        ] {
            let kind = if current.mode == mode { ButtonKind::Primary } else { ButtonKind::Glass };
            buttons = buttons.child(button_sm(format!("{prefix}-{id}"), kind, label).on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                let filter = this.list_filter(list);
                filter.mode = if filter.mode == mode { Filter::All } else { mode };
                this.close_conflicts();
                cx.notify();
            })));
        }
        div().flex().flex_wrap().items_center().gap(px(8.)).child(search).child(buttons)
    }

    pub(super) fn no_matches(&self, list: OrderList, cx: &mut Context<Self>) -> Div {
        let order = list == OrderList::Advanced;
        let label = if order { tr!("No matching layers") } else { tr!("No matches") };
        let id = if order { "order-clear-filters" } else { "mods-clear-filters" };
        card_box().py(px(16.)).gap(px(8.)).items_center().child(div().text_sm().text_color(theme::text_muted()).child(label)).child(
            button_sm(id, ButtonKind::Glass, tr!("Clear filters")).on_click(cx.listener(move |this, _, window, cx| {
                this.list_filter(list).clear(window, cx);
            })),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Conflicts, Filter, ModEntry, ModList};
    use heronite_mods::{catalog::installed_mods, conflicts::ModConflicts, fluffy::Part};

    #[test]
    fn overwrite_is_always_active_and_only_conflicts_when_paths_overlap() {
        assert!(Filter::All.matches_overwrite(&[], false));
        assert!(Filter::Enabled.matches_overwrite(&[], false));
        assert!(!Filter::Disabled.matches_overwrite(&[], true));
        assert!(!Filter::Conflicts.matches_overwrite(&[], false));
        assert!(Filter::Conflicts.matches_overwrite(&[], true));
        assert!(!Filter::All.matches_overwrite(&["not-a-folder-name"], true));
    }

    #[test]
    fn layer_filters_combine_breadcrumbs_and_package_metadata() {
        let package = ModEntry { author: Some("Author".into()), ..Default::default() };
        let matches = |filter: Filter, active, conflict| {
            filter.matches_layer(&package, "Armor › Helmet", &["armor", "helm", "author"], active, conflict)
        };
        assert!(matches(Filter::All, false, false));
        assert!(matches(Filter::Disabled, false, false));
        assert!(!matches(Filter::Disabled, true, false));
        assert!(matches(Filter::Enabled, true, false));
        assert!(!matches(Filter::Conflicts, true, false));
        assert!(matches(Filter::Conflicts, true, true));
        assert!(!Filter::All.matches_layer(&package, "Armor › Helmet", &["boots"], true, true));
    }

    #[test]
    fn standalone_filters_combine_search_status_and_overwrite() {
        let mut list = ModList::new("test", "Game");
        list.mods.push(ModEntry {
            id: "meter".into(),
            name: "MHR Overlay".into(),
            author: Some("Author".into()),
            archive: Some("Meter.zip".into()),
            enabled: true,
            ..Default::default()
        });
        let mut report = Conflicts::default();
        report.per_group.insert("meter".into(), ModConflicts { files: vec![0], overwritten: 1, ..Default::default() });
        let rows = installed_mods(&list);
        let matches = |filter: Filter, terms: &[&str]| filter.matches(&rows[0], &list, Some(&report), terms);
        assert!(matches(Filter::Enabled, &["author", "overlay", "meter.zip"]));
        assert!(!matches(Filter::Disabled, &[]));
        assert!(matches(Filter::Conflicts, &["mhr"]));
        assert!(!matches(Filter::Conflicts, &["unrelated"]));
    }

    #[test]
    fn shared_fluffy_options_match_only_their_menu_and_respect_pause() {
        let mut list = ModList::new("test", "Game");
        let part = |name: &str, menu: &str| Part {
            key: name.into(),
            name: name.into(),
            bundle: Some(menu.into()),
            enabled: true,
            ..Default::default()
        };
        list.mods.push(ModEntry {
            id: "armor".into(),
            name: "Equipment".into(),
            enabled: true,
            components: Some(vec![part("Helmet", "Armor"), part("Blade", "Weapons")]),
            ..Default::default()
        });
        let armor = installed_mods(&list).into_iter().find(|m| m.name() == "Armor").unwrap().id();
        list.paused_groups.insert(armor);
        let groups = installed_mods(&list);
        let find = |filter: Filter, terms: &[&str]| {
            groups.iter().filter(|m| filter.matches(m, &list, None, terms)).map(|m| m.name().to_owned()).collect::<Vec<_>>()
        };
        assert_eq!(find(Filter::Disabled, &["equipment", "helm"]), ["Armor"]);
        assert_eq!(find(Filter::All, &["blade"]), ["Weapons"]);
        assert!(find(Filter::Enabled, &["helm"]).is_empty());
        assert_eq!(find(Filter::Enabled, &[]), ["Weapons"]);
    }
}
