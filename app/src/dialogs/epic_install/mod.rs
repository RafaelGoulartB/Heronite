mod console;
mod render;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::store_folders;
use heronite_data::{AppPaths, DataPaths};
use heronite_epic::cmd::Legendary;
use heronite_epic::info::{self, InstallInfo, Sdl};
use heronite_epic::third_party::{self, Provider};
use heronite_epic::util::file_size;
use heronite_i18n::tr;
use serde_json::Value;

use super::install_form::{DlcPick, InstallForm, InstallView};
use super::{text_of, DialogEvent};
use crate::console::list;
use crate::services::{self, downloads::InstallRequest};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Install,
    Import,
}

pub struct EpicInstallDialog {
    form: InstallForm,
    game: Value,
    third_party: Option<Result<Provider, String>>,
    platform: String,
    info: Option<InstallInfo>,
    sdl: Vec<(Sdl, bool)>,
}

impl EventEmitter<DialogEvent> for EpicInstallDialog {}

impl EpicInstallDialog {
    pub fn new(data_paths: DataPaths, _app: AppPaths, game: Value, mode: Mode, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let third_party = third_party::managed_by(&game);
        // legendary can neither download nor import these games.
        let importing = mode == Mode::Import && third_party.is_none();
        let form = InstallForm::new(data_paths, &game, store_folders::EPIC, &Default::default(), importing, window, cx);
        let mut this = Self { form, game, third_party, platform: "Windows".into(), info: None, sdl: Vec::new() };
        if this.third_party.is_some() {
            this.load_wine(cx);
            return this;
        }
        // A warm cache (6 hours) shows the sizes at once.
        let cached = heronite_epic::cache_store::CacheStore::install_info(&this.form.data_paths)
            .get(&this.form.app_name)
            .filter(|c| c.get("manifest").is_some_and(|m| !m.is_null()));
        match cached {
            Some(c) => this.apply_info(InstallInfo(c)),
            None => this.load_info(cx),
        }
        this.load_sdl(cx);
        this.load_wine(cx);
        this.form.check_space_now(cx);
        this
    }

    fn apply_info(&mut self, i: InstallInfo) {
        log::info!("install info of {}: download {} disk {}", self.form.app_name, i.download_size(), i.disk_size());
        // Like Heroic: every owned DLC starts selected.
        self.form.dlcs = i.owned_dlc().into_iter().map(|d| DlcPick { id: d.app_name, title: d.title, on: true }).collect();
        self.info = Some(i);
        self.form.info_error = None;
    }

