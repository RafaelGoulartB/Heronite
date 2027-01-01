mod console;
mod palette;
mod render;

use std::marker::PhantomData;
use std::process::{Command, Stdio};

use gpui_kit::base::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::{tr, trc};

use super::launcher_choice::LauncherChoice;
use super::shelf::{Of, Shelf};
use super::store_folder::{Owner, StoreFolder};
use super::store_reading::StoreReading;
use super::{PageCtx, PageEvent};
use crate::dialogs::store_import::StoreImportPicker;
use crate::dialogs::store_install::{StoreInstallDialog, StoreInstallMode};
use crate::dialogs::DialogEvent;
use crate::services::downloads::Store;
use crate::services::{self, Downloads};
use crate::ui::fields::new_input;

pub trait StoreKind: 'static {
    const STORE: Store;
}

pub struct GogStore;
pub struct AmazonStore;
pub struct ItchStore;

impl StoreKind for GogStore {
    const STORE: Store = Store::Gog;
}

impl StoreKind for AmazonStore {
    const STORE: Store = Store::Amazon;
}

impl StoreKind for ItchStore {
    const STORE: Store = Store::Itch;
}

pub type GogPage = StorePage<GogStore>;
pub type AmazonPage = StorePage<AmazonStore>;
pub type ItchPage = StorePage<ItchStore>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Then {
    Window,
    Browser,
    CopyLink,
}

pub struct StorePage<K: StoreKind> {
    ctx: PageCtx,
    svc: Entity<Downloads>,
    code: Entity<InputState>,
    confirm_logout: bool,
    browser_login: bool,
    window_open: bool,
    fetching_url: bool,
    login_url: Option<String>,
    amazon_app: bool,
    galaxy: bool,
    gog_playtime_sync: bool,
    /// GOG Galaxy starts the games it installed (`heronite_launch::gog::KEY_LAUNCH_WITH_GALAXY`).
    galaxy_launch: bool,
    launcher: Option<Entity<LauncherChoice>>,
    /// The library also has the games of the itch.io collections (`heronite_itch::library::KEY_COLLECTION_GAMES`).
    collection_games: bool,
    notice: Option<(SharedString, bool)>,
    dialog: Option<AnyView>,
    dialog_sub: Option<Subscription>,
    folder: Entity<StoreFolder>,
    reading: StoreReading,
    shelf: Shelf,
    console_list: crate::console::list::ListNav,
    layer: crate::console::Layer,
    kind: PhantomData<K>,
}

impl<K: StoreKind> EventEmitter<PageEvent> for StorePage<K> {}

pub(crate) fn login_helper() -> Option<std::path::PathBuf> {
    let name = if cfg!(windows) { "heronite-epic-login.exe" } else { "heronite-epic-login" };
    if let Some(dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())) {
        let candidates = [dir.join(heronite_platform::dirs::HELPERS_DIR).join(name), dir.join(name)];
        if let Some(found) = candidates.into_iter().find(|c| c.exists()) {
            return Some(found);
        }
    }
    std::env::var_os("PATH").and_then(|paths| std::env::split_paths(&paths).map(|d| d.join(name)).find(|p| p.exists()))
}

pub(crate) const LOGIN_NO_WEBVIEW: i32 = 5;

/// What to tell the user then: install the runtime, or log in with the
/// browser.
pub(crate) fn no_webview_notice() -> SharedString {
    tr!("The login window needs the Microsoft Edge WebView2 Runtime, which is not installed. Install it from Microsoft's website, or use the browser method below.").into()
}

/// "1 installed" / "3 installed" (Portuguese inflects it).
pub(crate) fn installed_count(n: usize) -> String {
    if n == 1 {
        trc!("one", "{n} installed", n)
    } else {
        trc!("other", "{n} installed", n)
    }
}

fn galaxy_launch_enabled(paths: &heronite_data::DataPaths) -> bool {
    heronite_launch::settings::GlobalSettings::load(paths).flag_or(heronite_launch::gog::KEY_LAUNCH_WITH_GALAXY, true)
}

/// "1 not installed" / "3 not installed" (Portuguese inflects it).
pub(crate) fn not_installed_count(n: usize) -> String {
    if n == 1 {
        trc!("one", "{n} not installed", n)
    } else {
        trc!("other", "{n} not installed", n)
    }
}

