//! Add / edit one emulator: name, executable and launch kind, and its
//! profiles (system, arguments, extensions, RetroArch core). Used by the
//! Emulators page. Writes `local_library/emulators.json` through
//! `heronite_emulation::store`.

mod console;
mod profiles;
mod render;

use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::DataPaths;
use heronite_emulation::catalog::emulator_definition;
use heronite_emulation::detect::profiles_for_definition;
use heronite_emulation::store::{insert_user_emulator, replace_user_emulator};
use heronite_emulation::{list_rom_scanners, DetectedEmulator, RomScanner, SystemEnv};
use heronite_i18n::{n_, tr};
use heronite_launch::emulators::{UserEmulator, UserEmulatorProfile};

use super::system_picker::SystemSelection;
use super::{text_of, DialogEvent};
use crate::theme;
use crate::ui::dialog::{dialog, DialogProps};
use crate::ui::fields::new_input;

/// How an emulator runs on Linux (Windows has no choice: as it is).
const KINDS: [(&str, &str); 3] = [("native", n_!("Native (Linux)")), ("flatpak", "Flatpak"), ("wine", n_!("Windows program (Wine)"))];

/// A picked Windows program runs through Wine on Linux.
fn kind_of_pick(path: &str, current: &str) -> String {
    if !cfg!(windows) && path.to_lowercase().ends_with(".exe") {
        "wine".into()
    } else {
        current.into()
    }
}

/// Whether the emulator offers its Ludusavi entry: only where save backups
/// run.
fn offers_saves() -> bool {
    heronite_platform::supported(heronite_platform::Feature::SaveBackups)
}

/// The custom games of the Ludusavi set in Settings → Saves (spawns it:
/// off the UI thread). Empty where save backups do not run.
fn ludusavi_games(paths: &DataPaths) -> Vec<String> {
    if !offers_saves() {
        return vec![];
    }
    let binary = heronite_data::settings::load(paths).map(|s| s.ludusavi.binary_path).unwrap_or_default();
    let runner = heronite_emulation::ludusavi::SystemRunner { timeout: std::time::Duration::from_secs(10) };
    heronite_emulation::ludusavi::custom_games(
        &runner,
        &heronite_launch::SystemProbe,
        Some(binary.as_str()).filter(|b| !b.trim().is_empty()),
    )
}

/// RetroArch's core files on this system.
const CORE_EXT: &str = if cfg!(windows) { "dll" } else { "so" };

fn core_label() -> &'static str {
    if cfg!(windows) {
        tr!("RetroArch core (.dll)")
    } else {
        tr!("RetroArch core (.so)")
    }
}
const WORKING_DIRS: [(&str, &str); 3] = [("", n_!("Default")), ("emulator", n_!("Emulator folder")), ("rom", n_!("ROM folder"))];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Menu {
    Definition,
    Kind,
    WorkingDir,
    /// The open profile's System.
    System,
}

/// Inputs of the profile being edited.
struct ProfileForm {
    name: Entity<InputState>,
    /// What the System select picks (a custom one's name is `system_custom`).
    system: SystemSelection,
    /// The name of a System of the user's own.
    system_custom: Entity<InputState>,
    /// The System menu's search box.
    system_filter: Entity<InputState>,
    arguments: Entity<InputState>,
    extensions: Entity<InputState>,
    rom_glob: Entity<InputState>,
    core: Entity<InputState>,
    working_dir: Option<String>,
}

pub struct EmulatorEditDialog {
    paths: DataPaths,
    create: bool,
    base: UserEmulator,
    definition_id: String,
    launch_kind: String,
    profiles: Vec<UserEmulatorProfile>,
    scanners: Vec<RomScanner>,
    detected: Vec<DetectedEmulator>,
    name: Entity<InputState>,
    executable: Entity<InputState>,
    install_dir: Entity<InputState>,
    flatpak_id: Entity<InputState>,
    /// `UserEmulator::ludusavi_entry`.
    ludusavi_entry: Entity<InputState>,
    /// The custom games of the user's Ludusavi, offered for the entry.
    ludusavi_games: Vec<String>,
    open_profile: Option<usize>,
    form: Option<ProfileForm>,
    menu: Option<Menu>,
    /// Input values to apply on the next render (needs a `Window`).
    pending: Vec<(Entity<InputState>, String)>,
    /// Open the first profile on the next render (needs a `Window`): a new
    /// Custom emulator shows its System, arguments and extensions at once.
    open_first_on_render: bool,
    saving: bool,
    error: String,
    /// The emulator that was saved (read by the page after the dialog closes).
    pub saved: Option<UserEmulator>,
    console_list: crate::console::list::ListNav,
    console_profile_list: crate::console::list::ListNav,
    layer: crate::console::Layer,
}

impl EventEmitter<DialogEvent> for EmulatorEditDialog {}

