//! The tabs at the top of the desktop window (issue #471): the pages the
//! user pinned in the ☰ menu, a theme's `[interface] tabs` and the running
//! extensions' `[[contributes.nav_tabs]]` put in the header, after the
//! Collection's, which the app adds so the user can always get back.
//!
//! The strip is drawn in the Collection's header (between the ☰ button and
//! the search field, or where a theme layout puts `nav.tabs`) and in the top
//! bar of every other page, so a tab never leads somewhere without the way
//! back. A click navigates as the ☰ menu's row does. The tabs that do not fit
//! are left out from the end (the ☰ menu still lists every page); when not
//! even the Collection's and one more fit, there is no strip.
//!
//! The Software tab opens a menu under it instead: the user's tools, and the
//! way to their page.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::appearance::TabStyle;
use heronite_data::ui_state::ExtSlotPrefs;
use heronite_ext::manifest::Manifest;
use heronite_ext::ExtSnapshot;
use heronite_package::ui_parts::Route;
use heronite_themes::{ExtThemeData, ResolvedTheme};

use super::header::Menu;
use super::view_mode::{drop_in, turning_caret, CARET, CARET_EXTRA, CARET_SLOT};
use super::CollectionView;
use crate::icons::Icon;
use crate::pages::ext_page::ExtPage;
use crate::pages::Page;
use crate::theme;
use crate::ui::hidden_parts::Hidden;
use crate::ui::hui::{self, contribution_slot, Contribution, ExtWhenGame};
use crate::ui::icon;

// The track and segments of the page tabs.
const TRACK_PAD: f32 = 3.;
const SEG_GAP: f32 = 2.;
const SEG_H: f32 = 26.;
const SEG_PAD: f32 = 11.;
const ICON: f32 = 15.;
const ICON_GAP: f32 = 6.;
/// A tab of the icons-only look, and its icon.
const ICON_TAB_W: f32 = 30.;
const ICON_ONLY: f32 = 16.;
/// The least room the header's middle lane (and a page bar's drag area)
/// keeps beside the tabs.
const MIN_LANE: f32 = 48.;
/// The least room an extension page's title keeps when the page has no tab shown.
const MIN_TITLE: f32 = 140.;

/// One tab of the strip.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Tab {
    /// Only user pins can move. Keep the saved route even when other pins are hidden.
    pin: Option<SharedString>,
    pub page: Page,
    pub label: String,
    pub icon: Icon,
    /// The "Stores" tab: it opens the store page shown last and is the
    /// current one on any store page.
    pub stores: bool,
    /// What the tab does in place of opening `page`: one of the ☰ menu's
    /// actions the user pinned.
    pub action: Option<TabAction>,
}

impl Tab {
    /// The tab opens a menu under it (the user's software tools) instead of
    /// its page; not while an extension's page takes that one's place.
    fn opens_menu(&self) -> bool {
        self.action.is_none() && self.page == Page::Software && crate::ui::replaced_pages::page_for(self.page) == self.page
    }
}

struct PinDrag(SharedString);

struct PinPreview {
    icon: Icon,
    offset: Point<Pixels>,
}

impl Render for PinPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        // Keep the destination visible even when dragging a wide tab by its label.
        div().relative().child(
            div()
                .absolute()
                .left(self.offset.x - px(SEG_H / 2.))
                .top(self.offset.y + px(SEG_H))
                .flex()
                .items_center()
                .justify_center()
                .size(px(SEG_H))
                .map(theme::control_corners)
                .bg(theme::solid_pill())
                .child(icon(self.icon, px(ICON_ONLY), theme::on_solid_pill())),
        )
    }
}

/// The ☰ menu's actions the user can pin to the header, with their pin
/// routes (`UiState::pinned_tabs`, beside the pages').
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TabAction {
    AddGame,
    AddFolder,
    Console,
    Palette,
}

