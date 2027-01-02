mod console;
mod render;

use std::sync::Arc;
use std::time::Duration;

use gpui_kit::base::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_amazon::cmd::Nile;
use heronite_data::game_config;
use heronite_data::DataPaths;
use heronite_epic::disk;
use heronite_epic::util::remove_special_characters;
use heronite_gog::cmd::{Cancel, Gogdl};
use heronite_gog::info::{Build, Dlc, InstallInfo as GogInfo};
use heronite_i18n::{tr, Lang};
use heronite_itch::files::{GameFile, System};
use heronite_wine::WineInstallation;
use serde_json::Value;

use super::install_sizes::InstallSizes;
use super::{text_of, DialogEvent};
use crate::services;
use crate::services::downloads::{InstallRequest, Store};
use crate::ui::fields::{new_input, on_commit};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StoreInstallMode {
    Install,
    Import,
}

enum Loaded {
    Gog(GogInfo),
    Amazon(heronite_amazon::info::InstallInfo),
    Itch(heronite_itch::ops::InstallInfo),
}

/// Changing selection or closing the dialog cancels both the pending UI
/// update and the gogdl process if it already started.
struct SizeLookup {
    _task: Task<()>,
    cancel: Arc<Cancel>,
}

impl Drop for SizeLookup {
    fn drop(&mut self) {
        self.cancel.request();
    }
}

pub struct StoreInstallDialog {
    data_paths: DataPaths,
    store: Store,
    game: Value,
    app_name: String,
    title: String,
    mode: StoreInstallMode,
    platform: String,
    platforms: Vec<String>,
    platform_open: bool,
    info: Option<Loaded>,
    sizes: InstallSizes,
    size_task: Option<SizeLookup>,
    load_token: u64,
    language: String,
    language_open: bool,
    builds: Vec<Build>,
    build: Option<String>,
    build_open: bool,
    dlcs: Vec<(Dlc, bool)>,
    /// itch.io: the game's files that can be installed, and the chosen one.
    files: Vec<GameFile>,
    file: Option<i64>,
    file_open: bool,
    path: Entity<InputState>,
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
    console_list: crate::console::list::ListNav,
    layer: crate::console::Layer,
}

impl EventEmitter<DialogEvent> for StoreInstallDialog {}

fn ui_language() -> &'static str {
    match heronite_i18n::current() {
        Lang::En => "en-US",
        Lang::PtBr => "pt-BR",
        Lang::Es => "es-ES",
        Lang::De => "de-DE",
        Lang::Fr => "fr-FR",
        Lang::ZhCn => "zh-CN",
        Lang::Ru => "ru-RU",
        Lang::Tr => "tr-TR",
        Lang::Ja => "ja-JP",
        Lang::Pl => "pl-PL",
        Lang::Uk => "uk-UA",
        Lang::It => "it-IT",
    }
}

fn language_name(code: &str) -> String {
    let name = match code {
        "en-US" => "English",
        "en-GB" => "English (UK)",
        "pt-BR" => "Português (Brasil)",
        "pt-PT" => "Português (Portugal)",
        "es-ES" => "Español",
        "es-MX" => "Español (México)",
        "fr-FR" => "Français",
        "de-DE" => "Deutsch",
        "it-IT" => "Italiano",
        "ru-RU" => "Русский",
        "pl-PL" => "Polski",
        "uk-UA" => "Українська",
        "zh-Hans" | "zh-CN" => "中文 (简体)",
        "zh-Hant" | "zh-TW" => "中文 (繁體)",
        "ja-JP" => "日本語",
        "ko-KR" => "한국어",
        "tr-TR" => "Türkçe",
        "cs-CZ" => "Čeština",
        "hu-HU" => "Magyar",
        "nl-NL" => "Nederlands",
        "sv-SE" => "Svenska",
        "da-DK" => "Dansk",
        "fi-FI" => "Suomi",
        "nb-NO" => "Norsk",
        "ro-RO" => "Română",
        "bg-BG" => "Български",
        "el-GR" => "Ελληνικά",
        _ => return code.to_string(),
    };
    name.to_string()
}

/// What tells an itch.io file from the game's others: its version, system and size, and whether it runs here.
pub fn file_note(file: &GameFile) -> String {
    let system = match file.system {
        Some(System::Linux) => "Linux",
        Some(System::Windows) => "Windows",
        None => tr!("System not given"),
    };
    let mut parts: Vec<String> = file.version.iter().cloned().collect();
    parts.push(system.to_string());
    if file.foreign {
        parts.push("ARM".into());
    }
    if file.demo {
        parts.push(tr!("Demo").into());
    }
    parts.push(heronite_epic::util::file_size_local(file.size as f64));
    parts.join(" \u{b7} ")
}

