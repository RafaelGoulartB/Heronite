//! Source, platform and upload selection for itch.io installs.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;
use heronite_itch::{archive, files::System};

use super::{Loaded, StoreInstallDialog};
use crate::services::downloads::Store;

pub(super) fn itch_platform_items() -> [(System, &'static str); 2] {
    [(System::Linux, "Linux"), (System::Windows, "Windows")]
}

impl StoreInstallDialog {
    pub(super) fn itch_platform_options(&self) -> bool {
        cfg!(target_os = "linux") && self.store == Store::Itch
    }

    pub(super) fn itch_system(&self) -> System {
        if self.platform == "Windows" {
            System::Windows
        } else {
            System::Linux
        }
    }

    pub(super) fn itch_upload_matches_platform(&self) -> bool {
        self.files.get(self.file_index()).is_some_and(|file| file.download_system() == self.itch_system())
    }

    pub(super) fn select_itch_upload(&mut self, cx: &mut Context<Self>) -> bool {
        if self.use_local_zip() || self.itch_platform.is_none() || self.itch_upload_matches_platform() {
            return false;
        }
        let Some(file) = self.files.iter().find(|file| file.download_system() == self.itch_system()) else { return false };
        self.file = Some(file.id);
        self.load_info(cx);
        true
    }

    pub(super) fn set_itch_platform(&mut self, system: System, cx: &mut Context<Self>) {
        self.itch_platform = Some(system);
        if system == self.itch_system() {
            return;
        }
        self.platform = match system {
            System::Linux => "linux",
            System::Windows => "Windows",
        }
        .into();
        self.file_open = false;
        self.source_open = false;
        self.zip_upload = None;
        self.zip_upload_open = false;
        if self.use_local_zip() {
            self.inspect_zip(cx);
        } else if self.select_itch_upload(cx) {
            return;
        }
        self.check_space(cx);
        cx.notify();
    }

    pub(super) fn use_local_zip(&self) -> bool {
        self.local_source
    }

    pub(super) fn set_local_source(&mut self, index: usize, cx: &mut Context<Self>) {
        let local_source = index == 1;
        self.source_open = false;
        if self.local_source != local_source {
            self.zip_upload_open = false;
            self.zip_program_open = false;
            self.local_source = local_source;
            if self.use_local_zip() {
                self.inspect_zip(cx);
            }
            if !self.select_itch_upload(cx) {
                self.load_info(cx);
            }
        }
        self.check_space(cx);
        cx.notify();
    }

    pub(super) fn zip_upload_id(&self) -> Option<i64> {
        if let Some(id) = self.zip_upload {
            return self.files.iter().any(|file| file.id == id).then_some(id);
        }
        heronite_itch::files::match_zip_upload(&self.files, self.itch_system(), self.zip_path.as_deref()?)
    }

    pub(super) fn zip_upload_index(&self) -> usize {
        self.files.iter().position(|file| Some(file.id) == self.zip_upload).map_or(0, |index| index + 1)
    }

    pub(super) fn set_zip_upload(&mut self, index: usize) {
        self.zip_upload = index.checked_sub(1).and_then(|index| self.files.get(index)).map(|file| file.id);
        self.zip_upload_open = false;
    }

    pub(super) fn itch_download_notice(&self) -> Option<&str> {
        let Some(Loaded::Itch(info)) = &self.info else { return None };
        if !self.itch_upload_matches_platform() {
            Some(tr!("No itch.io download is available for this platform."))
        } else if info.external {
            Some(tr!("This file is hosted outside itch.io. Download the ZIP and select it here."))
        } else {
            info.problem.as_deref()
        }
    }

    pub(super) fn zip_upload_notice(&self) -> Option<&str> {
        if let Some(error) = &self.info_error {
            return error.lines().next();
        }
        self.zip_programs()?;
        if self.info.is_none() {
            Some(tr!("Loading…"))
        } else if self.zip_upload_id().is_none() {
            Some(tr!("Choose the itch.io upload that matches your ZIP in More options."))
        } else {
            None
        }
    }

    fn show_zip_upload_options(&self) -> bool {
        // Ask only when Butler needs a manual upload choice, and keep that choice editable.
        self.zip_programs().is_some() && self.info.is_some() && (self.zip_upload.is_some() || self.zip_upload_id().is_none())
    }

    pub(super) fn zip_upload_options(&self) -> Option<Vec<SharedString>> {
        self.show_zip_upload_options()
            .then(|| std::iter::once(tr!("Automatic").into()).chain(self.files.iter().map(|file| file.upload_label().into())).collect())
    }

    pub(super) fn zip_program_options(&self) -> Option<Vec<SharedString>> {
        let programs = self.zip_programs().filter(|programs| !programs.is_empty())?;
        Some(std::iter::once(tr!("Automatic").into()).chain(programs.iter().cloned().map(Into::into)).collect())
    }

    pub(super) fn zip_options_available(&self) -> bool {
        self.show_zip_upload_options() || self.zip_programs().is_some_and(|programs| !programs.is_empty())
    }

    pub(super) fn toggle_zip_options(&mut self) {
        self.zip_options_open = !self.zip_options_open;
        self.zip_upload_open = false;
        self.zip_program_open = false;
    }

    pub(super) fn choose_zip(&mut self, path: std::path::PathBuf, cx: &mut Context<Self>) {
        if self.use_local_zip() {
            self.zip_path = Some(path);
            self.zip_upload = None;
            self.zip_upload_open = false;
            self.inspect_zip(cx);
        }
    }

    pub(super) fn inspect_zip(&mut self, cx: &mut Context<Self>) {
        self.zip_info = None;
        self.zip_program = None;
        self.zip_program_open = false;
        self.zip_token += 1;
        let token = self.zip_token;
        let Some(path) = self.zip_path.clone() else { return };
        let windows = self.platform == "Windows";
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { archive::inspect(&path, windows).map_err(|err| format!("{err:#}")) }).await;
            this.update(cx, |this, cx| {
                if this.zip_token == token {
                    this.zip_info = Some(result);
                    this.check_space(cx);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(super) fn zip_programs(&self) -> Option<&[String]> {
        self.zip_info.as_ref()?.as_ref().ok().map(|info| info.programs.as_slice())
    }

    pub(super) fn zip_status(&self) -> Option<String> {
        match &self.zip_info {
            Some(Err(error)) => Some(tr!("Could not read the ZIP file: {error}", error)),
            None if self.zip_path.is_some() => Some(tr!("Reading the ZIP file…").into()),
            _ => None,
        }
    }

    pub(super) fn zip_source(&self) -> Option<&heronite_itch::archive::ZipSource> {
        Some(&self.zip_info.as_ref()?.as_ref().ok()?.source)
    }
}
