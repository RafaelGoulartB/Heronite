//! The tabs at the top of the desktop window (issue #471): the pages a
//! theme's `[interface] tabs` and the running extensions'
//! `[[contributes.nav_tabs]]` put in the header, after the Collection's,
//! which the app adds so the user can always get back.
//!
//! The strip is drawn in the Collection's header (between the ☰ button and
//! the search field, or where a theme layout puts `nav.tabs`) and in the top
//! bar of every other page, so a tab never leads somewhere without the way
//! back. A click navigates as the ☰ menu's row does. The tabs that do not fit
//! are left out from the end (the ☰ menu still lists every page); when not
//! even the Collection's and one more fit, there is no strip.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::ui_state::ExtSlotPrefs;
use heronite_ext::manifest::Manifest;
use heronite_ext::ExtSnapshot;
use heronite_package::ui_parts::Route;
use heronite_themes::{ExtThemeData, ResolvedTheme};

use super::CollectionView;
use crate::icons::Icon;
use crate::pages::ext_page::ExtPage;
use crate::pages::Page;
use crate::theme;
use crate::ui::hidden_parts::Hidden;
use crate::ui::hui::{self, contribution_slot, Contribution, ExtWhenGame};
use crate::ui::icon;

// The Focus / Grid switch's track and segments (`view_mode.rs`).
const TRACK_PAD: f32 = 3.;
const SEG_GAP: f32 = 2.;
const SEG_H: f32 = 26.;
const SEG_PAD: f32 = 11.;
const ICON: f32 = 15.;
const ICON_GAP: f32 = 6.;
/// The least room the header's middle lane (and a page bar's drag area)
/// keeps beside the tabs.
const MIN_LANE: f32 = 48.;
/// The least room a page's title keeps when its page has no tab shown.
const MIN_TITLE: f32 = 140.;

/// One tab of the strip.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Tab {
    pub page: Page,
    pub label: String,
    pub icon: Icon,
}

/// The tabs to show, in order: the Collection's, then the theme's, then the
/// extensions' in the user's order (`nav.tabs` slot), each page once, less
/// pages that are hidden (`nav.<route>`) or not `available` here. Empty when
/// no tab but the Collection's would be left. Only running extensions are in
/// `manifests`; a tab's `when` reads the extension's own global data.
pub(super) fn plan(
    theme: &[Route],
    manifests: &[Arc<Manifest>],
    snapshot: &ExtSnapshot,
    prefs: &BTreeMap<String, ExtSlotPrefs>,
    hidden: Hidden,
    available: impl Fn(Page) -> bool,
) -> Vec<Tab> {
    let builtin = |route: Route, label: Option<&str>, ic: Option<&str>| {
        let page = Page::of_route(route);
        Tab {
            page,
            label: label.map_or_else(|| page.title().to_owned(), str::to_owned),
            icon: ic.map_or_else(|| page.icon(), hui::ext_icon),
        }
    };
    let mut candidates: Vec<Tab> = theme.iter().map(|r| builtin(*r, None, None)).collect();

    let mut data: Option<ExtThemeData> = None;
    let mut items = Vec::new();
    for m in manifests {
        for t in &m.contributes.nav_tabs {
            if let Some(expr) = &t.when {
                let data = data.get_or_insert_with(|| ExtThemeData {
                    installed: std::sync::Arc::new(snapshot.installed_ids.clone()),
                    global: snapshot.global.clone(),
                    ..ExtThemeData::default()
                });
                if !hui::eval_ext_when(expr, &m.id, Some(data), ExtWhenGame::default()) {
                    continue;
                }
            }
            let tab = match (t.route(), t.own_page()) {
                (Some(route), _) => builtin(route, t.label.as_deref(), t.icon.as_deref()),
                (None, Some(page_id)) => {
                    let Some(page) = m.contributes.nav_pages.iter().find(|p| p.id == page_id) else { continue };
                    let page_icon = page.icon.as_deref().map_or(Icon::Extension, hui::ext_icon);
                    let label = t.label.clone().unwrap_or_else(|| page.label.clone());
                    let ic = t.icon.as_deref().map_or(page_icon, hui::ext_icon);
                    Tab { page: Page::Ext(ExtPage::of(&m.id, &page.id, &page.label, page_icon)), label, icon: ic }
                }
                (None, None) => continue,
            };
            items.push((contribution_slot(Contribution::NavTab, &m.id, &t.id).1, tab));
        }
    }
    let slot = contribution_slot(Contribution::NavTab, "", "").0;
    candidates.extend(hui::slots::apply_prefs(prefs.get(slot), items).into_iter().map(|(_, tab)| tab));

    let mut out: Vec<Tab> = Vec::new();
    for tab in candidates {
        if tab.page != Page::Collection && available(tab.page) && !hidden.page(tab.page) && !out.iter().any(|t| t.page == tab.page) {
            out.push(tab);
        }
    }
    if out.is_empty() {
        return out;
    }
    let home = Page::Collection;
    out.insert(0, Tab { page: home, label: home.title().to_owned(), icon: home.icon() });
    out
}

