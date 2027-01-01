//! Handoff to the launcher the user chose for a store. The existing queue
//! keeps ownership of downloads that were already in it when the choice changed.

use gpui_kit::*;
use heronite_data::{game_config, models::GameInfo};
use heronite_epic::queue::ElementKind;
use heronite_i18n::tr;
use heronite_launch::epic_launcher;
use heronite_launch::settings::GlobalSettings;
use heronite_launch::store_launcher::StoreLauncher;
use serde_json::Value;

use super::{DataPaths, Downloads};

/// The launchers chosen in place of Heronite's tools.
pub(super) fn chosen(paths: &DataPaths) -> Vec<StoreLauncher> {
    let settings = GlobalSettings::load(paths);
    StoreLauncher::ALL.into_iter().filter(|l| l.selected(&settings)).collect()
}

/// A previously opened install dialog or a history entry may outlive a
/// change of launcher. DLC installs use the base game's existing folder.
fn transfer_uri(launcher: StoreLauncher, managed: bool, kind: ElementKind, info: &Value) -> Option<String> {
    // An old history entry may not read as a whole game: its id is enough for a link.
    let by_id = || GameInfo { app_name: info["app_name"].as_str().unwrap_or_default().to_string(), ..Default::default() };
    let game = || serde_json::from_value::<GameInfo>(info.clone()).unwrap_or_else(|_| by_id());
    if kind == ElementKind::Update || info["is_installed"] == true || info["install"]["is_dlc"] == true {
        return managed.then(|| launcher.manage_uri(&game()));
    }
    Some(launcher.install_uri(&game()))
}

impl Downloads {
    pub fn uses_launcher(&self, launcher: StoreLauncher) -> bool {
        self.launchers.contains(&launcher)
    }

    /// The chosen launcher, when this install of the game is one of its own.
    pub fn launcher_of(&self, runner: &str, app: &str) -> Option<StoreLauncher> {
        StoreLauncher::of(runner).filter(|l| self.uses_launcher(*l)).filter(|l| match l {
            StoreLauncher::Epic => self.game_flags(app).epic_install.is_some(),
            StoreLauncher::Galaxy => self.gog.from_launcher.contains(app),
            StoreLauncher::Amazon => self.amazon.from_launcher.contains(app),
            StoreLauncher::Itch => self.itch.from_launcher.contains(app),
        })
    }

    pub fn set_launcher(&mut self, launcher: StoreLauncher, on: bool, cx: &mut Context<Self>) -> anyhow::Result<()> {
        let home = heronite_epic::ops::home();
        game_config::set_global_setting(&self.data_paths, &home, launcher.key(), on.into())?;
        self.launchers.retain(|l| *l != launcher);
        if on {
            self.launchers.push(launcher);
        }
        match launcher {
            StoreLauncher::Epic => {
                self.launcher_recheck = Default::default();
                if on {
                    self.epic_reload_local(cx);
                }
            }
            _ if !on => {}
            StoreLauncher::Galaxy => self.recheck_gog_galaxy(cx),
            StoreLauncher::Amazon => {
                self.amazon_app_seen = None;
                self.recheck_amazon_app(cx);
            }
            StoreLauncher::Itch => {
                self.itch_app_seen = None;
                self.recheck_itch_app(cx);
            }
        }
        cx.notify();
        Ok(())
    }

    /// What a launcher installed or removed happened outside Heronite's download queue.
    pub fn recheck_launchers(&mut self, cx: &mut Context<Self>) {
        self.recheck_epic_launcher(cx);
        if self.uses_launcher(StoreLauncher::Galaxy) {
            self.recheck_gog_galaxy(cx);
        }
        if self.uses_launcher(StoreLauncher::Amazon) {
            self.recheck_amazon_app(cx);
        }
        if self.uses_launcher(StoreLauncher::Itch) {
            self.recheck_itch_app(cx);
        }
    }

    pub(super) fn redirect_transfer(&self, app: &str, runner: &str, kind: ElementKind, info: &Value, cx: &mut Context<Self>) -> bool {
        let runner = if runner.is_empty() { info["runner"].as_str().unwrap_or("legendary") } else { runner };
        let Some(launcher) = StoreLauncher::of(runner).filter(|l| self.uses_launcher(*l)) else { return false };
        let Some(uri) = transfer_uri(launcher, self.launcher_of(runner, app).is_some(), kind, info) else { return false };
        self.open_launcher(launcher, uri, cx);
        true
    }

    pub fn open_launcher(&self, launcher: StoreLauncher, uri: String, cx: &mut Context<Self>) {
        self.open_launcher_at(launcher, move || uri, cx);
    }

    /// Opens `uri` only while the launcher that gets it has this copy of `game`, else its library.
    pub fn open_launcher_for(&self, launcher: StoreLauncher, game: &GameInfo, uri: String, cx: &mut Context<Self>) {
        let game = game.clone();
        let has_it = move || launcher != StoreLauncher::Epic || epic_launcher::registration(&game).is_some();
        self.open_launcher_at(launcher, move || if has_it() { uri } else { epic_launcher::LIBRARY.into() }, cx);
    }

    /// `uri` is asked in the background, once it is known which launcher opens it.
    pub(super) fn open_launcher_at(&self, launcher: StoreLauncher, uri: impl FnOnce() -> String + Send + 'static, cx: &mut Context<Self>) {
        // EGLv2 removes its own games with Legendary chosen too.
        let chosen = self.uses_launcher(launcher);
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    if !launcher.available() {
                        return Err(if chosen { launcher.missing_or_choose() } else { launcher.missing() });
                    }
                    launcher.open(&uri()).map_err(|e| tr!("Could not open {client}: {error}", client = launcher.name(), error = e))
                })
                .await;
            if let Err(why) = result {
                this.update(cx, |this, cx| this.toast(cx, why, true)).ok();
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{transfer_uri as uri, ElementKind, StoreLauncher};
    use serde_json::json;

    #[test]
    fn pending_install_dialogs_and_retry_follow_the_current_launcher() {
        let (epic, galaxy, itch) = (StoreLauncher::Epic, StoreLauncher::Galaxy, StoreLauncher::Itch);
        let game = |app: &str| json!({"app_name": app, "is_installed": false});
        let install = uri(epic, false, ElementKind::Install, &game("Fortnite"));
        assert_eq!(install.as_deref(), Some("com.epicgames.launcher://apps/Fortnite?action=installer"));
        let install = uri(galaxy, false, ElementKind::Install, &game("42"));
        assert_eq!(install.as_deref(), Some("goggalaxy://installationscreen/42"));
        assert_eq!(uri(itch, false, ElementKind::Install, &game("42")).as_deref(), Some("itch://install?game_id=42"));
        let amazon = uri(StoreLauncher::Amazon, false, ElementKind::Install, &game("amzn1.p"));
        assert_eq!(amazon.as_deref(), Some("amazon-games://install/amzn1.p"));
        // Only the launcher's own copies are updated there.
        assert_eq!(uri(itch, true, ElementKind::Update, &game("42")).as_deref(), Some("itch://games/42"));
        assert_eq!(uri(epic, true, ElementKind::Update, &game("Fortnite")).as_deref(), Some("com.epicgames.launcher://library"));
        assert_eq!(uri(galaxy, true, ElementKind::Update, &game("42")).as_deref(), Some("goggalaxy://openGameView/42"));
        for launcher in StoreLauncher::ALL {
            assert_eq!(uri(launcher, false, ElementKind::Update, &game("42")), None);
            assert_eq!(uri(launcher, false, ElementKind::Install, &json!({"is_installed": true, "app_name": "42"})), None);
        }
    }
}
