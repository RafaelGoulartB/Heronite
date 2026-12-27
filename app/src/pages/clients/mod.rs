mod console;
mod ea;
mod logic;
mod palette;
mod render;

use std::marker::PhantomData;
use std::path::PathBuf;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_clients::ClientGame;
use heronite_data::clients::Client;
use heronite_data::store_libraries::Source;

use super::shelf::{Of, Shelf};
use super::store_folder::{Owner, StoreFolder};
use super::store_reading::StoreReading;
use super::{Page, PageCtx, PageEvent};
use crate::dialogs::client_settings::ClientSettingsDialog;
use crate::dialogs::DialogEvent;
use crate::services::clients::{debug_client, ClientState, Clients};

pub trait ClientKind: 'static {
    const CLIENT: Client;
    const PAGE: Page;
}

pub struct BattleNetKind;
pub struct EaKind;
pub struct UbisoftKind;
pub struct RockstarKind;

impl ClientKind for BattleNetKind {
    const CLIENT: Client = Client::BattleNet;
    const PAGE: Page = Page::BattleNet;
}

impl ClientKind for EaKind {
    const CLIENT: Client = Client::Ea;
    const PAGE: Page = Page::Ea;
}

impl ClientKind for UbisoftKind {
    const CLIENT: Client = Client::Ubisoft;
    const PAGE: Page = Page::Ubisoft;
}

impl ClientKind for RockstarKind {
    const CLIENT: Client = Client::Rockstar;
    const PAGE: Page = Page::Rockstar;
}

pub type BattleNetPage = ClientPage<BattleNetKind>;
pub type EaPage = ClientPage<EaKind>;
pub type UbisoftPage = ClientPage<UbisoftKind>;
pub type RockstarPage = ClientPage<RockstarKind>;

pub struct ClientPage<K: ClientKind> {
    ctx: PageCtx,
    svc: Entity<Clients>,
    confirm_forget: bool,
    wine: Option<String>,
    wine_for: Option<PathBuf>,
    dialog: Option<AnyView>,
    dialog_sub: Option<Subscription>,
    ea_window: bool,
    ea_notice: Option<String>,
    folder: Entity<StoreFolder>,
    reading: StoreReading,
    shelf: Shelf,
    console_list: crate::console::list::ListNav,
    layer: crate::console::Layer,
    kind: PhantomData<K>,
}

impl<K: ClientKind> EventEmitter<PageEvent> for ClientPage<K> {}

impl<K: ClientKind> ClientPage<K> {
    pub fn new(ctx: PageCtx, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let svc = crate::services::clients(cx);
        cx.observe(&svc, |this, _, cx| {
            this.load_wine(cx);
            cx.notify();
        })
        .detach();
        super::stores::watch(cx);
        // A window closed to the tray takes its pages without hiding them
        // first: the client is not asked whether it runs any more.
        cx.on_release(|this, cx| this.svc.update(cx, |s, cx| s.set_visible(K::CLIENT, false, cx))).detach();
        let paths = ctx.data_paths.clone();
        let folder = cx.new(|cx| StoreFolder::new(paths, Owner::Client(K::CLIENT), cx));
        cx.observe(&folder, |_, _, cx| cx.notify()).detach();
        let shelf = Shelf::new(Of::Store(K::PAGE.title()), &ctx.data_paths, &ctx.app, cx);
        let mut this = Self {
            ctx,
            svc,
            confirm_forget: false,
            wine: None,
            wine_for: None,
            dialog: None,
            dialog_sub: None,
            ea_window: false,
            ea_notice: None,
            folder,
            reading: StoreReading::new(Source::Client(K::CLIENT), cx),
            shelf,
            console_list: Default::default(),
            layer: Default::default(),
            kind: PhantomData,
        };
        match debug_client().filter(|(c, _)| *c == K::CLIENT).as_ref().map(|(_, s)| s.as_str()) {
            Some("forget") => this.confirm_forget = true,
            Some("settings") => this.open_settings(window, cx),
            _ => {}
        }
        this
    }

