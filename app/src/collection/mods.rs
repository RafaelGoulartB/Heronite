use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::collection::Game;
use heronite_i18n::tr;

use super::{CollectionView, ToastAction};
use crate::dialogs::game_settings::{GameSettingsDialog, Tab as SettingsTab};
use crate::dialogs::mod_installer::{self, ModInstallerDialog};
use crate::dialogs::mod_link_game::ModLinkGameDialog;
use crate::dialogs::mods::{self as panel, ModsPanelEvent, Tab};
use crate::dialogs::{DialogCtx, DialogEvent};
use crate::services::mods::{self, LinkRequest, ModsEvent};

#[derive(Default)]
pub(super) struct ModsUi {
    /// Subscription to the Mods section's requests.
    settings_sub: Option<Subscription>,
    /// Subscription to the wizard or picker that replaced the settings.
    nested_sub: Option<Subscription>,
    /// Restore the actual settings view, with its current tab and edits.
    reopen: Option<Entity<GameSettingsDialog>>,
    /// A link was accepted while its game picker is still closing.
    pending_manager: Option<String>,
    counts_asked: bool,
}

impl CollectionView {
    /// Listens to the service (once, when the view is created).
    pub(super) fn init_mods(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let service = mods::service(cx);
        cx.subscribe_in(&service, window, |this, _, ev: &ModsEvent, window, cx| this.on_mods_event(ev, window, cx)).detach();
    }

    /// The Focus panel's "Mods" row needs the counts: asked once the library is here.
    pub(super) fn mods_library_loaded(&mut self, cx: &mut Context<Self>) {
        if !mods::available() || std::mem::replace(&mut self.mods.counts_asked, true) {
            return;
        }
        mods::service(cx).update(cx, |s, cx| s.load_counts(cx));
    }

    /// "12 · 10 on" for the facts card, when the game has mods.
    pub(super) fn mods_counts_text(&self, key: &str, cx: &App) -> Option<String> {
        let (total, on) = mods::started(cx)?.read(cx).counts(key)?;
        Some(tr!("{total} \u{b7} {on} on", total, on))
    }

    pub(super) fn open_mods(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.open_mods_tab(key, None, window, cx);
    }