impl<K: StoreKind> StorePage<K> {
    pub fn new(ctx: PageCtx, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let svc = services::downloads(cx);
        cx.observe_in(&svc, window, |this, svc, window, cx| {
            if svc.read(cx).store(K::STORE).account.logged_in {
                this.login_url = None;
                if !this.code.read(cx).value().is_empty() {
                    this.code.update(cx, |s, cx| s.set_value("", window, cx));
                }
            }
            cx.notify();
        })
        .detach();
        super::stores::watch(cx);
        let code = if K::STORE == Store::Itch {
            let placeholder = tr!("Paste your API key");
            cx.new(|cx| {
                let mut s = InputState::new(window, cx).masked(true);
                s.set_placeholder(placeholder, window, cx);
                s
            })
        } else {
            new_input(window, cx, "", tr!("Paste the address of the page or its code"))
        };
        let paths = ctx.data_paths.clone();
        let folder = cx.new(|cx| StoreFolder::new(paths, Owner::Store(K::STORE.folder_key(), K::STORE.name()), cx));
        cx.observe(&folder, |_, _, cx| cx.notify()).detach();
        let gog_playtime_sync = K::STORE == Store::Gog && heronite_gog::playtime::sync_enabled(&ctx.data_paths);
        let galaxy_launch = K::STORE == Store::Gog && galaxy_launch_enabled(&ctx.data_paths);
        let collection_games = K::STORE == Store::Itch && heronite_itch::library::collection_games_shown(&ctx.data_paths);
        let games = match K::STORE {
            Store::Gog => "GOG",
            Store::Amazon => "Amazon Games",
            Store::Itch => "itch.io",
        };
        let debug = crate::env::value("HERONITE_DEBUG_STORE_PAGE");
        let launcher = LauncherChoice::of(K::STORE.runner(), debug.as_deref(), window, cx);
        if let Some(launcher) = &launcher {
            cx.observe(launcher, |_, _, cx| cx.notify()).detach();
        }
        let shelf = Shelf::new(Of::Store(games), &ctx.data_paths, &ctx.app, cx);
        let mut this = Self {
            ctx,
            svc,
            code,
            confirm_logout: false,
            browser_login: false,
            window_open: false,
            fetching_url: false,
            login_url: None,
            amazon_app: K::STORE == Store::Amazon && heronite_amazon::amazon_app::database().is_some(),
            galaxy: K::STORE == Store::Gog
                && services::store_libraries::enabled(K::STORE.source(), cx)
                && heronite_gog::galaxy::has_games(),
            gog_playtime_sync,
            galaxy_launch,
            launcher,
            collection_games,
            notice: None,
            dialog: None,
            dialog_sub: None,
            folder,
            reading: StoreReading::new(K::STORE.source(), cx),
            shelf,
            console_list: Default::default(),
            layer: Default::default(),
            kind: PhantomData,
        };
        if K::STORE == Store::Gog {
            let libraries = services::store_libraries::get(cx);
            cx.observe(&libraries, |this, _, cx| {
                if this.reading.enabled(cx) && !this.galaxy {
                    this.galaxy = heronite_gog::galaxy::has_games();
                }
            })
            .detach();
        }
        // Screenshots: `HERONITE_DEBUG_STORE_PAGE=import|logout` (and [`LauncherChoice::of`]'s).
        match debug.as_deref() {
            Some("import") => this.open_import(window, cx),
            Some("logout") => this.confirm_logout = true,
            _ => {}
        }
        this
    }

    fn store(&self) -> Store {
        K::STORE
    }

    /// The store's launcher asks where to install, and starts and manages what it installed.
    fn official(&self, cx: &App) -> bool {
        self.launcher.as_ref().is_some_and(|l| l.read(cx).official())
    }

    /// The page came on screen: the default install folder may have changed.
    pub fn shown(&mut self, cx: &mut Context<Self>) {
        if self.store() == Store::Gog {
            self.gog_playtime_sync = heronite_gog::playtime::sync_enabled(&self.ctx.data_paths);
            self.galaxy_launch = galaxy_launch_enabled(&self.ctx.data_paths);
        }
        if let Some(launcher) = &self.launcher {
            launcher.update(cx, |l, cx| l.refresh(cx));
        }
        if self.store() == Store::Itch {
            self.collection_games = heronite_itch::library::collection_games_shown(&self.ctx.data_paths);
        }
        self.folder.update(cx, |f, cx| f.reload(cx));
    }

    pub(super) fn toggle_galaxy_launch(&mut self, cx: &mut Context<Self>) {
        let next = !self.galaxy_launch;
        let home = dirs::home_dir().map(|h| h.to_string_lossy().into_owned()).unwrap_or_default();
        let key = heronite_launch::gog::KEY_LAUNCH_WITH_GALAXY;
        match heronite_data::game_config::set_global_setting(&self.ctx.data_paths, &home, key, next.into()) {
            Ok(()) => self.galaxy_launch = next,
            Err(err) => log::warn!("gog: saving whether GOG Galaxy starts its games: {err:#}"),
        }
        cx.notify();
    }

