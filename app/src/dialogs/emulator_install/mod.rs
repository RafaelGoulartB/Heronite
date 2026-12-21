//! "Install emulators": the catalog, each emulator added, found on this PC, ready to install
//! (with the ways this computer can install it), installing, installed or failed. The installs
//! themselves belong to `services::emulator_installs` and go on after the dialog closes.

mod console;
mod render;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::DataPaths;
use heronite_emulation::discover::{add_discovered, discover_emulators};
use heronite_emulation::install::{self, InstallOption, Method, Os, Progress, System};
use heronite_emulation::{emulator_definitions, list_user_emulators, DetectedEmulator, EmulatorDefinition, SystemEnv};
use heronite_i18n::tr;

use super::DialogEvent;
use crate::services::emulator_installs::{self, EmulatorInstalls, Finished, Job, JobState};

pub struct EmulatorInstallDialog {
    paths: DataPaths,
    installs: Entity<EmulatorInstalls>,
    /// Catalog ids of the emulators configured; `None` until read.
    added: Option<HashSet<String>>,
    /// Emulators found on this PC and not configured yet, by catalog id.
    found: HashMap<String, DetectedEmulator>,
    detecting: bool,
    /// The ways to install each emulator on `options_of`, by catalog id.
    options: HashMap<String, Vec<InstallOption>>,
    options_of: Option<Arc<System>>,
    /// The method picked in an emulator's menu (else the recommended one).
    chosen: HashMap<String, Method>,
    /// The emulator whose method menu is open.
    menu: Option<String>,
    search: Entity<InputState>,
    query: String,
    /// Emulators being added from this PC.
    adding: HashSet<String>,
    error: Option<String>,
    /// The emulator to install once this computer's facts are known (`debug_install`).
    install_when_ready: Option<String>,
    /// The emulator whose "Add ROM folder" was pressed (read by the page once the dialog closes).
    pub rom_folder_for: Option<String>,
    list_scroll: ScrollHandle,
    console_list: crate::console::list::ListNav,
    layer: crate::console::Layer,
    _subs: Vec<Subscription>,
}

impl EventEmitter<DialogEvent> for EmulatorInstallDialog {}

/// What a row of the list shows on its right.
#[derive(Clone)]
enum State {
    Job(Box<Job>),
    Added,
    Found,
    Install,
    /// No way to install it here: only its website.
    Nothing,
}

/// How a running install goes, in words.
pub(crate) struct Activity {
    /// 0..=1 when the size is known.
    pub fraction: Option<f32>,
    pub text: String,
    /// A package manager's own line (shown in the mono font).
    pub raw: bool,
}

fn megabytes(bytes: u64) -> String {
    let mb = bytes as f64 / 1_048_576.;
    if mb < 10. {
        heronite_i18n::decimal(mb, 1)
    } else {
        format!("{mb:.0}")
    }
}

/// What the install is doing now.
pub(crate) fn activity(progress: Option<&Progress>) -> Activity {
    let text = |t: &str| Activity { fraction: None, text: t.to_string(), raw: false };
    match progress {
        None | Some(Progress::Resolving) => text(tr!("Looking for the latest version\u{2026}")),
        Some(Progress::Downloading { received, total: Some(total) }) if *total > 0 => {
            let fraction = (*received as f64 / *total as f64).clamp(0., 1.) as f32;
            let size = tr!("{n} of {total}", n = megabytes(*received), total = format!("{} MB", megabytes(*total)));
            Activity { fraction: Some(fraction), text: size, raw: false }
        }
        Some(Progress::Downloading { received, .. }) => {
            Activity { fraction: None, text: tr!("Downloading\u{2026} {size}", size = format!("{} MB", megabytes(*received))), raw: false }
        }
        Some(Progress::Unpacking) => text(tr!("Unpacking\u{2026}")),
        Some(Progress::Line(line)) => Activity { fraction: None, text: line.split_whitespace().collect::<Vec<_>>().join(" "), raw: true },
        Some(Progress::WaitingForPassword) => text(tr!("Waiting for the administrator password\u{2026}")),
        Some(Progress::WaitingForTerminal) => text(tr!("Finish the installation in the terminal that opened.")),
        Some(Progress::Registering) => text(tr!("Adding it\u{2026}")),
    }
}

/// The catalog emulators, `custom` aside.
fn catalog() -> impl Iterator<Item = &'static EmulatorDefinition> {
    emulator_definitions().iter().filter(|d| d.id != "custom")
}

