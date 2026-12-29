use std::time::{Duration, Instant};

use gpui_kit::prelude::*;
use gpui_kit::*;

use super::header::Menu;
use super::nav_tabs::TabAction;
use super::CollectionView;
use crate::icons::Icon;
use crate::pages::{self, Page};
use crate::theme;
use crate::ui::dropdown::{menu_separator, Align};
use crate::ui::heading::group_label;
use crate::ui::{glass, icon, scroll_of, with_scrollbar};
use heronite_i18n::{tr, trn};

/// The extensions' items of the ☰ menu (see `CollectionView::ext_nav_items`).
#[derive(Default)]
struct ExtNavItems {
    pages: Vec<(pages::ext_page::ExtPage, ())>,
    sidebar: Vec<(String, heronite_ext::manifest::ActionItem)>,
    add_menu: Vec<(String, heronite_ext::manifest::ActionItem)>,
}

/// What the ☰ menu says of the pages, read off the UI thread.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Facts {
    /// Wine and Proton builds installed, and how many of them have an update.
    wine: Option<(usize, usize)>,
    emulators: Option<usize>,
    /// Play time this month ("12h 5m this month"); `None` without any.
    month: Option<String>,
}

#[derive(Default)]
pub(super) struct NavMeta {
    facts: Facts,
    /// The play time was read from the library.
    with_library: bool,
    loading: bool,
    loaded_at: Option<Instant>,
}

impl NavMeta {
    /// Reads everything again the next time it is asked for.
    pub(super) fn expire(&mut self) {
        self.loaded_at = None;
    }
}

/// This month's play time from the loaded library's sessions.
fn month_meta(lib: &heronite_data::Library) -> Option<String> {
    use heronite_data::stats;
    let history = stats::history(lib.games.iter().map(|g| stats::GameInput {
        sessions: g.sessions.as_deref().map_or(&[], Vec::as_slice),
        lifetime_minutes: 0,
        first_played: None,
    }));
    let today = chrono::Local::now().date_naive();
    let secs = stats::compute(&history, stats::Period::of(stats::Span::Month, today), today).total_secs;
    (secs > 0.).then(|| tr!("{time} this month", time = stats::fmt_secs(secs)))
}

fn read_facts(data_paths: &heronite_data::DataPaths, lib: Option<&heronite_data::Library>) -> Facts {
    let wine = Page::WineManager.available().then(|| {
        let builds = heronite_wine::store::read_releases(data_paths);
        let installed = builds.iter().filter(|r| r.installed());
        (installed.clone().count(), installed.filter(|r| r.has_update()).count())
    });
    let emulators = heronite_emulation::store::list_user_emulators(data_paths).ok().map(|l| l.len());
    Facts { wine, emulators, month: lib.and_then(month_meta) }
}

/// The downloads on the ☰ menu's row.
#[derive(Debug, PartialEq)]
struct Downloading {
    text: String,
    /// Of the one that downloads or is paused.
    percent: Option<f32>,
    running: bool,
}