    fn load_info(&mut self, cx: &mut Context<Self>) {
        let (data_paths, app, platform) = (self.form.data_paths.clone(), self.form.app_name.clone(), self.platform.clone());
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    let lg = Legendary::locate(&data_paths)?;
                    info::install_info(&data_paths, &lg, &app, &platform)
                })
                .await;
            this.update(cx, |this, cx| {
                match res {
                    Ok(i) => this.apply_info(i),
                    Err(err) => this.form.info_error = Some(format!("{err:#}")),
                }
                this.check_space(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Selective downloads come from a web API: they must not hold the sizes back.
    fn load_sdl(&mut self, cx: &mut Context<Self>) {
        let (data_paths, app) = (self.form.data_paths.clone(), self.form.app_name.clone());
        cx.spawn(async move |this, cx| {
            let sdl = cx.background_spawn(async move { info::game_sdl(&data_paths, &app) }).await;
            this.update(cx, |this, cx| {
                this.sdl = sdl.into_iter().map(|s| (s, false)).collect();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn not_enough(&self) -> bool {
        self.third_party.is_none() && self.sizes().is_some_and(|(_, disk)| self.form.free_after_queue().is_some_and(|free| free < disk))
    }

    fn selected_tags(&self) -> Vec<String> {
        self.sdl.iter().filter(|(s, on)| s.required || *on).flat_map(|(s, _)| s.tags.iter().cloned()).filter(|t| !t.is_empty()).collect()
    }

    fn install_third_party(&mut self, cx: &mut Context<Self>) {
        let (wine_prefix, wine_version) = self.wine_selection(cx);
        let req = InstallRequest {
            game_info: self.game.clone(),
            path: "thirdParty".into(),
            platform: self.platform.clone(),
            sdl_tags: Vec::new(),
            dlcs: Vec::new(),
            language: String::new(),
            size: None,
            wine_prefix,
            wine_version,
            ignore_free_space: false,
            build: None,
            upload: None,
        };
        services::downloads(cx).update(cx, |s, cx| s.queue_install(req, cx));
        cx.emit(DialogEvent::Close);
    }

    fn third_party_notice(&self) -> Option<(String, String)> {
        Some(match self.third_party.as_ref()? {
            Ok(p) if !self.wine_applies() => (
                tr!("This game is managed by a third-party application: \"{store}\"", store = p.label()),
                tr!(
                    "Play opens the game in {store}, which installs and runs it: sign in to {store} there. When {store} is not on this PC, its installer is downloaded and runs the first time you play.",
                    store = p.label()
                ),
            ),
            Ok(p) => (
                tr!("This game is managed by a third-party application: \"{store}\"", store = p.label()),
                tr!(
                    "Install downloads the {store} installer. The first time you play, it runs in the game's Wine prefix: sign in to {store} there to install and play the game.",
                    store = p.label()
                ),
            ),
            Err(name) => (tr!("This game is managed by \"{name}\", which is not supported.", name), String::new()),
        })
    }
}

impl InstallView for EpicInstallDialog {
    const ID: &'static str = "epic";

    fn form(&self) -> &InstallForm {
        &self.form
    }

    fn form_mut(&mut self) -> &mut InstallForm {
        &mut self.form
    }

    fn store_name(&self) -> String {
        "EPIC GAMES".into()
    }

    fn sizes(&self) -> Option<(f64, f64)> {
        let i = self.info.as_ref()?;
        let (mut download, mut disk) = (0., 0.);
        for tag in self.selected_tags() {
            let sizes = i.tag_sizes(&tag);
            download += sizes.0;
            disk += sizes.1;
        }
        Some((i.download_size() + download, i.disk_size() + disk))
    }

    fn wine_applies(&self) -> bool {
        cfg!(target_os = "linux") && self.platform == "Windows"
    }

    fn can_import(&self) -> bool {
        self.third_party.is_none()
    }

    fn can_install(&self, cx: &App) -> bool {
        match &self.third_party {
            Some(tp) => tp.is_ok(),
            None => self.info.is_some() && !text_of(&self.form.path, cx).is_empty(),
        }
    }

    fn install_label(&self) -> &'static str {
        if self.not_enough() {
            tr!("Force install")
        } else {
            tr!("Install")
        }
    }

    fn install(&mut self, cx: &mut Context<Self>) {
        if !self.can_install(cx) {
            return;
        }
        if self.third_party.is_some() {
            return self.install_third_party(cx);
        }
        let path = text_of(&self.form.path, cx);
        let (wine_prefix, wine_version) = self.wine_selection(cx);
        let req = InstallRequest {
            game_info: self.game.clone(),
            path,
            platform: self.platform.clone(),
            sdl_tags: self.selected_tags(),
            dlcs: self.form.selected_dlcs(),
            language: String::new(),
            size: Some(file_size(self.sizes().map_or(0., |s| s.0))),
            wine_prefix,
            wine_version,
            ignore_free_space: self.not_enough(),
            build: None,
            upload: None,
        };
        services::downloads(cx).update(cx, |s, cx| s.queue_install(req, cx));
        cx.emit(DialogEvent::Close);
    }

    fn import(&mut self, cx: &mut Context<Self>) {
        let folder = text_of(&self.form.import_path, cx);
        if folder.is_empty() {
            return;
        }
        let (wine_prefix, wine_version) = self.wine_selection(cx);
        let (app, platform) = (self.form.app_name.clone(), self.platform.clone());
        services::downloads(cx).update(cx, |s, cx| s.import_game(&app, &folder, &platform, wine_prefix, wine_version, cx));
        cx.emit(DialogEvent::Close);
    }

    fn toggle_mode(&mut self, cx: &mut Context<Self>) {
        self.form.importing = !self.form.importing;
        cx.notify();
    }

    fn install_rows(&self, rows: &mut Vec<list::Row>, cx: &App) {
        self.console_install_rows(rows, cx);
    }

    fn row_changed(&mut self, id: &str, value: list::Value, _cx: &mut Context<Self>) {
        self.console_row_changed(id, value);
    }
}
