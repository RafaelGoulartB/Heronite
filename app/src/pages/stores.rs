use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_clients::Account;
use heronite_data::clients::Client;
use heronite_i18n::{n_, tr, trn};

use super::settings::Section;
use super::side_nav::{self, Dot};
use super::{Page, PageEvent};
use crate::console::Pad;
use crate::icons::Icon;
use crate::services::clients::{Activity, ClientState};
use crate::services::downloads::Store;
use crate::services::steam_library::{SteamState, Summary};
use crate::services::xbox_library::Found;

/// The pages of the list, in its order (and of LB / RB).
pub const PAGES: [Page; 11] = [
    Page::Steam,
    Page::Epic,
    Page::Gog,
    Page::Amazon,
    Page::Itch,
    Page::Xbox,
    Page::BattleNet,
    Page::Ea,
    Page::Ubisoft,
    Page::Rockstar,
    Page::Software,
];

const GROUPS: [(&str, &[Page]); 3] = [
    (n_!("Stores"), &[Page::Steam, Page::Epic, Page::Gog, Page::Amazon, Page::Itch, Page::Xbox]),
    (n_!("Store apps"), &[Page::BattleNet, Page::Ea, Page::Ubisoft, Page::Rockstar]),
    (n_!("Tools"), &[Page::Software]),
];

/// Whether `page` is a store's: Software is on the list, with an entry of its
/// own in the menus.
pub fn is_store_page(page: Page) -> bool {
    page != Page::Software && PAGES.contains(&page)
}

/// The store pages this system has, in [`PAGES`] order.
pub fn shown() -> Vec<Page> {
    PAGES.into_iter().filter(|p| p.available()).collect()
}

/// Title of the store pages' list.
pub fn title() -> &'static str {
    tr!("Stores and apps")
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Glance {
    dot: Dot,
    line: String,
}

fn glance(dot: Dot, line: impl Into<String>) -> Glance {
    Glance { dot, line: line.into() }
}

/// "80 games · 1 installed".
fn counts(games: usize, installed: usize) -> String {
    format!("{} \u{b7} {}", trn!(games, "{n} game", "{n} games"), super::store::installed_count(installed))
}

/// A store Heronite signs in to (Epic Games, GOG, Amazon Games, itch.io).
fn account_glance(logged_in: bool, expired: bool, owned: usize, installed: usize) -> Glance {
    if logged_in {
        glance(Dot::On, counts(owned, installed))
    } else if expired {
        glance(Dot::Attention, tr!("Log in again"))
    } else {
        glance(Dot::Off, tr!("Not logged in"))
    }
}

/// Steam: whether it is on this PC and what its library holds.
fn steam_glance(state: SteamState, summary: &Summary) -> Glance {
    let library = || counts(summary.games, summary.installed);
    match state {
        SteamState::Off => glance(Dot::Off, tr!("Off")),
        SteamState::Checking => glance(Dot::Off, tr!("Checking")),
        SteamState::NotInstalled => glance(Dot::Off, tr!("Not found")),
        SteamState::NeedsRestart => glance(Dot::Attention, tr!("Restart once")),
        SteamState::NotAnswering => glance(Dot::Attention, tr!("Not answering")),
        SteamState::Blocked => glance(Dot::Attention, tr!("Blocked")),
        SteamState::Failed => glance(Dot::Attention, tr!("Could not connect")),
        SteamState::PortTaken => glance(Dot::Attention, tr!("Port in use")),
        SteamState::Opening | SteamState::Restarting | SteamState::Reading => glance(Dot::Busy, library()),
        SteamState::Closed if summary.games == 0 => glance(Dot::Off, tr!("Closed")),
        SteamState::Closed | SteamState::Connected => glance(Dot::On, library()),
    }
}

/// Xbox: the games found among the packages.
fn xbox_glance(found: Option<&Found>, syncing: bool) -> Glance {
    match found {
        None if syncing => glance(Dot::Busy, tr!("Checking")),
        None => glance(Dot::Off, ""),
        Some(f) if f.games.is_empty() && !f.xbox_app => glance(Dot::Off, tr!("Xbox app not found")),
        Some(f) if f.games.is_empty() => glance(Dot::On, tr!("No games yet")),
        Some(f) => glance(Dot::On, trn!(f.games.len(), "{n} game", "{n} games")),
    }
}

