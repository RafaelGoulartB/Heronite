//! The pages of Heronite an extension's page takes the place of
//! (`[[contributes.nav_pages]] replaces`). While the extension runs, every way
//! the user has to the page (its ☰ menu row, its tab, its `Ctrl` shortcut, its
//! entry in the command palette, `app.navigate` and the `navigate` effect)
//! opens the extension's page instead: they all go through
//! `CollectionView::navigate`, which asks [`page_for`]. The row, the tab and
//! the entry keep the page's own title and icon, and the extension's page has
//! no row of its own while it replaces one.
//!
//! What replaces what is built when one of its inputs changes (the running
//! extensions, the user's switches in Settings → Extensions → UI & Activity),
//! never while drawing. Safe mode needs nothing of its own: no extension runs,
//! so no page is replaced. Console mode has its own screens and never asks.
//! A page hidden by a theme or an extension (`nav.stats`) stays hidden: the
//! ☰ menu asks [`crate::ui::hidden_parts`] about the page itself.

use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};

use heronite_data::ui_state::ExtSlotPrefs;
use heronite_ext::manifest::Manifest;
use heronite_package::ui_parts::Route;

use crate::icons::Icon;
use crate::pages::ext_page::ExtPage;
use crate::pages::Page;
use crate::ui::hui::{self, contribution_slot, Contribution};

/// A page of Heronite and the extension's page shown in its place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Replacement {
    pub route: Route,
    pub page: ExtPage,
}

/// What `manifests` replace, less what the user switched off in `prefs` (the
/// `nav.replace` slot) and the pages this system does not have (`available`).
/// When two extensions replace the same page, the first by its id has it, as
/// with shortcuts and searches; the other's page is an ordinary page. Only
/// running extensions are in `manifests`.
pub fn plan(manifests: &[Arc<Manifest>], prefs: &BTreeMap<String, ExtSlotPrefs>, available: impl Fn(Page) -> bool) -> Vec<Replacement> {
    let off = prefs.get(contribution_slot(Contribution::Replace, "", "").0);
    let mut by_id: Vec<&Arc<Manifest>> = manifests.iter().collect();
    by_id.sort_by(|a, b| a.id.cmp(&b.id));
    let mut out: Vec<Replacement> = Vec::new();
    for m in by_id {
        for p in &m.contributes.nav_pages {
            let Some(route) = p.replaced() else { continue };
            if out.iter().any(|r| r.route == route) || !available(Page::of_route(route)) {
                continue;
            }
            let item = contribution_slot(Contribution::Replace, &m.id, route.id()).1;
            if off.is_some_and(|o| o.hidden.contains(&item)) {
                continue;
            }
            let icon = p.icon.as_deref().map_or(Icon::Extension, hui::ext_icon);
            out.push(Replacement { route, page: ExtPage::of(&m.id, &p.id, &p.label, icon) });
        }
    }
    out
}

/// The page shown when `asked` is asked for: the extension's page that
/// replaces it, or itself.
pub fn shown_for(asked: Page, plan: &[Replacement]) -> Page {
    asked.as_route().and_then(|route| plan.iter().find(|r| r.route == route)).map_or(asked, |r| Page::Ext(r.page))
}

/// The page of Heronite `shown` stands for: the one it replaces, or itself.
/// What the ☰ menu, the tabs and the bumpers mark as the page on screen.
pub fn stands_for(shown: Page, plan: &[Replacement]) -> Page {
    match shown {
        Page::Ext(p) => plan.iter().find(|r| r.page == p).map_or(shown, |r| Page::of_route(r.route)),
        _ => shown,
    }
}

static PLAN: RwLock<Vec<Replacement>> = RwLock::new(Vec::new());

/// Builds what replaces what again from what the UI cache and the slot prefs
/// hold now: after the extensions changed (one started, stopped, was turned
/// off, updated or removed), or a switch.
pub fn rebuild() {
    let now = plan(&hui::cached_manifests(), &hui::slots::prefs(), Page::available);
    *PLAN.write().unwrap_or_else(|e| e.into_inner()) = now;
}

fn with<T>(f: impl FnOnce(&[Replacement]) -> T) -> T {
    f(&PLAN.read().unwrap_or_else(|e| e.into_inner()))
}

/// [`shown_for`] with what replaces what now.
pub fn page_for(asked: Page) -> Page {
    with(|plan| shown_for(asked, plan))
}

/// [`stands_for`] with what replaces what now.
pub fn page_of(shown: Page) -> Page {
    with(|plan| stands_for(shown, plan))
}