impl TabAction {
    const ALL: [TabAction; 4] = [TabAction::AddGame, TabAction::AddFolder, TabAction::Console, TabAction::Palette];

    pub fn route(self) -> &'static str {
        match self {
            TabAction::AddGame => "add-game",
            TabAction::AddFolder => "add-folder",
            TabAction::Console => "console",
            TabAction::Palette => "palette",
        }
    }

    fn parse(route: &str) -> Option<TabAction> {
        Self::ALL.into_iter().find(|a| a.route() == route)
    }

    /// Its name and icon, on its tab and on its row of the ☰ menu.
    pub(super) fn face(self) -> (&'static str, Icon) {
        match self {
            TabAction::AddGame => (heronite_i18n::tr!("Add game"), Icon::Add),
            TabAction::AddFolder => (heronite_i18n::tr!("Add from folder"), Icon::FolderOpen),
            TabAction::Console => (heronite_i18n::tr!("Console mode"), Icon::Tv),
            TabAction::Palette => (heronite_i18n::tr!("Command palette"), Icon::FaSearch),
        }
    }

    fn tab(self) -> Tab {
        let (label, icon) = self.face();
        Tab { pin: None, page: Page::Collection, label: label.to_owned(), icon, stores: false, action: Some(self) }
    }
}

/// The route the ☰ menu's "Stores" row pins (`UiState::pinned_tabs`).
pub(super) const STORES_PIN: &str = "stores";

/// The tabs to show, in order: the Collection's, then the pages and actions
/// the user pinned (`pins`, routes; [`STORES_PIN`] opens `stores`, a
/// [`TabAction`]'s route runs it), then the theme's,
/// then the extensions' in the user's order (`nav.tabs` slot), each page once, less
/// pages that are hidden (`nav.<route>`) or not `available` here. Empty when
/// no tab but the Collection's would be left. Only running extensions are in
/// `manifests`; a tab's `when` reads the extension's own global data.
#[allow(clippy::too_many_arguments)]
pub(super) fn plan(
    pins: &[String],
    stores: Page,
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
            pin: None,
            page,
            label: label.map_or_else(|| page.title().to_owned(), str::to_owned),
            icon: ic.map_or_else(|| page.icon(), hui::ext_icon),
            stores: false,
            action: None,
        }
    };
    let ext_page = |m: &Manifest, page: &heronite_ext::manifest::NavPage| {
        let page_icon = page.icon.as_deref().map_or(Icon::Extension, hui::ext_icon);
        (ExtPage::of(&m.id, &page.id, &page.label, page_icon), page_icon)
    };
    let pinned = |route: &str| -> Option<Tab> {
        if let Some(action) = TabAction::parse(route) {
            return Some(action.tab());
        }
        if route == STORES_PIN {
            return Some(Tab {
                pin: None,
                page: stores,
                label: crate::pages::stores::title().to_owned(),
                icon: Icon::Storefront,
                stores: true,
                action: None,
            });
        }
        if let Some(r) = Route::parse(route) {
            return Some(builtin(r, None, None));
        }
        // An extension's page, while the extension runs.
        let (ext_id, page_id) = route.strip_prefix("ext:")?.split_once('/')?;
        let m = manifests.iter().find(|m| m.id == ext_id)?;
        let page = m.contributes.nav_pages.iter().find(|p| p.id == page_id)?;
        let (p, ic) = ext_page(m, page);
        Some(Tab { pin: None, page: Page::Ext(p), label: page.label.clone(), icon: ic, stores: false, action: None })
    };
    let mut candidates: Vec<Tab> = pins
        .iter()
        .filter_map(|route| {
            let mut tab = pinned(route)?;
            tab.pin = Some(route.clone().into());
            Some(tab)
        })
        .collect();
    candidates.extend(theme.iter().map(|r| builtin(*r, None, None)));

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
                    let (p, page_icon) = ext_page(m, page);
                    let label = t.label.clone().unwrap_or_else(|| page.label.clone());
                    let ic = t.icon.as_deref().map_or(page_icon, hui::ext_icon);
                    Tab { pin: None, page: Page::Ext(p), label, icon: ic, stores: false, action: None }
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
        // An action is a tab of its own, once.
        if let Some(action) = tab.action {
            if !out.iter().any(|t| t.action == Some(action)) {
                out.push(tab);
            }
            continue;
        }
        // The "Stores" tab stands for every store page.
        let taken = |t: &Tab| (t.action.is_none() && t.page == tab.page) || (t.stores && crate::pages::stores::is_store_page(tab.page));
        if tab.page != Page::Collection && available(tab.page) && !hidden.page(tab.page) && !out.iter().any(taken) {
            out.push(tab);
        }
    }
    if out.is_empty() {
        return out;
    }
    let home = Page::Collection;
    out.insert(0, Tab { pin: None, page: home, label: home.title().to_owned(), icon: home.icon(), stores: false, action: None });
    out
}