/// `def` matches the search `query` (lowercase): its name, or one of its platforms ("ps2",
/// "switch", "nintendo").
fn matches_query(def: &EmulatorDefinition, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    let has = |s: &str| s.to_lowercase().contains(query);
    has(&def.name)
        || has(&def.id)
        || def.profiles.iter().any(|p| has(&p.id) || has(&p.name) || has(&p.platform_name) || has(&p.platform_id))
}

/// The system's name for the line above the list.
fn system_name(system: &System) -> String {
    if system.in_flatpak {
        return tr!("Heronite's Flatpak").to_string();
    }
    match (&system.name, system.os) {
        (Some(name), _) if !name.is_empty() => name.clone(),
        (_, Os::Windows) => "Windows".into(),
        _ => tr!("This computer").to_string(),
    }
}

/// "Arch Linux: AppImage, pacman, AUR (yay)": the ways this computer installs emulators.
fn system_line(system: &System) -> String {
    use install::Family;
    let mut methods: Vec<String> = vec![];
    match system.os {
        Os::Linux => {
            if system.runs_x86_64 {
                methods.push("AppImage".into());
            }
            if system.flatpak.is_some() {
                methods.push("Flatpak".into());
            }
            if system.pkexec.is_some() {
                let manager = match system.family {
                    Family::Arch => Some("pacman"),
                    Family::Debian => Some("apt"),
                    Family::Fedora => Some("dnf"),
                    Family::Suse => Some("zypper"),
                    _ => None,
                };
                methods.extend(manager.map(String::from));
            }
            if system.family == Family::Arch && system.terminal.is_some() {
                methods.extend(system.aur_helper.as_ref().map(|h| format!("AUR ({h})")));
            }
        }
        Os::Windows => {
            if system.runs_x86_64 {
                methods.push(tr!("Portable").into());
            }
            methods.extend(system.winget.is_some().then(|| "winget".to_string()));
            methods.extend(system.scoop.is_some().then(|| "Scoop".to_string()));
        }
    }
    if methods.is_empty() {
        return tr!("{system}: nothing to install with here, but each emulator's website is linked.", system = system_name(system));
    }
    tr!("{system}: {methods}", system = system_name(system), methods = methods.join(", "))
}