/// A store whose own program runs (under Wine on Linux).
fn client_glance(client: Client, st: &ClientState) -> Glance {
    if matches!(st.activity, Activity::SettingUp(_)) {
        return glance(Dot::Busy, tr!("Setting up\u{2026}"));
    }
    if !st.installed() {
        return glance(Dot::Off, tr!("Not set up"));
    }
    match st.account() {
        Account::SignedOut => glance(Dot::Attention, tr!("Not signed in")),
        _ if st.owned.is_some() => {
            let games = st.status.as_ref().map(|s| s.games.as_slice()).unwrap_or_default();
            let installed = games.iter().filter(|g| st.in_collection_game(&heronite_clients::collection::app_name(client, &g.id))).count();
            glance(Dot::On, counts(st.in_collection, installed))
        }
        _ if st.in_collection > 0 => glance(Dot::On, trn!(st.in_collection, "{n} game", "{n} games")),
        _ => glance(Dot::On, tr!("Ready")),
    }
}

/// What the list says of `page`, from the services already running (a
/// store whose service has not started says nothing yet).
fn glance_of(page: Page, cx: &App) -> Glance {
    let unknown = || glance(Dot::Off, "");
    let downloads = crate::services::downloads_started(cx);
    let store = |store: Store| {
        downloads.as_ref().map_or_else(unknown, |d| {
            let s = d.read(cx).store(store);
            account_glance(s.account.logged_in, s.account.expired, s.owned, s.installed)
        })
    };
    let client =
        |client: Client| crate::services::clients_started(cx).map_or_else(unknown, |svc| client_glance(client, svc.read(cx).state(client)));
    match page {
        Page::Epic => downloads.as_ref().map_or_else(unknown, |d| {
            let d = d.read(cx);
            let (account, stats) = (d.account(), d.stats());
            account_glance(account.logged_in, account.expired, stats.owned, stats.installed)
        }),
        Page::Gog => store(Store::Gog),
        Page::Amazon => store(Store::Amazon),
        Page::Itch => store(Store::Itch),
        Page::Steam => crate::services::steam_library_started(cx).map_or_else(unknown, |s| {
            let s = s.read(cx);
            steam_glance(s.state(), &s.summary)
        }),
        Page::Xbox => crate::services::xbox_library_started(cx).map_or_else(unknown, |s| {
            let s = s.read(cx);
            xbox_glance(s.found.as_ref(), s.syncing)
        }),
        Page::BattleNet => client(Client::BattleNet),
        Page::Ea => client(Client::Ea),
        Page::Ubisoft => client(Client::Ubisoft),
        Page::Rockstar => client(Client::Rockstar),
        Page::Software => crate::services::software_started(cx).map_or_else(unknown, |s| {
            let count = s.read(cx).tools().len();
            glance(if count == 0 { Dot::Off } else { Dot::On }, super::software::count_line(count))
        }),
        _ => unknown(),
    }
}

fn glances(cx: &App) -> Vec<Glance> {
    PAGES.iter().map(|p| glance_of(*p, cx)).collect()
}

pub fn watch<V: 'static>(cx: &mut Context<V>) {
    let shown = Rc::new(RefCell::new(glances(cx)));
    observe(crate::services::downloads_started(cx), &shown, cx);
    observe(crate::services::steam_library_started(cx), &shown, cx);
    observe(crate::services::clients_started(cx), &shown, cx);
    observe(crate::services::xbox_library_started(cx), &shown, cx);
    observe(crate::services::software_started(cx), &shown, cx);
}

fn observe<V: 'static, T: 'static>(entity: Option<Entity<T>>, shown: &Rc<RefCell<Vec<Glance>>>, cx: &mut Context<V>) {
    let Some(entity) = entity else { return };
    let shown = shown.clone();
    cx.observe(&entity, move |_, _, cx| {
        let now = glances(cx);
        if *shown.borrow() != now {
            *shown.borrow_mut() = now;
            cx.notify();
        }
    })
    .detach();
}

/// Horizontal room for a store page's columns, beside the list.
pub fn content_width(window: &Window) -> f32 {
    side_nav::content_width(window)
}

/// Settings → Other launchers, under the stores: the games of Heroic,
/// Lutris, Bottles and Faugus (Heroic and Playnite on Windows) come in from there.
fn other_launchers<V: EventEmitter<PageEvent> + 'static>(rail: bool, cx: &mut Context<V>) -> Stateful<Div> {
    let names = heronite_data::launchers::Launcher::here().iter().map(|l| l.name()).collect::<Vec<_>>().join(", ");
    side_nav::link(rail, "stores-nav-launchers", Icon::CallMerge, tr!("Other launchers"), names).on_click(cx.listener(|_, _, _, cx| {
        super::settings::request_section(Section::Launchers, cx);
        cx.emit(PageEvent::Navigate(Page::Settings));
    }))
}