fn platform_name(platform: &str) -> &'static str {
    if platform.eq_ignore_ascii_case("linux") {
        "Linux"
    } else {
        "Windows"
    }
}

impl StoreInstallDialog {
    pub fn new(
        data_paths: DataPaths,
        store: Store,
        game: Value,
        mode: StoreInstallMode,
        file: Option<i64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // butler cannot import a copy already on disk.
        let mode = if store == Store::Itch { StoreInstallMode::Install } else { mode };
        let app_name = game.get("app_name").and_then(Value::as_str).unwrap_or_default().to_string();
        let title = game.get("title").and_then(Value::as_str).unwrap_or(&app_name).to_string();
        // Windows has no `HOME` of its own: the user's folder.
        let home = if cfg!(windows) {
            heronite_platform::dirs::home().map(|h| h.to_string_lossy().into_owned()).unwrap_or_default()
        } else {
            std::env::var("HOME").unwrap_or_default()
        };
        let global = game_config::load_global(&data_paths, &home);
        // The store's own folder, else the default one.
        let default_install = heronite_data::store_folders::install_dir(&global, store.folder_key(), &home);
        let prefix_dir = global
            .get("defaultWinePrefixDir")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| game_config::default_wine_prefix_dir(&home));
        // Another file of an installed itch.io game: the game's own prefix and Wine stay.
        let own = if store == Store::Itch { game_config::game_overrides(&data_paths, &app_name) } else { Default::default() };
        let own_prefix =
            own.get("winePrefix").and_then(Value::as_str).filter(|p| !p.is_empty()).map(|p| game_config::expand_tilde(p, &home));
        let suggested_prefix = own_prefix.unwrap_or_else(|| format!("{prefix_dir}/{}", remove_special_characters(&title)));
        let shared_prefix_path =
            global.get("winePrefix").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| game_config::shared_wine_prefix(&home));
        let default_wine = own.get("wineVersion").or_else(|| global.get("wineVersion")).filter(|v| v.get("bin").is_some()).cloned();

        let path = new_input(window, cx, &default_install, &default_install);
        on_commit(&path, window, cx, |this: &mut Self, _, _, cx| this.check_space(cx));
        let prefix = new_input(window, cx, &suggested_prefix, "");
        let import_path = new_input(window, cx, "", "");
        let platform = if store == Store::Gog { "windows" } else { "Windows" };
        let mut this = Self {
            data_paths,
            store,
            game,
            app_name,
            title,
            mode,
            platform: platform.into(),
            platforms: vec![platform.into()],
            platform_open: false,
            info: None,
            sizes: InstallSizes::default(),
            size_task: None,
            load_token: 0,
            language: String::new(),
            language_open: false,
            builds: Vec::new(),
            build: None,
            build_open: false,
            dlcs: Vec::new(),
            files: Vec::new(),
            file,
            file_open: crate::env::value("HERONITE_DEBUG_OPEN_SELECT").as_deref() == Some("store-file"),
            path,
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
            console_list: Default::default(),
            layer: Default::default(),
        };
        if store == Store::Gog {
            this.load_platforms(cx);
            // `HERONITE_DEBUG_INSTALL_BUILD=<build id>`: that build picked;
            // `HERONITE_DEBUG_OPEN_SELECT=store-build`: the version menu open.
            this.build = crate::env::value("HERONITE_DEBUG_INSTALL_BUILD");
            this.build_open = crate::env::value("HERONITE_DEBUG_OPEN_SELECT").as_deref() == Some("store-build");
        }
        if mode == StoreInstallMode::Install {
            this.load_info(cx);
        }
        this.load_wine(cx);
        let path = text_of(&this.path, cx);
        let queued = services::downloads_started(cx).map(|s| s.read(cx).queued_needs(&this.app_name)).unwrap_or_default();
        this.sizes.space = disk::check(&path);
        this.sizes.reserved = disk::reserved_on(&path, &queued);
        this
    }

    fn importing(&self) -> bool {
        self.mode == StoreInstallMode::Import
    }

    fn can_import(&self) -> bool {
        self.store != Store::Itch
    }

    fn wine_applies(&self) -> bool {
        cfg!(target_os = "linux") && (self.importing() || self.platform.eq_ignore_ascii_case("windows"))
    }

    fn load_platforms(&mut self, cx: &mut Context<Self>) {
        let (data_paths, app) = (self.data_paths.clone(), self.app_name.clone());
        cx.spawn(async move |this, cx| {
            let list = cx.background_spawn(async move { heronite_gog::info::platforms(&data_paths, &app) }).await;
            this.update(cx, |this, cx| {
                if !list.is_empty() {
                    this.platforms = list;
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn load_info(&mut self, cx: &mut Context<Self>) {
        self.info = None;
        self.sizes.bytes = None;
        self.size_task = None;
        self.sizes.error = None;
        self.dlcs.clear();
        self.load_token += 1;
        let token = self.load_token;
        let (data_paths, app, store, platform) = (self.data_paths.clone(), self.app_name.clone(), self.store, self.platform.clone());
        let (build, file) = (self.build.clone(), self.file);
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    match store {
                        Store::Gog => {
                            let gogdl = Gogdl::locate_or_install(&data_paths)?;
                            heronite_gog::info::install_info_of(&data_paths, &gogdl, &app, &platform, build.as_deref()).map(Loaded::Gog)
                        }
                        Store::Amazon => {
                            let nile = Nile::locate_or_install(&data_paths)?;
                            heronite_amazon::info::install_info(&data_paths, &nile, &app).map(Loaded::Amazon)
                        }
                        Store::Itch => heronite_itch::ops::install_info(&data_paths, &app, file).map(Loaded::Itch),
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                if this.load_token != token {
                    return;
                }
                match res {
                    Ok(i) => this.apply_info(i, cx),
                    Err(err) => this.sizes.error = Some(format!("{err:#}")),
                }
                this.check_space(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn apply_info(&mut self, loaded: Loaded, cx: &mut Context<Self>) {
        if let Loaded::Gog(i) = &loaded {
            log::info!("install info of {}: {} languages, {} DLCs", self.app_name, i.languages.len(), i.dlcs.len());
            self.dlcs = i.dlcs.iter().cloned().map(|d| (d, true)).collect();
            if !i.builds.is_empty() {
                self.builds = i.builds.clone();
            }
            if !i.languages.contains(&self.language) {
                self.language = if i.languages.is_empty() { String::new() } else { i.default_language(ui_language()) };
            }
        }
        if let Loaded::Itch(i) = &loaded {
            // The file has a system: the Wine choices show for a Windows one.
            self.platform = if i.windows { "Windows" } else { "linux" }.into();
            self.platforms = vec![self.platform.clone()];
            self.files = i.files.clone();
            self.file = Some(i.file);
            if i.problem.is_some() {
                self.sizes.error = i.problem.clone();
                return;
            }
        }
        self.info = Some(loaded);
        self.update_sizes(cx);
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

    fn set_platform(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(platform) = self.platforms.get(index).cloned() else { return };
        if platform == self.platform {
            return;
        }
        self.platform = platform;
        self.language.clear();
        self.builds.clear();
        self.build = None;
        self.load_info(cx);
    }

    fn set_build(&mut self, index: usize, cx: &mut Context<Self>) {
        let build = if index == 0 { None } else { self.builds.get(index).map(|b| b.id.clone()) };
        if build == self.build {
            return;
        }
        self.build = build;
        self.load_info(cx);
    }

    fn set_file(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(id) = self.files.get(index).map(|f| f.id).filter(|id| self.file != Some(*id)) else { return };
        self.file = Some(id);
        self.load_info(cx);
    }

    fn file_index(&self) -> usize {
        self.files.iter().position(|f| Some(f.id) == self.file).unwrap_or(0)
    }

    /// The chosen itch.io file is for another processor.
    fn file_is_foreign(&self) -> bool {
        self.files.get(self.file_index()).is_some_and(|f| f.foreign)
    }

    fn build_index(&self) -> usize {
        self.build.as_ref().and_then(|id| self.builds.iter().position(|b| b.id == *id)).unwrap_or(0)
    }

    fn selected_dlcs(&self) -> Vec<String> {
        self.dlcs.iter().filter(|(_, on)| *on).map(|(d, _)| d.id.clone()).collect()
    }

    fn set_language(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(language) = self.languages().get(index).cloned() {
            self.language = language;
            self.update_sizes(cx);
        }
    }

    fn set_dlc(&mut self, index: Option<usize>, on: bool, cx: &mut Context<Self>) {
        for (i, (_, selected)) in self.dlcs.iter_mut().enumerate() {
            if index.is_none_or(|index| i == index) {
                *selected = on;
            }
        }
        self.update_sizes(cx);
    }

    fn update_sizes(&mut self, cx: &mut Context<Self>) {
        // Dropping the previous task also discards late results for an older choice.
        self.size_task = None;
        self.sizes.error = None;
        self.sizes.bytes = match &self.info {
            Some(Loaded::Gog(i)) => {
                let dlcs = self.selected_dlcs();
                if i.needs_linux_size(&self.language, &dlcs) {
                    self.size_task = Some(self.load_linux_size(dlcs, cx));
                    None
                } else {
                    Some(i.size_for(&self.language, &dlcs))
                }
            }
            Some(Loaded::Amazon(i)) => Some((i.download_size, i.disk_size)),
            Some(Loaded::Itch(i)) => Some((i.download_size, i.disk_size)),
            None => None,
        };
    }

    fn load_linux_size(&self, dlcs: Vec<String>, cx: &mut Context<Self>) -> SizeLookup {
        let (paths, app, language) = (self.data_paths.clone(), self.app_name.clone(), self.language.clone());
        let cancel = Cancel::new();
        let worker_cancel = cancel.clone();
        let task = cx.spawn(async move |this, cx| {
            // Allow several DLCs to be toggled without starting a process for each.
            cx.background_executor().timer(Duration::from_millis(300)).await;
            let result = cx
                .background_spawn(async move {
                    let gogdl = Gogdl::locate(&paths)?;
                    heronite_gog::info::linux_size(&gogdl, &app, &language, &dlcs, &worker_cancel)
                })
                .await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(sizes) => this.sizes.bytes = Some(sizes),
                    Err(err) => this.sizes.error = Some(format!("{err:#}")),
                }
                cx.notify();
            })
            .ok();
        });
        SizeLookup { _task: task, cancel }
    }

    fn languages(&self) -> &[String] {
        match &self.info {
            Some(Loaded::Gog(i)) => &i.languages,
            _ => &[],
        }
    }

    fn wine_selection(&self, cx: &App) -> (Option<String>, Option<Value>) {
        if !self.wine_applies() {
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
        self.info.is_some() && (self.sizes.bytes.is_some() || self.sizes.error.is_some()) && !text_of(&self.path, cx).is_empty()
    }

    fn install(&mut self, cx: &mut Context<Self>) {
        if !self.can_install(cx) {
            return;
        }
        let mut game_info = self.game.clone();
        if let Some(Loaded::Gog(i)) = &self.info {
            // A game never installed has none: the queue needs the folder gogdl
            // will create to delete a cancelled download.
            game_info["folder_name"] = Value::String(i.install_folder(&self.app_name).to_string());
        }
        let (wine_prefix, wine_version) = self.wine_selection(cx);
        let req = InstallRequest {
            game_info,
            path: text_of(&self.path, cx),
            platform: self.platform.clone(),
            sdl_tags: Vec::new(),
            dlcs: self.selected_dlcs(),
            language: self.language.clone(),
            sizes: self.sizes.bytes,
            wine_prefix,
            wine_version,
            ignore_free_space: false,
            build: self.build.clone(),
            upload: self.file,
        };
        services::downloads(cx).update(cx, |s, cx| s.queue_install(req, cx));
        cx.emit(DialogEvent::Close);
    }

    fn import(&mut self, cx: &mut Context<Self>) {
        let folder = text_of(&self.import_path, cx);
        if folder.is_empty() {
            return;
        }
        let (wine_prefix, wine_version) = self.wine_selection(cx);
        let (store, app) = (self.store, (self.store == Store::Amazon).then(|| self.app_name.clone()));
        services::downloads(cx).update(cx, |s, cx| s.store_import(store, app, &folder, wine_prefix, wine_version, cx));
        cx.emit(DialogEvent::Close);
    }

    fn toggle_mode(&mut self, cx: &mut Context<Self>) {
        self.mode = if self.importing() { StoreInstallMode::Install } else { StoreInstallMode::Import };
        if self.mode == StoreInstallMode::Install && self.info.is_none() && self.sizes.error.is_none() && self.load_token == 0 {
            self.load_info(cx);
        }
        cx.notify();
    }
}