    pub(super) fn toggle_collection_games(&mut self, cx: &mut Context<Self>) {
        let next = !self.collection_games;
        let home = dirs::home_dir().map(|h| h.to_string_lossy().into_owned()).unwrap_or_default();
        let key = heronite_itch::library::KEY_COLLECTION_GAMES;
        if let Err(err) = heronite_data::game_config::set_global_setting(&self.ctx.data_paths, &home, key, next.into()) {
            log::warn!("itch: saving whether the games of the collections are shown: {err:#}");
        }
        self.collection_games = heronite_itch::library::collection_games_shown(&self.ctx.data_paths);
        self.svc.update(cx, |s, cx| s.itch_rebuild_library(cx));
        cx.notify();
    }

    pub(super) fn toggle_gog_playtime_sync(&mut self, cx: &mut Context<Self>) {
        let next = !self.gog_playtime_sync;
        let home = dirs::home_dir().map(|h| h.to_string_lossy().into_owned()).unwrap_or_default();
        match heronite_gog::playtime::set_sync_enabled(&self.ctx.data_paths, &home, next) {
            Ok(()) => {
                self.gog_playtime_sync = next;
                if next {
                    heronite_gog::playtime::flush_queue_in_background(&self.ctx.data_paths);
                }
            }
            Err(err) => log::warn!("gog: saving playtime sync setting: {err:#}"),
        }
        cx.notify();
    }

    /// The page of this store.
    fn page(&self) -> crate::pages::Page {
        match K::STORE {
            Store::Gog => crate::pages::Page::Gog,
            Store::Amazon => crate::pages::Page::Amazon,
            Store::Itch => crate::pages::Page::Itch,
        }
    }

    fn open_dialog<V>(&mut self, view: Entity<V>, window: &mut Window, cx: &mut Context<Self>)
    where
        V: Render + EventEmitter<DialogEvent>,
    {
        self.dialog_sub = Some(cx.subscribe_in(&view, window, |this, view, ev: &DialogEvent, window, cx| {
            if matches!(ev, DialogEvent::Close | DialogEvent::ChangedAndClose) {
                this.dialog = None;
                this.dialog_sub = None;
                if let Ok(picker) = view.clone().into_any().downcast::<StoreImportPicker>() {
                    if let Some(game) = picker.update(cx, |p, _| p.picked.take()) {
                        let (data_paths, store) = (this.ctx.data_paths.clone(), this.store());
                        let dlg = cx.new(|cx| StoreInstallDialog::new(data_paths, store, game, StoreInstallMode::Import, None, window, cx));
                        this.open_dialog(dlg, window, cx);
                    }
                }
            }
            cx.notify();
        }));
        self.dialog = Some(view.into());
        cx.notify();
    }

    /// Amazon: brings in the games the Amazon Games app installed.
    fn import_app_games(&mut self, cx: &mut Context<Self>) {
        self.svc.update(cx, |s, cx| s.amazon_import_app_games(false, cx));
    }

    fn import_galaxy_games(&mut self, cx: &mut Context<Self>) {
        self.svc.update(cx, |s, cx| s.gog_import_galaxy(cx));
    }

