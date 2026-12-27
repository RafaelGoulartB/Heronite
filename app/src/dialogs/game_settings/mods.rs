use gpui_kit::prelude::*;
use gpui_kit::*;

use super::{GameSettingsDialog, Tab, View};
use crate::dialogs::mods::{ModsPanel, ModsPanelEvent, Tab as ModsTab};

impl GameSettingsDialog {
    pub fn game_key(&self) -> &str {
        &self.game.key
    }

    pub fn app_name(&self) -> &str {
        &self.game.app_name
    }

    pub fn set_running(&mut self, running: bool, cx: &mut Context<Self>) {
        self.running = running;
        if let Some(mods) = &self.mods {
            mods.update(cx, |mods, cx| mods.set_running(running, cx));
        }
    }

    pub fn showing_mods(&self, cx: &App) -> bool {
        self.tab == Tab::Mods && self.view(cx) == View::Section
    }

    pub(crate) fn refresh_steam_options(&self, cx: &mut Context<Self>) {
        if let Some(panel) = &self.panel {
            panel.update(cx, |panel, cx| panel.refresh_steam_options(cx));
        }
    }

    pub fn open_mods(&mut self, tab: Option<ModsTab>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.showing_mods(cx) {
            self.show(Tab::Mods, window, cx);
        }
        if let (Some(mods), Some(tab)) = (&self.mods, tab) {
            mods.update(cx, |mods, cx| mods.show_tab(tab, cx));
        }
    }

    pub(super) fn offers_mods(&self, cx: &App) -> bool {
        self.mods.is_some() || crate::dialogs::mods::can_manage(&self.game, cx)
    }

    pub(super) fn load_mods(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.mods.is_some() {
            return;
        }
        let game = self.game.clone();
        let mods = cx.new(|cx| ModsPanel::new(self.ctx.clone(), game, ModsTab::Installed, self.running, window, cx));
        cx.observe(&mods, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&mods, |_, _, event: &ModsPanelEvent, cx| cx.emit(event.clone())).detach();
        self.mods = Some(mods);
    }
}
