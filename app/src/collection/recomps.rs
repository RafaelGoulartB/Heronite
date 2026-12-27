use gpui_kit::*;
use heronite_data::collection::Game;
use heronite_data::sideload::RECOMP_SOURCE;
use heronite_i18n::{tr, trn};

use super::{CollectionView, ToastAction};
use crate::pages::Page;
use crate::services::recomps::{self, RecompsEvent};

impl CollectionView {
    /// Hears of the recomps installed and of their new versions.
    pub(super) fn watch_recomps(&mut self, cx: &mut Context<Self>) {
        if !Page::Recomps.available() {
            return;
        }
        let svc = recomps::get(cx);
        cx.subscribe(&svc, |this, _, ev: &RecompsEvent, cx| match ev {
            RecompsEvent::Installed { name, updated } => {
                this.reload(cx);
                let text = match updated {
                    true => tr!("{name} was updated.", name),
                    false => tr!("{name} is in your library.", name),
                };
                this.show_toast(text, false, cx);
            }
            RecompsEvent::Failed { name } => {
                this.show_toast(tr!("The download of {name} failed.", name), true, cx);
                this.toast_action = Some(ToastAction::OpenRecomps);
            }
            RecompsEvent::Imported { names, failed } => {
                this.reload(cx);
                let text = match (failed, names.as_slice()) {
                    (Some((name, error)), _) => tr!("{name} could not be imported: {error}", name, error),
                    (None, [name]) => tr!("{name} is in your library.", name),
                    (None, _) => trn!(names.len(), "{n} recomp is in your library.", "{n} recomps are in your library."),
                };
                this.show_toast(text, failed.is_some(), cx);
            }
            RecompsEvent::Followed => this.reload(cx),
            RecompsEvent::NewVersions(names) => {
                this.show_toast(recomps::new_versions_line(names), false, cx);
                this.toast_action = Some(ToastAction::OpenRecomps);
            }
        })
        .detach();
    }

    /// Downloads the next version of the recomp that is the game `key`.
    pub(super) fn update_recomp(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(game) = self.lib.as_ref().and_then(|l| l.get(key)).cloned() else { return };
        let result = recomps::get(cx).update(cx, |s, cx| s.update(&game.app_name, cx));
        match result {
            Ok(()) => self.show_toast(tr!("Updating {name}\u{2026}", name = game.title), false, cx),
            Err(why) => self.show_toast(why, true, cx),
        }
    }

    /// The page of the recomp `game` was before it was uninstalled, where it can be installed again;
    /// `false` when it was not one.
    pub(super) fn open_recomp(&mut self, game: &Game, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !Page::Recomps.available() || game.meta.as_deref().is_none_or(|m| m.source != RECOMP_SOURCE) {
            return false;
        }
        let Some(record) = heronite_recomp::installed::of_game(&self.data_paths, &game.app_name) else { return false };
        self.navigate_own(Page::Recomps, window, cx);
        self.with_recomps_page(cx, |page, cx| page.open_recomp(record.from.key(), cx));
        true
    }
}