impl EmulatorEditDialog {
    /// Adds a new emulator (`existing` = `None`) or edits one.
    pub fn new(paths: DataPaths, existing: Option<UserEmulator>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let create = existing.is_none();
        let base =
            existing.unwrap_or_else(|| UserEmulator { definition_id: "custom".into(), launch_kind: "native".into(), ..Default::default() });
        let profiles = if create { heronite_emulation::store::default_profiles("custom", None) } else { base.profiles.clone() };
        let mut this = Self {
            paths: paths.clone(),
            create,
            definition_id: base.definition_id.clone(),
            // Windows runs every emulator as it is (a Flatpak or Wine one
            // there comes from a Linux backup).
            launch_kind: if base.launch_kind.is_empty() || cfg!(windows) { "native".into() } else { base.launch_kind.clone() },
            profiles,
            scanners: vec![],
            detected: vec![],
            name: new_input(window, cx, &base.name, tr!("Name")),
            executable: new_input(window, cx, if base.launch_kind == "flatpak" { "" } else { &base.executable }, ""),
            install_dir: new_input(window, cx, base.install_dir.as_deref().unwrap_or(""), ""),
            flatpak_id: new_input(window, cx, base.flatpak_id.as_deref().unwrap_or(""), "org.example.Emulator"),
            ludusavi_entry: new_input(window, cx, base.ludusavi_entry().unwrap_or(""), tr!("Each game under its own name")),
            ludusavi_games: vec![],
            base,
            open_profile: None,
            form: None,
            menu: None,
            pending: vec![],
            open_first_on_render: false,
            saving: false,
            error: String::new(),
            saved: None,
            console_list: Default::default(),
            console_profile_list: Default::default(),
            layer: Default::default(),
        };
        // A new Custom emulator is described by its profile: open it (on the
        // desktop; console mode opens a profile's page with A).
        if create && this.definition_id == "custom" && !crate::console::active() {
            this.edit_profile(0, window, cx);
        }
        // Folders that point at this emulator (profiles in use) and, for new
        // emulators, what is installed on this PC (prefills the executable).
        let paths_for_games = paths.clone();
        let (p, want_detect) = (paths, create);
        let load = move || {
            let scanners = list_rom_scanners(&p).unwrap_or_default();
            let detected = if want_detect {
                let existing = heronite_emulation::list_user_emulators(&p).unwrap_or_default();
                heronite_emulation::discover::discover_emulators(&SystemEnv, &existing)
            } else {
                vec![]
            };
            (scanners, detected)
        };
        // Screenshots: the hidden window does not repaint late results.
        if crate::env::flag("HERONITE_DEBUG_SYNC") {
            let (scanners, detected) = load();
            this.scanners = scanners;
            this.detected = detected;
            this.ludusavi_games = ludusavi_games(&paths_for_games);
            this.prefill_executable(cx);
            return this;
        }
        // Apart from the load above: Ludusavi is spawned to find its config,
        // and a slow one must not hold up the executable's prefill.
        cx.spawn(async move |this, cx| {
            let games = cx.background_spawn(async move { ludusavi_games(&paths_for_games) }).await;
            this.update(cx, |this, cx| {
                this.ludusavi_games = games;
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let (scanners, detected) = cx.background_spawn(async move { load() }).await;
            this.update(cx, |this, cx| {
                this.scanners = scanners;
                this.detected = detected;
                this.prefill_executable(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        this
    }

    /// Debug helper: opens the first profile for editing.
    pub fn open_first_profile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.edit_profile(0, window, cx);
    }

    /// Debug helper: the open profile's System menu open (opens the first
    /// profile when none is).
    pub fn debug_open_system_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.form.is_none() {
            self.edit_profile(0, window, cx);
        }
        self.menu = Some(Menu::System);
        cx.notify();
    }

    /// An emulator of the chosen definition, for reading what a profile's
    /// unset fields are (its catalog profile's).
    fn definition_snapshot(&self) -> UserEmulator {
        UserEmulator { definition_id: self.definition_id.clone(), ..Default::default() }
    }

    /// Debug helper: picks a catalog definition as if chosen in the select.
    pub fn debug_select_definition(&mut self, id: &str, cx: &mut Context<Self>) {
        self.select_definition(id, cx);
    }

    /// Debug helper: fills the form as a user would and saves.
    pub fn debug_fill_and_save(&mut self, definition: &str, executable: &str, name: Option<&str>, cx: &mut Context<Self>) {
        if self.create {
            self.select_definition(definition, cx);
        }
        let input = self.executable.clone();
        self.set_later(&input, executable);
        if let Some(n) = name {
            let input = self.name.clone();
            self.set_later(&input, n);
        }
        // Inputs only take values on render; save from the next frame.
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(300)).await;
            this.update(cx, |this, cx| this.save(cx)).ok();
        })
        .detach();
    }

    fn set_later(&mut self, input: &Entity<InputState>, value: impl Into<String>) {
        self.pending.push((input.clone(), value.into()));
    }

    /// Fills the executable from what was detected for the chosen definition
    /// (only while the executable is empty).
    fn prefill_executable(&mut self, cx: &mut Context<Self>) {
        if !self.create || self.definition_id == "custom" || !text_of(&self.executable, cx).is_empty() {
            return;
        }
        let pick = self.detected.iter().filter(|d| d.definition_id == self.definition_id).min_by_key(|d| d.already_added).cloned();
        if let Some(d) = pick {
            self.launch_kind = d.launch_kind.clone();
            if d.launch_kind == "flatpak" {
                let fid = d.flatpak_id.clone().unwrap_or_default();
                let input = self.flatpak_id.clone();
                self.set_later(&input, fid);
            } else {
                let input = self.executable.clone();
                self.set_later(&input, d.executable.clone());
            }
            self.profiles = profiles_for_definition(&SystemEnv, &self.definition_id, &d.executable, &d.launch_kind);
        }
    }

    fn select_definition(&mut self, id: &str, cx: &mut Context<Self>) {
        let previous = emulator_definition(&self.definition_id).map(|d| d.name.clone());
        self.commit_profile(cx);
        self.definition_id = id.to_string();
        self.menu = None;
        self.open_profile = None;
        self.form = None;
        let def = emulator_definition(id);
        let name_now = text_of(&self.name, cx);
        if name_now.is_empty() || Some(&name_now) == previous.as_ref() {
            let name = if id == "custom" { String::new() } else { def.map(|d| d.name.clone()).unwrap_or_default() };
            let input = self.name.clone();
            self.set_later(&input, name);
        }
        for input in [self.executable.clone(), self.flatpak_id.clone()] {
            self.set_later(&input, "");
        }
        self.launch_kind = "native".into();
        if let Some(fid) = def.and_then(|d| d.flatpak_id.clone()) {
            let input = self.flatpak_id.clone();
            self.set_later(&input, fid);
        }
        self.profiles = profiles_for_definition(&SystemEnv, id, "", "native");
        self.prefill_executable(cx);
        self.open_first_on_render = id == "custom" && !crate::console::active();
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        self.commit_profile(cx);
        let mut emulator = self.base.clone();
        emulator.definition_id = self.definition_id.clone();
        emulator.name = text_of(&self.name, cx);
        emulator.launch_kind = self.launch_kind.clone();
        if self.launch_kind == "flatpak" {
            let id = text_of(&self.flatpak_id, cx);
            if id.is_empty() {
                self.error = tr!("Enter the Flatpak application id (for example org.DolphinEmu.dolphin-emu).").into();
                cx.notify();
                return;
            }
            emulator.flatpak_id = Some(id);
            emulator.executable = "flatpak".into();
        } else {
            let exe = text_of(&self.executable, cx);
            if exe.is_empty() {
                self.error = tr!("Choose the emulator's executable.").into();
                cx.notify();
                return;
            }
            emulator.flatpak_id = None;
            emulator.executable = exe;
        }
        let dir = text_of(&self.install_dir, cx);
        emulator.install_dir = (!dir.is_empty()).then_some(dir);
        let entry = text_of(&self.ludusavi_entry, cx);
        emulator.ludusavi_entry = (!entry.is_empty()).then_some(entry);
        if let Some(bad) = self.profiles.iter().find(|p| p.name.trim().is_empty()) {
            self.error = tr!("Every profile needs a name ({platform}).", platform = bad.platform_name.clone().unwrap_or_default());
            cx.notify();
            return;
        }
        for p in &self.profiles {
            if let Some(glob) = p.rom_glob.as_deref().map(str::trim).filter(|g| !g.is_empty()) {
                if let Err(err) = heronite_emulation::glob::validate(glob) {
                    self.error = tr!("Invalid ROM glob pattern: {error}", error = err.as_str());
                    cx.notify();
                    return;
                }
            }
        }
        emulator.profiles = self.profiles.clone();
        let (paths, create) = (self.paths.clone(), self.create);
        self.saving = true;
        self.error.clear();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    if create {
                        insert_user_emulator(&paths, emulator)
                    } else {
                        replace_user_emulator(&paths, emulator)
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                this.saving = false;
                match res {
                    Ok(e) => {
                        this.saved = Some(e);
                        cx.emit(DialogEvent::ChangedAndClose);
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
}

impl Render for EmulatorEditDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        for (input, value) in std::mem::take(&mut self.pending) {
            input.update(cx, |s, cx| s.set_value(value, window, cx));
        }
        if std::mem::take(&mut self.open_first_on_render) && self.form.is_none() && !crate::console::active() {
            self.edit_profile(0, window, cx);
        }
        if crate::console::active() {
            return self.render_console(cx);
        }
        let mut body = div().flex().flex_col().gap(px(12.));
        body = self.render_fields(body, cx);
        body = self.render_profiles(body, cx);
        body = self.render_saves(body, cx);
        if !self.error.is_empty() {
            body = body.child(div().text_color(theme::danger_text()).text_size(px(13.33)).child(self.error.clone()));
        }

        let footer = self.render_footer(cx);
        let entity = cx.entity().downgrade();
        dialog(
            DialogProps {
                id: "emulator-edit".into(),
                title: if self.create { tr!("Add emulator") } else { tr!("Edit emulator") }.into(),
                width: 720f32.min(f32::from(crate::ui::content_size(window).width) * 0.9) + 64.,
                height: None,
            },
            body.into_any_element(),
            Some(footer),
            move |_, cx| {
                entity.update(cx, |_, cx| cx.emit(DialogEvent::Close)).ok();
            },
        )
    }
}