fn downloading(svc: Option<&crate::services::downloads::Downloads>) -> Option<Downloading> {
    use heronite_epic::manager::DmState;
    let svc = svc?;
    let snap = svc.snapshot();
    let waiting = snap.queue.len().checked_sub(1)?;
    let percent = snap.current.as_ref().and_then(|(_, p)| p.as_ref()).map(|p| p.percent as f32);
    let running = snap.state == DmState::Running;
    let text = match snap.state {
        DmState::Running => {
            let now = percent.map_or_else(|| tr!("Starting...").to_string(), |p| format!("{}%", p.round() as u32));
            if waiting == 0 {
                now
            } else {
                format!("{now} \u{b7} {}", tr!("{n} queued", n = waiting))
            }
        }
        DmState::Paused if svc.paused_offline() => tr!("Waiting for the connection").to_string(),
        DmState::Paused => {
            tr!("Paused{percent}", percent = percent.map(|p| format!(" \u{b7} {}%", p.round() as u32)).unwrap_or_default())
        }
        DmState::Idle => tr!("{n} queued", n = snap.queue.len()),
    };
    Some(Downloading { text, percent, running })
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
/// A row of the menu, and the least it shrinks to in a short window.
const ROW_H: f32 = 38.;
const ROW_MIN_H: f32 = 24.;
const MENU_W: f32 = 316.;
const FLYOUT_W: f32 = 290.;
pub(super) const MENU_SCROLL: &str = "nav-menu-list";
/// The stores named by their logos on the menu's row; the rest are counted.
const LOGOS: usize = 4;

/// What a row of the ☰ menu says at its end.
enum Trailing {
    None,
    /// How many there are, or another fact that asks for nothing.
    Quiet(String),
    Key(&'static str),
    /// The stores connected, by their logos.
    Logos(Vec<Icon>),
    /// Something that runs or is new.
    Live(String),
    /// Something that needs the user.
    Attention(String),
    /// Only the hovered Add-ons row spells out the total. The resting
    /// row and its flyout pair a count with the same update glyph.
    AddonUpdates {
        count: usize,
        summary: bool,
    },
}

impl Trailing {
    /// How many there are; nothing for none.
    fn count(n: usize) -> Self {
        if n == 0 {
            Trailing::None
        } else {
            Trailing::Quiet(n.to_string())
        }
    }

    /// `n` updates, else `quiet`.
    fn updates(n: usize, quiet: Trailing) -> Self {
        if n == 0 {
            quiet
        } else {
            Trailing::Live(trn!(n, "{n} update", "{n} updates"))
        }
    }

    fn addon_updates(count: usize, quiet: Trailing) -> Self {
        if count == 0 {
            quiet
        } else {
            Self::AddonUpdates { count, summary: false }
        }
    }

    /// Whether it stays on a row pointed at, beside the row's button; the
    /// others give it their place.
    fn stays(&self) -> bool {
        matches!(self, Trailing::Live(_) | Trailing::Attention(_) | Trailing::AddonUpdates { .. })
    }

    fn element(self) -> Option<AnyElement> {
        let text = |text: String, color: Hsla| {
            Some(div().min_w_0().truncate().text_size(px(13.)).text_color(color).child(text).into_any_element())
        };
        match self {
            Trailing::None => None,
            Trailing::Quiet(t) => text(t, theme::text_muted().into()),
            Trailing::Live(t) => text(t, theme::readable(theme::accent())),
            Trailing::Attention(t) => text(t, theme::readable(theme::warning())),
            Trailing::AddonUpdates { count: n, summary } => {
                let label = if summary { trn!(n, "{n} update", "{n} updates") } else { n.to_string() };
                let ink = theme::readable(theme::accent());
                Some(
                    div()
                        .flex()
                        .min_w_0()
                        .items_center()
                        .gap(px(4.))
                        .px(px(7.))
                        .h(px(21.))
                        .rounded_full()
                        .bg(theme::accent_tint())
                        .text_color(ink)
                        .font_weight(theme::W_BOLD)
                        .text_size(px(12.))
                        .child(icon(Icon::Update, px(14.), ink))
                        .child(div().min_w_0().truncate().child(label))
                        .into_any_element(),
                )
            }
            Trailing::Key(k) => Some(crate::ui::controls::kbd(k).into_any_element()),
            Trailing::Logos(logos) => {
                let more = logos.len().saturating_sub(LOGOS);
                Some(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(7.))
                        .children(logos.into_iter().take(LOGOS).map(|ic| icon(ic, px(17.), theme::text_muted())))
                        .when(more > 0, |d| d.child(div().text_size(px(13.)).text_color(theme::text_muted()).child(format!("+{more}"))))
                        .into_any_element(),
                )
            }
        }
    }
}

/// How a row of the ☰ menu looks.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Look {
    Plain,
    /// The page on screen.
    Active,
    /// Its flyout is open.
    Open,
    /// Console mode: no page, but another face of the whole app.
    Special,
}

impl Look {
    fn of(active: bool) -> Self {
        if active {
            Look::Active
        } else {
            Look::Plain
        }
    }
}