/// Keep programs and imported launchers accessible even on a short window.
fn nav<V: EventEmitter<PageEvent> + 'static>(active: Page, window: &mut Window, cx: &mut Context<V>) -> Div {
    let rail = side_nav::compact(window);
    let item = |p: Page| {
        let g = glance_of(p, cx);
        let page = cx.entity().downgrade();
        side_nav::item(rail, SharedString::from(format!("stores-nav-{p:?}")), p.icon(), p.title(), g.line, g.dot, p == active).on_click(
            move |_, _, cx| {
                if p != active {
                    page.update(cx, |_, cx| cx.emit(PageEvent::Navigate(p))).ok();
                }
            },
        )
    };
    let mut items = Vec::new();
    let mut selected = None;
    for (group, pages) in GROUPS {
        let visible = pages.iter().copied().filter(|p| is_store_page(*p) && p.available()).collect::<Vec<_>>();
        if visible.is_empty() {
            continue;
        }
        if !rail {
            items.push(side_nav::group(heronite_i18n::tr(group), Some(visible.len())).into_any_element());
        } else if !items.is_empty() {
            items.push(div().flex_none().h(px(1.)).my(px(6.)).bg(crate::theme::row_separator()).into_any_element());
        }
        for p in visible {
            if p == active {
                selected = Some(items.len());
            }
            items.push(item(p).into_any_element());
        }
    }
    let footer = div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(item(Page::Software))
        .when(heronite_platform::supported(heronite_platform::Feature::LauncherImports), |d| d.child(other_launchers(rail, cx)));
    let heading = side_nav::heading(Icon::GridView, title(), None);
    side_nav::nav("stores-nav", heading, items, selected, Some(footer.into_any_element()), window, cx)
}

/// The same section title and status on desktop and on the narrow icon rail.
pub fn sheet<V: EventEmitter<PageEvent> + 'static>(
    id: impl Into<SharedString>,
    active: Page,
    lead: impl Into<SharedString>,
    window: &mut Window,
    cx: &mut Context<V>,
    body: impl IntoElement,
) -> Div {
    let status = glance_of(active, cx);
    let tags = (!status.line.is_empty() && matches!(active, Page::Steam | Page::Epic | Page::Gog | Page::Amazon | Page::Itch | Page::Xbox))
        .then(|| {
            let color = match status.dot {
                Dot::On => crate::theme::success(),
                Dot::Busy => crate::theme::accent(),
                Dot::Attention => crate::theme::warning(),
                Dot::Broken => crate::theme::danger_text(),
                Dot::Off => crate::theme::text_muted(),
            };
            super::status_pill(status.line, color).into_any_element()
        });
    let header = side_nav::header(active.icon(), active.title(), tags, lead, None);
    let nav = nav(active, window, cx);
    side_nav::sheet(id, Some(nav), header, window, cx, body)
}

/// Optional browser sign-in stays next to the account it belongs to.
pub fn browser_toggle(expanded: bool) -> Stateful<Div> {
    use crate::theme;
    div()
        .id("browser-method")
        .mt(px(10.))
        .flex()
        .items_center()
        .gap(px(10.))
        .px(px(14.))
        .py(px(12.))
        .rounded(px(theme::R_ITEM))
        .bg(theme::ink_a(0.04))
        .cursor_pointer()
        .hover(|s| s.bg(theme::ink_a(0.08)))
        .child(crate::ui::icon(Icon::OpenInNew, px(17.), theme::text_muted()))
        .child(div().text_size(px(14.)).flex_1().child(tr!("Or log in with your browser")))
        .child(crate::ui::icon(if expanded { Icon::ExpandLess } else { Icon::ExpandMore }, px(18.), theme::text_muted()))
}

/// Keep instructions above the buttons so longer translations have a full line.
pub fn browser_step(label: &'static str, hint: &'static str, buttons: Div) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .py(px(12.))
        .child(div().text_size(px(14.)).child(label))
        .child(crate::ui::controls::help_text(hint))
        .child(buttons.flex_wrap())
}

pub fn browser_url(url: impl Into<SharedString>) -> Stateful<Div> {
    let url = url.into();
    div()
        .id("login-page-address")
        .mt(px(8.))
        .mx(px(6.))
        .text_size(px(12.))
        .text_color(crate::theme::text_muted())
        .truncate()
        .child(url.clone())
        .tooltip(crate::ui::tooltip(url))
}

/// The console top bar's tabs (switched with LB / RB, see [`switch`]).
pub fn console_tabs(active: Page) -> Div {
    let pages = shown();
    let names: Vec<SharedString> = pages.iter().map(|p| SharedString::from(p.title())).collect();
    crate::console::kit::tabs(&names, pages.iter().position(|p| *p == active).unwrap_or(0))
}

/// The store LB / RB moves to from `active`, if `pad` is one of them.
pub fn switch(active: Page, pad: Pad) -> Option<Page> {
    switch_in(&shown(), active, pad)
}