/// Everything [`current`] reads, compared by identity: the `Arc`s are held so
/// a pointer is never reused while it is a key.
struct TabsKey {
    theme: Option<Arc<ResolvedTheme>>,
    /// The running extensions (what [`Page::available`] reads too).
    manifests: Vec<Arc<Manifest>>,
    /// The published global values and the epoch of their last change (or of
    /// the installed extensions'), what a tab's `when` reads.
    global: Arc<BTreeMap<String, serde_json::Value>>,
    global_epoch: u64,
    prefs: u64,
    hidden: Hidden,
    /// The language of the pages' titles.
    lang: heronite_i18n::Lang,
}

impl PartialEq for TabsKey {
    fn eq(&self, other: &Self) -> bool {
        match (&self.theme, &other.theme) {
            (Some(a), Some(b)) if Arc::ptr_eq(a, b) => {}
            (None, None) => {}
            _ => return false,
        }
        self.manifests.len() == other.manifests.len()
            && self.manifests.iter().zip(&other.manifests).all(|(a, b)| Arc::ptr_eq(a, b))
            && Arc::ptr_eq(&self.global, &other.global)
            && (self.global_epoch, self.prefs, self.hidden, self.lang) == (other.global_epoch, other.prefs, other.hidden, other.lang)
    }
}

/// The last value computed and what it was computed from.
struct Memo<K, V>(Option<(K, V)>);

impl<K: PartialEq, V: Clone> Memo<K, V> {
    /// The value of `key`: the last one when `key` did not change, else `compute`'s.
    fn get(&mut self, key: K, compute: impl FnOnce(&K) -> V) -> V {
        match &self.0 {
            Some((k, v)) if *k == key => v.clone(),
            _ => {
                let v = compute(&key);
                self.0 = Some((key, v.clone()));
                v
            }
        }
    }
}

/// The tabs of the moment, from what the theme and the extensions ask;
/// worked out again only when one of those changed (the header asks on every
/// draw).
pub(super) fn current() -> Vec<Tab> {
    thread_local! {
        static LAST: std::cell::RefCell<Memo<TabsKey, Vec<Tab>>> = const { std::cell::RefCell::new(Memo(None)) };
    }
    // The key is read before what it stands for: a change in between makes
    // the next call compute again.
    let prefs = hui::slots::generation();
    let snapshot = hui::cached_snapshot();
    let key = TabsKey {
        theme: crate::theme::pack::active(),
        manifests: hui::cached_manifests(),
        global: snapshot.global.clone(),
        global_epoch: snapshot.global_epoch,
        prefs,
        hidden: crate::ui::hidden_parts::now(),
        lang: heronite_i18n::current(),
    };
    LAST.with(|last| {
        last.borrow_mut().get(key, |key| {
            let theme_tabs = key.theme.as_ref().map_or(&[][..], |t| &t.interface.tabs[..]);
            plan(theme_tabs, &key.manifests, &snapshot, &hui::slots::prefs(), key.hidden, Page::available)
        })
    })
}

/// How many tabs of `widths`, from the first, fit in a strip of `room`:
/// none when not even the Collection's and one more do.
pub(super) fn fit(widths: &[f32], room: f32) -> usize {
    let mut used = 2. * TRACK_PAD;
    let mut n = 0;
    for (i, w) in widths.iter().enumerate() {
        let next = used + w + if i > 0 { SEG_GAP } else { 0. };
        if next > room {
            break;
        }
        used = next;
        n += 1;
    }
    if n < 2 {
        0
    } else {
        n
    }
}

