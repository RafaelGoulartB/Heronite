mod console;
mod render;

use gpui_kit::base::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::game_config;
use heronite_data::{AppPaths, DataPaths};
use heronite_epic::cmd::Legendary;
use heronite_epic::disk;
use heronite_epic::info::{self, ComponentSizes, Dlc, Sdl};
use heronite_epic::third_party::{self, Provider};
use heronite_epic::util::remove_special_characters;
use heronite_i18n::tr;
use heronite_wine::WineInstallation;
use serde_json::Value;

use super::install_sizes::InstallSizes;
use super::{text_of, DialogEvent};
use crate::services::{self, downloads::InstallRequest};
use crate::ui::fields::{new_input, on_commit};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Install,
    Import,
}

pub struct EpicInstallDialog {
    data_paths: DataPaths,
    game: Value,
    app_name: String,
    title: String,
    mode: Mode,
    third_party: Option<Result<Provider, String>>,
    platform: String,
    loaded: bool,
    component_sizes: Option<ComponentSizes>,
    path: Entity<InputState>,
    dlcs: Vec<(Dlc, bool)>,
    sdl: Vec<(Sdl, bool)>,
    sizes: InstallSizes,
    // Wine (Linux, Windows builds).
    wine_list: Vec<WineInstallation>,
    wine_loaded: bool,
    wine_pick: usize,
    wine_open: bool,
    wine_details: bool,
    shared_prefix: bool,
    prefix: Entity<InputState>,
    suggested_prefix: String,
    shared_prefix_path: String,
    default_wine: Option<Value>,
    import_path: Entity<InputState>,
    busy: bool,
    console_list: crate::console::list::ListNav,
    layer: crate::console::Layer,
}

impl EventEmitter<DialogEvent> for EpicInstallDialog {}

