//! Background work of the dialog: detecting emulators, saving a custom one, scanning and importing.

use gpui_kit::prelude::*;
use heronite_emulation::{
    add_detected_emulators, import_scanned_roms, preview_rom_scan, upsert_user_emulator, RomScanArgs, RomScanImportArgs, SystemEnv,
    UpsertUserEmulatorArgs,
};
use heronite_i18n::tr;
use heronite_launch::emulators::UserEmulatorProfile;

use super::{text_of, ScanInitial, ScanRomsDialog};
use crate::dialogs::system_picker::SystemSelection;
use crate::dialogs::DialogEvent;

fn custom_emulator_args(name: String, exe: String, system: &SystemSelection, extensions: String, args: String) -> UpsertUserEmulatorArgs {
    let display = if name.is_empty() { "Custom emulator".to_string() } else { name.clone() };
    let mut profile = UserEmulatorProfile {
        id: "custom".into(),
        definition_profile_id: Some("custom".into()),
        name: if name.is_empty() { "Custom".into() } else { name },
        arguments: if args.is_empty() { "{ImagePath}".into() } else { args },
        extensions: extensions
            .split(|c: char| c == ',' || c.is_whitespace())
            .map(|e| e.trim_start_matches('.').to_lowercase())
            .filter(|e| !e.is_empty())
            .collect(),
        ..Default::default()
    };
    system.apply_to(&mut profile);
    UpsertUserEmulatorArgs {
        definition_id: "custom".into(),
        name: display,
        // On Linux a Windows program runs through Wine.
        launch_kind: if !cfg!(windows) && exe.to_lowercase().ends_with(".exe") { "wine" } else { "native" }.into(),
        executable: exe,
        profiles: Some(vec![profile]),
        ..Default::default()
    }
}