/// The end of a row: `trailing`, the row's button (it takes the place of a
/// quiet `trailing`), and the arrow of a row with a flyout.
fn row_end(trailing: Trailing, button: Option<AnyElement>, arrow: bool) -> Div {
    let fixed = matches!(trailing, Trailing::Logos(_) | Trailing::Key(_));
    let said = if button.is_some() && !trailing.stays() { None } else { trailing.element() };
    div()
        .flex()
        // Logos and keycaps need their full width. A text hint can truncate instead.
        .when_else(fixed, |d| d.flex_none().ml_auto(), |d| d.flex_1().min_w_0())
        .items_center()
        .justify_end()
        .gap(px(6.))
        .children(said)
        .children(button)
        .when(arrow, |d| d.mr(px(-4.)).child(icon(Icon::ChevronRight, px(18.), theme::text_muted())))
}

fn nav_row(id: impl Into<SharedString>, ic: Icon, title: &str, look: Look, end: Div) -> Stateful<Div> {
    let active = look == Look::Active;
    let fill = if active { theme::accent_tint() } else { theme::menu_item_hover() };
    div()
        .id(id.into())
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(13.))
        .h(px(ROW_H))
        .px(px(11.))
        .rounded(px(theme::R_ITEM))
        .when(matches!(look, Look::Active | Look::Open), |d| d.bg(fill))
        .cursor_pointer()
        .hover(move |s| s.bg(fill))
        .child(
            // The magnifier fills its box, the others leave a margin in theirs.
            div().flex().flex_none().items_center().justify_center().size(px(19.)).child(icon(
                ic,
                px(if ic == Icon::FaSearch { 15. } else { 19. }),
                match look {
                    Look::Active => theme::accent().into(),
                    Look::Special => theme::text_bright(),
                    Look::Plain | Look::Open => Hsla::from(theme::text_muted()),
                },
            )),
        )
        .child(
            div()
                .min_w_0()
                .max_w(relative(0.75))
                .truncate()
                .text_size(px(15.))
                .when(look == Look::Special, |d| d.font_weight(theme::W_BOLD))
                .text_color(match look {
                    Look::Active | Look::Special => theme::text_bright(),
                    Look::Plain | Look::Open => theme::text_primary().into(),
                })
                .child(title.to_string()),
        )
        .child(end)
}

/// A round button at the end of a row, over the row's own click.
fn row_button(id: &'static str, tip: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(24.))
        .mr(px(-5.))
        .rounded(px(7.))
        .cursor_pointer()
        .hover(|s| s.bg(theme::ink_a(0.1)))
        .tooltip(crate::ui::tooltip(tip))
}

/// How far the running download is, along the bottom of its row.
fn row_progress(d: &Downloading) -> Option<Div> {
    let done = (d.percent? / 100.).clamp(0., 1.);
    let color = if d.running { theme::accent() } else { theme::text_dim() };
    Some(
        div()
            .absolute()
            .left(px(43.))
            .right(px(11.))
            .bottom(px(1.5))
            .h(px(2.))
            .rounded_full()
            .bg(theme::ink_a(0.1))
            .child(div().h_full().w(relative(done)).rounded_full().bg(color)),
    )
}

/// `fly` beside the row it is in, moved up where the window ends before it.
fn beside(fly: Stateful<Div>) -> Div {
    let fly = anchored().snap_to_window_with_margin(px(8.)).child(div().occlude().child(fly));
    div().absolute().top(px(-6.)).left_full().ml(px(10.)).child(deferred(fly).with_priority(11))
}

/// How tall each of `rows` rows is for the menu, with its `lines`, to fit in
/// `room`: [`ROW_H`], less in a short window.
fn row_height(rows: usize, lines: usize, room: f32) -> f32 {
    // A gap after every part, a line's margins, the menu's padding.
    let rest = 2. * (rows + lines).saturating_sub(1) as f32 + 9. * lines as f32 + 14.;
    ((room - rest) / rows.max(1) as f32).floor().clamp(ROW_MIN_H, ROW_H)
}