/// The width of a strip of `widths`.
fn strip_width(widths: &[f32]) -> f32 {
    2. * TRACK_PAD + widths.iter().sum::<f32>() + SEG_GAP * widths.len().saturating_sub(1) as f32
}

fn tab_width(tab: &Tab, window: &Window) -> f32 {
    SEG_PAD + ICON + ICON_GAP + super::toolbar::text_width(&tab.label, window) + SEG_PAD
}

/// Widths measured as the window was last drawn, for the room the strip has.
#[derive(Default)]
pub(super) struct Room {
    /// The Collection's header.
    header: Rc<Cell<f32>>,
    /// What follows the header's middle lane: pills, actions, the Focus /
    /// Grid switch, the window's controls.
    right: Rc<Cell<f32>>,
    /// A page's top bar.
    bar: Rc<Cell<f32>>,
    /// The window's controls in a page's top bar.
    controls: Rc<Cell<f32>>,
}

/// A strip ready to draw.
pub(super) struct Strip {
    pub el: AnyElement,
    pub width: f32,
    /// The page on screen has its tab in the strip.
    pub current_shown: bool,
}

/// A page's top bar: its strip, the window's controls (measured when there
/// are tabs), whether the page's title is still wanted, and what measures
/// the bar (an absolute child of it).
pub(super) struct PageBar {
    pub strip: Option<Strip>,
    pub controls: Option<AnyElement>,
    pub title: bool,
    pub watch: Option<AnyElement>,
}

