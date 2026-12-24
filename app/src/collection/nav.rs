use gpui_kit::prelude::*;
use gpui_kit::*;

use super::header::Menu;
use super::nav_tabs::TabAction;
use super::CollectionView;
use crate::icons::Icon;
use crate::pages::commands::{CommandCtx, PageCommand, PaletteCommands};
use crate::pages::{self, Page, PageCtx, PageEvent};
use crate::services::downloads::Store;
use crate::theme;
use crate::ui::dropdown::{menu_separator, Align};
use crate::ui::window_controls;
use crate::ui::{glass, icon};
use heronite_data::clients::Client;
use heronite_i18n::{tr, trn};

/// The extensions' items of the ☰ menu (see `CollectionView::ext_nav_items`).
#[derive(Default)]
struct ExtNavItems {
    pages: Vec<(pages::ext_page::ExtPage, ())>,
    sidebar: Vec<(String, heronite_ext::manifest::ActionItem)>,
    add_menu: Vec<(String, heronite_ext::manifest::ActionItem)>,
}

/// Lazily created page views.
#[derive(Default)]
pub struct Pages {
    downloads: Option<AnyView>,
    wine: Option<AnyView>,
    epic: Option<AnyView>,
    gog: Option<AnyView>,
    amazon: Option<AnyView>,
    itch: Option<AnyView>,
    steam: Option<AnyView>,
    xbox: Option<AnyView>,
    battlenet: Option<AnyView>,
    ea: Option<AnyView>,
    ubisoft: Option<AnyView>,
    rockstar: Option<AnyView>,
    emulators: Option<AnyView>,
    software: Option<AnyView>,
    stats: Option<AnyView>,
    settings: Option<AnyView>,
    /// The extensions' pages (`nav_pages`), created when first shown.
    ext: std::collections::HashMap<pages::ext_page::ExtPage, AnyView>,
    subs: Vec<Subscription>,
    meta: NavMeta,
    /// The store page "Stores" opens: the one shown last (Epic at first).
    last_store: Option<Page>,
    /// The page the lifecycle hooks last treated as shown (`sync_shown`).
    shown: Option<Page>,
    /// Controller hooks of the pages (console mode).
    hooks: std::collections::HashMap<Page, crate::console::PadHook>,
    pub(super) downloads_seen: u64,
    /// The ☰ menu's page row under the pointer: it shows its pin (and the
    /// Collection's, its refresh button).
    /// (Its key, `CollectionView::nav_key` or a `TabAction`'s route.)
    pub(super) nav_hovered: Option<String>,
    /// The mouse went down on the Software tab while its menu was open: the
    /// click that follows closes it.
    pub(super) software_tab_press: bool,
}

impl Pages {
    /// Reads the ☰ menu facts again (their text is built in the language of the moment).
    pub(super) fn language_changed(&mut self) {
        self.meta.loaded_at = None;
    }

    pub(super) fn hook(&self, page: Page) -> Option<crate::console::PadHook> {
        self.hooks.get(&page).cloned()
    }

    /// The store page the "Stores" entry opens.
    pub(super) fn stores_page(&self) -> Page {
        self.last_store.or_else(|| pages::stores::shown().first().copied()).unwrap_or(Page::Steam)
    }
}

fn set_client_shown<K: pages::clients::ClientKind>(view: &Option<AnyView>, shown: bool, cx: &mut App) {
    if let Some(v) = view.clone().and_then(|v| v.downcast::<pages::clients::ClientPage<K>>().ok()) {
        v.update(cx, |p, cx| p.set_shown(shown, cx));
    }
}

/// Live one-line facts the ☰ menu tiles show.
#[derive(Default)]
struct NavMeta {
    wine: Option<String>,
    emulators: Option<usize>,
    /// Play time this month ("12h 5m this month").
    month: Option<String>,
    loading: bool,
    loaded_at: Option<std::time::Instant>,
}

/// This month's play time from the loaded library's sessions.
fn month_meta(lib: &heronite_data::Library) -> String {
    use heronite_data::stats;
    let history = stats::history(lib.games.iter().map(|g| stats::GameInput {
        sessions: g.sessions.as_deref().map_or(&[], Vec::as_slice),
        lifetime_minutes: 0,
        first_played: None,
    }));
    let today = chrono::Local::now().date_naive();
    let secs = stats::compute(&history, stats::Period::of(stats::Span::Month, today), today).total_secs;
    if secs > 0. {
        tr!("{time} this month", time = stats::fmt_secs(secs))
    } else {
        tr!("Nothing this month").into()
    }
}

fn read_nav_meta(data_paths: &heronite_data::DataPaths) -> (Option<String>, Option<usize>) {
    let wine = std::fs::read_to_string(data_paths.store_config())
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v.pointer("/defaultSettings/wineVersion/name").and_then(|n| n.as_str()).map(str::to_owned))
        .map(|n| crate::dialogs::settings_panel::logic::display_wine_name(&n))
        .or_else(|| Some(crate::dialogs::settings_panel::logic::default_wine().name));
    let emulators = heronite_emulation::store::list_user_emulators(data_paths).ok().map(|l| l.len());
    (wine, emulators)
}

/// "1 active · 42%", "Paused · 42%", "3 queued"; `None` while idle.
pub(super) fn downloads_meta(svc: Option<&crate::services::downloads::Downloads>) -> Option<String> {
    use heronite_epic::manager::DmState;
    let snap = svc?.snapshot();
    if snap.queue.is_empty() {
        return None;
    }
    let percent = snap.current.as_ref().and_then(|(_, p)| p.as_ref()).map(|p| format!(" \u{b7} {}%", p.percent.round() as u32));
    let percent = percent.unwrap_or_default();
    Some(match snap.state {
        DmState::Running => tr!("{n} active{percent}", n = snap.queue.len(), percent),
        DmState::Paused => tr!("Paused{percent}", percent),
        DmState::Idle => tr!("{n} queued", n = snap.queue.len()),
    })
}

fn downloads_menu_meta(svc: Option<&crate::services::downloads::Downloads>) -> Option<(String, usize)> {
    use heronite_epic::manager::DmState;
    let svc = svc?;
    let snap = svc.snapshot();
    if snap.queue.is_empty() {
        return None;
    }
    let percent = snap.current.as_ref().and_then(|(_, p)| p.as_ref()).map(|p| p.percent.round() as u32);
    let text = match snap.state {
        DmState::Running => percent.map_or_else(|| tr!("Starting...").to_string(), |p| format!("{p}%")),
        DmState::Paused if svc.paused_offline() => tr!("Waiting for the connection").to_string(),
        DmState::Paused => tr!("Paused{percent}", percent = percent.map(|p| format!(" \u{b7} {p}%")).unwrap_or_default()),
        DmState::Idle => tr!("Waiting").to_string(),
    };
    Some((text, snap.queue.len()))
}

fn update_meta(cx: &App) -> Option<String> {
    use crate::services::update::Phase;
    let updater = crate::services::update::get(cx)?;
    let u = updater.read(cx);
    let version = &u.release()?.version;
    match u.phase() {
        Phase::Available if !u.skipped() => Some(tr!("Update {version}", version)),
        Phase::Downloading(p) => {
            Some(p.percent().map_or_else(|| tr!("Updating").into(), |p| tr!("Updating {percent}%", percent = p.round() as u32)))
        }
        Phase::Installing => Some(tr!("Installing update").into()),
        Phase::Ready => Some(tr!("Restart to update").into()),
        _ => None,
    }
}

/// The rows of the ☰ menu that open a flyout beside them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum NavFlyout {
    #[default]
    Addons,
    Software,
}

const NAV_FLYOUT_ROW: u8 = 1;
const NAV_FLYOUT_PANEL: u8 = 2;
/// Neither, for the moment before the flyout closes.
const NAV_FLYOUT_LEAVING: u8 = 4;
/// The ☰ menu's own hover part for the flyout (beside its button and panel).
const NAV_FLYOUT_MENU_PART: u8 = 4;
/// The tools of the Software flyout past this height scroll.
const NAV_SOFTWARE_LIST_H: f32 = 320.;
/// Hover intent: how long the pointer rests on a row before its flyout opens,
/// so running down the menu opens none.
const NAV_FLYOUT_OPEN_DELAY: std::time::Duration = std::time::Duration::from_millis(200);
/// How long the flyout waits after the pointer left it and its row.
const NAV_FLYOUT_CLOSE_DELAY: std::time::Duration = std::time::Duration::from_millis(250);