impl CollectionView {
    /// Refreshes [`NavMeta`] in the background (at start and when the menu opens).
    pub(super) fn sync_nav_meta(&mut self, cx: &mut Context<Self>) {
        let open = self.open_menu == Some(Menu::Nav);
        let meta = &mut self.pages.meta;
        let wanted = meta.loaded_at.is_none() || open;
        if meta.loading || !wanted || meta.loaded_at.is_some_and(|t| t.elapsed() < Duration::from_secs(5)) {
            return;
        }
        meta.loading = true;
        let data_paths = self.data_paths.clone();
        let lib = self.lib.clone();
        cx.spawn(async move |this, cx| {
            let with_library = lib.is_some();
            let facts = cx.background_spawn(async move { read_facts(&data_paths, lib.as_deref()) }).await;
            this.update(cx, |this, cx| {
                let has_library = this.lib.is_some();
                let m = &mut this.pages.meta;
                m.loading = false;
                m.with_library = with_library;
                m.loaded_at = Some(Instant::now());
                if m.facts != facts {
                    m.facts = facts;
                    cx.notify();
                }
                // The library arrived while this ran without it.
                if !m.with_library && has_library {
                    m.expire();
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

    pub(super) fn nav_dropdown(&self, window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let open = self.open_menu == Some(Menu::Nav);
        let room = f32::from(crate::ui::content_size(window).height) - f32::from(theme::HEADER_H) - 8.;
        self.hover_dropdown(
            Menu::Nav,
            crate::ui::tool_button("btn-Nav", Icon::Menu, open),
            Align::Left,
            |this, cx| this.nav_menu(room, cx).into_any_element(),
            cx,
        )
    }

    /// The menu under ☰: the pages, what the extensions add, the ways to add
    /// a game, the app itself, and Console mode. `room`: the height it may take.
    fn nav_menu(&self, room: f32, cx: &mut Context<Self>) -> Div {
        let ext = self.ext_nav_items();
        let ext_pages: Vec<Page> = ext.pages.iter().map(|(p, _)| Page::Ext(*p)).collect();
        let stores = self.pages.stores_page();
        let mut blocks: Vec<Vec<AnyRow>> = vec![
            // The games: those here, where more come from, what is coming, and what was played.
            self.nav_page_rows(&[Page::Collection, stores, Page::Downloads, Page::Statistics], cx),
            // What runs them, and the programs beside them.
            self.nav_page_rows(&[Page::Emulators, Page::Recomps, Page::WineManager, Page::Software], cx),
        ];
        let mut added = self.nav_page_rows(&ext_pages, cx);
        added.extend(self.nav_ext_rows("side", ext.sidebar, cx));
        blocks.push(added);
        let mut games = vec![
            self.nav_action_row(TabAction::AddGame, Trailing::Key("Ctrl N"), cx, |this, window, cx| {
                this.open_add_game(window, cx);
            }),
            self.nav_action_row(TabAction::AddFolder, Trailing::None, cx, |this, window, cx| {
                this.open_scan_folder(window, cx);
            }),
        ];
        games.extend(self.nav_ext_rows("add", ext.add_menu, cx));
        blocks.push(games);
        let settings = update_meta(cx).map_or(Trailing::Key("Ctrl ,"), Trailing::Live);
        // The app itself: Settings at the end of it, where it is looked for.
        blocks.push(vec![
            self.nav_action_row(TabAction::Palette, Trailing::Key("Ctrl K"), cx, |this, window, cx| {
                this.open_menu = None;
                this.open_palette(window, cx);
            }),
            self.nav_addons_row(cx),
            self.nav_page_row(Page::Settings, settings, cx),
        ]);
        // Apart from the rest, as it changes the whole app.
        blocks
            .push(vec![self.nav_action_row(TabAction::Console, Trailing::None, cx, |this, window, cx| this.set_console(true, window, cx))]);
        blocks.retain(|b| !b.is_empty());
        let h = row_height(blocks.iter().map(Vec::len).sum(), blocks.len() - 1, room);
        // Rows as low as they go may still not fit (many extensions): they scroll then.
        let scroll = scroll_of(MENU_SCROLL, cx);
        let mut rows = div()
            .id(MENU_SCROLL)
            .flex()
            .flex_col()
            .gap(px(2.))
            .max_h(px((room - 14.).max(ROW_H)))
            .overflow_y_scroll()
            .track_scroll(&scroll);
        for (i, block) in blocks.into_iter().enumerate() {
            if i > 0 {
                rows = rows.child(menu_separator().flex_none());
            }
            rows = rows.children(block.into_iter().map(|row| row(h)));
        }
        let rows = with_scrollbar(div().child(rows), "nav-menu-scrollbar", &scroll, -4., 0.);
        glass::glass_panel(theme::R_POPOVER).w(px(MENU_W)).p(px(6.)).child(rows)
    }

    /// The rows of the pages there are; a page hidden by `nav.<route>` leaves the menu.
    fn nav_page_rows(&self, pages: &[Page], cx: &mut Context<Self>) -> Vec<AnyRow> {
        pages
            .iter()
            .filter(|p| p.available() && !crate::ui::hidden_parts::page_hidden(**p))
            .map(|&page| match page {
                Page::Software => self.nav_software_row(cx),
                _ => {
                    let trailing = self.nav_trailing(page, cx);
                    self.nav_page_row(page, trailing, cx)
                }
            })
            .collect()
    }

    /// What there is to say of `page` before opening it.
    fn nav_trailing(&self, page: Page, cx: &App) -> Trailing {
        let facts = &self.pages.meta.facts;
        match page {
            Page::Collection => Trailing::count(self.lib.as_ref().map_or(0, |l| l.games.len())),
            Page::Statistics => facts.month.clone().map_or(Trailing::None, Trailing::Quiet),
            Page::Emulators => Trailing::count(facts.emulators.unwrap_or_default()),
            Page::Recomps => crate::services::recomps::started(cx).map_or(Trailing::None, |s| {
                let s = s.read(cx);
                Trailing::updates(s.update_count(), Trailing::count(s.installed().len()))
            }),
            Page::WineManager => {
                let (installed, updates) = facts.wine.unwrap_or_default();
                Trailing::updates(updates, Trailing::count(installed))
            }
            p if pages::stores::is_store_page(p) => {
                let (connected, expired) = pages::stores::connected(cx);
                if expired {
                    Trailing::Attention(tr!("Log in again").into())
                } else if connected.is_empty() {
                    Trailing::None
                } else {
                    Trailing::Logos(connected)
                }
            }
            _ => Trailing::None,
        }
    }

    fn nav_page_row(&self, page: Page, trailing: Trailing, cx: &mut Context<Self>) -> AnyRow {
        // An extension's page in the place of one of Heronite's marks that one's row.
        let on_screen = crate::ui::replaced_pages::page_of(self.page);
        let is_stores = pages::stores::is_store_page(page);
        let (id, ic, title) = if is_stores {
            (SharedString::from("nav-stores"), Icon::Storefront, pages::stores::title())
        } else {
            (SharedString::from(format!("nav-{page:?}")), page.icon(), page.title())
        };
        let active = on_screen == page || (is_stores && pages::stores::is_store_page(on_screen));
        let key = Self::nav_key(page);
        let button = match page {
            Page::Collection => self.nav_refresh_button(cx),
            _ => self.nav_pin(&key, cx),
        };
        let mut trailing = trailing;
        let mut progress = None;
        if page == Page::Downloads {
            let svc = crate::services::try_downloads(cx);
            if let Some(d) = downloading(svc.as_ref().map(|s| s.read(cx))) {
                progress = row_progress(&d);
                trailing = if d.running { Trailing::Live(d.text) } else { Trailing::Quiet(d.text) };
            }
        }
        let row = nav_row(id, ic, title, Look::of(active), row_end(trailing, button, false))
            .children(progress)
            .on_click(cx.listener(move |this, _, window, cx| this.navigate(page, window, cx)))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| this.nav_row_hover(&key, *hovered, cx)));
        Box::new(move |h| row.h(px(h)).into_any_element())
    }

    /// A row that does something, as its tab in the header does.
    fn nav_action_row(
        &self,
        action: TabAction,
        trailing: Trailing,
        cx: &mut Context<Self>,
        run: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> AnyRow {
        let (title, ic) = action.face();
        let key = action.route().to_owned();
        let end = row_end(trailing, self.nav_pin(&key, cx), false);
        let look = if action == TabAction::Console { Look::Special } else { Look::Plain };
        let row = nav_row(format!("nav-{key}"), ic, title, look, end)
            .on_click(cx.listener(move |this, _, window, cx| run(this, window, cx)))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| this.nav_row_hover(&key, *hovered, cx)));
        Box::new(move |h| row.h(px(h)).into_any_element())
    }

    /// The commands the extensions add to the menu (`kind`: which of its lists).
    fn nav_ext_rows(&self, kind: &str, items: Vec<(String, heronite_ext::manifest::ActionItem)>, cx: &mut Context<Self>) -> Vec<AnyRow> {
        items
            .into_iter()
            .enumerate()
            .map(|(i, (ext_id, act))| {
                let ic = act.icon.as_deref().map(crate::ui::hui::ext_icon).unwrap_or(Icon::Extension);
                let command = act.command;
                let row = nav_row(format!("nav-ext-{kind}-{i}"), ic, &act.label, Look::Plain, row_end(Trailing::None, None, false))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_menu = None;
                        this.invoke_ext_command(ext_id.clone(), command.clone(), serde_json::json!({}), cx);
                    }));
                Box::new(move |h: f32| row.h(px(h)).into_any_element()) as AnyRow
            })
            .collect()
    }