impl EpicInstallDialog {
    pub fn new(data_paths: DataPaths, _app: AppPaths, game: Value, mode: Mode, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let app_name = game.get("app_name").and_then(Value::as_str).unwrap_or_default().to_string();
        let title = game.get("title").and_then(Value::as_str).unwrap_or(&app_name).to_string();
        let home = heronite_epic::ops::home();
        let global = game_config::load_global(&data_paths, &home);
        // Epic's own folder, else the default one.
        let default_install = heronite_data::store_folders::install_dir(&global, heronite_data::store_folders::EPIC, &home);
        let prefix_dir = global
            .get("defaultWinePrefixDir")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| game_config::default_wine_prefix_dir(&home));
        let suggested_prefix = format!("{prefix_dir}/{}", remove_special_characters(&title));
        let shared_prefix_path =
            global.get("winePrefix").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| game_config::shared_wine_prefix(&home));
        let default_wine = global.get("wineVersion").filter(|v| v.get("bin").is_some()).cloned();

        let path = new_input(window, cx, &default_install, &default_install);
        on_commit(&path, window, cx, |this: &mut Self, _, _, cx| this.check_space(cx));
        let prefix = new_input(window, cx, &suggested_prefix, "");
        let import_path = new_input(window, cx, "", "");
        let third_party = third_party::managed_by(&game);
        // legendary can neither download nor import these games.
        let mode = if third_party.is_some() { Mode::Install } else { mode };
        let mut this = Self {
            data_paths,
            game,
            app_name,
            title,
            mode,
            third_party,
            platform: "Windows".into(),
            loaded: false,
            component_sizes: None,
            path,
            dlcs: Vec::new(),
            sdl: Vec::new(),
            sizes: InstallSizes::default(),
            wine_list: Vec::new(),
            wine_loaded: false,
            wine_pick: 0,
            wine_open: false,
            wine_details: true,
            shared_prefix: false,
            prefix,
            suggested_prefix,
            shared_prefix_path,
            default_wine,
            import_path,
            busy: false,
            console_list: Default::default(),
            layer: Default::default(),
        };
        if this.third_party.is_some() {
            this.load_wine(cx);
            return this;
        }
        this.load_info(cx);
        this.load_wine(cx);
        let path = text_of(&this.path, cx);
        let queued = services::downloads_started(cx).map(|s| s.read(cx).queued_needs(&this.app_name)).unwrap_or_default();
        this.sizes.space = disk::check(&path);
        this.sizes.reserved = disk::reserved_on(&path, &queued);
        this
    }

    fn linux_windows_game(&self) -> bool {
        cfg!(target_os = "linux") && self.platform == "Windows"
    }

    fn load_info(&mut self, cx: &mut Context<Self>) {
        let (paths, app, platform) = (self.data_paths.clone(), self.app_name.clone(), self.platform.clone());
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    let info = match info::cached_install_info(&paths, &app) {
                        Some(i) => i,
                        None => info::install_info(&paths, &Legendary::locate(&paths)?, &app, &platform)?,
                    };
                    // Keep Install and the space warning pending until the required tags are known.
                    let sdl = if info.has_install_tags() { info::game_sdl(&paths, &app) } else { Ok(Vec::new()) };
                    let (options, sizes) = match sdl {
                        Ok(options) if options.is_empty() => (options, Ok(info.whole_game())),
                        Ok(options) => (
                            options,
                            info.component_sizes(&paths, &app, &platform).map_err(|err| {
                                log::warn!("Could not size components of {app}: {err:#}");
                                tr!("Size unknown").to_string()
                            }),
                        ),
                        // Legendary can still choose the defaults and check free space.
                        Err(_) => (Vec::new(), Err(tr!("Components unavailable. Legendary will use the defaults.").into())),
                    };
                    anyhow::Ok((info.owned_dlc(), options, sizes))
                })
                .await;
            this.update(cx, |this, cx| {
                match res {
                    Ok((dlcs, components, sizes)) => {
                        this.loaded = true;
                        this.dlcs = dlcs.into_iter().map(|d| (d, true)).collect();
                        this.sdl = components.into_iter().map(|s| (s, false)).collect();
                        match sizes {
                            Ok(sizes) => {
                                this.component_sizes = Some(sizes);
                                this.update_sizes();
                            }
                            Err(err) => this.sizes.error = Some(err),
                        }
                    }
                    Err(err) => this.sizes.error = Some(format!("{err:#}")),
                }
                this.check_space(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn update_sizes(&mut self) {
        if let Some(sizes) = &self.component_sizes {
            self.sizes.bytes = Some(sizes.size_for(&info::selected_tags(&self.sdl)));
            self.sizes.estimated_download = sizes.estimated_download;
        }
    }

    fn set_component(&mut self, index: usize, on: bool) {
        if let Some((component, selected)) = self.sdl.get_mut(index) {
            *selected = component.required || on;
            self.update_sizes();
        }
    }

    fn load_wine(&mut self, cx: &mut Context<Self>) {
        if !cfg!(target_os = "linux") {
            return;
        }
        let data_paths = self.data_paths.clone();
        cx.spawn(async move |this, cx| {
            let list = cx.background_spawn(async move { heronite_wine::list_installations(&data_paths) }).await;
            this.update(cx, |this, cx| {
                let default_name = this.default_wine.as_ref().and_then(|w| w.get("name")).and_then(Value::as_str).map(str::to_string);
                this.wine_pick = default_name.and_then(|n| list.iter().position(|w| w.name == n)).unwrap_or(0);
                if list.is_empty() {
                    crate::dialogs::auto_proton(cx, Self::load_wine);
                }
                this.wine_list = list;
                this.wine_loaded = true;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn check_space(&mut self, cx: &mut Context<Self>) {
        let path = text_of(&self.path, cx);
        let queued = services::downloads_started(cx).map(|s| s.read(cx).queued_needs(&self.app_name)).unwrap_or_default();
        cx.spawn(async move |this, cx| {
            let (space, reserved) = cx.background_spawn(async move { (disk::check(&path), disk::reserved_on(&path, &queued)) }).await;
            this.update(cx, |this, cx| {
                this.sizes.space = space;
                this.sizes.reserved = reserved;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn wine_selection(&self, cx: &App) -> (Option<String>, Option<Value>) {
        if !self.linux_windows_game() {
            return (None, None);
        }
        if self.shared_prefix {
            return (Some(self.shared_prefix_path.clone()), self.default_wine.clone());
        }
        let version = self.wine_list.get(self.wine_pick).and_then(|w| serde_json::to_value(w).ok());
        let prefix = text_of(&self.prefix, cx);
        ((!prefix.is_empty()).then_some(prefix), version.or_else(|| self.default_wine.clone()))
    }

    fn can_install(&self, cx: &App) -> bool {
        match &self.third_party {
            Some(tp) => tp.is_ok() && !self.busy,
            None => self.loaded && !text_of(&self.path, cx).is_empty() && !self.busy,
        }
    }

    fn install(&mut self, cx: &mut Context<Self>) {
        if !self.can_install(cx) {
            return;
        }
        if self.third_party.is_some() {
            return self.install_third_party(cx);
        }
        let path = text_of(&self.path, cx);
        let (wine_prefix, wine_version) = self.wine_selection(cx);
        let req = InstallRequest {
            game_info: self.game.clone(),
            path,
            platform: self.platform.clone(),
            sdl_tags: info::selected_tags(&self.sdl),
            dlcs: self.dlcs.iter().filter(|(_, on)| *on).map(|(d, _)| d.app_name.clone()).collect(),
            language: String::new(),
            sizes: self.sizes.bytes,
            wine_prefix,
            wine_version,
            ignore_free_space: self.sizes.not_enough(),
            build: None,
            upload: None,
        };
        services::downloads(cx).update(cx, |s, cx| s.queue_install(req, cx));
        cx.emit(DialogEvent::Close);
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
            sizes: None,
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
            Ok(p) if !self.linux_windows_game() => (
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

    fn import(&mut self, cx: &mut Context<Self>) {
        let folder = text_of(&self.import_path, cx);
        if folder.is_empty() {
            return;
        }
        let (wine_prefix, wine_version) = self.wine_selection(cx);
        let (app, platform) = (self.app_name.clone(), self.platform.clone());
        services::downloads(cx).update(cx, |s, cx| s.import_game(&app, &folder, &platform, wine_prefix, wine_version, cx));
        cx.emit(DialogEvent::Close);
    }
}