    fn open_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (data_paths, store) = (self.ctx.data_paths.clone(), self.store());
        let picker = cx.new(|cx| StoreImportPicker::new(data_paths, store, window, cx));
        self.open_dialog(picker, window, cx);
    }

    /// The login window helper, or a notice that points to the browser method.
    fn helper_or_notice(&mut self, cx: &mut Context<Self>) -> Option<std::path::PathBuf> {
        let helper = login_helper();
        if helper.is_none() {
            self.browser_login = true;
            self.notice = Some((
                tr!("The login window (heronite-epic-login) was not found next to the app. Use the browser method below.").into(),
                true,
            ));
            cx.notify();
        }
        helper
    }

    /// Opens the login window (the store's own page, typing the password
    /// needs a keyboard).
    fn start_window_login(&mut self, cx: &mut Context<Self>) {
        if self.store() == Store::Itch {
            if heronite_itch::user::oauth_available() {
                self.notice = None;
                match self.svc.update(cx, |s, _| s.itch_begin_oauth()) {
                    Ok(url) => self.open_browser(&url, cx),
                    Err(err) => self.notice = Some((format!("{err:#}").into(), true)),
                }
                cx.notify();
            } else {
                self.open_browser(heronite_itch::user::KEYS_URL, cx);
            }
            return;
        }
        if self.helper_or_notice(cx).is_none() {
            return;
        }
        self.with_login_url(Then::Window, cx);
    }

    /// Hands `then` the sign-in page address.
    fn with_login_url(&mut self, then: Then, cx: &mut Context<Self>) {
        let store = self.store();
        if store == Store::Gog {
            self.url_ready(Ok(Some(heronite_gog::user::LOGIN_URL.to_string())), then, cx);
            return;
        }
        if store == Store::Itch {
            let then = if then == Then::Window { Then::Browser } else { then };
            self.url_ready(Ok(Some(heronite_itch::user::KEYS_URL.to_string())), then, cx);
            return;
        }
        if then != Then::Window {
            if let Some(url) = self.login_url.clone() {
                self.url_ready(Ok(Some(url)), then, cx);
                return;
            }
        }
        if self.fetching_url {
            return;
        }
        self.fetching_url = true;
        self.notice = None;
        cx.notify();
        let page = cx.entity().downgrade();
        self.svc.update(cx, |s, cx| {
            s.amazon_begin_login(cx, move |_, res, cx| {
                page.update(cx, |this, cx| {
                    this.fetching_url = false;
                    this.url_ready(res, then, cx);
                })
                .ok();
            })
        });
    }

    fn url_ready(&mut self, res: Result<Option<String>, String>, then: Then, cx: &mut Context<Self>) {
        match res {
            Ok(Some(url)) => {
                if self.store() == Store::Amazon {
                    self.login_url = Some(url.clone());
                }
                match then {
                    Then::Window => self.run_login_window((self.store() == Store::Amazon).then_some(url), cx),
                    Then::Browser => self.open_browser(&url, cx),
                    Then::CopyLink => cx.write_to_clipboard(ClipboardItem::new_string(url)),
                }
            }
            Ok(None) => self.login_url = None,
            Err(err) => self.notice = Some((err.lines().next().unwrap_or("").to_string().into(), true)),
        }
        cx.notify();
    }

    /// Runs `heronite-epic-login --store <store> [--url <url>]` and logs in
    /// with the code it prints.
    fn run_login_window(&mut self, url: Option<String>, cx: &mut Context<Self>) {
        let Some(helper) = self.helper_or_notice(cx) else { return };
        let store = self.store();
        self.window_open = true;
        self.notice = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let out = cx
                .background_spawn(async move {
                    // Guarded helper: closes with the app instead of being orphaned.
                    let mut cmd = Command::new(helper);
                    cmd.arg("--store").arg(if store == Store::Gog { "gog" } else { "amazon" });
                    if let Some(url) = &url {
                        cmd.arg("--url").arg(url);
                    }
                    cmd.stdin(Stdio::null());
                    heronite_data::proc::guard(&mut cmd).output()
                })
                .await;
            this.update(cx, |this, cx| {
                this.window_open = false;
                // A missing or failed webview leaves the browser as the way in.
                if !matches!(&out, Ok(o) if o.status.success() || o.status.code() == Some(4)) {
                    this.browser_login = true;
                }
                match out {
                    Ok(o) if o.status.success() => {
                        let code = String::from_utf8_lossy(&o.stdout).trim().to_string();
                        if code.is_empty() {
                            this.notice = Some((tr!("The login window closed without a code.").into(), true));
                        } else {
                            this.svc.update(cx, |s, cx| s.store_login(store, code, cx));
                        }
                    }
                    // 127: the loader could not start it (WebKitGTK 4.1 is missing).
                    Ok(o) if !cfg!(windows) && o.status.code() == Some(127) => {
                        this.notice = Some((
                            tr!("The login window needs WebKitGTK 4.1, which is not installed. Use the browser method below.").into(),
                            true,
                        ))
                    }
                    Ok(o) if cfg!(windows) && o.status.code() == Some(LOGIN_NO_WEBVIEW) => {
                        this.notice = Some((no_webview_notice(), true));
                    }
                    Ok(o) if o.status.code() == Some(4) => {}
                    Ok(o) => {
                        log::warn!("the login window stopped ({}): {}", o.status, String::from_utf8_lossy(&o.stderr).trim());
                        this.notice = Some((tr!("The login window stopped unexpectedly. Use the browser method below.").into(), true));
                    }
                    Err(err) => this.notice = Some((tr!("Could not open the login window: {err}", err).into(), true)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn open_browser(&mut self, url: &str, cx: &mut Context<Self>) {
        if let Err(err) = heronite_platform::shell::open(url) {
            self.notice = Some((tr!("Could not open the browser: {err}", err).into(), true));
            cx.notify();
        }
    }

    /// Whether a pasted code can be used now (Amazon needs its sign-in page
    /// opened first: the code is checked against that request).
    fn can_submit(&self) -> bool {
        matches!(self.store(), Store::Gog | Store::Itch) || self.login_url.is_some()
    }

    fn submit_code(&mut self, text: String, cx: &mut Context<Self>) {
        if text.trim().is_empty() {
            return;
        }
        if !self.can_submit() {
            self.notice = Some((tr!("Open the Amazon sign-in page first").into(), true));
            cx.notify();
            return;
        }
        self.notice = None;
        let store = self.store();
        self.svc.update(cx, |s, cx| s.store_login(store, text, cx));
    }
}
