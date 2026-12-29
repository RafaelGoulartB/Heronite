use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::*;

use super::nav_menu::NavMeta;
use super::CollectionView;
use crate::pages::commands::{CommandCtx, PageCommand, PaletteCommands};
use crate::pages::{self, Page, PageCtx, PageEvent};
use crate::theme;
use crate::ui::window_controls;
use heronite_i18n::tr;

#[derive(Default)]
pub struct Pages {
    /// The pages created so far, the extensions' (`nav_pages`) too: each when first shown.
    views: HashMap<Page, AnyView>,
    /// Heronite's own among them, for the calls that do not need their type.
    calls: HashMap<Page, Rc<dyn PageCalls>>,
    subs: Vec<Subscription>,
    pub(super) meta: NavMeta,
    /// The store page "Stores" opens: the one shown last (Epic at first).
    last_store: Option<Page>,
    /// The page the lifecycle hooks last treated as shown (`sync_shown`).
    shown: Option<Page>,
    hooks: HashMap<Page, crate::console::PadHook>,
    pub(super) downloads_seen: u64,
    /// The ☰ menu's page row under the pointer: it shows its pin (and the
    /// Collection's, its refresh button).
    /// (Its key, `CollectionView::nav_key` or a `TabAction`'s route.)
    pub(super) nav_hovered: Option<String>,
    /// The mouse went down on the Software tab while its menu was open: the
    /// click that follows closes it.
    pub(super) software_tab_press: bool,
}

/// What the palette and Esc ask of a page, whatever its type.
trait PageCalls {
    fn run(&self, id: &str, window: &mut Window, cx: &mut App);
    fn modal(&self, cx: &App) -> bool;
    fn close(&self, window: &mut Window, cx: &mut App) -> bool;
}

impl<P: PaletteCommands> PageCalls for Entity<P> {
    fn run(&self, id: &str, window: &mut Window, cx: &mut App) {
        self.update(cx, |p, cx| p.run_palette_command(id, window, cx));
    }

    fn modal(&self, cx: &App) -> bool {
        self.read(cx).page_modal()
    }

    fn close(&self, window: &mut Window, cx: &mut App) -> bool {
        self.update(cx, |p, cx| p.close_modal(window, cx))
    }
}

impl Pages {
    fn view<P: 'static>(&self, page: Page) -> Option<Entity<P>> {
        self.views.get(&page).cloned().and_then(|v| v.downcast().ok())
    }

    fn update<P: 'static>(&self, page: Page, cx: &mut App, f: impl FnOnce(&mut P, &mut Context<P>)) {
        if let Some(v) = self.view::<P>(page) {
            v.update(cx, f);
        }
    }

    /// Reads the ☰ menu facts again (their text is built in the language of the moment).
    pub(super) fn language_changed(&mut self) {
        self.meta.expire();
    }

    pub(super) fn hook(&self, page: Page) -> Option<crate::console::PadHook> {
        self.hooks.get(&page).cloned()
    }

    pub(super) fn stores_page(&self) -> Page {
        self.last_store.or_else(|| pages::stores::shown().first().copied()).unwrap_or(Page::Steam)
    }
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