/// Writes the width of the element it is drawn in to `cell`, and draws the
/// view again when it changed.
fn watch(cell: Rc<Cell<f32>>, entity: EntityId) -> impl IntoElement {
    canvas(
        move |bounds, _, cx| {
            let w = f32::from(bounds.size.width).floor();
            if cell.replace(w) != w {
                cx.notify(entity);
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_full()
}

impl CollectionView {
    /// The strip of `tabs` that fits in `room`, if any does.
    pub(super) fn nav_tabs_strip(&self, tabs: &[Tab], room: f32, window: &Window, cx: &mut Context<Self>) -> Option<Strip> {
        let widths: Vec<f32> = tabs.iter().map(|t| tab_width(t, window)).collect();
        let n = fit(&widths, room);
        if n == 0 {
            return None;
        }
        let mut track =
            div().id("nav-tabs").flex().flex_none().items_center().gap(px(SEG_GAP)).p(px(TRACK_PAD)).rounded_full().bg(theme::ink_a(0.06));
        let mut current_shown = false;
        // An extension's page in the place of one of Heronite's marks that one's tab.
        let on_screen = crate::ui::replaced_pages::page_of(self.page);
        for (i, (tab, w)) in tabs.iter().zip(&widths).take(n).enumerate() {
            let current = on_screen == tab.page;
            current_shown |= current;
            let fg: Hsla = if current { theme::on_solid_pill().into() } else { theme::ink_a(0.68) };
            let page = tab.page;
            track = track.child(
                div()
                    .id(("nav-tab", i))
                    .flex()
                    .flex_none()
                    .items_center()
                    .w(px(*w))
                    .h(px(SEG_H))
                    .px(px(SEG_PAD))
                    .rounded_full()
                    .text_size(px(12.5))
                    .text_color(fg)
                    .whitespace_nowrap()
                    .when(current, |d| d.bg(theme::solid_pill()))
                    .when(!current, |d| d.cursor_pointer().hover(|s| s.bg(theme::ink_a(0.08))))
                    .child(icon(tab.icon, px(ICON), fg))
                    .child(div().flex_none().ml(px(ICON_GAP)).child(tab.label.clone()))
                    .on_click(cx.listener(move |this, _, window, cx| this.navigate(page, window, cx))),
            );
        }
        Some(Strip { el: track.into_any_element(), width: strip_width(&widths[..n]), current_shown })
    }

    /// The Collection header's strip: its room is what the header leaves
    /// beside the list column's controls (`left`), the middle lane's least
    /// room and the right cluster, as last measured.
    pub(super) fn header_tabs(&self, tabs: &[Tab], left: f32, window: &Window, cx: &mut Context<Self>) -> Option<Strip> {
        if tabs.is_empty() {
            return None;
        }
        let header = match self.nav_tab_room.header.get() {
            0. => f32::from(crate::ui::content_size(window).width),
            w => w,
        };
        // Padding, the gaps around the middle lane (it starts 4px into its
        // gap), the strip's gap to the search field and the View button's
        // quick-toolbar toggle at its widest.
        let room = header - 24. - left - super::toolbar::TOGGLE_W - (10. - 4.) - 10. - 6. - MIN_LANE - self.nav_tab_room.right.get();
        self.nav_tabs_strip(tabs, room, window, cx)
    }

    /// Measures the Collection's header (an absolute child of it).
    pub(super) fn header_watch(&self, cx: &mut Context<Self>) -> impl IntoElement {
        watch(self.nav_tab_room.header.clone(), cx.entity_id())
    }

    /// Holds what follows the header's middle lane, measured.
    pub(super) fn header_right(&self, children: Vec<AnyElement>, cx: &mut Context<Self>) -> Div {
        div()
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.))
            .child(watch(self.nav_tab_room.right.clone(), cx.entity_id()))
            .children(children)
    }

    /// The tabs of a page's top bar, with what the bar needs to fit them.
    pub(super) fn page_bar_tabs(&self, window: &Window, cx: &mut Context<Self>) -> PageBar {
        let tabs = current();
        let controls = crate::ui::window_controls::controls(window, cx);
        if tabs.is_empty() {
            return PageBar { strip: None, controls: controls.map(IntoElement::into_any_element), title: true, watch: None };
        }
        let controls = controls.map(|c| {
            div().relative().flex().flex_none().child(watch(self.nav_tab_room.controls.clone(), cx.entity_id())).child(c).into_any_element()
        });
        let bar = match self.nav_tab_room.bar.get() {
            0. => f32::from(crate::ui::content_size(window).width),
            w => w,
        };
        // Padding, the ☰ button and its 6px to the tabs, then the gaps to
        // the drag area and to the window's controls.
        let base = bar - 24. - f32::from(theme::TOOL_BTN) - 6. - 10. - MIN_LANE - 10. - self.nav_tab_room.controls.get();
        // The page keeps its title when its tab is not among those shown.
        let strip = match self.nav_tabs_strip(&tabs, base, window, cx) {
            Some(s) if !s.current_shown => self.nav_tabs_strip(&tabs, base - MIN_TITLE - 10., window, cx),
            s => s,
        };
        let title = strip.as_ref().is_none_or(|s| !s.current_shown);
        PageBar { strip, controls, title, watch: Some(watch(self.nav_tab_room.bar.clone(), cx.entity_id()).into_any_element()) }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use heronite_data::ui_state::ExtSlotPrefs;
    use heronite_ext::manifest::Manifest;
    use heronite_ext::ExtSnapshot;
    use heronite_package::ui_parts::Route;

    use super::{fit, plan, strip_width, Memo, Tab, TabsKey};
    use crate::pages::Page;
    use crate::ui::hidden_parts::Hidden;
    use crate::ui::hui::{contribution_slot, Contribution};

    fn manifest(id: &str, body: &str) -> Arc<Manifest> {
        let text = format!("api = 1\nid = \"{id}\"\nname = \"X\"\nversion = \"1.0.0\"\nauthor = \"T\"\nmain = \"main.js\"\n{body}");
        Arc::new(heronite_ext::manifest::parse(&text).unwrap())
    }

    fn tab(id: &str, route: &str, extra: &str) -> String {
        format!("[[contributes.nav_tabs]]\nid = \"{id}\"\nroute = \"{route}\"\n{extra}\n")
    }

    fn pages(tabs: &[Tab]) -> Vec<Page> {
        tabs.iter().map(|t| t.page).collect()
    }

    fn everywhere(_: Page) -> bool {
        true
    }

    fn none() -> BTreeMap<String, ExtSlotPrefs> {
        BTreeMap::new()
    }

    fn slot_prefs(hidden: &[&str], order: &[&str]) -> BTreeMap<String, ExtSlotPrefs> {
        let own = |l: &[&str]| l.iter().map(|s| (*s).to_owned()).collect();
        BTreeMap::from([(
            contribution_slot(Contribution::NavTab, "", "").0.to_owned(),
            ExtSlotPrefs { hidden: own(hidden), order: own(order) },
        )])
    }

    #[test]
    fn no_tab_asked_means_no_strip() {
        assert!(plan(&[], &[], &ExtSnapshot::default(), &none(), Hidden::default(), everywhere).is_empty());
        let m = [manifest("plain", "")];
        assert!(plan(&[], &m, &ExtSnapshot::default(), &none(), Hidden::default(), everywhere).is_empty());
    }

    #[test]
    fn the_collection_comes_first_then_the_theme_then_the_extensions_each_page_once() {
        let m = [
            manifest("top-bar", &format!("{}{}", tab("dl", "downloads", "label = \"Queue\""), tab("st", "stats", ""))),
            manifest("other", &tab("dl", "downloads", "")),
        ];
        let tabs = plan(&[Route::Stats, Route::Settings], &m, &ExtSnapshot::default(), &none(), Hidden::default(), everywhere);
        assert_eq!(pages(&tabs), [Page::Collection, Page::Statistics, Page::Settings, Page::Downloads]);
        assert_eq!(tabs[0].label, "Collection");
        assert_eq!(tabs[1].label, "Statistics", "the theme's tab has the page's own title");
        assert_eq!(tabs[3].label, "Queue", "the first to name a page gives its label");
    }

    #[test]
    fn hidden_and_unavailable_pages_have_no_tab() {
        let m = [manifest("top-bar", &format!("{}{}", tab("dl", "downloads", ""), tab("steam", "steam", "")))];
        let hidden = Hidden::of(&[heronite_package::ui_parts::UiPart::NavDownloads, heronite_package::ui_parts::UiPart::NavStores]);
        assert!(plan(&[Route::Epic], &m, &ExtSnapshot::default(), &none(), hidden, everywhere).is_empty(), "nothing left: no strip");
        let no_wine = |p: Page| p != Page::WineManager;
        let tabs = plan(&[Route::Wine, Route::Emulators], &m, &ExtSnapshot::default(), &none(), hidden, no_wine);
        assert_eq!(pages(&tabs), [Page::Collection, Page::Emulators]);
    }

    #[test]
    fn the_users_switches_and_order_apply_to_the_extensions_tabs() {
        let m = [
            manifest("aa", &format!("{}{}", tab("dl", "downloads", ""), tab("st", "stats", ""))),
            manifest("bb", &tab("emu", "emulators", "")),
        ];
        let s = ExtSnapshot::default();
        let order = slot_prefs(&[], &["ext:bb.emu", "ext:aa.st"]);
        assert_eq!(
            pages(&plan(&[], &m, &s, &order, Hidden::default(), everywhere)),
            [Page::Collection, Page::Emulators, Page::Statistics, Page::Downloads]
        );
        let off = slot_prefs(&["ext:aa.dl", "ext:bb.emu"], &[]);
        assert_eq!(
            pages(&plan(&[Route::Settings], &m, &s, &off, Hidden::default(), everywhere)),
            [Page::Collection, Page::Settings, Page::Statistics]
        );
    }

    #[test]
    fn an_extension_that_is_not_running_or_whose_when_fails_adds_no_tab() {
        // Turned off, removed, stopped or in safe mode: not among the manifests.
        assert!(plan(&[], &[], &ExtSnapshot::default(), &none(), Hidden::default(), everywhere).is_empty());
        let m = [manifest("top-bar", &tab("dl", "downloads", "when = \"data.ready\""))];
        assert!(plan(&[], &m, &ExtSnapshot::default(), &none(), Hidden::default(), everywhere).is_empty());
        let mut ready = ExtSnapshot::default();
        ready.installed_ids.insert("top-bar".into());
        std::sync::Arc::make_mut(&mut ready.global).insert("top-bar.ready".into(), serde_json::json!(true));
        assert_eq!(pages(&plan(&[], &m, &ready, &none(), Hidden::default(), everywhere)), [Page::Collection, Page::Downloads]);
    }

    #[test]
    fn an_extensions_own_page_has_its_tab() {
        let body = format!(
            "[[contributes.nav_pages]]\nid = \"board\"\nlabel = \"Board page\"\nicon = \"star\"\nsurface = \"board\"\n{}",
            tab("b", "ext:top-bar/board", "label = \"Board\"")
        );
        let tabs = plan(&[], &[manifest("top-bar", &body)], &ExtSnapshot::default(), &none(), Hidden::default(), everywhere);
        assert_eq!(tabs.len(), 2);
        let Page::Ext(p) = tabs[1].page else { panic!("{:?}", tabs[1].page) };
        assert_eq!(p.ids(), Some(("top-bar".to_owned(), "board".to_owned())));
        assert_eq!(tabs[1].label, "Board");
    }

    fn key(manifests: &[Arc<Manifest>], snapshot: &ExtSnapshot) -> TabsKey {
        TabsKey {
            theme: None,
            manifests: manifests.to_vec(),
            global: snapshot.global.clone(),
            global_epoch: snapshot.global_epoch,
            prefs: 0,
            hidden: Hidden::default(),
            lang: heronite_i18n::Lang::En,
        }
    }

    #[test]
    fn the_tabs_are_worked_out_again_only_when_what_they_come_from_changes() {
        let m = vec![manifest("top-bar", &tab("dl", "downloads", "when = \"data.ready\""))];
        let mut ready = ExtSnapshot::default();
        ready.installed_ids.insert("top-bar".into());
        Arc::make_mut(&mut ready.global).insert("top-bar.ready".into(), serde_json::json!(true));
        ready.global_epoch = 1;
        let mut memo = Memo(None);
        let mut runs = 0;
        let mut tabs = |memo: &mut Memo<TabsKey, Vec<Tab>>, k: TabsKey, s: &ExtSnapshot| {
            memo.get(k, |k| {
                runs += 1;
                plan(&[], &k.manifests, s, &none(), k.hidden, everywhere)
            })
        };

        let first = tabs(&mut memo, key(&m, &ready), &ready);
        assert_eq!(first, plan(&[], &m, &ready, &none(), Hidden::default(), everywhere), "as worked out each time");
        assert_eq!(pages(&first), [Page::Collection, Page::Downloads]);
        assert_eq!(tabs(&mut memo, key(&m, &ready), &ready), first);

        let mut off = ready.clone();
        Arc::make_mut(&mut off.global).insert("top-bar.ready".into(), serde_json::json!(false));
        off.global_epoch = 2;
        assert!(tabs(&mut memo, key(&m, &off), &off).is_empty(), "new data, new tabs");

        let hidden = Hidden::of(&[heronite_package::ui_parts::UiPart::NavDownloads]);
        assert_eq!(tabs(&mut memo, key(&m, &ready), &ready), first);
        assert!(tabs(&mut memo, TabsKey { hidden, ..key(&m, &ready) }, &ready).is_empty(), "a part hidden since");
        drop(tabs);
        assert_eq!(runs, 4);
    }

    #[test]
    fn the_key_of_the_tabs_compares_what_it_holds_by_identity() {
        let m = vec![manifest("aa", "")];
        let s = ExtSnapshot::default();
        assert!(key(&m, &s) == key(&m, &s));
        assert!(key(&m, &s) != key(&[manifest("aa", "")], &s), "a manifest read again");
        assert!(key(&m, &s) != key(&[], &s));
        let mut other = s.clone();
        other.global = Arc::new(BTreeMap::new());
        assert!(key(&m, &s) != key(&m, &other), "other published values");
        assert!(key(&m, &s) != TabsKey { global_epoch: 9, ..key(&m, &s) });
        assert!(key(&m, &s) != TabsKey { prefs: 1, ..key(&m, &s) }, "the user's switches");
        assert!(key(&m, &s) != TabsKey { lang: heronite_i18n::Lang::PtBr, ..key(&m, &s) }, "the pages' titles");
    }

    #[test]
    fn tabs_that_do_not_fit_are_left_out_from_the_end() {
        let w = [100., 80., 90.];
        assert_eq!(fit(&w, 1000.), 3);
        // 3 + 100 + 2 + 80 + 3 = 188.
        assert_eq!(fit(&w, 188.), 2);
        assert_eq!(fit(&w, 187.), 0, "the Collection alone is no strip");
        assert_eq!(fit(&w, 0.), 0);
        assert_eq!(strip_width(&w[..2]), 188.);
    }
}