fn switch_in(pages: &[Page], active: Page, pad: Pad) -> Option<Page> {
    let i = pages.iter().position(|p| *p == active)?;
    let n = pages.len();
    match pad {
        Pad::LB => Some(pages[(i + n - 1) % n]),
        Pad::RB => Some(pages[(i + 1) % n]),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{is_store_page, Pad, Page, PAGES};

    #[test]
    fn lb_and_rb_cycle_through_the_stores() {
        let switch = |active, pad| super::switch_in(&PAGES, active, pad);
        assert_eq!(switch(Page::Steam, Pad::RB), Some(Page::Epic));
        assert_eq!(switch(Page::Rockstar, Pad::RB), Some(Page::Software));
        assert_eq!(switch(Page::Software, Pad::RB), Some(Page::Steam));
        assert_eq!(switch(Page::Steam, Pad::LB), Some(Page::Software));
        assert_eq!(switch(Page::BattleNet, Pad::LB), Some(Page::Xbox));
        assert_eq!(switch(Page::Gog, Pad::A), None);
        assert_eq!(switch(Page::Downloads, Pad::RB), None);
        assert!(is_store_page(Page::Gog) && is_store_page(Page::Ubisoft) && !is_store_page(Page::Emulators));
        assert!(!is_store_page(Page::Software), "listed with the stores, but not one");
        assert_eq!(super::switch_in(&[Page::Steam], Page::Steam, Pad::RB), Some(Page::Steam));
    }

    #[test]
    fn steam_says_what_is_missing_before_its_library() {
        use super::{steam_glance, Dot, SteamState, Summary};
        let read = Summary { games: 36, installed: 8, ..Default::default() };
        assert_eq!(steam_glance(SteamState::Connected, &read).dot, Dot::On);
        assert_eq!(steam_glance(SteamState::Closed, &read).dot, Dot::On);
        assert_eq!(steam_glance(SteamState::Closed, &Summary::default()).dot, Dot::Off);
        assert_eq!(steam_glance(SteamState::NeedsRestart, &read).dot, Dot::Attention);
        assert_eq!(steam_glance(SteamState::Reading, &read).dot, Dot::Busy);
        assert_eq!(steam_glance(SteamState::Off, &read).dot, Dot::Off);
    }

    #[test]
    fn a_client_that_knows_the_accounts_library_counts_it_like_the_stores() {
        use super::{client_glance, counts, glance, Dot};
        use crate::services::clients::{Activity, ClientState, Progress};
        use heronite_clients::setup::Step;
        use heronite_clients::{Account, ClientGame, Status};
        use heronite_data::clients::{Client, LastSync};
        use heronite_i18n::tr;

        let game = |id: &str| ClientGame { id: id.into(), title: id.into(), folder: None, launch: String::new() };
        let synced = || Some(LastSync { at: "2026-12-11T10:00:00Z".into(), games: 0 });
        let state = |account, games: Vec<ClientGame>, in_collection, owned: bool| {
            let mut st = ClientState::default();
            st.status = Some(Status { exe: Some("/pfx/upc.exe".into()), account, games, ..Default::default() });
            st.in_collection = in_collection;
            st.last = synced();
            st.owned = owned.then(synced).flatten();
            st
        };
        let signed_in = || Account::SignedIn(None);
        let ubisoft = state(signed_in(), Vec::new(), 36, true);
        assert_eq!(client_glance(Client::Ubisoft, &ubisoft), glance(Dot::On, counts(36, 0)));
        let mut two = state(signed_in(), vec![game("46"), game("54")], 37, true);
        two.removed.insert("ubisoft_54".into());
        assert_eq!(client_glance(Client::Ubisoft, &two), glance(Dot::On, counts(37, 1)));
        assert_eq!(client_glance(Client::BattleNet, &state(signed_in(), vec![game("wow")], 1, false)).line, "1 game");
        assert_eq!(client_glance(Client::Ubisoft, &state(Account::SignedOut, Vec::new(), 36, true)).line, tr!("Not signed in"));
        let mut setting_up = ubisoft;
        setting_up.activity = Activity::SettingUp(Progress::Step(Step::Installing));
        assert_eq!(client_glance(Client::Ubisoft, &setting_up).line, tr!("Setting up\u{2026}"));
    }

    #[test]
    fn every_store_page_is_listed_once_and_clients_have_a_debug_page() {
        use super::{GROUPS, PAGES};
        let listed: Vec<Page> = GROUPS.iter().flat_map(|(_, pages)| pages.iter().copied()).collect();
        assert_eq!(listed, PAGES);
        use heronite_data::clients::Client;
        for (client, page) in [
            (Client::BattleNet, Page::BattleNet),
            (Client::Ea, Page::Ea),
            (Client::Ubisoft, Page::Ubisoft),
            (Client::Rockstar, Page::Rockstar),
        ] {
            assert!(is_store_page(page));
            assert_eq!(Page::from_debug(client.id()), Some(page));
        }
    }
}
