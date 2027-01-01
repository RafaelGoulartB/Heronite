use gpui_kit::prelude::*;
use gpui_kit::*;

use super::nav_menu::NavMeta;
use super::CollectionView;
use crate::pages::commands::{CommandCtx, PageCommand, PaletteCommands};
use crate::pages::{self, Page, PageCtx, PageEvent};
use crate::theme;
use crate::ui::window_controls;
use heronite_i18n::tr;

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
    recomps: Option<AnyView>,
    software: Option<AnyView>,
    stats: Option<AnyView>,
    settings: Option<AnyView>,
    /// Extension pages, including store sheets, created when first shown.
    ext: std::collections::HashMap<pages::ext_page::ExtPage, AnyView>,
    subs: Vec<Subscription>,
    pub(super) meta: NavMeta,
    /// The store page "Stores" opens: the one shown last (Steam at first).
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
        self.meta.expire();
    }

    pub(super) fn hook(&self, page: Page) -> Option<crate::console::PadHook> {
        self.hooks.get(&page).cloned()
    }

    /// The store page the "Stores" entry opens.
    pub(super) fn stores_page(&self) -> Page {
        self.last_store.filter(|p| p.available()).unwrap_or(Page::Steam)
    }

    /// Drop a disabled store's view and its controller hook together.
    pub(super) fn refresh_extension_stores(&mut self) {
        self.ext.retain(|p, _| {
            if p.is_store() && !p.available() {
                self.hooks.remove(&Page::Ext(*p));
                if self.last_store == Some(Page::Ext(*p)) {
                    self.last_store = None;
                }
                return false;
            }
            true
        });
    }
}

fn set_client_shown<K: pages::clients::ClientKind>(view: &Option<AnyView>, shown: bool, cx: &mut App) {
    if let Some(v) = view.clone().and_then(|v| v.downcast::<pages::clients::ClientPage<K>>().ok()) {
        v.update(cx, |p, cx| p.set_shown(shown, cx));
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
                    v.update(cx, |p, _| p.hidden());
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
            Page::Recomps => {
                if let Some(v) = p.recomps.clone().and_then(|v| v.downcast::<pages::recomps::RecompsPage>().ok()) {
                    v.update(cx, |p, cx| p.hidden(window, cx));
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
            Page::Recomps => {
                if let Some(v) = p.recomps.clone().and_then(|v| v.downcast::<pages::recomps::RecompsPage>().ok()) {
                    v.update(cx, |p, cx| p.shown(cx));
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
            Page::Recomps => self.pages.recomps.is_none(),
            Page::Statistics => self.pages.stats.is_none(),
            Page::Settings => self.pages.settings.is_none(),
            // A page that ended (closed itself) opens again on the next visit.
            Page::Ext(p) if p.is_store() => !self.pages.ext.contains_key(&p),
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
            Page::Recomps => {
                let v = cx.new(|cx| pages::recomps::RecompsPage::new(ctx, window, cx));
                self.pages.subs.push(cx.subscribe_in(&v, window, Self::on_page_event));
                self.pages.hooks.insert(Page::Recomps, crate::console::PadHook::new(&v));
                self.pages.recomps = Some(v.into());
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
            Page::Ext(p) if p.is_store() => {
                let v = cx.new(|cx| pages::ext_store::ExtStorePage::new(p, ctx, cx));
                self.pages.subs.push(cx.subscribe_in(&v, window, Self::on_page_event));
                self.pages.hooks.insert(page, crate::console::PadHook::new(&v));
                self.pages.ext.insert(p, v.into());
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
        list::<pages::recomps::RecompsPage>(Page::Recomps, &p.recomps, &ctx, cx, &mut out);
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
            Page::Recomps => run::<pages::recomps::RecompsPage>(&p.recomps, id, window, cx),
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
            Page::Recomps => modal::<pages::recomps::RecompsPage>(&p.recomps, cx),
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
            Page::Recomps => close::<pages::recomps::RecompsPage>(&p.recomps, window, cx),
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
        self.pages.meta.expire();
        if let Some(lib) = &self.lib {
            pages::shelf::GameArt::share(lib, &self.app_paths, cx);
        }
        self.sync_nav_meta(cx);
        if self.page == Page::WineManager {
            if let Some(v) = self.pages.wine.clone().and_then(|v| v.downcast::<pages::wine_manager::WineManagerPage>().ok()) {
                v.update(cx, |p, cx| p.library_changed(cx));
            }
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
        let (Some(offer), Some(view)) = (self.library_offer(), self.pages.settings.clone()) else { return };
        let Ok(view) = view.downcast::<pages::settings::SettingsPage>() else { return };
        view.update(cx, |p, cx| p.set_library(offer, cx));
    }

    fn uninstall_game(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(game) = self.lib.as_ref().and_then(|l| l.get(key)).cloned() else { return };
        let actions = self.game_actions(&game, cx).into_iter().map(|item| item.action);
        let action = super::game_actions::uninstall_from(actions, heronite_itch::itch_app::has_links(&game.game));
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

    /// Runs `f` on the Recomps page, when it was opened.
    pub(super) fn with_recomps_page(
        &self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut pages::recomps::RecompsPage, &mut Context<pages::recomps::RecompsPage>),
    ) {
        if let Some(v) = self.pages.recomps.clone().and_then(|v| v.downcast::<pages::recomps::RecompsPage>().ok()) {
            v.update(cx, f);
        }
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
        if crate::console::active() {
            if let pages::shelf::Of::Extension { id, name } = of {
                self.console_show_store_games(id, name);
                cx.notify();
                return;
            }
        }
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
            Page::Recomps => self.pages.recomps.clone(),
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
            Page::Recomps => self.pages.recomps.clone(),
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