    /// The pin of the row `key` (see [`Pages::nav_hovered`](super::nav::Pages)),
    /// while the row is under the pointer; filled while the page or action is
    /// pinned to the header's tabs.
    fn nav_pin(&self, key: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.pages.nav_hovered.as_deref() != Some(key) {
            return None;
        }
        let pinned = self.ui.pinned_tabs.iter().any(|t| t == key);
        let tip = if pinned { tr!("Unpin from the top bar") } else { tr!("Pin to the top bar") };
        let (ic, color) = if pinned { (Icon::PushPin, theme::accent()) } else { (Icon::PushPinOutlined, theme::text_muted()) };
        let route = key.to_owned();
        Some(
            row_button("nav-pin", tip)
                .child(icon(ic, px(15.), color))
                .on_click(cx.listener(move |this, _, _, cx| {
                    // The row under it opens the page.
                    cx.stop_propagation();
                    this.toggle_pinned_tab(&route, cx);
                }))
                .into_any_element(),
        )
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

    /// Add-ons: managing what extends the app, in a flyout.
    fn nav_addons_row(&self, cx: &mut Context<Self>) -> AnyRow {
        let (active, ext_updates, off) = match crate::services::extensions::extensions_started(cx) {
            Some(svc) => {
                let s = svc.read(cx);
                let active = s.installed().iter().filter(|e| e.enabled() && e.error.is_none() && e.stopped().is_none()).count();
                (active, s.updates().len(), s.disabled())
            }
            None => (0, 0, false),
        };
        let themes = crate::services::themes(cx);
        let themes = themes.read(cx);
        let theme_updates = themes.snapshot().updates.len();
        let theme = themes.active_resolved().map_or_else(|| "Heronite".to_string(), |t| t.name.clone());
        let console_updates = crate::services::addon_updates::console_catalog(cx).read(cx).updates;
        let source_updates = crate::dialogs::metadata_update::hub::hub(cx).read(cx).extensions.snapshot.updates.len();
        let count = ext_updates + theme_updates + console_updates + source_updates;
        let open = self.nav_flyout_open(NavFlyout::Addons);
        // A flyout can stay open after the pointer has left its row. Also
        // expand the label during the short delay before the flyout opens.
        let hovered =
            (open && self.nav_flyout_parts & NAV_FLYOUT_ROW != 0) || matches!(self.nav_flyout_pending, Some((NavFlyout::Addons, _)));
        let trailing = if count == 0 { Trailing::None } else { Trailing::AddonUpdates { count, summary: hovered } };

        let look = if open { Look::Open } else { Look::Plain };
        let row = nav_row("nav-addons", Icon::Extension, tr!("Add-ons"), look, row_end(trailing, None, true))
            .on_hover(cx.listener(move |this, h: &bool, _, cx| {
                this.nav_flyout_hover(NavFlyout::Addons, NAV_FLYOUT_ROW, *h, cx);
                if count > 0 {
                    cx.notify();
                }
            }))
            .on_click(cx.listener(|this, _, _, cx| this.open_nav_flyout(NavFlyout::Addons, NAV_FLYOUT_ROW, cx)));
        let fly = open.then(|| {
            let item = |id: &'static str, ic: Icon, title: &str, trailing: Trailing| {
                nav_row(id, ic, title, Look::Plain, row_end(trailing, None, false))
            };
            let extensions = match off {
                // Off for this run (safe mode, a start that failed).
                true => Trailing::Quiet(tr!("Off").into()),
                false => Trailing::addon_updates(ext_updates, Trailing::count(active)),
            };
            self.nav_flyout_panel("nav-addons-flyout", NavFlyout::Addons, cx)
                .child(item("nav-extensions", Icon::Extension, tr!("Extensions"), extensions).on_click(cx.listener(
                    |this, _, window, cx| {
                        this.close_nav_menu(cx);
                        this.open_extensions_manager(crate::dialogs::extensions_manager::ExtensionsModalTab::Installed, window, cx);
                    },
                )))
                .child(
                    item("nav-themes", Icon::Palette, tr!("Themes"), Trailing::addon_updates(theme_updates, Trailing::Quiet(theme)))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.close_nav_menu(cx);
                            this.open_themes(crate::services::themes::ThemesRequest::Manage, window, cx);
                        })),
                )
                .child(
                    item("nav-console-themes", Icon::Tv, tr!("Console themes"), Trailing::addon_updates(console_updates, Trailing::None))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.close_nav_menu(cx);
                            this.open_settings_section(crate::pages::settings::Section::ConsoleMode, window, cx);
                        })),
                )
                .child(
                    item(
                        "nav-metadata-sources",
                        Icon::TravelExplore,
                        tr!("Metadata sources"),
                        Trailing::addon_updates(source_updates, Trailing::None),
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.close_nav_menu(cx);
                        this.open_sources(crate::dialogs::extensions::SourcesRequest::Gallery { pick: None }, window, cx);
                    })),
                )
        });
        Box::new(move |h| div().relative().flex_none().child(row.h(px(h))).children(fly.map(beside)).into_any_element())
    }

    /// The panel of the flyout `which`.
    fn nav_flyout_panel(&self, id: &'static str, which: NavFlyout, cx: &mut Context<Self>) -> Stateful<Div> {
        glass::glass_panel(theme::R_POPOVER).id(id).w(px(FLYOUT_W)).p(px(6.)).flex().flex_col().gap(px(2.)).on_hover(cx.listener(
            move |this, h: &bool, _, cx| {
                this.nav_flyout_hover(which, NAV_FLYOUT_PANEL, *h, cx);
                // The ☰ menu stays open while the pointer is here.
                this.menu_hover(Menu::Nav, NAV_FLYOUT_MENU_PART, *h, cx);
            },
        ))
    }

    /// Software: its page, and the tools in a flyout, each a click away.
    fn nav_software_row(&self, cx: &mut Context<Self>) -> AnyRow {
        let tools = crate::services::software(cx).read(cx).tools().len();
        let open = self.nav_flyout_open(NavFlyout::Software);
        let look = match crate::ui::replaced_pages::page_of(self.page) {
            Page::Software => Look::Active,
            _ if open => Look::Open,
            _ => Look::Plain,
        };
        let key = Self::nav_key(Page::Software);
        let end = row_end(Trailing::count(tools), self.nav_pin(&key, cx), true);
        let row = nav_row("nav-Software", Page::Software.icon(), Page::Software.title(), look, end)
            .on_click(cx.listener(|this, _, window, cx| this.navigate(Page::Software, window, cx)))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| this.nav_row_hover(&key, *hovered, cx)));
        // The pin follows the pointer on the row itself: the flyout needs a layer of its own.
        let wrap = div()
            .id("nav-software")
            .relative()
            .flex_none()
            .on_hover(cx.listener(|this, h: &bool, _, cx| this.nav_flyout_hover(NavFlyout::Software, NAV_FLYOUT_ROW, *h, cx)));
        let fly = open.then(|| {
            self.software_panel(false, cx).on_hover(cx.listener(|this, h: &bool, _, cx| {
                this.nav_flyout_hover(NavFlyout::Software, NAV_FLYOUT_PANEL, *h, cx);
                // The ☰ menu stays open while the pointer is here.
                this.menu_hover(Menu::Nav, NAV_FLYOUT_MENU_PART, *h, cx);
            }))
        });
        Box::new(move |h| wrap.child(row.h(px(h))).children(fly.map(beside)).into_any_element())
    }

    /// The user's software tools, each a click away, and the way to their
    /// page: the ☰ menu's flyout, and the menu of the Software tab (`named`:
    /// it says what it is, its tab may be an icon alone).
    pub(super) fn software_panel(&self, named: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let svc = crate::services::software(cx);
        let tools = svc.read(cx).tools().to_vec();
        let none = tools.is_empty();
        let scroll = scroll_of("nav-software-list", cx);
        let mut list = div()
            .id("nav-software-list")
            .flex()
            .flex_col()
            .gap(px(2.))
            .max_h(px(NAV_SOFTWARE_LIST_H))
            .overflow_y_scroll()
            .track_scroll(&scroll);
        for (i, tool) in tools.into_iter().enumerate() {
            let picture = pages::software::icon_of(svc.read(cx), &tool.id, px(20.));
            let id = tool.id.clone();
            list = list.child(
                div()
                    .id(SharedString::from(format!("nav-software-{i}")))
                    .flex()
                    .flex_none()
                    .items_center()
                    // Its name in line with the rows' titles.
                    .gap(px(12.))
                    .h(px(ROW_H))
                    .px(px(11.))
                    .rounded(px(theme::R_ITEM))
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::menu_item_hover()))
                    .child(picture)
                    .child(
                        div().flex_1().min_w_0().truncate().text_size(px(15.)).text_color(theme::text_primary()).child(tool.name.clone()),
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
            .w(px(FLYOUT_W))
            .p(px(6.))
            .flex()
            .flex_col()
            .gap(px(2.))
            .when(named, |d| d.child(group_label(Page::Software.title()).px(px(11.)).pt(px(6.)).pb(px(4.))))
            .map(|d| match none {
                true => d.child(
                    div()
                        .px(px(10.))
                        .py(px(8.))
                        .text_size(px(12.5))
                        .line_height(px(17.))
                        .text_color(theme::text_muted())
                        .child(tr!("Keep the programs you use beside your games here: OBS, a mod manager, a controller mapper.")),
                ),
                false => d.child(with_scrollbar(div().child(list), "nav-software-scrollbar", &scroll, -4., 0.)),
            })
            .child(menu_separator())
            .child(nav_row("nav-software-manage", Icon::Add, manage, Look::Plain, row_end(Trailing::None, None, false)).on_click(
                cx.listener(|this, _, window, cx| {
                    this.close_nav_menu(cx);
                    this.navigate(Page::Software, window, cx);
                }),
            ))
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

    /// Refreshes the library, from the Collection's row; it turns while that
    /// runs, wherever the pointer is.
    fn nav_refresh_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.pages.nav_hovered.as_deref() != Some(Page::Collection.route().as_str()) && !self.refreshing {
            return None;
        }
        let refresh_icon = icon(Icon::Refresh, px(15.), theme::text_muted());
        Some(
            row_button("nav-refresh", tr!("Refresh library"))
                .on_click(cx.listener(|this, _, _, cx| {
                    // The row under it opens the Collection.
                    cx.stop_propagation();
                    this.refresh_all(cx);
                }))
                .child(if self.refreshing {
                    refresh_icon
                        .with_animation("nav-refresh-spin", Animation::new(Duration::from_secs(1)).repeat().with_max_fps(30.), |svg, t| {
                            svg.with_transformation(Transformation::rotate(percentage(t)))
                        })
                        .into_any_element()
                } else {
                    refresh_icon.into_any_element()
                })
                .into_any_element(),
        )
    }
}

/// A row waiting for its height, known once all of them are there.
type AnyRow = Box<dyn FnOnce(f32) -> AnyElement>;

#[cfg(test)]
mod tests {
    use super::{row_height, ROW_H, ROW_MIN_H};

    #[test]
    fn rows_shrink_to_fit_a_short_window() {
        assert_eq!(row_height(13, 3, 1000.), ROW_H);
        let h = row_height(13, 3, 432.);
        assert!((ROW_MIN_H..ROW_H).contains(&h), "{h}");
        // The rows, the lines with their margins, the gaps and the padding.
        assert!(13. * h + 3. * 9. + 15. * 2. + 14. <= 432.);
        assert_eq!(row_height(30, 4, 300.), ROW_MIN_H, "never too small to click: the menu scrolls");
    }
}