/// Everything [`current`] reads, compared by identity: the `Arc`s are held so
/// a pointer is never reused while it is a key.
struct TabsKey {
    /// The user's pins and the store page "Stores" opens.
    pins: Vec<String>,
    stores: Page,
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
            && (&self.pins, self.stores) == (&other.pins, other.stores)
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

/// The tabs of the moment, from the user's pins (`pins`, the "Stores" one
/// opening `stores`) and what the theme and the extensions ask; worked out
/// again only when one of those changed (the header asks on every draw).
pub(super) fn current(pins: &[String], stores: Page) -> Vec<Tab> {
    thread_local! {
        static LAST: std::cell::RefCell<Memo<TabsKey, Vec<Tab>>> = const { std::cell::RefCell::new(Memo(None)) };
    }
    // The key is read before what it stands for: a change in between makes
    // the next call compute again.
    let prefs = hui::slots::generation();
    let snapshot = hui::cached_snapshot();
    let key = TabsKey {
        pins: pins.to_vec(),
        stores,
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
            plan(&key.pins, key.stores, theme_tabs, &key.manifests, &snapshot, &hui::slots::prefs(), key.hidden, Page::available)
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

/// The tabs show their icon alone (Settings → Appearance → "Top bar tabs").
fn icons_only() -> bool {
    theme::appearance().tab_style == TabStyle::Icons
}

fn tab_width(tab: &Tab, icons: bool, window: &Window) -> f32 {
    let menu = tab.opens_menu();
    if icons {
        ICON_TAB_W + if menu { CARET } else { 0. }
    } else {
        SEG_PAD + ICON + ICON_GAP + super::toolbar::text_width(&tab.label, window) + SEG_PAD + if menu { CARET_EXTRA } else { 0. }
    }
}

/// Widths measured as the window was last drawn, for the room the strip has.
#[derive(Default)]
pub(super) struct Room {
    /// The Collection's header.
    header: Rc<Cell<f32>>,
    /// What follows the header's middle lane: pills, actions, the view
    /// switch and the window's controls.
    right: Rc<Cell<f32>>,
    /// The switch itself, so changing its width does not change its budget.
    switch: Rc<Cell<f32>>,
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
/// are tabs), whether an extension page's title is wanted, and what measures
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
    /// The header's tabs of the moment ([`current`]).
    pub(super) fn nav_tabs(&self) -> Vec<Tab> {
        current(&self.ui.pinned_tabs, self.pages.stores_page())
    }

    /// The key of the ☰ menu's row of `page`: the route its pin pins
    /// ([`STORES_PIN`] for the "Stores" row; the Collection's, `collection`,
    /// has no pin, as it is always the first tab).
    pub(super) fn nav_key(page: Page) -> String {
        if crate::pages::stores::is_store_page(page) {
            STORES_PIN.to_owned()
        } else {
            page.route()
        }
    }

    /// Does what an action's tab stands for, as its ☰ menu row does.
    fn run_tab_action(&mut self, action: TabAction, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            TabAction::AddGame => {
                self.open_add_game(window, cx);
            }
            TabAction::AddFolder => {
                self.open_scan_folder(window, cx);
            }
            TabAction::Console => self.set_console(true, window, cx),
            TabAction::Palette => {
                self.open_menu = None;
                self.open_palette(window, cx);
            }
        }
    }

    /// Pins the page of `route` to the header's tabs, or takes its pin away.
    pub(super) fn toggle_pinned_tab(&mut self, route: &str, cx: &mut Context<Self>) {
        self.ui.toggle_pinned_tab(route);
        self.save_ui();
        cx.notify();
    }

    /// The strip of `tabs` that fits in `room`, if any does.
    pub(super) fn nav_tabs_strip(&self, tabs: &[Tab], room: f32, window: &Window, cx: &mut Context<Self>) -> Option<Strip> {
        let icons = icons_only();
        let widths: Vec<f32> = tabs.iter().map(|t| tab_width(t, icons, window)).collect();
        let n = fit(&widths, room);
        if n == 0 {
            return None;
        }
        let mut track = div()
            .id("nav-tabs")
            .flex()
            .flex_none()
            .items_center()
            .gap(px(SEG_GAP))
            .p(px(TRACK_PAD))
            .map(theme::control_corners)
            .bg(theme::ink_a(0.06));
        let movable = tabs[..n].iter().filter(|tab| tab.pin.is_some()).count() > 1;
        let mut current_shown = false;
        // An extension's page in the place of one of Heronite's marks that one's tab.
        let on_screen = crate::ui::replaced_pages::page_of(self.page);
        for (i, (tab, w)) in tabs.iter().zip(&widths).take(n).enumerate() {
            let current = tab.action.is_none() && (on_screen == tab.page || (tab.stores && crate::pages::stores::is_store_page(on_screen)));
            current_shown |= current;
            let fg: Hsla = if current { theme::on_solid_pill().into() } else { theme::ink_a(0.68) };
            let (page, action, menu) = (tab.page, tab.action, tab.opens_menu());
            let open = menu && self.open_menu == Some(Menu::Software);
            let el = div()
                .id(("nav-tab", i))
                .flex()
                .flex_none()
                .items_center()
                .w(px(*w))
                .h(px(SEG_H))
                .map(theme::control_corners)
                .when(current, |d| d.bg(theme::solid_pill()))
                .when(!current, |d| d.cursor_pointer().hover(|s| s.bg(theme::ink_a(0.08))))
                .when(open && !current, |d| d.bg(theme::ink_a(0.08)))
                .when(menu, |d| {
                    d.cursor_pointer().capture_any_mouse_down(cx.listener(|this, _: &MouseDownEvent, _, _| {
                        this.pages.software_tab_press = this.open_menu == Some(Menu::Software);
                    }))
                })
                .when_some(tab.pin.clone().filter(|_| movable), |el, target| {
                    let icon = tab.icon;
                    el.on_drag(PinDrag(target.clone()), move |_, offset, _, cx| cx.new(|_| PinPreview { icon, offset }))
                        .drag_over::<PinDrag>(move |s, _, _, _| {
                            let tint: Hsla = theme::accent_alpha(0.28).into();
                            s.bg(if current { theme::solid_pill().blend(tint) } else { tint })
                        })
                        .on_drop(cx.listener(move |this, drag: &PinDrag, _, cx| {
                            if this.ui.move_pinned_tab(&drag.0, &target) {
                                this.save_ui();
                                cx.notify();
                            }
                        }))
                })
                .on_click(cx.listener(move |this, _, window, cx| match action {
                    Some(action) => this.run_tab_action(action, window, cx),
                    None if menu => this.toggle_software_menu(cx),
                    None => this.navigate(page, window, cx),
                }));
            let caret = menu.then(|| turning_caret("nav-tab-caret", open, fg));
            let el = if icons {
                el.justify_center()
                    .when(!open, |d| d.tooltip(crate::ui::tooltip(tab.label.clone())))
                    .child(icon(tab.icon, px(ICON_ONLY), fg))
                    .children(caret)
            } else {
                el.px(px(SEG_PAD))
                    .text_size(px(12.5))
                    .text_color(fg)
                    .whitespace_nowrap()
                    .child(icon(tab.icon, px(ICON), fg))
                    .child(div().flex_none().ml(px(ICON_GAP)).child(tab.label.clone()))
                    .children(caret.map(|c| div().flex().flex_none().justify_end().w(px(CARET_SLOT)).child(c)))
            };
            // The menu is beside the tab, not in it: its clicks are its own.
            track = track.child(if open {
                div().relative().flex_none().child(el).child(self.software_tab_menu(cx)).into_any_element()
            } else {
                el.into_any_element()
            });
        }
        Some(Strip { el: track.into_any_element(), width: strip_width(&widths[..n]), current_shown })
    }

    /// The Software tab was clicked: its menu opens, or closes when open.
    fn toggle_software_menu(&mut self, cx: &mut Context<Self>) {
        self.open_menu = if self.open_menu == Some(Menu::Software) { None } else { Some(Menu::Software) };
        cx.notify();
    }

    /// The user's software tools, under the Software tab.
    fn software_tab_menu(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let panel = div().relative().occlude().child(self.software_panel(true, cx).on_mouse_down_out(cx.listener(|this, _, _, cx| {
            // A press on the tab itself: its click closes the menu.
            if !std::mem::take(&mut this.pages.software_tab_press) && this.open_menu == Some(Menu::Software) {
                this.open_menu = None;
                cx.notify();
            }
        })));
        let panel = drop_in("nav-software-in", panel);
        let place = div().absolute().left_0().top(px(SEG_H + TRACK_PAD + 6.));
        deferred(place.child(anchored().snap_to_window_with_margin(px(12.)).child(panel))).with_priority(10)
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

    /// Keep the menu, the search field and the filter usable even with
    /// long translated view names and all three window controls.
    pub(super) fn mode_switch_room(&self, window: &Window) -> f32 {
        let other = self.nav_tab_room.right.get() - self.nav_tab_room.switch.get();
        let left = 2. * (f32::from(theme::TOOL_BTN) + 6.) + 164.;
        // Header padding and the gaps around the middle lane.
        f32::from(crate::ui::content_size(window).width) - 24. - (10. - 4.) - 10. - left - other
    }

    pub(super) fn mode_switch_watch(&self, cx: &mut Context<Self>) -> impl IntoElement {
        watch(self.nav_tab_room.switch.clone(), cx.entity_id())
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
        let tabs = self.nav_tabs();
        let controls = crate::ui::window_controls::controls(window, cx);
        // A store sheet already has its own heading, like a built-in store.
        let needs_title = matches!(self.page, Page::Ext(p) if !p.is_store());
        if tabs.is_empty() {
            return PageBar { strip: None, controls: controls.map(IntoElement::into_any_element), title: needs_title, watch: None };
        }
        let controls = controls.map(|c| {
            div().relative().flex().flex_none().child(watch(self.nav_tab_room.controls.clone(), cx.entity_id())).child(c).into_any_element()
        });
        if controls.is_none() {
            // Nothing is left to measure: the last width would stay reserved.
            self.nav_tab_room.controls.set(0.);
        }
        let bar = match self.nav_tab_room.bar.get() {
            0. => f32::from(crate::ui::content_size(window).width),
            w => w,
        };
        // Padding, the ☰ button and its 6px to the tabs, then the gaps to
        // the drag area and to the window's controls.
        let base = bar - 24. - f32::from(theme::TOOL_BTN) - 6. - 10. - MIN_LANE - 10. - self.nav_tab_room.controls.get();
        // An extension's page keeps its title when its tab is not among those
        // shown, and beside icons alone, which do not name it.
        let icons = icons_only();
        let named = !needs_title;
        let strip = match self.nav_tabs_strip(&tabs, base, window, cx) {
            Some(s) if !named && (!s.current_shown || icons) => self.nav_tabs_strip(&tabs, base - MIN_TITLE - 10., window, cx),
            s => s,
        };
        let title = !named && (icons || strip.as_ref().is_none_or(|s| !s.current_shown));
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

    use super::{fit, plan, strip_width, Memo, Tab, TabAction, TabsKey, STORES_PIN};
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
        assert!(plan(&[], Page::Steam, &[], &[], &ExtSnapshot::default(), &none(), Hidden::default(), everywhere).is_empty());
        let m = [manifest("plain", "")];
        assert!(plan(&[], Page::Steam, &[], &m, &ExtSnapshot::default(), &none(), Hidden::default(), everywhere).is_empty());
    }

    #[test]
    fn the_collection_comes_first_then_the_theme_then_the_extensions_each_page_once() {
        let m = [
            manifest("top-bar", &format!("{}{}", tab("dl", "downloads", "label = \"Queue\""), tab("st", "stats", ""))),
            manifest("other", &tab("dl", "downloads", "")),
        ];
        let tabs =
            plan(&[], Page::Steam, &[Route::Stats, Route::Settings], &m, &ExtSnapshot::default(), &none(), Hidden::default(), everywhere);
        assert_eq!(pages(&tabs), [Page::Collection, Page::Statistics, Page::Settings, Page::Downloads]);
        assert_eq!(tabs[0].label, "Collection");
        assert_eq!(tabs[1].label, "Statistics", "the theme's tab has the page's own title");
        assert_eq!(tabs[3].label, "Queue", "the first to name a page gives its label");
    }

    #[test]
    fn hidden_and_unavailable_pages_have_no_tab() {
        let m = [manifest("top-bar", &format!("{}{}", tab("dl", "downloads", ""), tab("steam", "steam", "")))];
        let hidden = Hidden::of(&[heronite_package::ui_parts::UiPart::NavDownloads, heronite_package::ui_parts::UiPart::NavStores]);
        assert!(
            plan(&[], Page::Steam, &[Route::Epic], &m, &ExtSnapshot::default(), &none(), hidden, everywhere).is_empty(),
            "nothing left: no strip"
        );
        let no_wine = |p: Page| p != Page::WineManager;
        let tabs = plan(&[], Page::Steam, &[Route::Wine, Route::Emulators], &m, &ExtSnapshot::default(), &none(), hidden, no_wine);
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
            pages(&plan(&[], Page::Steam, &[], &m, &s, &order, Hidden::default(), everywhere)),
            [Page::Collection, Page::Emulators, Page::Statistics, Page::Downloads]
        );
        let off = slot_prefs(&["ext:aa.dl", "ext:bb.emu"], &[]);
        assert_eq!(
            pages(&plan(&[], Page::Steam, &[Route::Settings], &m, &s, &off, Hidden::default(), everywhere)),
            [Page::Collection, Page::Settings, Page::Statistics]
        );
    }

    #[test]
    fn an_extension_that_is_not_running_or_whose_when_fails_adds_no_tab() {
        // Turned off, removed, stopped or in safe mode: not among the manifests.
        assert!(plan(&[], Page::Steam, &[], &[], &ExtSnapshot::default(), &none(), Hidden::default(), everywhere).is_empty());
        let m = [manifest("top-bar", &tab("dl", "downloads", "when = \"data.ready\""))];
        assert!(plan(&[], Page::Steam, &[], &m, &ExtSnapshot::default(), &none(), Hidden::default(), everywhere).is_empty());
        let mut ready = ExtSnapshot::default();
        ready.installed_ids.insert("top-bar".into());
        std::sync::Arc::make_mut(&mut ready.global).insert("top-bar.ready".into(), serde_json::json!(true));
        assert_eq!(
            pages(&plan(&[], Page::Steam, &[], &m, &ready, &none(), Hidden::default(), everywhere)),
            [Page::Collection, Page::Downloads]
        );
    }

    #[test]
    fn an_extensions_own_page_has_its_tab() {
        let body = format!(
            "[[contributes.nav_pages]]\nid = \"board\"\nlabel = \"Board page\"\nicon = \"star\"\nsurface = \"board\"\n{}",
            tab("b", "ext:top-bar/board", "label = \"Board\"")
        );
        let tabs =
            plan(&[], Page::Steam, &[], &[manifest("top-bar", &body)], &ExtSnapshot::default(), &none(), Hidden::default(), everywhere);
        assert_eq!(tabs.len(), 2);
        let Page::Ext(p) = tabs[1].page else { panic!("{:?}", tabs[1].page) };
        assert_eq!(p.ids(), Some(("top-bar".to_owned(), "board".to_owned())));
        assert_eq!(tabs[1].label, "Board");
    }

    #[test]
    fn the_users_pins_come_first_after_the_collection() {
        let pins = |l: &[&str]| l.iter().map(|s| (*s).to_owned()).collect::<Vec<String>>();
        assert!(
            plan(&pins(&[]), Page::Gog, &[], &[], &ExtSnapshot::default(), &none(), Hidden::default(), everywhere).is_empty(),
            "no pin, no strip"
        );
        let body = "[[contributes.nav_pages]]\nid = \"board\"\nlabel = \"Board page\"\nsurface = \"board\"\n";
        let m = [manifest("top-bar", body)];
        let tabs = plan(
            &pins(&["stats", STORES_PIN, "ext:top-bar/board", "ext:gone/page", "nonsense", "collection", "add-game", "add-game"]),
            Page::Gog,
            &[Route::Downloads, Route::Stats, Route::Epic],
            &m,
            &ExtSnapshot::default(),
            &none(),
            Hidden::default(),
            everywhere,
        );
        // The theme's Epic tab is a store page: the "Stores" tab has it.
        assert_eq!(pages(&tabs)[..3], [Page::Collection, Page::Statistics, Page::Gog]);
        assert_eq!(
            tabs.iter().map(|t| t.pin.as_deref()).collect::<Vec<_>>(),
            [None, Some("stats"), Some(STORES_PIN), Some("ext:top-bar/board"), Some("add-game"), None]
        );
        assert!(tabs[2].stores && !tabs[1].stores);
        assert_eq!(tabs[3].label, "Board page");
        assert_eq!(tabs[4].action, Some(TabAction::AddGame), "an action, once");
        assert_eq!(pages(&tabs)[5..], [Page::Downloads]);
        let tabs = plan(&pins(&["add-game"]), Page::Gog, &[], &[], &ExtSnapshot::default(), &none(), Hidden::default(), everywhere);
        assert_eq!(tabs.iter().map(|t| t.action).collect::<Vec<_>>(), [None, Some(TabAction::AddGame)], "the Collection, then the action");
        let hidden = Hidden::of(&[heronite_package::ui_parts::UiPart::NavStats]);
        let tabs = plan(&pins(&["stats"]), Page::Gog, &[], &[], &ExtSnapshot::default(), &none(), hidden, everywhere);
        assert!(tabs.is_empty(), "a hidden page is no tab");
    }

    fn key(manifests: &[Arc<Manifest>], snapshot: &ExtSnapshot) -> TabsKey {
        TabsKey {
            pins: Vec::new(),
            stores: Page::Steam,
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
                plan(&[], Page::Steam, &[], &k.manifests, s, &none(), k.hidden, everywhere)
            })
        };

        let first = tabs(&mut memo, key(&m, &ready), &ready);
        assert_eq!(first, plan(&[], Page::Steam, &[], &m, &ready, &none(), Hidden::default(), everywhere), "as worked out each time");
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
