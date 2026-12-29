//! What the Epic dialog and the other stores' dialog share to install or import a game.

pub(super) mod console;
pub(super) mod render;

use gpui_kit::base::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::game_config::{self, Settings};
use heronite_data::DataPaths;
use heronite_epic::disk::{self, DiskSpace};
use heronite_epic::util::remove_special_characters;
use heronite_i18n::tr;
use heronite_wine::WineInstallation;
use serde_json::Value;

use super::{text_of, DialogEvent};
use crate::console::list;
use crate::services;
use crate::ui::fields::{new_input, on_commit};

pub(super) struct DlcPick {
    pub(super) id: String,
    pub(super) title: String,
    pub(super) on: bool,
}

pub(super) struct InstallForm {
    pub(super) data_paths: DataPaths,
    pub(super) app_name: String,
    title: String,
    pub(super) importing: bool,
    pub(super) info_error: Option<String>,
    pub(super) dlcs: Vec<DlcPick>,
    pub(super) path: Entity<InputState>,
    space: Option<DiskSpace>,
    reserved: u64,
    // Wine (Linux, Windows builds).
    wine_list: Vec<WineInstallation>,
    wine_loaded: bool,
    wine_pick: usize,
    pub(super) wine_open: bool,
    wine_details: bool,
    shared_prefix: bool,
    prefix: Entity<InputState>,
    suggested_prefix: String,
    shared_prefix_path: String,
    default_wine: Option<Value>,
    pub(super) import_path: Entity<InputState>,
    console_list: list::ListNav,
    layer: crate::console::Layer,
}

impl InstallForm {
    /// `folder_key` names the store's own install folder; `own` holds the game's own settings, which win over the global ones.
    pub(super) fn new<T: InstallView>(
        data_paths: DataPaths,
        game: &Value,
        folder_key: &str,
        own: &Settings,
        importing: bool,
        window: &mut Window,
        cx: &mut Context<T>,
    ) -> Self {
        let app_name = game.get("app_name").and_then(Value::as_str).unwrap_or_default().to_string();
        let title = game.get("title").and_then(Value::as_str).unwrap_or(&app_name).to_string();
        let home = heronite_epic::ops::home();
        let global = game_config::load_global(&data_paths, &home);
        // The store's own folder, else the default one.
        let default_install = heronite_data::store_folders::install_dir(&global, folder_key, &home);
        let prefix_dir = global
            .get("defaultWinePrefixDir")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| game_config::default_wine_prefix_dir(&home));
        let own_prefix =
            own.get("winePrefix").and_then(Value::as_str).filter(|p| !p.is_empty()).map(|p| game_config::expand_tilde(p, &home));
        let suggested_prefix = own_prefix.unwrap_or_else(|| format!("{prefix_dir}/{}", remove_special_characters(&title)));
        let shared_prefix_path =
            global.get("winePrefix").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| game_config::shared_wine_prefix(&home));
        let default_wine = own.get("wineVersion").or_else(|| global.get("wineVersion")).filter(|v| v.get("bin").is_some()).cloned();

        let path = new_input(window, cx, &default_install, &default_install);
        on_commit(&path, window, cx, |this: &mut T, _, _, cx| this.check_space(cx));
        let prefix = new_input(window, cx, &suggested_prefix, "");
        let import_path = new_input(window, cx, "", "");
        Self {
            data_paths,
            app_name,
            title,
            importing,
            info_error: None,
            dlcs: Vec::new(),
            path,
            space: None,
            reserved: 0,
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
        }
    }

    fn queued_needs(&self, cx: &App) -> Vec<(String, f64)> {
        services::downloads_started(cx).map(|s| s.read(cx).queued_needs(&self.app_name)).unwrap_or_default()
    }

    /// For the first frame: a statvfs is cheap.
    pub(super) fn check_space_now(&mut self, cx: &App) {
        let path = text_of(&self.path, cx);
        let queued = self.queued_needs(cx);
        self.space = disk::check(&path);
        self.reserved = disk::reserved_on(&path, &queued);
    }

    pub(super) fn free_after_queue(&self) -> Option<f64> {
        self.space.as_ref().map(|s| s.free.saturating_sub(self.reserved) as f64)
    }

    pub(super) fn selected_dlcs(&self) -> Vec<String> {
        self.dlcs.iter().filter(|d| d.on).map(|d| d.id.clone()).collect()
    }
}

pub(super) trait InstallView: EventEmitter<DialogEvent> + Sized + 'static {
    /// Prefix of the element ids.
    const ID: &'static str;

    fn form(&self) -> &InstallForm;
    fn form_mut(&mut self) -> &mut InstallForm;
    fn store_name(&self) -> String;
    /// Download and disk bytes, once known.
    fn sizes(&self) -> Option<(f64, f64)>;
    fn wine_applies(&self) -> bool;
    fn can_import(&self) -> bool;
    fn can_install(&self, cx: &App) -> bool;
    fn install_label(&self) -> &'static str {
        tr!("Install")
    }
    fn install(&mut self, cx: &mut Context<Self>);
    fn import(&mut self, cx: &mut Context<Self>);
    fn toggle_mode(&mut self, cx: &mut Context<Self>);
    /// Console rows above the Wine ones, when installing.
    fn install_rows(&self, rows: &mut Vec<list::Row>, cx: &App);
    /// A console row of `install_rows` that the shared code does not know changed.
    fn row_changed(&mut self, id: &str, value: list::Value, cx: &mut Context<Self>);

    fn load_wine(&mut self, cx: &mut Context<Self>) {
        if !cfg!(target_os = "linux") {
            return;
        }
        let data_paths = self.form().data_paths.clone();
        cx.spawn(async move |this, cx| {
            let list = cx.background_spawn(async move { heronite_wine::list_installations(&data_paths) }).await;
            this.update(cx, |this, cx| {
                let form = this.form_mut();
                let default_name = form.default_wine.as_ref().and_then(|w| w.get("name")).and_then(Value::as_str).map(str::to_string);
                form.wine_pick = default_name.and_then(|n| list.iter().position(|w| w.name == n)).unwrap_or(0);
                if list.is_empty() {
                    crate::dialogs::auto_proton(cx, Self::load_wine);
                }
                form.wine_list = list;
                form.wine_loaded = true;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn check_space(&mut self, cx: &mut Context<Self>) {
        let path = text_of(&self.form().path, cx);
        let queued = self.form().queued_needs(cx);
        cx.spawn(async move |this, cx| {
            let (space, reserved) = cx.background_spawn(async move { (disk::check(&path), disk::reserved_on(&path, &queued)) }).await;
            this.update(cx, |this, cx| {
                let form = this.form_mut();
                form.space = space;
                form.reserved = reserved;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The Wine prefix and version to install or import with.
    fn wine_selection(&self, cx: &App) -> (Option<String>, Option<Value>) {
        if !self.wine_applies() {
            return (None, None);
        }
        let form = self.form();
        if form.shared_prefix {
            return (Some(form.shared_prefix_path.clone()), form.default_wine.clone());
        }
        let version = form.wine_list.get(form.wine_pick).and_then(|w| serde_json::to_value(w).ok());
        let prefix = text_of(&form.prefix, cx);
        ((!prefix.is_empty()).then_some(prefix), version.or_else(|| form.default_wine.clone()))
    }
}