    fn open_mods_tab(&mut self, key: &str, tab: Option<Tab>, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(ctx), Some(game)) = (self.dialog_ctx(), self.lib.as_ref().and_then(|l| l.get(key)).cloned()) else { return };
        if !panel::supported_for(&game) {
            return;
        }
        if let Some(settings) = self.game_settings_dialog().filter(|view| view.read(cx).game_key() == key) {
            settings.update(cx, |settings, cx| settings.open_mods(tab, window, cx));
            return;
        }
        let view = self.new_game_settings(ctx, game, SettingsTab::Mods, window, cx);
        if tab.is_some() {
            view.update(cx, |settings, cx| settings.open_mods(tab, window, cx));
        }
        self.open_dialog(view, cx);
    }

    pub(super) fn new_game_settings(
        &mut self,
        ctx: DialogCtx,
        game: Game,
        tab: SettingsTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<GameSettingsDialog> {
        let running = self.playing.contains_key(&game.app_name);
        let view = cx.new(|cx| GameSettingsDialog::new(ctx, game, tab, running, window, cx));
        self.mods.settings_sub = Some(cx.subscribe_in(&view, window, |this, _, ev: &ModsPanelEvent, window, cx| match ev {
            ModsPanelEvent::OpenSettings => {
                this.dialog = None;
                this.dialog_sub = None;
                this.open_settings_section(crate::pages::settings::Section::Mods, window, cx);
            }
            ModsPanelEvent::OpenInstaller => this.show_pending_mod_prompt(window, cx),
        }));
        view
    }

    fn game_settings_dialog(&self) -> Option<Entity<GameSettingsDialog>> {
        self.dialog.clone()?.downcast::<GameSettingsDialog>().ok()
    }

    /// Tells the Mods section whether its game is running.
    pub(super) fn sync_mods_running(&self, cx: &mut Context<Self>) {
        if let Some(settings) = self.game_settings_dialog() {
            let running = self.playing.contains_key(settings.read(cx).app_name());
            settings.update(cx, |settings, cx| settings.set_running(running, cx));
        }
    }

    fn on_mods_event(&mut self, ev: &ModsEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            // The Focus panel's "Mods" row shows the selected game's counts.
            ModsEvent::Changed { game_key } if self.selected.as_deref() == Some(game_key.as_str()) => cx.notify(),
            ModsEvent::Changed { .. } => {}
            ModsEvent::SteamOptionsChanged { game_key } => {
                if let Some(settings) = self.game_settings_dialog().filter(|view| view.read(cx).game_key() == game_key) {
                    settings.update(cx, |settings, cx| settings.refresh_steam_options(cx));
                }
            }
            ModsEvent::Fomod | ModsEvent::PickGame => self.show_pending_mod_prompt(window, cx),
            ModsEvent::OpenManager { game_key } => {
                if self.mod_prompt_open() {
                    self.mods.pending_manager = Some(game_key.clone());
                } else {
                    self.show_linked_mods(game_key, window, cx);
                }
            }
            ModsEvent::Notice { game_key, message, error } => {
                let manager_open = self.game_settings_dialog().is_some_and(|d| {
                    let settings = d.read(cx);
                    settings.game_key() == game_key && settings.showing_mods(cx)
                });
                self.show_toast(message.clone(), *error, cx);
                if !error && !manager_open {
                    self.toast_action = Some(ToastAction::OpenMods(game_key.clone()));
                }
            }
            ModsEvent::Jobs | ModsEvent::Account => {}
        }
    }

    fn show_linked_mods(&mut self, game_key: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.select(game_key.to_string().into(), true);
        self.reveal_selected();
        self.open_mods(game_key, window, cx);
    }

    fn mod_prompt_open(&self) -> bool {
        self.mods.nested_sub.is_some()
            && self.dialog.as_ref().is_none_or(|dialog| {
                dialog.clone().downcast::<ModInstallerDialog>().is_ok() || dialog.clone().downcast::<ModLinkGameDialog>().is_ok()
            })
    }

    fn show_pending_mod_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.mod_prompt_open() {
            return;
        }
        let service = mods::service(cx);
        let service = service.read(cx);
        if let (Some(req), Some(ctx)) = (service.fomod().cloned(), self.dialog_ctx()) {
            self.open_installer_request(req, ctx, window, cx);
        } else if let Some(req) = service.link_request().cloned() {
            self.open_link_picker(req, window, cx);
        }
    }

    fn open_installer_request(
        &mut self,
        req: mods::FomodRequest,
        ctx: crate::dialogs::DialogCtx,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.mods.reopen = self.game_settings_dialog();
        let view = cx.new(|cx| ModInstallerDialog::new(ctx, req, cx));
        self.resume_after_mod_prompt(&view, window, cx);
        self.open_dialog(view, cx);
    }

    fn open_link_picker(&mut self, req: LinkRequest, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ctx) = self.dialog_ctx() else { return };
        self.mods.reopen = self.game_settings_dialog();
        let view = cx.new(|cx| ModLinkGameDialog::new(ctx, req, window, cx));
        self.resume_after_mod_prompt(&view, window, cx);
        self.open_dialog(view, cx);
    }

    fn resume_after_mod_prompt<V: 'static + EventEmitter<DialogEvent>>(
        &mut self,
        view: &Entity<V>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.mods.nested_sub = Some(cx.subscribe_in(view, window, |_, _, ev: &DialogEvent, window, cx| {
            if !matches!(ev, DialogEvent::Close | DialogEvent::ChangedAndClose) {
                return;
            }
            // The prompt closes through the usual dialog handler. A queued
            // prompt may already be ready but must wait until that handler runs.
            cx.defer_in(window, move |this, window, cx| {
                this.mods.nested_sub = None;
                if let Some(settings) = this.mods.reopen.take() {
                    this.open_dialog(settings, cx);
                    this.sync_mods_running(cx);
                }
                if let Some(key) = this.mods.pending_manager.take() {
                    this.show_linked_mods(&key, window, cx);
                }
                this.show_pending_mod_prompt(window, cx);
            });
        }));
    }

    /// `HERONITE_DEBUG_DIALOG=mods:<game key>[:<tab>]`, `mod-installer[:<steps>]`
    /// (the installer folder in `HERONITE_DEBUG_FOMOD`) and `mod-link`.
    pub(super) fn mods_debug_dialog(&mut self, which: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some(rest) = which.strip_prefix("mods:") {
            let (key, tab) = match rest.rsplit_once(':') {
                Some((k, t)) if Tab::parse(t).is_some() => (k, Tab::parse(t)),
                _ => (rest, None),
            };
            self.open_mods_tab(key, tab, window, cx);
            return true;
        }
        if let Some(rest) = which.strip_prefix("mod-installer") {
            let Some(dir) = crate::env::value("HERONITE_DEBUG_FOMOD") else {
                log::warn!("mod-installer: set HERONITE_DEBUG_FOMOD to a folder holding fomod/ModuleConfig.xml");
                return true;
            };
            match (mod_installer::debug_request(std::path::Path::new(&dir)), self.dialog_ctx()) {
                (Ok(req), Some(ctx)) => {
                    // `mod-installer:3` shows the third step.
                    let steps = rest.trim_start_matches(':').parse::<usize>().unwrap_or(1).saturating_sub(1);
                    for _ in 0..steps {
                        if let Ok(mut w) = req.wizard.lock() {
                            w.next();
                        }
                    }
                    self.open_installer_request(req, ctx, window, cx);
                }
                (Err(e), _) => log::warn!("mod-installer: {e}"),
                _ => {}
            }
            return true;
        }
        if which == "mod-link" {
            let candidates = self
                .lib
                .as_ref()
                .map(|l| l.games.iter().filter(|g| g.installed).take(2).map(|g| g.key.clone()).collect())
                .unwrap_or_default();
            let req = LinkRequest { id: 0, site_game: Some("Skyrim Special Edition".into()), candidates };
            self.open_link_picker(req, window, cx);
            return true;
        }
        false
    }
}