/// Whether `page` takes the place of a page of Heronite now: it has no ☰ menu
/// row of its own then (the page's row is its).
pub fn replaces_one(page: ExtPage) -> bool {
    with(|plan| plan.iter().any(|r| r.page == page))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::hidden_parts::Hidden;
    use heronite_package::ui_parts::UiPart;

    fn manifest(id: &str, body: &str) -> Arc<Manifest> {
        let text = format!("api = 1\nid = \"{id}\"\nname = \"X\"\nversion = \"1.0.0\"\nauthor = \"T\"\nmain = \"main.js\"\n{body}");
        Arc::new(heronite_ext::manifest::parse(&text).unwrap())
    }

    fn page(id: &str, replaces: Option<&str>) -> String {
        let replaces = replaces.map(|r| format!("replaces = \"{r}\"\n")).unwrap_or_default();
        format!("[[contributes.nav_pages]]\nid = \"{id}\"\nlabel = \"Page {id}\"\nsurface = \"{id}\"\n{replaces}")
    }

    fn everywhere(_: Page) -> bool {
        true
    }

    fn switched_off(items: &[&str]) -> BTreeMap<String, ExtSlotPrefs> {
        let slot = contribution_slot(Contribution::Replace, "", "").0.to_owned();
        BTreeMap::from([(slot, ExtSlotPrefs { hidden: items.iter().map(|s| (*s).to_owned()).collect(), ..Default::default() })])
    }

    fn ext_page(shown: Page) -> Option<(String, String)> {
        match shown {
            Page::Ext(p) => p.ids(),
            _ => None,
        }
    }

    #[test]
    fn a_running_extensions_page_is_shown_for_the_page_it_replaces() {
        let m = [manifest("capability-pages", &format!("{}{}", page("stats", Some("stats")), page("notes", None)))];
        let plan = plan(&m, &BTreeMap::new(), everywhere);
        let shown = shown_for(Page::Statistics, &plan);
        assert_eq!(ext_page(shown), Some(("capability-pages".to_owned(), "stats".to_owned())));
        assert_eq!(stands_for(shown, &plan), Page::Statistics, "the Statistics row and tab are marked");
        assert_eq!(shown_for(Page::Downloads, &plan), Page::Downloads, "the other pages are Heronite's");
        assert_eq!(shown_for(Page::Collection, &plan), Page::Collection);
        assert_eq!(shown_for(Page::Settings, &plan), Page::Settings);
        let notes = Page::Ext(ExtPage::of("capability-pages", "notes", "Page notes", Icon::Extension));
        assert_eq!(shown_for(notes, &plan), notes);
        assert_eq!(stands_for(notes, &plan), notes, "an ordinary page stands for itself");
    }

    #[test]
    fn the_users_switch_gives_heronites_page_back() {
        let m = [manifest("capability-pages", &page("stats", Some("stats")))];
        let plan = plan(&m, &switched_off(&["ext:capability-pages.stats"]), everywhere);
        assert!(plan.is_empty());
        assert_eq!(shown_for(Page::Statistics, &plan), Page::Statistics);
        let p = ExtPage::of("capability-pages", "stats", "Page stats", Icon::Extension);
        assert!(!plan.iter().any(|r| r.page == p), "its page is an ordinary page again, with its own row");
    }

    #[test]
    fn of_two_extensions_the_first_by_id_has_the_page() {
        let m = [manifest("zz-stats", &page("s", Some("stats"))), manifest("aa-stats", &page("s", Some("stats")))];
        let plan_both = plan(&m, &BTreeMap::new(), everywhere);
        assert_eq!(plan_both.len(), 1);
        assert_eq!(ext_page(shown_for(Page::Statistics, &plan_both)), Some(("aa-stats".to_owned(), "s".to_owned())));
        let first_off = plan(&m, &switched_off(&["ext:aa-stats.stats"]), everywhere);
        assert_eq!(ext_page(shown_for(Page::Statistics, &first_off)), Some(("zz-stats".to_owned(), "s".to_owned())), "the other one then");
    }

    #[test]
    fn a_hidden_page_stays_hidden_and_a_missing_one_is_not_replaced() {
        let m = [manifest("capability-pages", &format!("{}{}", page("stats", Some("stats")), page("wine", Some("wine"))))];
        let no_wine = |p: Page| p != Page::WineManager;
        let plan = plan(&m, &BTreeMap::new(), no_wine);
        // Hidden by a theme or another extension: the ☰ menu asks about the
        // page itself, and the replacing page has no row of its own.
        let hidden = Hidden::of(&[UiPart::NavStats]);
        assert!(hidden.page(stands_for(shown_for(Page::Statistics, &plan), &plan)));
        assert!(plan.iter().any(|r| r.route == Route::Stats));
        assert_eq!(shown_for(Page::WineManager, &plan), Page::WineManager, "a page this system does not have opens nothing");
        assert!(!plan.iter().any(|r| r.route == Route::Wine), "its page is an ordinary page");
    }

    #[test]
    fn an_extension_that_is_not_running_replaces_nothing() {
        // Turned off, removed, stopped after errors or in safe mode: not among the manifests.
        let plan = plan(&[], &BTreeMap::new(), everywhere);
        assert_eq!(shown_for(Page::Statistics, &plan), Page::Statistics);
    }
}