impl EmulatorInstallDialog {
    pub fn new(paths: DataPaths, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let installs = emulator_installs::get(cx);
        installs.update(cx, |s, cx| s.refresh_system(cx));
        let search = crate::ui::fields::new_input(window, cx, "", tr!("Search emulators or systems\u{2026}"));
        let subs = vec![
            cx.subscribe_in(&search, window, |this, state, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.query = state.read(cx).value().trim().to_lowercase();
                    this.console_list.reset();
                    cx.notify();
                }
            }),
            cx.observe(&installs, |this, _, cx| {
                this.sync_options(cx);
                this.install_pending(cx);
                cx.notify();
            }),
            cx.subscribe(&installs, |this, _, _: &Finished, cx| {
                this.load(false, cx);
                cx.emit(DialogEvent::Changed);
            }),
        ];
        let mut this = Self {
            paths,
            installs,
            added: None,
            found: HashMap::new(),
            detecting: true,
            options: HashMap::new(),
            options_of: None,
            chosen: HashMap::new(),
            menu: None,
            search,
            query: String::new(),
            adding: HashSet::new(),
            error: None,
            install_when_ready: None,
            rom_folder_for: None,
            list_scroll: ScrollHandle::new(),
            console_list: Default::default(),
            layer: Default::default(),
            _subs: subs,
        };
        this.sync_options(cx);
        this.load(true, cx);
        this
    }

    /// Reads the emulators configured and, with `detect`, looks for the ones on this PC.
    fn load(&mut self, detect: bool, cx: &mut Context<Self>) {
        let paths = self.paths.clone();
        let find = move || {
            let existing = list_user_emulators(&paths)?;
            let found = if detect { discover_emulators(&SystemEnv, &existing) } else { vec![] };
            anyhow::Ok((existing, found))
        };
        if detect {
            self.detecting = true;
        }
        // Screenshots: the hidden window does not repaint late results.
        if crate::env::flag("HERONITE_DEBUG_SYNC") {
            let res = find();
            self.loaded(detect, res);
            return;
        }
        cx.spawn(async move |this, cx| {
            let res = cx.background_spawn(async move { find() }).await;
            this.update(cx, |this, cx| {
                this.loaded(detect, res);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn loaded(&mut self, detect: bool, res: anyhow::Result<(Vec<heronite_launch::emulators::UserEmulator>, Vec<DetectedEmulator>)>) {
        match res {
            Ok((existing, found)) => {
                let added: HashSet<String> = existing.into_iter().map(|e| e.definition_id).filter(|d| !d.is_empty()).collect();
                if detect {
                    self.detecting = false;
                    self.found.clear();
                    for item in found.into_iter().filter(|i| !i.already_added) {
                        self.found.entry(item.definition_id.clone()).or_insert(item);
                    }
                }
                self.found.retain(|id, _| !added.contains(id));
                self.added = Some(added);
            }
            Err(e) => {
                self.detecting = false;
                self.error = Some(format!("{e:#}"));
            }
        }
    }

    /// Works out each emulator's ways to install when this computer's facts changed.
    fn sync_options(&mut self, cx: &App) {
        let Some(system) = self.installs.read(cx).system().cloned() else { return };
        if self.options_of.as_ref().is_some_and(|s| Arc::ptr_eq(s, &system)) {
            return;
        }
        self.options = catalog().map(|d| (d.id.clone(), install::options(&d.id, &system))).collect();
        self.options_of = Some(system);
    }

    fn install_pending(&mut self, cx: &mut Context<Self>) {
        if self.options_of.is_some() {
            if let Some(id) = self.install_when_ready.take() {
                self.install(&id, cx);
            }
        }
    }

    /// The facts are this computer's operating system (not a simulated one).
    fn native(&self) -> bool {
        let here = if cfg!(windows) { Os::Windows } else { Os::Linux };
        self.options_of.as_ref().is_none_or(|s| s.os == here)
    }

    fn state(&self, id: &str, cx: &App) -> State {
        if let Some(job) = self.installs.read(cx).job(id) {
            return State::Job(Box::new(job.clone()));
        }
        if self.added.as_ref().is_some_and(|a| a.contains(id)) {
            return State::Added;
        }
        if self.native() && self.found.contains_key(id) {
            return State::Found;
        }
        match self.options.get(id) {
            Some(o) if !o.is_empty() => State::Install,
            // Not known yet: the row waits with nothing on its right.
            None if self.options_of.is_none() => State::Install,
            _ => State::Nothing,
        }
    }

    /// The option Install uses: the one picked in the menu, else the first that can run here
    /// (the recommended one), else the first.
    fn chosen<'a>(&'a self, id: &str, cx: &App) -> Option<(usize, &'a InstallOption)> {
        let list = self.options.get(id)?;
        // Else the one an install that ended was started with (Retry uses it again).
        let method = self.chosen.get(id).copied().or_else(|| self.installs.read(cx).job(id).map(|j| j.method));
        let picked = method.and_then(|m| list.iter().position(|o| o.method == m && o.available));
        let i = picked.or_else(|| list.iter().position(|o| o.available)).unwrap_or(0);
        list.get(i).map(|o| (i, o))
    }

    fn definition(id: &str) -> Option<&'static EmulatorDefinition> {
        catalog().find(|d| d.id == id)
    }

    fn install(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some((_, option)) = self.chosen(id, cx).filter(|(_, o)| o.available) else { return };
        let option = option.clone();
        let Some(def) = Self::definition(id) else { return };
        self.menu = None;
        self.installs.update(cx, |s, cx| s.start(id, &def.name, option, cx));
    }

    fn cancel(&mut self, id: &str, cx: &mut Context<Self>) {
        self.installs.update(cx, |s, cx| s.cancel(id, cx));
    }

    fn pick(&mut self, id: &str, method: Method, cx: &mut Context<Self>) {
        self.chosen.insert(id.to_string(), method);
        self.menu = None;
        cx.notify();
    }

    fn toggle_menu(&mut self, id: &str, cx: &mut Context<Self>) {
        self.menu = if self.menu.as_deref() == Some(id) { None } else { Some(id.to_string()) };
        cx.notify();
    }

    fn copy_command(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(command) = self.chosen(id, cx).and_then(|(_, o)| o.command.clone()) {
            cx.write_to_clipboard(ClipboardItem::new_string(command));
        }
        self.menu = None;
        cx.notify();
    }

    fn open_website(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(url) = Self::definition(id).and_then(|d| d.website.as_deref()) {
            crate::ui::open_external(url);
        }
        self.menu = None;
        cx.notify();
    }

    /// Adds the emulator found on this PC, as Detect emulators does.
    fn add_found(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(item) = self.found.get(id).cloned() else { return };
        if !self.adding.insert(id.to_string()) {
            return;
        }
        let (paths, id) = (self.paths.clone(), id.to_string());
        cx.spawn(async move |this, cx| {
            let res = cx.background_spawn(async move { add_discovered(&paths, &[item]) }).await;
            this.update(cx, |this, cx| {
                this.adding.remove(&id);
                match res {
                    Ok(_) => {
                        this.found.remove(&id);
                        this.added.get_or_insert_default().insert(id);
                        cx.emit(DialogEvent::Changed);
                    }
                    Err(e) => this.error = Some(format!("{e:#}")),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Closes the dialog and asks the page for the ROM folder dialog of the emulator installed.
    fn add_rom_folder(&mut self, id: &str, cx: &mut Context<Self>) {
        let emulator = match self.installs.read(cx).job(id).map(|j| &j.state) {
            Some(JobState::Done(installed)) => installed.emulator.as_ref().map(|e| e.id.clone()),
            _ => None,
        };
        let Some(emulator) = emulator else { return };
        self.rom_folder_for = Some(emulator);
        self.installs.update(cx, |s, cx| s.dismiss_ended(cx));
        cx.emit(DialogEvent::ChangedAndClose);
    }

    /// Closes the dialog: installs that ended are forgotten (the page told how they went), the
    /// ones running go on.
    fn close(&mut self, cx: &mut Context<Self>) {
        self.installs.update(cx, |s, cx| s.dismiss_ended(cx));
        cx.emit(DialogEvent::Close);
    }

    /// Esc closes the open method menu first.
    pub fn on_escape(&mut self, cx: &mut Context<Self>) -> bool {
        if self.menu.take().is_none() {
            self.close(cx);
        }
        cx.notify();
        true
    }

    /// The catalog ids shown, in the catalog's order.
    fn shown(&self) -> Vec<&'static EmulatorDefinition> {
        catalog().filter(|d| matches_query(d, &self.query)).collect()
    }

    pub fn debug_open_menu(&mut self, id: &str, cx: &mut Context<Self>) {
        self.menu = Some(id.to_string());
        self.debug_show(id, cx);
    }

    /// Scrolls the list to `id`'s row.
    pub fn debug_show(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(i) = self.shown().iter().position(|d| d.id == id) {
            self.list_scroll.scroll_to_item(i);
        }
        // The scroll needs the rows laid out once: one more frame.
        cx.spawn(async |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(400)).await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
        cx.notify();
    }

    pub fn debug_search(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |s, cx| s.set_value(text.to_string(), window, cx));
        self.query = text.trim().to_lowercase();
        cx.notify();
    }

    /// Starts installing `id` with its recommended option, as Install does.
    pub fn debug_install(&mut self, id: &str, cx: &mut Context<Self>) {
        self.install_when_ready = Some(id.to_string());
        self.install_pending(cx);
    }
}

impl Render for EmulatorInstallDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if crate::console::active() {
            return self.render_console(cx);
        }
        self.render_desktop(window, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::{activity, catalog, install, matches_query, system_line, Progress, System};

    #[test]
    fn search_finds_names_and_platforms() {
        let find = |q: &str| catalog().filter(|d| matches_query(d, q)).map(|d| d.id.as_str()).collect::<Vec<_>>();
        assert!(find("ps2").contains(&"pcsx2"));
        assert!(find("pcsx").contains(&"pcsx2"));
        assert!(find("nintendo").contains(&"dolphin"));
        assert!(!find("nintendo").contains(&"pcsx2"));
        assert_eq!(find("").len(), catalog().count());
        assert!(catalog().all(|d| d.id != "custom"));
    }

    #[test]
    fn the_activity_line_names_the_size_when_known() {
        let a = activity(Some(&Progress::Downloading { received: 51 * 1_048_576, total: Some(118 * 1_048_576) }));
        assert_eq!(a.text, "51 of 118 MB");
        assert!((a.fraction.unwrap() - 0.432).abs() < 0.01);
        assert!(activity(Some(&Progress::Line("x".into()))).raw);
        assert!(activity(None).fraction.is_none());
    }

    #[test]
    fn the_system_line_lists_what_this_computer_has() {
        let arch = System {
            runs_x86_64: true,
            family: install::Family::Arch,
            name: Some("Arch Linux".into()),
            pkexec: Some("/usr/bin/pkexec".into()),
            aur_helper: Some("yay".into()),
            terminal: Some(vec!["kitty".into()]),
            ..Default::default()
        };
        assert_eq!(system_line(&arch), "Arch Linux: AppImage, pacman, AUR (yay)");
    }
}
