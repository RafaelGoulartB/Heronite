mod console;
mod render;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_amazon::cmd::Nile;
use heronite_data::game_config;
use heronite_data::DataPaths;
use heronite_epic::util::file_size;
use heronite_gog::cmd::Gogdl;
use heronite_gog::info::{Build, InstallInfo as GogInfo};
use heronite_i18n::{tr, Lang};
use heronite_itch::files::{GameFile, System};
use serde_json::Value;

use super::install_form::{DlcPick, InstallForm, InstallView};
use super::{text_of, DialogEvent};
use crate::console::list;
use crate::services;
use crate::services::downloads::{InstallRequest, Store};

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

pub struct StoreInstallDialog {
    form: InstallForm,
    store: Store,
    game: Value,
    platform: String,
    platforms: Vec<String>,
    platform_open: bool,
    info: Option<Loaded>,
    load_token: u64,
    language: String,
    language_open: bool,
    builds: Vec<Build>,
    build: Option<String>,
    build_open: bool,
    files: Vec<GameFile>,
    file: Option<i64>,
    file_open: bool,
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
        let importing = mode == StoreInstallMode::Import;
        // Another file of an installed itch.io game: the game's own prefix and Wine stay.
        let own = if store == Store::Itch {
            game_config::game_overrides(&data_paths, game.get("app_name").and_then(Value::as_str).unwrap_or_default())
        } else {
            Default::default()
        };
        let form = InstallForm::new(data_paths, &game, store.folder_key(), &own, importing, window, cx);
        let platform = if store == Store::Gog { "windows" } else { "Windows" };
        let mut this = Self {
            form,
            store,
            game,
            platform: platform.into(),
            platforms: vec![platform.into()],
            platform_open: false,
            info: None,
            load_token: 0,
            language: String::new(),
            language_open: false,
            builds: Vec::new(),
            build: None,
            build_open: false,
            files: Vec::new(),
            file,
            file_open: crate::env::value("HERONITE_DEBUG_OPEN_SELECT").as_deref() == Some("store-file"),
        };
        if store == Store::Gog {
            this.load_platforms(cx);
            // `HERONITE_DEBUG_INSTALL_BUILD=<build id>`: that build picked;
            // `HERONITE_DEBUG_OPEN_SELECT=store-build`: the version menu open.
            this.build = crate::env::value("HERONITE_DEBUG_INSTALL_BUILD");
            this.build_open = crate::env::value("HERONITE_DEBUG_OPEN_SELECT").as_deref() == Some("store-build");
        }
        if !importing {
            this.load_info(cx);
        }
        this.load_wine(cx);
        this.form.check_space_now(cx);
        this
    }

    fn load_platforms(&mut self, cx: &mut Context<Self>) {
        let (data_paths, app) = (self.form.data_paths.clone(), self.form.app_name.clone());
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
        self.form.info_error = None;
        self.form.dlcs.clear();
        self.load_token += 1;
        let token = self.load_token;
        let (data_paths, app, store, platform) =
            (self.form.data_paths.clone(), self.form.app_name.clone(), self.store, self.platform.clone());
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

    fn apply_info(&mut self, loaded: Loaded) {
        if let Loaded::Gog(i) = &loaded {
            log::info!("install info of {}: {} languages, {} DLCs", self.form.app_name, i.languages.len(), i.dlcs.len());
            self.form.dlcs = i.dlcs.iter().map(|d| DlcPick { id: d.id.clone(), title: d.title.clone(), on: true }).collect();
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
                self.form.info_error = i.problem.clone();
                return;
            }
        }
        self.info = Some(loaded);
        self.form.info_error = None;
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

    fn file_is_foreign(&self) -> bool {
        self.files.get(self.file_index()).is_some_and(|f| f.foreign)
    }

    fn build_index(&self) -> usize {
        self.build.as_ref().and_then(|id| self.builds.iter().position(|b| b.id == *id)).unwrap_or(0)
    }

    fn languages(&self) -> &[String] {
        match &self.info {
            Some(Loaded::Gog(i)) => &i.languages,
            _ => &[],
        }
    }
}

impl InstallView for StoreInstallDialog {
    const ID: &'static str = "store";

    fn form(&self) -> &InstallForm {
        &self.form
    }

    fn form_mut(&mut self) -> &mut InstallForm {
        &mut self.form
    }

    fn store_name(&self) -> String {
        self.store.name().to_uppercase()
    }

    fn sizes(&self) -> Option<(f64, f64)> {
        Some(match self.info.as_ref()? {
            Loaded::Gog(i) => {
                let (download, disk) = i.size_for(&self.language, &self.form.selected_dlcs());
                (download as f64, disk as f64)
            }
            Loaded::Amazon(i) => (i.download_size as f64, i.disk_size as f64),
            Loaded::Itch(i) => (i.download_size as f64, i.disk_size as f64),
        })
    }

    fn wine_applies(&self) -> bool {
        cfg!(target_os = "linux") && (self.form.importing || self.platform.eq_ignore_ascii_case("windows"))
    }

    fn can_import(&self) -> bool {
        self.store != Store::Itch
    }

    fn can_install(&self, cx: &App) -> bool {
        self.info.is_some() && !text_of(&self.form.path, cx).is_empty()
    }

    fn install(&mut self, cx: &mut Context<Self>) {
        if !self.can_install(cx) {
            return;
        }
        let mut game_info = self.game.clone();
        if let Some(Loaded::Gog(i)) = &self.info {
            // A game never installed has none: the queue needs the folder gogdl
            // will create to delete a cancelled download.
            game_info["folder_name"] = Value::String(i.install_folder(&self.form.app_name).to_string());
        }
        let (wine_prefix, wine_version) = self.wine_selection(cx);
        let req = InstallRequest {
            game_info,
            path: text_of(&self.form.path, cx),
            platform: self.platform.clone(),
            sdl_tags: Vec::new(),
            dlcs: self.form.selected_dlcs(),
            language: self.language.clone(),
            size: Some(file_size(self.sizes().map_or(0., |s| s.0))),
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
        let folder = text_of(&self.form.import_path, cx);
        if folder.is_empty() {
            return;
        }
        let (wine_prefix, wine_version) = self.wine_selection(cx);
        let (store, app) = (self.store, (self.store == Store::Amazon).then(|| self.form.app_name.clone()));
        services::downloads(cx).update(cx, |s, cx| s.store_import(store, app, &folder, wine_prefix, wine_version, cx));
        cx.emit(DialogEvent::Close);
    }

    fn toggle_mode(&mut self, cx: &mut Context<Self>) {
        self.form.importing = !self.form.importing;
        if !self.form.importing && self.info.is_none() && self.form.info_error.is_none() && self.load_token == 0 {
            self.load_info(cx);
        }
        cx.notify();
    }

    fn install_rows(&self, rows: &mut Vec<list::Row>, cx: &App) {
        self.console_install_rows(rows, cx);
    }

    fn row_changed(&mut self, id: &str, value: list::Value, cx: &mut Context<Self>) {
        self.console_row_changed(id, value, cx);
    }
}