impl CollectionView {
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
            Page::Downloads => p.update::<pages::downloads::DownloadsPage>(page, cx, |p, _| p.hidden()),
            Page::Statistics => p.update::<pages::stats::StatsPage>(page, cx, |p, _| p.hidden(window)),
            Page::Settings => p.update::<pages::settings::SettingsPage>(page, cx, |p, _| p.hidden(window)),
            Page::WineManager => p.update::<pages::wine_manager::WineManagerPage>(page, cx, |p, cx| p.set_shown(false, cx)),
            Page::Emulators => p.update::<pages::emulators::EmulatorsPage>(page, cx, |p, cx| p.set_shown(false, cx)),
            Page::Recomps => p.update::<pages::recomps::RecompsPage>(page, cx, |p, cx| p.hidden(window, cx)),
            Page::BattleNet => p.update::<pages::clients::BattleNetPage>(page, cx, |p, cx| p.set_shown(false, cx)),
            Page::Ea => p.update::<pages::clients::EaPage>(page, cx, |p, cx| p.set_shown(false, cx)),
            Page::Ubisoft => p.update::<pages::clients::UbisoftPage>(page, cx, |p, cx| p.set_shown(false, cx)),
            Page::Rockstar => p.update::<pages::clients::RockstarPage>(page, cx, |p, cx| p.set_shown(false, cx)),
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
            Page::WineManager => p.update::<pages::wine_manager::WineManagerPage>(page, cx, |p, cx| p.set_shown(true, cx)),
            Page::Emulators => p.update::<pages::emulators::EmulatorsPage>(page, cx, |p, cx| p.set_shown(true, cx)),
            Page::Recomps => p.update::<pages::recomps::RecompsPage>(page, cx, |p, cx| p.shown(cx)),
            Page::BattleNet => p.update::<pages::clients::BattleNetPage>(page, cx, |p, cx| p.set_shown(true, cx)),
            Page::Ea => p.update::<pages::clients::EaPage>(page, cx, |p, cx| p.set_shown(true, cx)),
            Page::Ubisoft => p.update::<pages::clients::UbisoftPage>(page, cx, |p, cx| p.set_shown(true, cx)),
            Page::Rockstar => p.update::<pages::clients::RockstarPage>(page, cx, |p, cx| p.set_shown(true, cx)),
            // The default install folder may have changed in Settings.
            Page::Epic => p.update::<pages::epic::EpicPage>(page, cx, |p, cx| p.shown(cx)),
            Page::Gog => p.update::<pages::store::GogPage>(page, cx, |p, cx| p.shown(cx)),
            Page::Amazon => p.update::<pages::store::AmazonPage>(page, cx, |p, cx| p.shown(cx)),
            Page::Itch => p.update::<pages::store::ItchPage>(page, cx, |p, cx| p.shown(cx)),
            _ => {}
        }
    }

    fn page_ctx(&self) -> PageCtx {
        PageCtx { data_paths: self.data_paths.clone(), app: self.app_paths.clone() }
    }

    fn ensure_page(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        if page == Page::Settings {
            // Coming back: lists and flags may have changed in the Collection.
            self.offer_settings_data(cx);
            self.pages.update::<pages::settings::SettingsPage>(page, cx, |p, cx| p.refresh(window, cx));
        }
        if page == Page::Steam {
            self.pages.update::<pages::steam::SteamPage>(page, cx, |p, cx| p.refresh(cx));
        }
        if page == Page::Xbox {
            self.pages.update::<pages::xbox::XboxPage>(page, cx, |p, cx| p.refresh(cx));
        }
        if page == Page::Statistics {
            // Hand the page the library after the slot below is filled.
            cx.defer_in(window, |this, _, cx| this.offer_stats_data(cx));
        }
        let slot_empty = match page {
            Page::Collection => return,
            // A page that ended (closed itself) opens again on the next visit.
            Page::Ext(_) => self.pages.view::<pages::ext_page::ExtPageView>(page).is_none_or(|v| v.read(cx).is_closed()),
            _ => !self.pages.views.contains_key(&page),
        };
        if !slot_empty {
            return;
        }
        match page {
            Page::Collection => {}
            Page::Downloads => self.create_page(page, pages::downloads::DownloadsPage::new, window, cx),
            Page::WineManager => self.create_page(page, pages::wine_manager::WineManagerPage::new, window, cx),
            Page::Epic => self.create_page(page, pages::epic::EpicPage::new, window, cx),
            Page::Gog => self.create_page(page, pages::store::GogPage::new, window, cx),
            Page::Amazon => self.create_page(page, pages::store::AmazonPage::new, window, cx),
            Page::Software => self.create_page(page, pages::software::SoftwarePage::new, window, cx),
            Page::Itch => self.create_page(page, pages::store::ItchPage::new, window, cx),
            Page::Steam => self.create_page(page, pages::steam::SteamPage::new, window, cx),
            Page::Xbox => self.create_page(page, pages::xbox::XboxPage::new, window, cx),
            Page::BattleNet => self.create_page(page, pages::clients::BattleNetPage::new, window, cx),
            Page::Ea => self.create_page(page, pages::clients::EaPage::new, window, cx),
            Page::Ubisoft => self.create_page(page, pages::clients::UbisoftPage::new, window, cx),
            Page::Rockstar => self.create_page(page, pages::clients::RockstarPage::new, window, cx),
            Page::Emulators => self.create_page(page, pages::emulators::EmulatorsPage::new, window, cx),
            Page::Recomps => self.create_page(page, pages::recomps::RecompsPage::new, window, cx),
            Page::Statistics => self.create_page(page, pages::stats::StatsPage::new, window, cx),
            Page::Settings => self.create_page(page, pages::settings::SettingsPage::new, window, cx),
            Page::Ext(p) => {
                let v = cx.new(|cx| pages::ext_page::ExtPageView::new(p, cx));
                self.pages.subs.push(cx.subscribe_in(&v, window, Self::on_page_event));
                self.pages.views.insert(page, v.into());
            }
        }
    }

    fn create_page<P: PaletteCommands + crate::console::PadTarget + Render + EventEmitter<PageEvent>>(
        &mut self,
        page: Page,
        new: impl FnOnce(PageCtx, &mut Window, &mut Context<P>) -> P,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ctx = self.page_ctx();
        let v = cx.new(|cx| new(ctx, window, cx));
        self.pages.subs.push(cx.subscribe_in(&v, window, Self::on_page_event));
        self.pages.hooks.insert(page, crate::console::PadHook::new(&v));
        self.pages.calls.insert(page, Rc::new(v.clone()));
        self.pages.views.insert(page, v.into());
    }

    pub(super) fn page_commands(&self, cx: &App) -> Vec<(Page, PageCommand)> {
        fn list<P: PaletteCommands>(page: Page, pages: &Pages, ctx: &CommandCtx, cx: &App, out: &mut Vec<(Page, PageCommand)>) {
            let entity = pages.view::<P>(page);
            out.extend(P::palette_commands(entity.as_ref().map(|e| e.read(cx)), ctx, cx).into_iter().map(|c| (page, c)));
        }
        let ctx = CommandCtx { settings: self.lib.as_ref().map(|l| &l.settings) };
        let p = &self.pages;
        let mut out = Vec::new();
        list::<pages::downloads::DownloadsPage>(Page::Downloads, p, &ctx, cx, &mut out);
        list::<pages::wine_manager::WineManagerPage>(Page::WineManager, p, &ctx, cx, &mut out);
        list::<pages::epic::EpicPage>(Page::Epic, p, &ctx, cx, &mut out);
        list::<pages::store::GogPage>(Page::Gog, p, &ctx, cx, &mut out);
        list::<pages::store::AmazonPage>(Page::Amazon, p, &ctx, cx, &mut out);
        list::<pages::store::ItchPage>(Page::Itch, p, &ctx, cx, &mut out);
        list::<pages::software::SoftwarePage>(Page::Software, p, &ctx, cx, &mut out);
        list::<pages::steam::SteamPage>(Page::Steam, p, &ctx, cx, &mut out);
        if Page::Xbox.available() {
            list::<pages::xbox::XboxPage>(Page::Xbox, p, &ctx, cx, &mut out);
        }
        list::<pages::clients::BattleNetPage>(Page::BattleNet, p, &ctx, cx, &mut out);
        list::<pages::clients::EaPage>(Page::Ea, p, &ctx, cx, &mut out);
        list::<pages::clients::UbisoftPage>(Page::Ubisoft, p, &ctx, cx, &mut out);
        list::<pages::clients::RockstarPage>(Page::Rockstar, p, &ctx, cx, &mut out);
        list::<pages::emulators::EmulatorsPage>(Page::Emulators, p, &ctx, cx, &mut out);
        list::<pages::recomps::RecompsPage>(Page::Recomps, p, &ctx, cx, &mut out);
        list::<pages::stats::StatsPage>(Page::Statistics, p, &ctx, cx, &mut out);
        list::<pages::settings::SettingsPage>(Page::Settings, p, &ctx, cx, &mut out);
        out
    }

    pub(super) fn run_page_command(&mut self, page: Page, id: &str, navigate: bool, window: &mut Window, cx: &mut Context<Self>) {
        // A command of Heronite's own page runs, and is seen, there.
        if navigate {
            self.navigate_own(page, window, cx);
        } else {
            self.ensure_page(page, window, cx);
        }
        if let Some(p) = self.pages.calls.get(&page) {
            p.run(id, window, cx);
        }
        cx.notify();
    }

    pub(super) fn page_modal(&self, cx: &App) -> bool {
        self.pages.calls.get(&self.page).is_some_and(|p| p.modal(cx))
    }

    /// Ctrl F on the Settings page: its section search.
    pub(super) fn settings_search(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.page != Page::Settings {
            return false;
        }
        let Some(v) = self.pages.view::<pages::settings::SettingsPage>(self.page) else { return false };
        v.update(cx, |p, cx| p.focus_search(window, cx));
        true
    }

    /// The Settings page's section list has the keyboard (not a field).
    pub(super) fn settings_nav_focused(&self, window: &Window, cx: &App) -> bool {
        self.page == Page::Settings
            && self.pages.view::<pages::settings::SettingsPage>(self.page).is_some_and(|v| v.read(cx).nav_has_keyboard(window))
    }

    pub(super) fn settings_search_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.page != Page::Settings {
            return false;
        }
        let Some(v) = self.pages.view::<pages::settings::SettingsPage>(self.page) else { return false };
        v.update(cx, |p, cx| p.search_escape(window, cx))
    }

    pub(super) fn page_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.page == Page::Collection {
            return;
        }
        let closed = self.pages.calls.get(&self.page).is_some_and(|p| p.close(window, cx));
        if !closed {
            self.navigate(Page::Collection, window, cx);
            window.focus(&self.focus_handle, cx);
        }
    }

    pub(super) fn nav_library_loaded(&mut self, cx: &mut Context<Self>) {
        self.pages.meta.expire();
        if let Some(lib) = &self.lib {
            pages::shelf::GameArt::share(lib, &self.app_paths, cx);
        }
        self.sync_nav_meta(cx);
        if self.page == Page::WineManager {
            self.pages.update::<pages::wine_manager::WineManagerPage>(self.page, cx, |p, cx| p.library_changed(cx));
        }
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
        let Some(offer) = self.library_offer() else { return };
        self.pages.update::<pages::settings::SettingsPage>(Page::Settings, cx, |p, cx| p.set_library(offer, cx));
    }

    fn uninstall_game(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        use super::game_actions::GameAction as A;
        let Some(game) = self.lib.as_ref().and_then(|l| l.get(key)).cloned() else { return };
        let action = self.game_actions(&game, cx).into_iter().map(|i| i.action).find(|a| {
            matches!(a, A::SteamUninstall | A::LocalUninstall | A::Epic(super::epic::EpicAction::Uninstall))
                || (matches!(a, A::Epic(super::epic::EpicAction::Files)) && heronite_itch::itch_app::has_links(&game.game))
        });
        match action {
            Some(action) => self.run_game_action(key, &action, window, cx),
            None => self.show_toast(tr!("This game cannot be uninstalled from here").to_string(), true, cx),
        }
    }

    pub(super) fn mirror_hidden_lock(&self, cx: &mut Context<Self>) {
        let on = self.ui.show_hidden;
        self.pages.update::<pages::settings::SettingsPage>(Page::Settings, cx, |p, cx| p.hidden_lock_changed(on, cx));
    }

    pub(super) fn open_restore_removed(&mut self, cx: &mut Context<Self>) {
        use crate::dialogs::restore_removed::RestoreRemovedDialog;
        let paths = self.data_paths.clone();
        let view = cx.new(|cx| RestoreRemovedDialog::new(paths, cx));
        cx.subscribe(&view, |this, _, ev: &crate::dialogs::DialogEvent, cx| {
            if matches!(ev, crate::dialogs::DialogEvent::Close | crate::dialogs::DialogEvent::Changed) {
                this.pages.update::<pages::settings::SettingsPage>(Page::Settings, cx, |p, cx| p.removed_games_changed(cx));
            }
        })
        .detach();
        self.open_dialog(view, cx);
    }

    pub(super) fn offer_stats_data(&self, cx: &mut Context<Self>) {
        let Some(lib) = self.lib.clone() else { return };
        self.pages.update::<pages::stats::StatsPage>(Page::Statistics, cx, |p, cx| p.set_library(lib, self.art.clone(), cx));
    }

    pub(super) fn with_recomps_page(
        &self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut pages::recomps::RecompsPage, &mut Context<pages::recomps::RecompsPage>),
    ) {
        self.pages.update::<pages::recomps::RecompsPage>(Page::Recomps, cx, f);
    }

    pub(super) fn open_year_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The review is a part of Heronite's own page.
        self.navigate_own(Page::Statistics, window, cx);
        let year = chrono::Datelike::year(&chrono::Local::now().date_naive());
        self.pages.update::<pages::stats::StatsPage>(Page::Statistics, cx, |p, cx| p.open_review(year, cx));
    }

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
            self.fold_groups(super::vm::GroupFold::ExpandAll, cx);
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
            PageEvent::CustomFields => self.open_custom_fields(None, window, cx),
            PageEvent::ShowGame(key) => self.show_game(key, window, cx),
            PageEvent::OpenMoment(path) => self.open_moment(path.clone(), cx),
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
        self.pages.views.get(&self.page).cloned().map(IntoElement::into_any_element)
    }

    pub(super) fn render_page(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let view = self.pages.views.get(&self.page).cloned()?;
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
            .child(
                div().flex().flex_none().items_center().gap(px(6.)).child(self.nav_dropdown(window, cx)).children(bar.strip.map(|t| t.el)),
            )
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
        // Statistics draws its own artwork in dark mode. Only its outer
        // layout opts back into the desktop theme, the view stays native.
        let view = if self.page == Page::Statistics {
            theme::drawn_as_theme(theme::pack::active(), theme::Scheme::Dark, || self.theme_page(view, window, cx))
        } else {
            self.theme_page(view, window, cx)
        };
        let regions = self.desktop_regions(crate::ui::content_size(window).height.into(), cx);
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
                .children(regions.toolbar)
                .child(div().flex_1().min_h_0().child(view))
                .children(regions.footer)
                .into_any_element(),
        )
    }
}