fn nav_row(id: SharedString, ic: Icon, title: &str, trailing: Trailing, active: bool) -> Stateful<Div> {
    let trailing = match trailing {
        Trailing::None => None,
        Trailing::Meta(text, live) => Some(
            div()
                .min_w_0()
                .truncate()
                .text_size(px(12.))
                .text_color(if live { theme::accent() } else { theme::text_dim() })
                .child(text)
                .into_any_element(),
        ),
        Trailing::Key(k) => Some(crate::ui::controls::kbd(k).into_any_element()),
        Trailing::MetaWith(text, el) => Some(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .min_w_0()
                .child(div().min_w_0().truncate().text_size(px(12.)).text_color(theme::text_dim()).child(text))
                .child(el)
                .into_any_element(),
        ),
        Trailing::Count(text, n) => Some(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .min_w_0()
                .child(div().min_w_0().truncate().text_size(px(12.)).text_color(theme::accent()).child(text))
                .child(
                    div()
                        .flex_none()
                        .min_w(px(20.))
                        .h(px(20.))
                        .px(px(6.))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(theme::accent())
                        .text_size(px(11.))
                        .font_weight(theme::W_BOLD)
                        .text_color(theme::on_accent())
                        .child(n.to_string()),
                )
                .into_any_element(),
        ),
    };
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(10.))
        .h(px(40.))
        .px(px(6.))
        .rounded(px(theme::R_ITEM))
        .when(active, |d| d.bg(theme::accent_tint()))
        .cursor_pointer()
        .hover(|s| s.bg(if active { theme::accent_tint() } else { theme::menu_item_hover() }))
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(28.))
                .rounded(px(8.))
                .bg(if active { theme::accent_tint() } else { theme::ink_a(0.06) })
                .child(icon(ic, px(16.), if active { theme::accent() } else { theme::text_muted() })),
        )
        .child(
            div()
                .flex_none()
                .text_size(px(14.))
                .text_color(if active { theme::text_bright() } else { theme::text_primary().into() })
                .child(title.to_string()),
        )
        .child(div().flex().flex_1().min_w_0().justify_end().children(trailing))
}

enum Trailing {
    None,
    /// Text, and whether it reports something running.
    Meta(String, bool),
    Key(&'static str),
    /// Text, then an element of the row's own (the Collection's refresh).
    MetaWith(String, AnyElement),
    /// Something running, and how many elements wait with it.
    Count(String, usize),
}

impl CollectionView {
    /// Refreshes [`NavMeta`] in the background (at start and when the menu opens).
    pub(super) fn sync_nav_meta(&mut self, cx: &mut Context<Self>) {
        let meta = &mut self.pages.meta;
        let wanted = meta.loaded_at.is_none() || self.open_menu == Some(Menu::Nav);
        if meta.loading || !wanted || meta.loaded_at.is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(5)) {
            return;
        }
        meta.loading = true;
        let data_paths = self.data_paths.clone();
        let lib = self.lib.clone();
        cx.spawn(async move |this, cx| {
            let (wine, emulators, month) = cx
                .background_spawn(async move {
                    let (wine, emulators) = read_nav_meta(&data_paths);
                    (wine, emulators, lib.map(|l| month_meta(&l)))
                })
                .await;
            this.update(cx, |this, cx| {
                let m = &mut this.pages.meta;
                m.loading = false;
                m.loaded_at = Some(std::time::Instant::now());
                if m.wine != wine || m.emulators != emulators || m.month != month {
                    m.wine = wine;
                    m.emulators = emulators;
                    m.month = month;
                    cx.notify();
                }
                // The library arrived while this ran without it.
                if m.month.is_none() && this.lib.is_some() {
                    m.loaded_at = None;
                    this.sync_nav_meta(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn ext_nav_items(&self) -> ExtNavItems {
        use crate::ui::hui::{cached_manifests, contribution_slot, eval_ext_when, ext_icon, slots, Contribution, ExtWhenGame};
        let manifests = cached_manifests();
        let mut out = ExtNavItems::default();
        if manifests.is_empty() {
            return out;
        }
        let ext_data = crate::services::extensions::theme_data(self.selected.as_deref());
        let gctx = self
            .focus
            .as_ref()
            .map(|f| ExtWhenGame { selected: true, installed: f.installed, playing: f.playing, favourite: f.favourite })
            .unwrap_or_default();
        let (mut pages_items, mut side_items, mut add_items) = (Vec::new(), Vec::new(), Vec::new());
        let (mut page_slot, mut side_slot, mut add_slot) = ("", "", "");
        for m in &manifests {
            for pg in &m.contributes.nav_pages {
                let (slot, id) = contribution_slot(Contribution::NavPage, &m.id, &pg.id);
                page_slot = slot;
                let ic = pg.icon.as_deref().map_or(Icon::Extension, ext_icon);
                let page = pages::ext_page::ExtPage::of(&m.id, &pg.id, &pg.label, ic);
                // The row of the page it replaces is its own.
                if !crate::ui::replaced_pages::replaces_one(page) {
                    pages_items.push((id, page));
                }
            }
            let visible = |a: &heronite_ext::manifest::ActionItem| {
                a.when.as_deref().is_none_or(|e| eval_ext_when(e, &m.id, ext_data.as_deref(), gctx))
            };
            for a in m.contributes.sidebar.iter().filter(|a| visible(a)) {
                let (slot, id) = contribution_slot(Contribution::Sidebar, &m.id, &a.id);
                side_slot = slot;
                side_items.push((id, (m.id.clone(), a.clone())));
            }
            for a in m.contributes.library_add_menu.iter().filter(|a| visible(a)) {
                let (slot, id) = contribution_slot(Contribution::AddMenu, &m.id, &a.id);
                add_slot = slot;
                add_items.push((id, (m.id.clone(), a.clone())));
            }
        }
        out.pages = slots::filter_and_order(page_slot, pages_items).into_iter().map(|(_, p)| (p, ())).collect();
        out.sidebar = slots::filter_and_order(side_slot, side_items).into_iter().map(|(_, v)| v).collect();
        out.add_menu = slots::filter_and_order(add_slot, add_items).into_iter().map(|(_, v)| v).collect();
        out
    }

    pub(super) fn nav_dropdown(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let open = self.open_menu == Some(Menu::Nav);
        self.hover_dropdown(
            Menu::Nav,
            crate::ui::tool_button("btn-Nav", Icon::Menu, open),
            Align::Left,
            |this, cx| {
                let games = this.lib.as_ref().map_or(0, |l| l.games.len());
                let svc = crate::services::try_downloads(cx);
                let svc = svc.as_ref().map(|s| s.read(cx));
                let signed_in = svc.is_some_and(|s| s.account().logged_in);
                let downloading = downloads_menu_meta(svc);
                let meta = &this.pages.meta;
                let pending = || "\u{2026}".to_string();
                let emulators = match meta.emulators {
                    Some(0) => tr!("None").to_string(),
                    Some(n) => trn!(n, "{n} emulator", "{n} emulators"),
                    None => pending(),
                };
                let update = update_meta(cx);
                let clients_on = crate::services::clients_started(cx).map_or(0, |c| c.read(cx).signed_in());
                let stores_on = usize::from(signed_in)
                    + Store::ALL.iter().filter(|st| svc.is_some_and(|s| s.store(**st).account.logged_in)).count()
                    + clients_on;
                let stores_meta = match stores_on {
                    0 => tr!("Not signed in").to_string(),
                    // Steam has no login of its own here.
                    n => tr!("{n} of {total} signed in", n, total = Store::ALL.len() + 1 + Client::ALL.len()),
                };
                let themes_svc = crate::services::themes(cx);
                let themes_svc = themes_svc.read(cx);
                let theme_updates = themes_svc.snapshot().updates.len();
                let theme_label = themes_svc.active_resolved().map_or_else(|| "Heronite".to_string(), |t| t.name.clone());
                let themes_trailing = Trailing::Meta(theme_label, theme_updates > 0);
                let extensions_trailing = match crate::services::extensions::extensions_started(cx) {
                    // Off for this run (safe mode, a start that failed).
                    Some(svc) if svc.read(cx).disabled() => Trailing::Meta(tr!("Off").to_string(), false),
                    Some(svc) => {
                        let s = svc.read(cx);
                        let active = s.installed().iter().filter(|e| e.enabled() && e.error.is_none() && e.stopped().is_none()).count();
                        let label = if active == 0 { tr!("None").to_string() } else { trn!(active, "{n} active", "{n} active") };
                        Trailing::Meta(label, !s.updates().is_empty())
                    }
                    None => Trailing::Meta(tr!("None").to_string(), false),
                };
                let ext_items = this.ext_nav_items();
                let ext_page_list: Vec<Page> = ext_items.pages.iter().map(|(p, _)| Page::Ext(*p)).collect();
                let ext_command_rows = |kind: &str, items: Vec<(String, heronite_ext::manifest::ActionItem)>, cx: &mut Context<Self>| {
                    items
                        .into_iter()
                        .enumerate()
                        .map(|(i, (ext_id, act))| {
                            let ic = act.icon.as_deref().map(crate::ui::hui::ext_icon).unwrap_or(Icon::Extension);
                            let (label, command) = (act.label.clone(), act.command.clone());
                            nav_row(SharedString::from(format!("nav-ext-{kind}-{i}")), ic, &label, Trailing::None, false)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_menu = None;
                                    this.invoke_ext_command(ext_id.clone(), command.clone(), serde_json::json!({}), cx);
                                }))
                                .into_any_element()
                        })
                        .collect::<Vec<AnyElement>>()
                };
                let add_rows = ext_command_rows("add", ext_items.add_menu, cx);
                let sidebar_rows = ext_command_rows("side", ext_items.sidebar, cx);
                let mut refresh = this.nav_refresh_button(cx);
                let mut trailing = |page: Page| match page {
                    Page::Collection => match refresh.take() {
                        Some(btn) => Trailing::MetaWith(trn!(games, "{n} game", "{n} games"), btn.into_any_element()),
                        None => Trailing::Meta(trn!(games, "{n} game", "{n} games"), false),
                    },
                    Page::Downloads => match &downloading {
                        Some((text, n)) => Trailing::Count(text.clone(), *n),
                        None => Trailing::Meta(tr!("Idle").to_string(), false),
                    },
                    Page::Statistics => Trailing::Meta(meta.month.clone().unwrap_or_else(pending), false),
                    Page::Epic
                    | Page::Gog
                    | Page::Amazon
                    | Page::Itch
                    | Page::Steam
                    | Page::Xbox
                    | Page::BattleNet
                    | Page::Ea
                    | Page::Ubisoft
                    | Page::Rockstar => Trailing::Meta(stores_meta.clone(), false),
                    Page::WineManager => Trailing::Meta(meta.wine.clone().unwrap_or_else(pending), false),
                    Page::Emulators => Trailing::Meta(emulators.clone(), false),
                    Page::Settings => match &update {
                        Some(text) => Trailing::Meta(text.clone(), true),
                        None => Trailing::Key("Ctrl ,"),
                    },
                    Page::Software | Page::Ext(_) => Trailing::None,
                };
                let mut p = glass::glass_panel(theme::R_POPOVER).w(px(300.)).p(px(6.)).flex().flex_col().gap(px(2.));
                // Where the games are, then where they come from and what
                // runs them.
                let stores = this.pages.stores_page();
                // An extension's page in the place of one of Heronite's marks that one's row.
                let on_screen = crate::ui::replaced_pages::page_of(this.page);
                for (i, group) in [
                    &[Page::Collection, Page::Downloads, Page::Statistics][..],
                    &[stores, Page::Emulators, Page::WineManager, Page::Software][..],
                    &ext_page_list[..],
                ]
                .into_iter()
                .enumerate()
                .filter(|(_, g)| g.iter().any(|p| p.available() && !crate::ui::hidden_parts::page_hidden(*p)))
                {
                    if i > 0 {
                        p = p.child(menu_separator());
                    }
                    // A page hidden by `nav.<route>` leaves the menu.
                    for &page in group.iter().filter(|p| p.available() && !crate::ui::hidden_parts::page_hidden(**p)) {
                        let is_stores = pages::stores::is_store_page(page);
                        let (id, ic, title) = if is_stores {
                            (SharedString::from("nav-stores"), Icon::Storefront, pages::stores::title())
                        } else {
                            (SharedString::from(format!("nav-{page:?}")), page.icon(), page.title())
                        };
                        let active = on_screen == page || (is_stores && pages::stores::is_store_page(on_screen));
                        if page == Page::Software {
                            p = p.child(this.nav_software_row(active, cx));
                            continue;
                        }
                        let row = nav_row(id, ic, title, trailing(page), active)
                            .on_click(cx.listener(move |this, _, window, cx| this.navigate(page, window, cx)));
                        p = p.child(this.pinnable(row, Self::nav_key(page), cx));
                    }
                }
                p.child(menu_separator())
                    .child(
                        this.pinnable(
                            nav_row(
                                "nav-add-game".into(),
                                Icon::Add,
                                tr!("Add game"),
                                Trailing::Meta(tr!("Program or script").into(), false),
                                false,
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_add_game(window, cx);
                            })),
                            TabAction::AddGame.route().to_owned(),
                            cx,
                        ),
                    )
                    .child(
                        this.pinnable(
                            nav_row(
                                "nav-scan-folder".into(),
                                Icon::FolderOpen,
                                tr!("Add from folder"),
                                Trailing::Meta(tr!("Find many games at once").into(), false),
                                false,
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_scan_folder(window, cx);
                            })),
                            TabAction::AddFolder.route().to_owned(),
                            cx,
                        ),
                    )
                    .children(add_rows)
                    .child(menu_separator())
                    .child(
                        this.pinnable(
                            nav_row("nav-console".into(), Icon::Tv, tr!("Console mode"), Trailing::None, false)
                                .on_click(cx.listener(|this, _, window, cx| this.set_console(true, window, cx))),
                            TabAction::Console.route().to_owned(),
                            cx,
                        ),
                    )
                    // Add-ons (managing what extends the app, in its flyout),
                    // then what the extensions add to the menu.
                    .child(menu_separator())
                    .child(this.nav_addons_row(themes_trailing, extensions_trailing, cx))
                    .children(sidebar_rows)
                    .child(menu_separator())
                    .child(
                        this.pinnable(
                            nav_row(
                                "nav-Settings".into(),
                                Icon::Settings,
                                tr!("Settings"),
                                trailing(Page::Settings),
                                this.page == Page::Settings,
                            )
                            .on_click(cx.listener(|this, _, window, cx| this.navigate(Page::Settings, window, cx))),
                            Self::nav_key(Page::Settings),
                            cx,
                        ),
                    )
                    .child(this.pinnable(
                        nav_row("nav-palette".into(), Icon::FaSearch, tr!("Command palette"), Trailing::Key("Ctrl K"), false).on_click(
                            cx.listener(|this, _, window, cx| {
                                this.open_menu = None;
                                this.open_palette(window, cx);
                            }),
                        ),
                        TabAction::Palette.route().to_owned(),
                        cx,
                    ))
                    .into_any_element()
            },
            cx,
        )
    }

