//! Handoff to the launcher the user chose for a store. The existing queue
//! keeps ownership of downloads that were already in it when the choice changed.

use std::path::Path;

use gpui_kit::*;
use heronite_data::{game_config, models::GameInfo};
use heronite_epic::queue::{DmElement, ElementKind, InstallParams};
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

/// Whether `launcher` has a game in `folder` or inside it; `None`: it cannot tell.
fn owns_folder(launcher: StoreLauncher, paths: &DataPaths, folder: &Path) -> Option<bool> {
    let folder = folder.to_string_lossy();
    match launcher {
        StoreLauncher::Epic => epic_launcher::owns_folder(&folder),
        StoreLauncher::Galaxy => Some(heronite_gog::galaxy::owns_folder(&folder)),
        StoreLauncher::Amazon => heronite_amazon::amazon_app::owns_folder(paths, &folder),
        StoreLauncher::Itch => heronite_itch::itch_app::owns_folder(&folder),
    }
}

/// Whether deleting `folder` could take a game of a chosen launcher with it.
pub(super) fn holds_a_launchers_game(paths: &DataPaths, folder: &Path) -> bool {
    chosen(paths).into_iter().any(|launcher| owns_folder(launcher, paths, folder) != Some(false))
}

/// Whether the launcher installed the game of a download that was still waiting here.
fn has_installed(launcher: StoreLauncher, params: &InstallParams) -> bool {
    let app = params.app_name.as_str();
    match launcher {
        StoreLauncher::Epic => epic_launcher::has_installed(app),
        StoreLauncher::Galaxy => heronite_gog::galaxy::has_installed(app),
        StoreLauncher::Amazon => heronite_amazon::amazon_app::has_installed(app),
        StoreLauncher::Itch => heronite_itch::itch_app::has_installed(app, params.upload),
    }
}

/// The chosen launcher, when the copy a queued download is for, or its folder, is one of its own by now.
pub(super) fn owner_of_download(paths: &DataPaths, el: &DmElement) -> Option<StoreLauncher> {
    let app = el.params.app_name.as_str();
    let own = StoreLauncher::of(&el.params.runner);
    let settings = GlobalSettings::load(paths);
    if el.kind == ElementKind::Install {
        let chosen = chosen(paths);
        if let Some(own) = own.filter(|l| chosen.contains(l) && has_installed(*l, &el.params)) {
            return Some(own);
        }
        // A folder that is not there yet is nobody's. A list that cannot be read only stops its own store's.
        let target = match el.partial_folder() {
            Some((path, folder)) => Path::new(path.trim_matches('\'')).join(folder),
            // An Epic DLC goes into its game's folder.
            None if el.params.is_dlc() => heronite_epic::launch_options::base_game_folder(paths, app)?.into(),
            None => return None,
        };
        let owns = |l: &StoreLauncher| owns_folder(*l, paths, &target).unwrap_or(own == Some(*l));
        return if target.is_dir() { chosen.into_iter().find(owns) } else { None };
    }
    let launcher = own?;
    let owns = || match launcher {
        // Where legendary would write now: the launcher may have moved the game since. A DLC is not in
        // the launcher's list, but its game's folder is.
        StoreLauncher::Epic => {
            let installed = heronite_epic::library::installed_games(paths);
            let folder = installed.get(app).and_then(|entry| entry["install_path"].as_str());
            folder.is_some_and(|folder| epic_launcher::owns_folder(folder) == Some(true))
        }
        // gogdl's and nile's updates look at it themselves.
        StoreLauncher::Galaxy | StoreLauncher::Amazon => false,
        StoreLauncher::Itch => heronite_itch::library::of_the_app(paths).iter().any(|a| a == app),
    };
    (launcher.selected(&settings) && owns()).then_some(launcher)
}