    /// The page came on screen or went away: the client is only asked
    /// whether it runs while it is on screen.
    pub fn set_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        self.svc.update(cx, |s, cx| s.set_visible(K::CLIENT, shown, cx));
        if shown {
            self.load_wine(cx);
            // A prefix set up or moved since: how the client sees the folder.
            self.folder.update(cx, |f, cx| f.reload(cx));
        } else {
            self.confirm_forget = false;
        }
    }

    /// Reads the name of the client's Wine build when its prefix changed.
    fn load_wine(&mut self, cx: &mut Context<Self>) {
        let prefix = self.svc.read(cx).state(K::CLIENT).prefix().map(|p| p.to_path_buf());
        if prefix.is_none() || prefix == self.wine_for {
            return;
        }
        self.wine_for = prefix;
        self.read_wine(cx);
    }

    fn read_wine(&mut self, cx: &mut Context<Self>) {
        let paths = self.ctx.data_paths.clone();
        cx.spawn(async move |this, cx| {
            let name = cx
                .background_spawn(async move {
                    let home = crate::env::home().unwrap_or_else(|| "/".into());
                    let settings = heronite_data::game_config::load_game(&paths, K::CLIENT.config_app(), &home);
                    crate::dialogs::settings_panel::logic::display_wine_name(
                        &crate::dialogs::settings_panel::logic::wine_of(&settings).name,
                    )
                })
                .await;
            this.update(cx, |this, cx| {
                this.wine = Some(name);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn open_dialog<V>(&mut self, view: Entity<V>, cx: &mut Context<Self>)
    where
        V: Render + EventEmitter<DialogEvent>,
    {
        self.dialog_sub = Some(cx.subscribe(&view, |this, _, ev: &DialogEvent, cx| {
            if matches!(ev, DialogEvent::Close | DialogEvent::ChangedAndClose) {
                this.dialog = None;
                this.dialog_sub = None;
                // The settings may have moved the client to another Wine or prefix.
                this.read_wine(cx);
                this.svc.update(cx, |s, cx| s.look(cx));
            }
            cx.notify();
        }));
        self.dialog = Some(view.into());
        cx.notify();
    }

    fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = self.ctx.data_paths.clone();
        let dialog = cx.new(|cx| ClientSettingsDialog::new(paths, K::CLIENT, window, cx));
        self.open_dialog(dialog, cx);
    }

    /// Opens the prefix folder (on Windows the client's own folder) in the
    /// file manager.
    fn open_folder(&self, cx: &App) {
        if let Some(folder) = logic::folder_to_open(self.svc.read(cx).state(K::CLIENT)) {
            crate::ui::open_external(&folder.to_string_lossy());
        }
    }

    /// Uses the client installed in the prefix at `picked` (a folder).
    fn use_existing(&mut self, picked: PathBuf, cx: &mut Context<Self>) {
        self.svc.update(cx, |s, cx| s.adopt(K::CLIENT, picked, cx));
    }

    fn choose_existing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        crate::ui::fields::choose_path(window, cx, true, heronite_i18n::tr!("Wine prefix"), |this: &mut Self, path, _, cx| {
            this.use_existing(PathBuf::from(path), cx);
        });
    }

    /// Runs what a button of the page (or a console row) asks.
    fn run_action(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let client = K::CLIENT;
        match id {
            "setup" => self.svc.update(cx, |s, cx| s.install(client, cx)),
            "cancel" => self.svc.update(cx, |s, cx| s.cancel_install(client, cx)),
            "open" => self.svc.update(cx, |s, cx| s.open(client, cx)),
            "close" => self.svc.update(cx, |s, cx| s.close(client, cx)),
            "sync" => self.svc.update(cx, |s, cx| s.sync(client, cx)),
            "settings" => self.open_settings(window, cx),
            "folder" => self.open_folder(cx),
            "adopt" => self.choose_existing(window, cx),
            "forget" => self.confirm_forget = true,
            "forget-no" => self.confirm_forget = false,
            "forget-yes" => {
                self.confirm_forget = false;
                self.svc.update(cx, |s, cx| s.forget(client, cx));
            }
            "shortcut-desktop" | "shortcut-menu" | "shortcuts-add" | "shortcuts-remove" => {
                let (desktop, menu) = logic::shortcut_change(id, &self.svc.read(cx).state(client).shortcuts);
                self.svc.update(cx, |s, cx| s.set_shortcuts(client, desktop, menu, cx));
            }
            _ => {}
        }
        cx.notify();
    }

    /// The games the client installed, but the ones hidden in the Collection:
    /// their names are not said here either.
    fn installed_games(&self, st: &ClientState, cx: &App) -> Vec<ClientGame> {
        let games = st.status.as_ref().map(|s| s.games.as_slice()).unwrap_or_default();
        let hidden = |g: &ClientGame| st.collection_key(&g.id).is_some_and(|key| !self.shelf.in_sight(&key, cx));
        games.iter().filter(|g| !hidden(g)).cloned().collect()
    }

    /// Selects `game_id` of this client on the Collection.
    fn show_game(&mut self, game_id: &str, cx: &mut Context<Self>) {
        if let Some(key) = self.svc.read(cx).state(K::CLIENT).collection_key(game_id) {
            cx.emit(PageEvent::ShowGame(key));
        }
    }
}