    /// `row` of the ☰ menu (`key`: see [`Pages::nav_hovered`]) with its pin
    /// at the end, only while the row is under the pointer; filled while
    /// the page or action is pinned to the header's tabs.
    fn pinnable(&self, row: Stateful<Div>, key: String, cx: &mut Context<Self>) -> Stateful<Div> {
        let hovered = self.pages.nav_hovered.as_deref() == Some(key.as_str());
        let pin = (hovered && key != Page::Collection.route()).then(|| {
            let pinned = self.ui.pinned_tabs.contains(&key);
            let tip = if pinned { tr!("Unpin from the top bar") } else { tr!("Pin to the top bar") };
            let (ic, color) = if pinned { (Icon::PushPin, theme::accent()) } else { (Icon::PushPinOutlined, theme::text_muted()) };
            let route = key.clone();
            div()
                .id("nav-pin")
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(24.))
                .rounded(px(6.))
                .cursor_pointer()
                .hover(|s| s.bg(theme::ink_a(0.08)))
                .tooltip(crate::ui::tooltip(tip))
                .child(icon(ic, px(15.), color))
                .on_click(cx.listener(move |this, _, _, cx| {
                    // The row under it opens the page.
                    cx.stop_propagation();
                    this.toggle_pinned_tab(&route, cx);
                }))
        });
        row.children(pin).on_hover(cx.listener(move |this, hovered: &bool, _, cx| this.nav_row_hover(&key, *hovered, cx)))
    }

    /// The pointer entered or left the ☰ menu's row of `key`.
    fn nav_row_hover(&mut self, key: &str, hovered: bool, cx: &mut Context<Self>) {
        let now = match (hovered, &self.pages.nav_hovered) {
            (true, _) => Some(key.to_owned()),
            // Leaving a row after the next one was entered keeps that one.
            (false, Some(k)) if k != key => Some(k.clone()),
            (false, _) => None,
        };
        if self.pages.nav_hovered != now {
            self.pages.nav_hovered = now;
            cx.notify();
        }
    }

    fn nav_addons_row(&self, themes_trailing: Trailing, extensions_trailing: Trailing, cx: &mut Context<Self>) -> Div {
        let open = self.nav_flyout_open(NavFlyout::Addons);
        let active = match &extensions_trailing {
            Trailing::Meta(text, live) => Trailing::MetaWith(
                text.clone(),
                icon(Icon::ChevronRight, px(16.), if *live { theme::accent() } else { theme::text_muted() }).into_any_element(),
            ),
            _ => Trailing::MetaWith(String::new(), icon(Icon::ChevronRight, px(16.), theme::text_muted()).into_any_element()),
        };
        let row = nav_row("nav-addons".into(), Icon::Extension, tr!("Add-ons"), active, open)
            .on_hover(cx.listener(|this, h: &bool, _, cx| this.nav_flyout_hover(NavFlyout::Addons, NAV_FLYOUT_ROW, *h, cx)))
            .on_click(cx.listener(|this, _, _, cx| this.open_nav_flyout(NavFlyout::Addons, NAV_FLYOUT_ROW, cx)));
        let mut wrap = div().relative().child(row);
        if !open {
            return wrap;
        }
        let fly = glass::glass_panel(theme::R_POPOVER)
            .id("nav-addons-flyout")
            .w(px(280.))
            .p(px(6.))
            .flex()
            .flex_col()
            .gap(px(2.))
            .on_hover(cx.listener(|this, h: &bool, _, cx| {
                this.nav_flyout_hover(NavFlyout::Addons, NAV_FLYOUT_PANEL, *h, cx);
                // The ☰ menu stays open while the pointer is here.
                this.menu_hover(Menu::Nav, NAV_FLYOUT_MENU_PART, *h, cx);
            }))
            .child(nav_row("nav-extensions".into(), Icon::Extension, tr!("Extensions"), extensions_trailing, false).on_click(cx.listener(
                |this, _, window, cx| {
                    this.close_nav_menu(cx);
                    this.open_extensions_manager(crate::dialogs::extensions_manager::ExtensionsModalTab::Installed, window, cx);
                },
            )))
            .child(nav_row("nav-themes".into(), Icon::Palette, tr!("Themes"), themes_trailing, false).on_click(cx.listener(
                |this, _, window, cx| {
                    this.close_nav_menu(cx);
                    this.open_themes(crate::services::themes::ThemesRequest::Manage, window, cx);
                },
            )))
            .child(nav_row("nav-console-themes".into(), Icon::Tv, tr!("Console themes"), Trailing::None, false).on_click(cx.listener(
                |this, _, window, cx| {
                    this.close_nav_menu(cx);
                    this.open_settings_section(crate::pages::settings::Section::ConsoleMode, window, cx);
                },
            )))
            .child(nav_row("nav-metadata-sources".into(), Icon::TravelExplore, tr!("Metadata sources"), Trailing::None, false).on_click(
                cx.listener(|this, _, window, cx| {
                    this.close_nav_menu(cx);
                    this.open_sources(crate::dialogs::extensions::SourcesRequest::Gallery { pick: None }, window, cx);
                }),
            ));
        wrap = wrap.child(super::context_menu::place_flyout(div().absolute().top(px(-6.)).occlude().child(fly), false));
        wrap
    }

    /// Software: its page, and the tools in a flyout, each a click away.
    fn nav_software_row(&self, active: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let tools = crate::services::software(cx).read(cx).tools().len();
        let open = self.nav_flyout_open(NavFlyout::Software);
        let count = if tools == 0 { String::new() } else { tools.to_string() };
        let trailing = Trailing::MetaWith(count, icon(Icon::ChevronRight, px(16.), theme::text_muted()).into_any_element());
        let row = nav_row("nav-Software".into(), Page::Software.icon(), Page::Software.title(), trailing, active || open)
            .on_click(cx.listener(|this, _, window, cx| this.navigate(Page::Software, window, cx)));
        // The pin follows the pointer on the row itself: the flyout needs a layer of its own.
        let wrap = div()
            .id("nav-software")
            .relative()
            .on_hover(cx.listener(|this, h: &bool, _, cx| this.nav_flyout_hover(NavFlyout::Software, NAV_FLYOUT_ROW, *h, cx)))
            .child(self.pinnable(row, Self::nav_key(Page::Software), cx));
        if !open {
            return wrap;
        }
        let fly = self.software_panel(cx).on_hover(cx.listener(|this, h: &bool, _, cx| {
            this.nav_flyout_hover(NavFlyout::Software, NAV_FLYOUT_PANEL, *h, cx);
            // The ☰ menu stays open while the pointer is here.
            this.menu_hover(Menu::Nav, NAV_FLYOUT_MENU_PART, *h, cx);
        }));
        wrap.child(super::context_menu::place_flyout(div().absolute().top(px(-6.)).occlude().child(fly), false))
    }

    /// The user's software tools, each a click away, and the way to their
    /// page: the ☰ menu's flyout, and the menu of the Software tab.
    pub(super) fn software_panel(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let svc = crate::services::software(cx);
        let tools = svc.read(cx).tools().to_vec();
        let none = tools.is_empty();
        let mut list = div().id("nav-software-list").flex().flex_col().gap(px(2.)).max_h(px(NAV_SOFTWARE_LIST_H)).overflow_y_scroll();
        for (i, tool) in tools.into_iter().enumerate() {
            let picture = pages::software::icon_of(svc.read(cx), &tool.id, px(22.));
            let id = tool.id.clone();
            list = list.child(
                div()
                    .id(SharedString::from(format!("nav-software-{i}")))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(10.))
                    .h(px(38.))
                    .px(px(9.))
                    .rounded(px(theme::R_ITEM))
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::menu_item_hover()))
                    .child(picture)
                    .child(
                        div().flex_1().min_w_0().truncate().text_size(px(14.)).text_color(theme::text_primary()).child(tool.name.clone()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.close_nav_menu(cx);
                        crate::services::software(cx).update(cx, |s, cx| s.open(&id, cx));
                    })),
            );
        }
        let manage = if none { tr!("Add software\u{2026}") } else { tr!("Add or manage\u{2026}") };
        glass::glass_panel(theme::R_POPOVER)
            .id("nav-software-panel")
            .w(px(280.))
            .p(px(6.))
            .flex()
            .flex_col()
            .gap(px(2.))
            .map(|d| match none {
                true => d.child(
                    div()
                        .px(px(9.))
                        .py(px(8.))
                        .text_size(px(12.5))
                        .line_height(px(17.))
                        .text_color(theme::text_muted())
                        .child(tr!("Keep the programs you use beside your games here: OBS, a mod manager, a controller mapper.")),
                ),
                false => d.child(list),
            })
            .child(menu_separator())
            .child(nav_row("nav-software-manage".into(), Icon::Add, manage, Trailing::None, false).on_click(cx.listener(
                |this, _, window, cx| {
                    this.close_nav_menu(cx);
                    this.navigate(Page::Software, window, cx);
                },
            )))
    }

    fn nav_flyout_open(&self, which: NavFlyout) -> bool {
        self.nav_flyout == which && self.nav_flyout_parts != 0
    }

    /// Opens the flyout `which` of the ☰ menu now, or keeps it open: `part`
    /// of it is pointed at.
    fn open_nav_flyout(&mut self, which: NavFlyout, part: u8, cx: &mut Context<Self>) {
        if self.nav_flyout != which {
            self.nav_flyout = which;
            self.nav_flyout_parts = 0;
        }
        self.nav_flyout_parts = (self.nav_flyout_parts & !NAV_FLYOUT_LEAVING) | part;
        self.nav_flyout_close = None;
        self.nav_flyout_pending = None;
        cx.notify();
    }

    /// A part of the flyout `which` of the ☰ menu starts or stops being
    /// pointed at. Its row opens it after [`NAV_FLYOUT_OPEN_DELAY`].
    fn nav_flyout_hover(&mut self, which: NavFlyout, part: u8, hovered: bool, cx: &mut Context<Self>) {
        if hovered {
            if self.nav_flyout_open(which) {
                self.open_nav_flyout(which, part, cx);
                return;
            }
            let wait = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(NAV_FLYOUT_OPEN_DELAY).await;
                this.update(cx, |this, cx| {
                    // The menu may have closed under the pointer meanwhile.
                    if this.open_menu == Some(Menu::Nav) {
                        this.open_nav_flyout(which, part, cx);
                    }
                })
                .ok();
            });
            self.nav_flyout_pending = Some((which, wait));
            return;
        }
        if self.nav_flyout_pending.as_ref().is_some_and(|(pending, _)| *pending == which) {
            self.nav_flyout_pending = None;
        }
        // It never opened, or the other flyout took its place already.
        if !self.nav_flyout_open(which) {
            return;
        }
        self.nav_flyout_parts &= !part;
        if self.nav_flyout_parts != 0 {
            return;
        }
        // Back on for a moment, so moving from the row to the flyout keeps it.
        self.nav_flyout_parts = NAV_FLYOUT_LEAVING;
        self.nav_flyout_close = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(NAV_FLYOUT_CLOSE_DELAY).await;
            this.update(cx, |this, cx| {
                if this.nav_flyout_parts == NAV_FLYOUT_LEAVING {
                    this.nav_flyout_parts = 0;
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    /// Closes the ☰ menu and its flyout (a row of it was picked).
    fn close_nav_menu(&mut self, cx: &mut Context<Self>) {
        self.open_menu = None;
        self.nav_flyout_parts = 0;
        self.nav_flyout_close = None;
        self.nav_flyout_pending = None;
        cx.notify();
    }

    fn nav_refresh_button(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        if self.pages.nav_hovered.as_deref() != Some(Page::Collection.route().as_str()) && !self.refreshing {
            return None;
        }
        let refresh_icon = icon(Icon::Refresh, px(16.), theme::tool_icon());
        Some(
            crate::ui::tool_button_base("nav-refresh", false)
                .size(px(28.))
                .tooltip(crate::ui::tooltip(tr!("Refresh library")))
                .on_click(cx.listener(|this, _, _, cx| {
                    // The row under it opens the Collection.
                    cx.stop_propagation();
                    this.refresh_all(cx);
                }))
                .child(if self.refreshing {
                    refresh_icon
                        .with_animation(
                            "nav-refresh-spin",
                            Animation::new(std::time::Duration::from_secs(1)).repeat().with_max_fps(30.),
                            |svg, t| svg.with_transformation(Transformation::rotate(percentage(t))),
                        )
                        .into_any_element()
                } else {
                    refresh_icon.into_any_element()
                }),
        )
    }

    /// Opens the page the user asked for: every way to a page goes here (the
    /// ☰ menu's rows, the header's tabs, `Ctrl 1`..`6`, the palette's pages,
    /// `app.navigate` and the `navigate` effect). On the desktop, a page of
    /// Heronite an extension's page takes the place of opens that page
    /// ([`crate::ui::replaced_pages`]); console mode has its own screens.
    pub(super) fn navigate(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        let page = if crate::console::active() { page } else { crate::ui::replaced_pages::page_for(page) };
        self.navigate_own(page, window, cx);
    }

    /// Opens `page` itself, Heronite's own even while an extension's page
    /// takes its place: for the flows that need what only Heronite's page
    /// shows or does (an install's progress, signing in to a store, setting
    /// up what a game needs, the onboarding's tour).
    pub(super) fn navigate_own(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.open_menu = None;
        self.context_menu = None;
        if !page.available() {
            return;
        }
        if page == Page::Downloads || self.page == Page::Downloads {
            self.pages.downloads_seen = heronite_epic::queue::now_ms();
        }
        self.page = page;
        // Console mode has pages of its own: only the desktop's are told.
        if !crate::console::active() {
            crate::services::extensions::page_changed(cx, page.route());
        }
        if page == Page::Statistics {
            self.mark_onboarding(crate::dialogs::onboarding::Step::Stats);
        }
        // A store page an extension's page replaces is the one "Stores" opens too.
        let heronite = crate::ui::replaced_pages::page_of(page);
        if pages::stores::is_store_page(heronite) {
            self.pages.last_store = Some(heronite);
        }
        self.ensure_page(page, window, cx);
        self.sync_shown(window, cx);
        cx.notify();
    }

    /// Tells the pages which one is on screen.
    fn sync_shown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pages.shown == Some(self.page) {
            return;
        }
        if let Some(left) = self.pages.shown.replace(self.page) {
            self.page_hidden(left, window, cx);
            pages::shelf::GameArt::release(window, cx);
        }
        self.page_shown(self.page, cx);
    }

    fn page_hidden(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        let p = &self.pages;
        match page {
            Page::Downloads => {
                if let Some(v) = p.downloads.clone().and_then(|v| v.downcast::<pages::downloads::DownloadsPage>().ok()) {
                    v.update(cx, |p, _| p.hidden(window));
                }
            }
            Page::Statistics => {
                if let Some(v) = p.stats.clone().and_then(|v| v.downcast::<pages::stats::StatsPage>().ok()) {
                    v.update(cx, |p, _| p.hidden(window));
                }
            }
            Page::Settings => {
                if let Some(v) = p.settings.clone().and_then(|v| v.downcast::<pages::settings::SettingsPage>().ok()) {
                    v.update(cx, |p, _| p.hidden(window));
                }
            }
            Page::WineManager => {
                if let Some(v) = p.wine.clone().and_then(|v| v.downcast::<pages::wine_manager::WineManagerPage>().ok()) {
                    v.update(cx, |p, cx| p.set_shown(false, cx));
                }
            }
            Page::Emulators => {
                if let Some(v) = p.emulators.clone().and_then(|v| v.downcast::<pages::emulators::EmulatorsPage>().ok()) {
                    v.update(cx, |p, cx| p.set_shown(false, cx));
                }
            }
            Page::BattleNet => set_client_shown::<pages::clients::BattleNetKind>(&p.battlenet, false, cx),
            Page::Ea => set_client_shown::<pages::clients::EaKind>(&p.ea, false, cx),
            Page::Ubisoft => set_client_shown::<pages::clients::UbisoftKind>(&p.ubisoft, false, cx),
            Page::Rockstar => set_client_shown::<pages::clients::RockstarKind>(&p.rockstar, false, cx),
            Page::Collection
            | Page::Epic
            | Page::Gog
            | Page::Amazon
            | Page::Itch
            | Page::Steam
            | Page::Xbox
            | Page::Software
            | Page::Ext(_) => {}
        }
    }

    fn page_shown(&mut self, page: Page, cx: &mut Context<Self>) {
        let p = &self.pages;
        match page {
            Page::WineManager => {
                if let Some(v) = p.wine.clone().and_then(|v| v.downcast::<pages::wine_manager::WineManagerPage>().ok()) {
                    v.update(cx, |p, cx| p.set_shown(true, cx));
                }
            }
            Page::Emulators => {
                if let Some(v) = p.emulators.clone().and_then(|v| v.downcast::<pages::emulators::EmulatorsPage>().ok()) {
                    v.update(cx, |p, cx| p.set_shown(true, cx));
                }
            }
            Page::BattleNet => set_client_shown::<pages::clients::BattleNetKind>(&p.battlenet, true, cx),
            Page::Ea => set_client_shown::<pages::clients::EaKind>(&p.ea, true, cx),
            Page::Ubisoft => set_client_shown::<pages::clients::UbisoftKind>(&p.ubisoft, true, cx),
            Page::Rockstar => set_client_shown::<pages::clients::RockstarKind>(&p.rockstar, true, cx),
            // The default install folder may have changed in Settings.
            Page::Epic => {
                if let Some(v) = p.epic.clone().and_then(|v| v.downcast::<pages::epic::EpicPage>().ok()) {
                    v.update(cx, |p, cx| p.shown(cx));
                }
            }
            Page::Gog => {
                if let Some(v) = p.gog.clone().and_then(|v| v.downcast::<pages::store::GogPage>().ok()) {
                    v.update(cx, |p, cx| p.shown(cx));
                }
            }
            Page::Amazon => {
                if let Some(v) = p.amazon.clone().and_then(|v| v.downcast::<pages::store::AmazonPage>().ok()) {
                    v.update(cx, |p, cx| p.shown(cx));
                }
            }
            Page::Itch => {
                if let Some(v) = p.itch.clone().and_then(|v| v.downcast::<pages::store::ItchPage>().ok()) {
                    v.update(cx, |p, cx| p.shown(cx));
                }
            }
            _ => {}
        }
    }

    fn page_ctx(&self) -> PageCtx {
        PageCtx { data_paths: self.data_paths.clone(), app: self.app_paths.clone() }
    }

    fn ensure_page(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        let ctx = self.page_ctx();
        if page == Page::Settings {
            // Coming back: lists and flags may have changed in the Collection.
            self.offer_settings_data(cx);
            if let Some(v) = self.pages.settings.clone().and_then(|v| v.downcast::<pages::settings::SettingsPage>().ok()) {
                v.update(cx, |p, cx| p.refresh(window, cx));
            }
        }
        if page == Page::Steam {
            if let Some(v) = self.pages.steam.clone().and_then(|v| v.downcast::<pages::steam::SteamPage>().ok()) {
                v.update(cx, |p, cx| p.refresh(cx));
            }
        }
        if page == Page::Xbox {
            if let Some(v) = self.pages.xbox.clone().and_then(|v| v.downcast::<pages::xbox::XboxPage>().ok()) {
                v.update(cx, |p, cx| p.refresh(cx));
            }
        }
        if page == Page::Statistics {
            // Hand the page the library after the slot below is filled.
            cx.defer_in(window, |this, _, cx| this.offer_stats_data(cx));
        }
        let slot_empty = match page {
            Page::Collection => return,
            Page::Downloads => self.pages.downloads.is_none(),
            Page::WineManager => self.pages.wine.is_none(),
            Page::Epic => self.pages.epic.is_none(),
            Page::Gog => self.pages.gog.is_none(),
            Page::Amazon => self.pages.amazon.is_none(),
            Page::Itch => self.pages.itch.is_none(),
            Page::Software => self.pages.software.is_none(),
            Page::Steam => self.pages.steam.is_none(),
            Page::Xbox => self.pages.xbox.is_none(),
            Page::BattleNet => self.pages.battlenet.is_none(),
            Page::Ea => self.pages.ea.is_none(),
            Page::Ubisoft => self.pages.ubisoft.is_none(),
            Page::Rockstar => self.pages.rockstar.is_none(),
            Page::Emulators => self.pages.emulators.is_none(),
            Page::Statistics => self.pages.stats.is_none(),
            Page::Settings => self.pages.settings.is_none(),
            // A page that ended (closed itself) opens again on the next visit.
            Page::Ext(p) => self
                .pages
                .ext
                .get(&p)
                .and_then(|v| v.clone().downcast::<pages::ext_page::ExtPageView>().ok())
                .is_none_or(|v| v.read(cx).is_closed()),
        };
        if !slot_empty {
            return;
        }
        match page {
            Page::Collection => {}
            Page::Downloads => {
                let v = cx.new(|cx| pages::downloads::DownloadsPage::new(ctx, window, cx));
                self.pages.subs.push(cx.subscribe_in(&v, window, Self::on_page_event));
                self.pages.hooks.insert(Page::Downloads, crate::console::PadHook::new(&v));
                self.pages.downloads = Some(v.into());
            }
            Page::WineManager => {
                let v = cx.new(|cx| pages::wine_manager::WineManagerPage::new(ctx, window, cx));
                self.pages.subs.push(cx.subscribe_in(&v, window, Self::on_page_event));
                self.pages.hooks.insert(Page::WineManager, crate::console::PadHook::new(&v));
                self.pages.wine = Some(v.into());
            }
            Page::Epic => {
                let v = cx.new(|cx| pages::epic::EpicPage::new(ctx, window, cx));
                self.pages.subs.push(cx.subscribe_in(&v, window, Self::on_page_event));
                self.pages.hooks.insert(Page::Epic, crate::console::PadHook::new(&v));
                self.pages.epic = Some(v.into());
            }
            Page::Gog => {
                let v = cx.new(|cx| pages::store::GogPage::new(ctx, window, cx));
                self.pages.subs.push(cx.subscribe_in(&v, window, Self::on_page_event));
                self.pages.hooks.insert(Page::Gog, crate::console::PadHook::new(&v));
                self.pages.gog = Some(v.into());
            }
            Page::Amazon => {
                let v = cx.new(|cx| pages::store::AmazonPage::new(ctx, window, cx));
                self.pages.subs.push(cx.subscribe_in(&v, window, Self::on_page_event));
                self.pages.hooks.insert(Page::Amazon, crate::console::PadHook::new(&v));
                self.pages.amazon = Some(v.into());
            }
            Page::Software => {
                let v = cx.new(|cx| pages::software::SoftwarePage::new(ctx, window, cx));
                self.pages.subs.push(cx.subscribe_in(&v, window, Self::on_page_event));
                self.pages.hooks.insert(Page::Software, crate::console::PadHook::new(&v));
                self.pages.software = Some(v.into());
            }
            Page::Itch => {
                let v = cx.new(|cx| pages::store::ItchPage::new(ctx, window, cx));
                self.pages.subs.push(cx.subscribe_in(&v, window, Self::on_page_event));
                self.pages.hooks.insert(Page::Itch, crate::console::PadHook::new(&v));
                self.pages.itch = Some(v.into());
            }
            Page::Steam => {
                let v = cx.new(|cx| pages::steam::SteamPage::new(ctx, window, cx));
                self.pages.subs.push(cx.subscribe_in(&v, window, Self::on_page_event));
                self.pages.hooks.insert(Page::Steam, crate::console::PadHook::new(&v));
                self.pages.steam = Some(v.into());
            }
            Page::Xbox => {
                let v = cx.new(|cx| pages::xbox::XboxPage::new(ctx, window, cx));
                self.pages.subs.push(cx.subscribe_in(&v, window, Self::on_page_event));
                self.pages.hooks.insert(Page::Xbox, crate::console::PadHook::new(&v));
                self.pages.xbox = Some(v.into());
            }
            Page::BattleNet => {
                let v = cx.new(|cx| pages::clients::BattleNetPage::new(ctx, window, cx));
                self.pages.subs.push(cx.subscribe_in(&v, window, Self::on_page_event));
                self.pages.hooks.insert(Page::BattleNet, crate::console::PadHook::new(&v));
                self.pages.battlenet = Some(v.into());
            }
            Page::Ea => {
                let v = cx.new(|cx| pages::clients::EaPage::new(ctx, window, cx));
                self.pages.subs.push(cx.subscribe_in(&v, window, Self::on_page_event));
                self.pages.hooks.insert(Page::Ea, crate::console::PadHook::new(&v));
                self.pages.ea = Some(v.into());
            }
            Page::Ubisoft => {
                let v = cx.new(|cx| pages::clients::UbisoftPage::new(ctx, window, cx));
                self.pages.subs.push(cx.subscribe_in(&v, window, Self::on_page_event));
                self.pages.hooks.insert(Page::Ubisoft, crate::console::PadHook::new(&v));
                self.pages.ubisoft = Some(v.into());
            }
            Page::Rockstar => {
                let v = cx.new(|cx| pages::clients::RockstarPage::new(ctx, window, cx));
                self.pages.subs.push(cx.subscribe_in(&v, window, Self::on_page_event));
                self.pages.hooks.insert(Page::Rockstar, crate::console::PadHook::new(&v));
                self.pages.rockstar = Some(v.into());
            }
            Page::Emulators => {
                let v = cx.new(|cx| pages::emulators::EmulatorsPage::new(ctx, window, cx));
                self.pages.subs.push(cx.subscribe_in(&v, window, Self::on_page_event));
                self.pages.hooks.insert(Page::Emulators, crate::console::PadHook::new(&v));
                self.pages.emulators = Some(v.into());
            }
            Page::Statistics => {
                let v = cx.new(|cx| pages::stats::StatsPage::new(ctx, window, cx));
                self.pages.subs.push(cx.subscribe_in(&v, window, Self::on_page_event));
                self.pages.hooks.insert(Page::Statistics, crate::console::PadHook::new(&v));
                self.pages.stats = Some(v.into());
            }
            Page::Settings => {
                let v = cx.new(|cx| pages::settings::SettingsPage::new(ctx, window, cx));
                self.pages.subs.push(cx.subscribe_in(&v, window, Self::on_page_event));
                self.pages.hooks.insert(Page::Settings, crate::console::PadHook::new(&v));
                self.pages.settings = Some(v.into());
            }
            Page::Ext(p) => {
                let v = cx.new(|cx| pages::ext_page::ExtPageView::new(p, cx));
                self.pages.subs.push(cx.subscribe_in(&v, window, Self::on_page_event));
                self.pages.ext.insert(p, v.into());
            }
        }
    }

    pub(super) fn page_commands(&self, cx: &App) -> Vec<(Page, PageCommand)> {
        fn list<P: PaletteCommands>(page: Page, view: &Option<AnyView>, ctx: &CommandCtx, cx: &App, out: &mut Vec<(Page, PageCommand)>) {
            let entity = view.clone().and_then(|v| v.downcast::<P>().ok());
            out.extend(P::palette_commands(entity.as_ref().map(|e| e.read(cx)), ctx, cx).into_iter().map(|c| (page, c)));
        }
        let ctx = CommandCtx { settings: self.lib.as_ref().map(|l| &l.settings) };
        let p = &self.pages;
        let mut out = Vec::new();
        list::<pages::downloads::DownloadsPage>(Page::Downloads, &p.downloads, &ctx, cx, &mut out);
        list::<pages::wine_manager::WineManagerPage>(Page::WineManager, &p.wine, &ctx, cx, &mut out);
        list::<pages::epic::EpicPage>(Page::Epic, &p.epic, &ctx, cx, &mut out);
        list::<pages::store::GogPage>(Page::Gog, &p.gog, &ctx, cx, &mut out);
        list::<pages::store::AmazonPage>(Page::Amazon, &p.amazon, &ctx, cx, &mut out);
        list::<pages::store::ItchPage>(Page::Itch, &p.itch, &ctx, cx, &mut out);
        list::<pages::software::SoftwarePage>(Page::Software, &p.software, &ctx, cx, &mut out);
        list::<pages::steam::SteamPage>(Page::Steam, &p.steam, &ctx, cx, &mut out);
        if Page::Xbox.available() {
            list::<pages::xbox::XboxPage>(Page::Xbox, &p.xbox, &ctx, cx, &mut out);
        }
        list::<pages::clients::BattleNetPage>(Page::BattleNet, &p.battlenet, &ctx, cx, &mut out);
        list::<pages::clients::EaPage>(Page::Ea, &p.ea, &ctx, cx, &mut out);
        list::<pages::clients::UbisoftPage>(Page::Ubisoft, &p.ubisoft, &ctx, cx, &mut out);
        list::<pages::clients::RockstarPage>(Page::Rockstar, &p.rockstar, &ctx, cx, &mut out);
        list::<pages::emulators::EmulatorsPage>(Page::Emulators, &p.emulators, &ctx, cx, &mut out);
        list::<pages::stats::StatsPage>(Page::Statistics, &p.stats, &ctx, cx, &mut out);
        list::<pages::settings::SettingsPage>(Page::Settings, &p.settings, &ctx, cx, &mut out);
        out
    }

    pub(super) fn run_page_command(&mut self, page: Page, id: &str, navigate: bool, window: &mut Window, cx: &mut Context<Self>) {
        fn run<P: PaletteCommands>(view: &Option<AnyView>, id: &str, window: &mut Window, cx: &mut App) {
            if let Some(e) = view.clone().and_then(|v| v.downcast::<P>().ok()) {
                e.update(cx, |p, cx| p.run_palette_command(id, window, cx));
            }
        }
        // A command of Heronite's own page runs, and is seen, there.
        if navigate {
            self.navigate_own(page, window, cx);
        } else {
            self.ensure_page(page, window, cx);
        }
        let p = &self.pages;
        match page {
            Page::Collection => {}
            Page::Downloads => run::<pages::downloads::DownloadsPage>(&p.downloads, id, window, cx),
            Page::WineManager => run::<pages::wine_manager::WineManagerPage>(&p.wine, id, window, cx),
            Page::Epic => run::<pages::epic::EpicPage>(&p.epic, id, window, cx),
            Page::Gog => run::<pages::store::GogPage>(&p.gog, id, window, cx),
            Page::Amazon => run::<pages::store::AmazonPage>(&p.amazon, id, window, cx),
            Page::Itch => run::<pages::store::ItchPage>(&p.itch, id, window, cx),
            Page::Software => run::<pages::software::SoftwarePage>(&p.software, id, window, cx),
            Page::Steam => run::<pages::steam::SteamPage>(&p.steam, id, window, cx),
            Page::Xbox => run::<pages::xbox::XboxPage>(&p.xbox, id, window, cx),
            Page::BattleNet => run::<pages::clients::BattleNetPage>(&p.battlenet, id, window, cx),
            Page::Ea => run::<pages::clients::EaPage>(&p.ea, id, window, cx),
            Page::Ubisoft => run::<pages::clients::UbisoftPage>(&p.ubisoft, id, window, cx),
            Page::Rockstar => run::<pages::clients::RockstarPage>(&p.rockstar, id, window, cx),
            Page::Emulators => run::<pages::emulators::EmulatorsPage>(&p.emulators, id, window, cx),
            Page::Statistics => run::<pages::stats::StatsPage>(&p.stats, id, window, cx),
            Page::Settings => run::<pages::settings::SettingsPage>(&p.settings, id, window, cx),
            Page::Ext(_) => {}
        }
        cx.notify();
    }

    pub(super) fn page_modal(&self, cx: &App) -> bool {
        fn modal<P: PaletteCommands>(view: &Option<AnyView>, cx: &App) -> bool {
            view.clone().and_then(|v| v.downcast::<P>().ok()).is_some_and(|e| e.read(cx).page_modal())
        }
        let p = &self.pages;
        match self.page {
            Page::Collection => false,
            Page::Downloads => modal::<pages::downloads::DownloadsPage>(&p.downloads, cx),
            Page::WineManager => modal::<pages::wine_manager::WineManagerPage>(&p.wine, cx),
            Page::Epic => modal::<pages::epic::EpicPage>(&p.epic, cx),
            Page::Gog => modal::<pages::store::GogPage>(&p.gog, cx),
            Page::Amazon => modal::<pages::store::AmazonPage>(&p.amazon, cx),
            Page::Itch => modal::<pages::store::ItchPage>(&p.itch, cx),
            Page::Software => modal::<pages::software::SoftwarePage>(&p.software, cx),
            Page::Steam => modal::<pages::steam::SteamPage>(&p.steam, cx),
            Page::Xbox => modal::<pages::xbox::XboxPage>(&p.xbox, cx),
            Page::BattleNet => modal::<pages::clients::BattleNetPage>(&p.battlenet, cx),
            Page::Ea => modal::<pages::clients::EaPage>(&p.ea, cx),
            Page::Ubisoft => modal::<pages::clients::UbisoftPage>(&p.ubisoft, cx),
            Page::Rockstar => modal::<pages::clients::RockstarPage>(&p.rockstar, cx),
            Page::Emulators => modal::<pages::emulators::EmulatorsPage>(&p.emulators, cx),
            Page::Statistics => modal::<pages::stats::StatsPage>(&p.stats, cx),
            Page::Settings => modal::<pages::settings::SettingsPage>(&p.settings, cx),
            Page::Ext(_) => false,
        }
    }

    /// Ctrl F on the Settings page: its section search.
    pub(super) fn settings_search(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.page != Page::Settings {
            return false;
        }
        let Some(v) = self.pages.settings.clone().and_then(|v| v.downcast::<pages::settings::SettingsPage>().ok()) else { return false };
        v.update(cx, |p, cx| p.focus_search(window, cx));
        true
    }

    /// The Settings page's section list has the keyboard (not a field).
    pub(super) fn settings_nav_focused(&self, window: &Window, cx: &App) -> bool {
        self.page == Page::Settings
            && self
                .pages
                .settings
                .clone()
                .and_then(|v| v.downcast::<pages::settings::SettingsPage>().ok())
                .is_some_and(|v| v.read(cx).nav_has_keyboard(window))
    }

    pub(super) fn settings_search_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.page != Page::Settings {
            return false;
        }
        let Some(v) = self.pages.settings.clone().and_then(|v| v.downcast::<pages::settings::SettingsPage>().ok()) else { return false };
        v.update(cx, |p, cx| p.search_escape(window, cx))
    }

    pub(super) fn page_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        fn close<P: PaletteCommands + Render>(view: &Option<AnyView>, window: &mut Window, cx: &mut App) -> bool {
            view.clone().and_then(|v| v.downcast::<P>().ok()).is_some_and(|e| e.update(cx, |p, cx| p.close_modal(window, cx)))
        }
        let p = &self.pages;
        let closed = match self.page {
            Page::Collection => return,
            Page::Downloads => close::<pages::downloads::DownloadsPage>(&p.downloads, window, cx),
            Page::WineManager => close::<pages::wine_manager::WineManagerPage>(&p.wine, window, cx),
            Page::Epic => close::<pages::epic::EpicPage>(&p.epic, window, cx),
            Page::Gog => close::<pages::store::GogPage>(&p.gog, window, cx),
            Page::Amazon => close::<pages::store::AmazonPage>(&p.amazon, window, cx),
            Page::Itch => close::<pages::store::ItchPage>(&p.itch, window, cx),
            Page::Software => close::<pages::software::SoftwarePage>(&p.software, window, cx),
            Page::Steam => close::<pages::steam::SteamPage>(&p.steam, window, cx),
            Page::Xbox => close::<pages::xbox::XboxPage>(&p.xbox, window, cx),
            Page::BattleNet => close::<pages::clients::BattleNetPage>(&p.battlenet, window, cx),
            Page::Ea => close::<pages::clients::EaPage>(&p.ea, window, cx),
            Page::Ubisoft => close::<pages::clients::UbisoftPage>(&p.ubisoft, window, cx),
            Page::Rockstar => close::<pages::clients::RockstarPage>(&p.rockstar, window, cx),
            Page::Emulators => close::<pages::emulators::EmulatorsPage>(&p.emulators, window, cx),
            Page::Statistics => close::<pages::stats::StatsPage>(&p.stats, window, cx),
            Page::Settings => close::<pages::settings::SettingsPage>(&p.settings, window, cx),
            Page::Ext(_) => false,
        };
        if !closed {
            self.navigate(Page::Collection, window, cx);
            window.focus(&self.focus_handle, cx);
        }
    }

    pub(super) fn nav_library_loaded(&mut self, cx: &mut Context<Self>) {
        self.pages.meta.loaded_at = None;
        if let Some(lib) = &self.lib {
            pages::shelf::GameArt::share(lib, &self.app_paths, cx);
        }
        self.sync_nav_meta(cx);
        self.offer_stats_library(cx);
        self.offer_settings_library(cx);
        self.mods_library_loaded(cx);
    }

    fn offer_stats_library(&self, cx: &mut Context<Self>) {
        if self.page == Page::Statistics {
            self.offer_stats_data(cx);
        }
    }

    fn offer_settings_library(&self, cx: &mut Context<Self>) {
        if self.page != Page::Settings {
            return;
        }
        let (Some(offer), Some(view)) = (self.library_offer(), self.pages.settings.clone()) else { return };
        let Ok(view) = view.downcast::<pages::settings::SettingsPage>() else { return };
        view.update(cx, |p, cx| p.set_library(offer, cx));
    }

    fn uninstall_game(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        use super::game_actions::GameAction as A;
        let Some(game) = self.lib.as_ref().and_then(|l| l.get(key)).cloned() else { return };
        let action = self
            .game_actions(&game, cx)
            .into_iter()
            .map(|i| i.action)
            .find(|a| matches!(a, A::SteamUninstall | A::LocalUninstall | A::Epic(super::epic::EpicAction::Uninstall)));
        match action {
            Some(action) => self.run_game_action(key, &action, window, cx),
            None => self.show_toast(tr!("This game cannot be uninstalled from here").to_string(), true, cx),
        }
    }

    pub(super) fn mirror_hidden_lock(&self, cx: &mut Context<Self>) {
        let Some(view) = self.pages.settings.clone() else { return };
        let Ok(view) = view.downcast::<pages::settings::SettingsPage>() else { return };
        let on = self.ui.show_hidden;
        view.update(cx, |p, cx| p.hidden_lock_changed(on, cx));
    }

    pub(super) fn open_restore_removed(&mut self, cx: &mut Context<Self>) {
        use crate::dialogs::restore_removed::RestoreRemovedDialog;
        let paths = self.data_paths.clone();
        let view = cx.new(|cx| RestoreRemovedDialog::new(paths, cx));
        cx.subscribe(&view, |this, _, ev: &crate::dialogs::DialogEvent, cx| {
            if matches!(ev, crate::dialogs::DialogEvent::Close | crate::dialogs::DialogEvent::Changed) {
                let Some(page) = this.pages.settings.clone() else { return };
                let Ok(page) = page.downcast::<pages::settings::SettingsPage>() else { return };
                page.update(cx, |p, cx| p.removed_games_changed(cx));
            }
        })
        .detach();
        self.open_dialog(view, cx);
    }

    pub(super) fn offer_stats_data(&self, cx: &mut Context<Self>) {
        let (Some(lib), Some(view)) = (self.lib.clone(), self.pages.stats.clone()) else { return };
        let Ok(view) = view.downcast::<pages::stats::StatsPage>() else { return };
        view.update(cx, |p, cx| p.set_library(lib, self.art.clone(), cx));
    }

    /// Shows the Statistics page with the Year in review of this year.
    pub(super) fn open_year_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The review is a part of Heronite's own page.
        self.navigate_own(Page::Statistics, window, cx);
        let Some(view) = self.pages.stats.clone() else { return };
        let Ok(view) = view.downcast::<pages::stats::StatsPage>() else { return };
        let year = chrono::Datelike::year(&chrono::Local::now().date_naive());
        view.update(cx, |p, cx| p.open_review(year, cx));
    }

    /// Back on the Collection with `key` selected (when it is in the library).
    pub(super) fn show_game(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.navigate(Page::Collection, window, cx);
        let Some(lib) = self.lib.clone().filter(|l| l.get(key).is_some()) else { return };
        let mut keys: Vec<SharedString> = vec![key.to_string().into()];
        if self.ui.group_copies {
            keys.extend(lib.copies_of(key).into_iter().map(|g| g.key.clone().into()));
        }
        if super::vm::card_of(&self.groups, &keys).is_none() {
            // A search or a filter leaves it out: nothing would show what was selected.
            self.search_input.update(cx, |s, cx| s.set_value("", window, cx));
            self.search.clear();
            self.ui.clear_filters();
            self.save_ui();
            self.refresh_groups();
        }
        let mut shown = keys[0].clone();
        if let Some((group, card)) = super::vm::card_of(&self.groups, &keys) {
            let g = &self.groups[group];
            if g.collapsed && g.show_header {
                let id = g.id.clone();
                self.toggle_group_fold(&id, cx);
            }
            shown = card;
        }
        self.select(shown, true);
        self.grid.opening = super::grid::Opening::Row;
    }

    /// Back on the Collection with the games of a page's shelf: the search and
    /// the filters it had would hide some of them.
    fn show_games(&mut self, of: &pages::shelf::Of, window: &mut Window, cx: &mut Context<Self>) {
        self.navigate(Page::Collection, window, cx);
        let Some(lib) = self.lib.clone() else { return };
        self.search_input.update(cx, |s, cx| s.set_value("", window, cx));
        self.search.clear();
        of.filter(&lib, &self.game_extras.emulators, &mut self.ui);
        self.save_ui();
        self.refresh_groups();
        // Every group folded away would leave "See all" with nothing to see.
        if self.groups.iter().all(|g| g.collapsed && g.show_header) {
            for g in &mut self.groups {
                g.collapsed = false;
                self.ui.toggle_group(&g.id);
            }
            self.save_ui();
            self.rebuild_items();
        }
        self.scroll_list_to_top();
        cx.notify();
    }

    fn on_page_event<E>(&mut self, _: &Entity<E>, ev: &PageEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            PageEvent::LibraryChanged => self.reload(cx),
            PageEvent::Toast(text, error) => self.show_toast(text.clone(), *error, cx),
            PageEvent::Navigate(page) => self.navigate(*page, window, cx),
            PageEvent::OpenStores => self.navigate(self.pages.stores_page(), window, cx),
            PageEvent::OpenConsoleExtensions => self.open_console_extensions(cx),
            PageEvent::OpenExtensions => {
                self.open_extensions_manager(crate::dialogs::extensions_manager::ExtensionsModalTab::Installed, window, cx)
            }
            PageEvent::BrowseExtensions => {
                self.open_extensions_manager(crate::dialogs::extensions_manager::ExtensionsModalTab::Browse, window, cx)
            }
            PageEvent::ScanRoms(initial) => self.open_scan_roms(initial.clone(), window, cx),
            PageEvent::ShowHidden(on) => self.set_show_hidden(*on, cx),
            PageEvent::HiddenPin(mode) => self.open_hidden_pin(*mode, cx),
            PageEvent::RestoreRemoved => self.open_restore_removed(cx),
            PageEvent::ShowGame(key) => self.show_game(key, window, cx),
            PageEvent::ShowGames(of) => self.show_games(of, window, cx),
            PageEvent::Play(key) => {
                if self.lib.as_ref().and_then(|l| l.get(key)).is_some_and(|g| g.installed) {
                    self.primary_action(key, cx);
                } else {
                    self.show_game(key, window, cx);
                }
            }
            PageEvent::Uninstall(key) => self.uninstall_game(key, window, cx),
            PageEvent::ResetPanelWidths => self.reset_panel_widths(cx),
            PageEvent::AppearanceChanged => cx.notify(),
            PageEvent::ConsoleStartOptionsChanged => self.console_start_options_changed(),
        }
    }

    /// The current page's view alone (console mode draws its own chrome).
    pub(super) fn render_page_view(&self) -> Option<AnyElement> {
        let view = match self.page {
            Page::Collection => return None,
            Page::Downloads => self.pages.downloads.clone(),
            Page::WineManager => self.pages.wine.clone(),
            Page::Epic => self.pages.epic.clone(),
            Page::Gog => self.pages.gog.clone(),
            Page::Amazon => self.pages.amazon.clone(),
            Page::Itch => self.pages.itch.clone(),
            Page::Software => self.pages.software.clone(),
            Page::Steam => self.pages.steam.clone(),
            Page::Xbox => self.pages.xbox.clone(),
            Page::BattleNet => self.pages.battlenet.clone(),
            Page::Ea => self.pages.ea.clone(),
            Page::Ubisoft => self.pages.ubisoft.clone(),
            Page::Rockstar => self.pages.rockstar.clone(),
            Page::Emulators => self.pages.emulators.clone(),
            Page::Statistics => self.pages.stats.clone(),
            Page::Settings => self.pages.settings.clone(),
            Page::Ext(p) => self.pages.ext.get(&p).cloned(),
        }?;
        Some(view.into_any_element())
    }

    /// Header + body of the current non-Collection page.
    pub(super) fn render_page(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let view = match self.page {
            Page::Collection => return None,
            Page::Downloads => self.pages.downloads.clone(),
            Page::WineManager => self.pages.wine.clone(),
            Page::Epic => self.pages.epic.clone(),
            Page::Gog => self.pages.gog.clone(),
            Page::Amazon => self.pages.amazon.clone(),
            Page::Itch => self.pages.itch.clone(),
            Page::Software => self.pages.software.clone(),
            Page::Steam => self.pages.steam.clone(),
            Page::Xbox => self.pages.xbox.clone(),
            Page::BattleNet => self.pages.battlenet.clone(),
            Page::Ea => self.pages.ea.clone(),
            Page::Ubisoft => self.pages.ubisoft.clone(),
            Page::Rockstar => self.pages.rockstar.clone(),
            Page::Emulators => self.pages.emulators.clone(),
            Page::Statistics => self.pages.stats.clone(),
            Page::Settings => self.pages.settings.clone(),
            Page::Ext(p) => self.pages.ext.get(&p).cloned(),
        }?;
        // The header's tabs (`nav_tabs`) are here too, so the way back is
        // on every page they lead to.
        let bar = self.page_bar_tabs(window, cx);
        let squeezed = bar.strip.is_some();
        let header = div()
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .h(theme::HEADER_H)
            .px(px(12.))
            .gap(px(10.))
            .children(bar.watch)
            // 6px between the ☰ button and the tabs, as in the Collection's
            // header, so they stay in place from page to page.
            .child(div().flex().flex_none().items_center().gap(px(6.)).child(self.nav_dropdown(cx)).children(bar.strip.map(|t| t.el)))
            // Heronite's pages name themselves in their sheet; an extension's
            // page may not, so its title stays here.
            .when(bar.title, |d| {
                d.child(
                    div()
                        .when(squeezed, |d| d.min_w_0().truncate())
                        .font_family(theme::font_heading())
                        .text_size(px(17.6))
                        .font_weight(theme::W_BOLD)
                        .text_color(theme::page_title())
                        .child(self.page.title()),
                )
            })
            .child(window_controls::drag_area(div().id("page-drag").flex_1().h_full(), window))
            .children(bar.controls);
        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .flex_col()
                // Darker veil than the Collection: pages are mostly text
                // (follows the Interface appearance: opaque when Solid).
                .bg(theme::page_backdrop())
                .child(header)
                .child(div().flex_1().min_h_0().child(view))
                .into_any_element(),
        )
    }
}