impl ScanRomsDialog {
    pub(super) fn detect(&mut self, cx: &mut Context<Self>) {
        self.detecting = true;
        self.error.clear();
        let paths = self.ctx.data_paths.clone();
        cx.spawn(async move |this, cx| {
            let res = cx.background_spawn(async move { add_detected_emulators(&paths, &SystemEnv) }).await;
            this.update(cx, |this, cx| {
                this.detecting = false;
                match res {
                    Ok(list) => {
                        this.reload(true, false, cx);
                        if list.is_empty() {
                            this.error = if cfg!(windows) {
                                tr!("No emulators were found on PATH or in the usual folders. Add one manually.")
                            } else {
                                tr!("No emulators were found on PATH or Flatpak. Add one manually.")
                            }
                            .into();
                        }
                    }
                    Err(err) => this.error = format!("{err:#}"),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(super) fn add_custom(&mut self, cx: &mut Context<Self>) {
        let exe = text_of(&self.custom_exe, cx);
        if exe.is_empty() {
            return;
        }
        let system = self.custom_system.named(&text_of(&self.custom_system_name, cx));
        let args = custom_emulator_args(
            text_of(&self.custom_name, cx),
            exe,
            &system,
            text_of(&self.custom_ext, cx),
            text_of(&self.custom_args, cx),
        );
        let paths = self.ctx.data_paths.clone();
        self.loading = true;
        self.error.clear();
        cx.spawn(async move |this, cx| {
            let res = cx.background_spawn(async move { upsert_user_emulator(&paths, args) }).await;
            this.update(cx, |this, cx| {
                this.loading = false;
                match res {
                    Ok(e) => {
                        this.custom_open = false;
                        // The next quick add starts on "Detect automatically".
                        this.custom_system = SystemSelection::Auto;
                        this.custom_system_open = false;
                        // Select it as soon as the state is reloaded.
                        this.initial = ScanInitial {
                            emulator_id: Some(e.id.clone()),
                            profile_id: e.profiles.first().map(|p| p.id.clone()),
                            directory: None,
                        };
                        this.reload_then_initial(cx);
                    }
                    Err(err) => this.error = format!("{err:#}"),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn reload_then_initial(&self, cx: &mut Context<Self>) {
        self.reload(false, true, cx);
    }

    pub(super) fn scan(&mut self, cx: &mut Context<Self>) {
        let directory = text_of(&self.directory, cx);
        let Some(profile) = self.profile().map(|p| p.id.clone()) else { return };
        if self.emulator_id.is_empty() || directory.is_empty() {
            return;
        }
        let args = RomScanArgs {
            emulator_id: self.emulator_id.clone(),
            profile_id: profile,
            directory,
            scan_subfolders: Some(self.scan_subfolders),
            merge_related_files: Some(self.merge_related),
            rom_glob: Some(text_of(&self.rom_glob, cx)),
        };
        let paths = self.ctx.data_paths.clone();
        self.loading = true;
        self.error.clear();
        cx.spawn(async move |this, cx| {
            let res = cx.background_spawn(async move { preview_rom_scan(&paths, &args) }).await;
            this.update(cx, |this, cx| {
                this.loading = false;
                match res {
                    Ok(p) => {
                        if !p.errors.is_empty() {
                            this.error = p.errors.join("\n");
                        }
                        this.preview = Some(p);
                    }
                    Err(err) => this.error = format!("{err:#}"),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(super) fn import(&mut self, cx: &mut Context<Self>) {
        let (Some(preview), Some(profile)) = (self.preview.clone(), self.profile().map(|p| p.id.clone())) else {
            return;
        };
        let args = RomScanImportArgs {
            emulator_id: self.emulator_id.clone(),
            profile_id: profile,
            directory: text_of(&self.directory, cx),
            scanner_id: self.scanner_id.clone(),
            scan_subfolders: Some(self.scan_subfolders),
            merge_related_files: Some(self.merge_related),
            auto_scan_on_refresh: Some(self.auto_scan),
            rom_glob: Some(text_of(&self.rom_glob, cx)),
            games: preview.games,
        };
        let paths = self.ctx.data_paths.clone();
        self.loading = true;
        self.error.clear();
        cx.spawn(async move |this, cx| {
            let res = cx.background_spawn(async move { import_scanned_roms(&paths, &args) }).await;
            this.update(cx, |this, cx| {
                this.loading = false;
                match res {
                    Ok(r) if r.errors.is_empty() => cx.emit(DialogEvent::ChangedAndClose),
                    Ok(r) => {
                        this.error = r.errors.join("\n");
                        cx.emit(DialogEvent::Changed);
                    }
                    Err(err) => this.error = format!("{err:#}"),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(super) fn toggle_all(&mut self, on: bool) {
        if let Some(p) = self.preview.as_mut() {
            for g in p.games.iter_mut().filter(|g| !g.already_imported) {
                g.import = on;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_data::{
        json_store,
        models::{LocalMetaFile, MetadataFile},
        DataPaths,
    };
    use heronite_emulation::store::resolve_template;

    #[test]
    fn quick_add_system_reaches_the_rom_import_template() {
        use SystemSelection::*;
        for (system, id, label) in [
            (Known("sega_saturn"), "sega_saturn", "Sega Saturn"),
            (Known("sony_playstation2"), "sony_playstation2", "PlayStation 2"),
            (Auto, "other", "Other"),
            (Custom("PICO-8".into()), "custom:pico8", "PICO-8"),
            (Custom("Game Boy Color".into()), "custom:gameboycolor", "Game Boy Color"),
        ] {
            let data = tempfile::tempdir().unwrap();
            let paths = DataPaths::at(data.path());
            let roms = tempfile::tempdir().unwrap();
            std::fs::write(roms.path().join("Example.chd"), "dummy").unwrap();
            let dir = roms.path().to_str().unwrap();
            let (exe, args, expected_args) = if system == Auto {
                ("my-player", "", "{ImagePath}")
            } else {
                ("my-player.exe", "--fullscreen {ImagePath}", "--fullscreen {ImagePath}")
            };
            let emulator = upsert_user_emulator(
                &paths,
                custom_emulator_args("My Player".into(), exe.into(), &system, ".CHD, zip".into(), args.into()),
            )
            .unwrap();
            let profile = &emulator.profiles[0];
            assert_eq!(profile.id, "custom");
            assert_eq!(profile.definition_profile_id.as_deref(), Some("custom"));
            assert_eq!(profile.name, "My Player");
            assert_eq!(emulator.launch_kind, if cfg!(windows) || system == Auto { "native" } else { "wine" });
            let template = resolve_template(&emulator, profile);
            assert_eq!(template.platform_id.as_deref(), Some(id));
            assert_eq!(template.platform_name.as_deref(), Some(label));
            // The editor reads back what was picked.
            assert_eq!(SystemSelection::from_profile(Some(&emulator), profile), system);
            assert_eq!(template.extensions, ["chd", "zip"]);
            assert_eq!(template.arguments, expected_args);

            let preview = preview_rom_scan(
                &paths,
                &RomScanArgs {
                    emulator_id: emulator.id.clone(),
                    profile_id: profile.id.clone(),
                    directory: dir.into(),
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(preview.games.len(), 1);
            assert!(preview.errors.is_empty());
            let result = import_scanned_roms(
                &paths,
                &RomScanImportArgs {
                    emulator_id: emulator.id.clone(),
                    profile_id: profile.id.clone(),
                    directory: dir.into(),
                    games: preview.games,
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(result.imported, 1);
            assert!(result.errors.is_empty());
            let metas: LocalMetaFile = json_store::read(&paths.local_meta()).unwrap();
            let game = metas.games.values().next().unwrap();
            assert_eq!(game.emulator_id.as_deref(), Some(emulator.id.as_str()));
            assert_eq!(game.emulator_profile_id.as_deref(), Some(profile.id.as_str()));
            assert_eq!(game.platform_id.as_deref(), Some(id));
            assert_eq!(game.launcher_args.as_deref(), Some(expected_args));
            let metadata: MetadataFile = json_store::read(&paths.metadata()).unwrap();
            assert_eq!(metadata.games[&format!("sideload:{}", game.app_name)].platforms, [label]);
        }
    }
}