/// A previously opened install dialog or a history entry may outlive a
/// change of launcher. DLC installs use the base game's existing folder; `upload`, one more file of an
/// itch.io game, gets its own.
fn transfer_uri(launcher: StoreLauncher, managed: bool, kind: ElementKind, info: &Value, upload: Option<i64>) -> Option<String> {
    // An old history entry may not read as a whole game: its id is enough for a link.
    let by_id = || GameInfo { app_name: info["app_name"].as_str().unwrap_or_default().to_string(), ..Default::default() };
    let game = || serde_json::from_value::<GameInfo>(info.clone()).unwrap_or_else(|_| by_id());
    let here = (info["is_installed"] == true && upload.is_none()) || info["install"]["is_dlc"] == true;
    if kind == ElementKind::Update || here {
        return managed.then(|| launcher.manage_uri(&game()));
    }
    Some(launcher.install_uri(&game(), upload))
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
                self.itch_app_seen = Default::default();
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

    pub(super) fn redirect_transfer(&self, kind: ElementKind, params: &InstallParams, cx: &mut Context<Self>) -> bool {
        let (app, info) = (params.app_name.as_str(), &params.game_info);
        let runner = if !params.runner.is_empty() { &params.runner } else { info["runner"].as_str().unwrap_or("legendary") };
        let Some(launcher) = StoreLauncher::of(runner).filter(|l| self.uses_launcher(*l)) else { return false };
        let Some(uri) = transfer_uri(launcher, self.launcher_of(runner, app).is_some(), kind, info, params.upload) else { return false };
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
    use super::{owner_of_download, transfer_uri, DataPaths, DmElement, ElementKind, InstallParams, StoreLauncher};
    use heronite_data::{game_config, json_store};
    use serde_json::{json, Value};

    fn uri(launcher: StoreLauncher, managed: bool, kind: ElementKind, info: &Value) -> Option<String> {
        transfer_uri(launcher, managed, kind, info, None)
    }

    #[test]
    fn an_update_queued_before_the_choice_does_not_touch_the_launchers_files() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let element =
            |kind, app: &str| DmElement::new(kind, InstallParams { runner: "itch".into(), app_name: app.into(), ..Default::default() });
        let game = |app: &str, install: Value| json!({"runner": "itch", "app_name": app, "is_installed": true, "install": install});
        let games = [game("1", json!({"itchApp": {"alone": true}})), game("2", json!({}))];
        json_store::write(&paths.itch_library(), &json!({"library": games})).unwrap();
        assert_eq!(owner_of_download(&paths, &element(ElementKind::Update, "1")), None, "butler is the default");
        game_config::set_global_setting(&paths, "", StoreLauncher::Itch.key(), true.into()).unwrap();
        assert_eq!(owner_of_download(&paths, &element(ElementKind::Update, "1")), Some(StoreLauncher::Itch));
        assert_eq!(owner_of_download(&paths, &element(ElementKind::Update, "2")), None, "butler installed it");
        assert_eq!(owner_of_download(&paths, &element(ElementKind::Install, "1")), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn an_install_into_a_folder_no_launcher_has_goes_on_with_one_chosen() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let base = dir.path().to_string_lossy().into_owned();
        let info = json!({"app_name": "a", "title": "A", "folder_name": "A"});
        let params = InstallParams { runner: "legendary".into(), app_name: "a".into(), path: base, game_info: info, ..Default::default() };
        let element = DmElement::new(ElementKind::Install, params);
        assert_eq!(element.partial_folder().unwrap().1, "A");
        assert_eq!(owner_of_download(&paths, &element), None, "nobody else has it");
        game_config::set_global_setting(&paths, "", StoreLauncher::Epic.key(), true.into()).unwrap();
        assert_eq!(owner_of_download(&paths, &element), None, "Epic's launcher has no game there");
    }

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
        let installed = json!({"is_installed": true, "app_name": "42"});
        let another_file = transfer_uri(itch, false, ElementKind::Install, &installed, Some(7));
        assert_eq!(another_file.as_deref(), Some("itch://install?game_id=42&upload_id=7"), "a new download, next to butler's copy");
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
