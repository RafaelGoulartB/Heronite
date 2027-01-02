//! `launch.install`, `launch.uninstall` and `app.removeGame`: an extension
//! starts what Install on a game's page, and Uninstall and Remove from
//! Collection in its menu, start, and the user decides in Heronite's own
//! dialogs. The broker already checked the permission, the user's action and
//! that the extension may see the game; the answers here are for the
//! extension's author.

use gpui_kit::*;
use heronite_data::collection::Game;
use heronite_data::CollectionGame;
use heronite_i18n::tr;

use super::CollectionView;
use crate::dialogs::epic_confirm::{Confirm, EpicConfirmDialog};
use crate::ui::hui::ext_display_name;

/// Why Install cannot start for a game titled `title`: it is installed, or
/// it starts or runs now (its main button is Stop then, never Install).
fn install_refusal(title: &str, installed: bool, busy: bool) -> Option<String> {
    if installed {
        Some(format!("{title} is already installed"))
    } else if busy {
        Some(format!("{title} is starting or running"))
    } else {
        None
    }
}

/// Why Uninstall cannot open for a game titled `title`: it is not
/// installed, or its menu has no Uninstall (`offered`).
fn uninstall_refusal(title: &str, installed: bool, offered: bool) -> Option<String> {
    if !installed {
        Some(format!("{title} is not installed"))
    } else if !offered {
        Some(format!("{title} has no Uninstall in Heronite"))
    } else {
        None
    }
}

/// Why "Remove from Collection" cannot open for a game titled `title`: it
/// comes from a store account (`removable` is false), or it runs now. The
/// reasons the dialog itself gives for the games of a selection it leaves.
fn remove_refusal(title: &str, removable: bool, running: bool) -> Option<String> {
    if !removable {
        Some(format!("{title} comes from a store account: games from a store account cannot be removed from the Collection"))
    } else if running {
        Some(format!("{title} is running: running games cannot be removed from the Collection"))
    } else {
        None
    }
}

impl CollectionView {
    /// The game `key` as the Collection has it: a hidden game is not there
    /// while "Show hidden games" is off.
    fn game_for_ext(&self, key: &str) -> Result<Game, String> {
        self.lib
            .as_ref()
            .and_then(|l| l.get(key))
            .cloned()
            .ok_or_else(|| format!("the Collection does not show game {key} now (a hidden game, while hidden games are not shown)"))
    }

    /// `launch.install` of `ext_id`: what Install on the game's page does for
    /// this very game (not another copy of it): its store's install dialog,
    /// the manual install, its client or store page, or the message that it
    /// cannot be installed. PC games have their own confirmation. A ROM
    /// download, which Install queues at once, is first confirmed here.
    pub(super) fn install_for_ext(&mut self, ext_id: &str, key: &str, window: &mut Window, cx: &mut Context<Self>) -> Result<(), String> {
        let game = self.game_for_ext(key)?;
        let busy = self.playing.contains_key(&game.app_name) || self.preparing.contains_key(&game.app_name);
        if let Some(why) = install_refusal(&game.title, game.installed, busy) {
            return Err(why);
        }
        if self.open_pc_install(&game, Some(ext_id), window, cx) {
            return Ok(());
        }
        if crate::services::extensions::has_download_plan(&game) {
            self.confirm_download_for_ext(ext_id, &game, window, cx);
            return Ok(());
        }
        self.install_or_play_on(&game, window, cx);
        Ok(())
    }

    /// `launch.uninstall`: the Uninstall of the game's menu, whose own
    /// confirmation (and its options) the user confirms or cancels.
    pub(super) fn uninstall_for_ext(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> Result<(), String> {
        let game = self.game_for_ext(key)?;
        let action = if game.installed { self.uninstall_action(&game, cx) } else { None };
        if let Some(why) = uninstall_refusal(&game.title, game.installed, action.is_some()) {
            return Err(why);
        }
        if let Some(action) = action {
            self.run_game_action(key, &action, window, cx);
        }
        Ok(())
    }

    /// `app.removeGame`: the "Remove from Collection" of the game's menu,
    /// which the user confirms or cancels.
    pub(super) fn remove_for_ext(&mut self, key: &str, cx: &mut Context<Self>) -> Result<(), String> {
        let game = self.game_for_ext(key)?;
        let running = self.playing.contains_key(&game.app_name);
        if let Some(why) = remove_refusal(&game.title, game.runner == "sideload", running) {
            return Err(why);
        }
        self.open_remove_game(key, cx);
        Ok(())
    }

    /// Install of a store extension's game with a download plan queues it
    /// with no question: asked for by an extension, the user confirms it
    /// first, in a dialog that names the game and the extension.
    fn confirm_download_for_ext(&mut self, ext_id: &str, game: &CollectionGame, window: &mut Window, cx: &mut Context<Self>) {
        let mut spec = Confirm::new(
            "ext-download",
            tr!("Install"),
            tr!(
                "{extension} asks to download \"{title}\". It goes in the download queue.",
                extension = ext_display_name(ext_id),
                title = game.title
            ),
        );
        spec.confirm = Some(tr!("Download").into());
        let key = game.key.clone();
        let weak = cx.entity().downgrade();
        let view = cx.new(|cx| {
            EpicConfirmDialog::new(
                spec,
                move |_, cx| {
                    let key = key.clone();
                    weak.update(cx, |this, cx| {
                        // Installed, or queued, meanwhile: the queue says so itself.
                        if let Some(game) = this.lib.as_ref().and_then(|l| l.get(&key)).filter(|g| !g.installed).cloned() {
                            this.primary_action_on(&game, cx);
                        }
                    })
                    .ok();
                },
                window,
                cx,
            )
        });
        self.open_dialog(view, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::{install_refusal, remove_refusal, uninstall_refusal};

    #[test]
    fn install_is_refused_for_a_game_installed_or_running() {
        assert_eq!(install_refusal("Hades", true, false).as_deref(), Some("Hades is already installed"));
        assert_eq!(install_refusal("Hades", false, true).as_deref(), Some("Hades is starting or running"));
        assert_eq!(install_refusal("Hades", false, false), None);
    }

    #[test]
    fn uninstall_is_refused_for_a_game_not_installed_or_without_uninstall() {
        assert_eq!(uninstall_refusal("Hades", false, false).as_deref(), Some("Hades is not installed"));
        assert_eq!(uninstall_refusal("Hades", true, false).as_deref(), Some("Hades has no Uninstall in Heronite"));
        assert_eq!(uninstall_refusal("Hades", true, true), None);
    }

    #[test]
    fn remove_is_refused_for_a_store_account_s_game_or_a_running_one() {
        assert_eq!(
            remove_refusal("Hades", false, false).as_deref(),
            Some("Hades comes from a store account: games from a store account cannot be removed from the Collection")
        );
        assert_eq!(
            remove_refusal("Celeste", true, true).as_deref(),
            Some("Celeste is running: running games cannot be removed from the Collection")
        );
        assert_eq!(remove_refusal("Celeste", true, false), None);
    }
}
