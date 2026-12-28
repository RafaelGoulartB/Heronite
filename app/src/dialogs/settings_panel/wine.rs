use std::path::Path;

use futures::StreamExt;
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;
use heronite_launch::dxvk::{self, Action};
use heronite_launch::settings::GameSettings;
use heronite_launch::tools::Tool;
use heronite_launch::wine_tools::{build_tool_command, WineTool};
use heronite_launch::{PlanContext, SystemProbe};
use serde_json::Value;

use super::layout::Setting;
use super::logic::{self, RunKind};
use super::parts::{column, danger_text, help, rows, Rows};
use super::protondb::{best_ge, ProtonDb, Recommendation};
use super::{Notice, SettingsPanel, Target};
use crate::theme;
use crate::ui::controls::with_sub_rows;
use crate::ui::fields::SelectOption;
use heronite_wine::WineInstallation;

impl SettingsPanel {
    pub(super) fn native(&self) -> bool {
        matches!(&self.target, Target::Game(f) if f.run_kind == RunKind::Native)
    }

    /// A Steam game Steam starts as it is ([`RunKind::SteamDirect`]).
    pub(super) fn steam_direct(&self) -> bool {
        matches!(&self.target, Target::Game(f) if f.run_kind == RunKind::SteamDirect)
    }

    /// The game's own Windows drive: which one, its folder and its tools.
    pub(super) fn prefix_rows(&mut self, cx: &mut Context<Self>) -> Rows {
        let mut prefix = rows();
        let folder_label = if self.is_game() {
            prefix = prefix.field(self.prefix_menu(cx));
            tr!("Prefix folder")
        } else {
            tr!("Prefix")
        };
        prefix = prefix.field_help(
            self.path_row("winePrefix", Some(folder_label), true, tr!("Choose the Wine prefix folder"), false, cx),
            vec![help(tr!("The game's own Windows drive: its settings, saves and what winetricks installs."))],
        );
        if self.is_game() {
            prefix = prefix.child(self.tools_row(cx));
        }
        prefix
    }

    /// The switches of DXVK and what needs it. Heroic dims them ("Please
    /// wait...") while a tool is being installed.
    pub(super) fn dxvk_row(&self, setting: Setting, cx: &mut Context<Self>) -> AnyElement {
        let on = self.flag("autoInstallDxvk", false);
        let busy = self.tool_toggle.is_some();
        match setting {
            Setting::Dxvk => {
                let (about, needed) = self.dxvk_help();
                self.toggle_row("auto-dxvk", "autoInstallDxvk", false, "DXVK", Some(about), needed || busy, cx)
            }
            Setting::Vkd3d => self.toggle_row(
                "auto-vkd3d",
                "autoInstallVkd3d",
                false,
                "VKD3D",
                Some(tr!("DirectX 12 through Vulkan (needs DXVK)")),
                !on || busy,
                cx,
            ),
            _ => self.toggle_row(
                "auto-dxvk-nvapi",
                "autoInstallDxvkNvapi",
                false,
                "DXVK-NVAPI",
                Some(tr!("DLSS and other NVIDIA features (needs DXVK)")),
                !on || busy,
                cx,
            ),
        }
    }

    /// What DXVK's row says, and whether it has to stay on. While it is off it
    /// can always go on: a reset may bring DXVK-NVAPI back without it.
    pub(super) fn dxvk_help(&self) -> (&'static str, bool) {
        if self.flag("autoInstallDxvk", false) && (self.flag("autoInstallDxvkNvapi", false) || self.flag("autoInstallVkd3d", false)) {
            // DXVK-NVAPI is in another category.
            return (tr!("VKD3D and DXVK-NVAPI need it: to turn it off, turn off VKD3D here and DXVK-NVAPI in Graphics"), true);
        }
        (tr!("DirectX 9 to 11 through Vulkan, installed and kept up to date in the prefix"), false)
    }

    /// The Wayland driver and, under it, the HDR it makes possible.
    /// `disabled`: a Steam game whose launch options cannot change now.
    pub(super) fn wayland_row(&self, disabled: bool, cx: &mut Context<Self>) -> AnyElement {
        let on = self.flag("enableWineWayland", false);
        let about = if self.is_steam() {
            tr!("Proton 10 or newer, or GE-Proton")
        } else {
            tr!("Runs the game on Wayland instead of X11; needs a Wine build that has it")
        };
        let wayland = self.toggle_row("wayland", "enableWineWayland", false, tr!("Wayland driver"), Some(about), disabled, cx);
        // On without the driver (typed by hand): it can still be turned off.
        let usable = on || self.flag("enableHDR", false);
        let about = if usable { tr!("The screen and the game must support it") } else { tr!("Needs the Wayland driver") };
        let hdr = self.toggle_row("hdr", "enableHDR", false, "HDR", Some(about), disabled || !usable, cx);
        with_sub_rows(wayland, vec![hdr])
    }

    pub(super) fn sync_options(&self) -> ([&'static str; 5], usize) {
        let e = self.flag("enableEsync", self.is_steam());
        let f = self.flag("enableFsync", self.is_steam());
        let nt = self.flag("enableNtsync", f && e);
        let index = match (nt, f, e) {
            (true, true, true) => 0,
            (true, _, _) => 1,
            (_, true, _) => 2,
            (_, _, true) => 3,
            _ => 4,
        };
        ([tr!("Auto"), "NTSync", "Fsync", "Esync", tr!("Off")], index)
    }

    pub(super) fn set_sync(&mut self, i: usize, cx: &mut Context<Self>) {
        self.set_all(
            vec![
                ("enableNtsync", Value::Bool(matches!(i, 0 | 1))),
                ("enableFsync", Value::Bool(matches!(i, 0 | 2))),
                ("enableEsync", Value::Bool(matches!(i, 0 | 2 | 3))),
            ],
            cx,
        );
    }

    pub(super) fn sync_select(&self, disabled: bool, cx: &mut Context<Self>) -> Div {
        let (names, current) = self.sync_options();
        let items = names.iter().enumerate().map(|(i, n)| (SharedString::from(*n), i == current)).collect();
        self.select_row("sync", None, names[current].to_string(), items, disabled, cx, |this, i, _, cx| {
            this.set_sync(i, cx);
        })
    }

    pub(super) fn anticheat_rows(&self, cx: &mut Context<Self>) -> Rows {
        let note = |on: bool, installed: bool| (on && !installed).then(|| tr!("Downloaded before the next launch"));
        let be = note(self.flag("battlEyeRuntime", false), self.runtimes.0);
        let eac = note(self.flag("eacRuntime", false), self.runtimes.1);
        rows().child(self.toggle_row("battleye", "battlEyeRuntime", false, "BattlEye", be, false, cx)).child(self.toggle_row(
            "eac",
            "eacRuntime",
            false,
            "Easy Anti-Cheat",
            eac,
            false,
            cx,
        ))
    }

    pub(super) fn wine_version_field(&self, cx: &mut Context<Self>) -> Div {
        if let Some(message) = self.xodus_notice() {
            return help(message);
        }
        let current = self.wine_version();
        let loading = self.wine_list.is_none();
        let list = self.wine_list.clone().unwrap_or_default();
        let options = logic::wine_options(&list, &current);
        let selected = options.iter().position(|w| w.name == current.name).unwrap_or(0);
        let shown = if loading && list.is_empty() { tr!("Loading\u{2026}").to_string() } else { logic::display_wine_name(&current.name) };
        let items: Vec<SelectOption> = options
            .iter()
            .enumerate()
            .map(|(i, w)| SelectOption {
                label: logic::display_wine_name(&w.name).into(),
                selected: i == selected,
                dot: None,
                group: Some(logic::wine_group(w).into()),
                note: (self.global_wine.as_deref() == Some(w.name.as_str())).then(|| tr!("default").into()),
                ..Default::default()
            })
            .collect();
        let field =
            self.select_menu_row("wine-version", Some(tr!("Version")), shown, items, loading && list.is_empty(), cx, |this, i, _, cx| {
                this.pick_wine(i, cx)
            });
        let mut col = column().gap(px(6.)).child(field);
        if !loading && list.is_empty() {
            col = col.child(danger_text(tr!("No Wine version was found, download one from the Wine Manager")));
        }
        if !list.is_empty() && !Path::new(&current.bin).exists() {
            col = col.child(danger_text(tr!("This Wine path does not work. Choose another one.")));
        }
        col = col.child(self.path_note("wine-bin-path", &current.bin, cx));
        let rec = self.wine_recommendation(&options, &current);
        if let Some(row) = self.protondb_row(rec, cx, Self::pick_wine) {
            col = col.child(div().border_t_1().border_color(theme::ink_a(0.06)).mt(px(4.)).child(row));
        }
        col
    }

    /// `drive_c` of the game's prefix (`pfx/drive_c` in a Proton one).
    pub(super) fn open_wine_prefix(&mut self, cx: &mut Context<Self>) {
        let dir = std::path::PathBuf::from(heronite_data::game_config::expand_tilde(&self.text("winePrefix"), &self.home));
        let target = [dir.join("pfx/drive_c"), dir.join("drive_c"), dir.clone()].into_iter().find(|d| d.is_dir());
        let res = match target {
            Some(d) => crate::pages::settings::open_folder(&d).map_err(|e| format!("{}: {e}", d.display())),
            None => Err(tr!("The prefix does not exist yet: it is created the first time the game runs.").to_string()),
        };
        if let Err(e) = res {
            self.notice = Some(Notice { text: e.into(), error: true });
            cx.notify();
        }
    }

    /// For games run through Wine: the newest GE-Proton, whatever the
    /// tier (umu runs them like Steam would; GE carries the extra fixes).
    pub(super) fn wine_recommendation(&self, options: &[WineInstallation], current: &WineInstallation) -> Option<Recommendation> {
        let ProtonDb::Tier(tier) = &self.protondb else { return None };
        if tier == "pending" || !self.is_game() {
            return None;
        }
        let names: Vec<String> = options.iter().map(|w| logic::display_wine_name(&w.name)).collect();
        Some(match best_ge(names.iter().map(String::as_str)) {
            Some(i) => Recommendation { label: names[i].clone(), index: Some(i), in_use: options[i].name == current.name },
            None => Recommendation { label: "GE-Proton".into(), index: None, in_use: false },
        })
    }

    /// Picks entry `index` of the Wine menu.
    pub(super) fn pick_wine(&mut self, index: usize, cx: &mut Context<Self>) {
        let list = self.wine_list.clone().unwrap_or_default();
        if let Some(w) = logic::wine_options(&list, &self.wine_version()).get(index) {
            self.set("wineVersion", logic::wine_to_value(w), cx);
        }
    }

    fn tools_row(&mut self, cx: &mut Context<Self>) -> Div {
        let busy = self.tool_busy;
        let idle = busy.is_none();
        let label =
            |name: &'static str, text: &'static str| if busy == Some(name) { tr!("{text} (running)", text) } else { text.to_string() };
        div().flex().flex_col().gap(px(8.)).py(px(12.)).child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(8.))
                .child(self.outline_button("tool-winecfg", &label("winecfg", "Winecfg"), idle, cx, |this, _, cx| {
                    this.run_tool("winecfg", WineTool::Winecfg, cx)
                }))
                .child(self.outline_button("tool-winetricks", &label("winetricks", "Winetricks"), idle, cx, |this, window, cx| {
                    this.open_winetricks(window, cx)
                }))
                .child(self.run_exe_button("tool-runexe", &label("runexe", tr!("Run .exe in prefix")), idle, cx))
                .child(self.outline_button("tool-openpfx", tr!("Open prefix folder"), true, cx, |this, _, cx| this.open_wine_prefix(cx))),
        )
    }

    /// Starts a Wine tool for this game: builds the command off the UI thread
    /// and waits for the program on its own thread.
    pub(super) fn run_tool(&mut self, name: &'static str, tool: WineTool, cx: &mut Context<Self>) {
        let Some(app) = self.facts().map(|f| f.app_name.clone()) else { return };
        if self.tool_busy.is_some() {
            return;
        }
        let special = self.steam_tool_settings().or_else(|| self.xbox_tool_settings());
        if (self.is_steam() || self.is_xbox_pc()) && special.is_none() {
            return;
        }
        // A program run in the prefix is offered again next time (prefix_programs.rs).
        let remember = match &tool {
            WineTool::RunExe(exe) => self.run_exe_prefix().map(|prefix| (prefix, exe.clone())),
            _ => None,
        };
        self.tool_busy = Some(name);
        self.notice = None;
        if let Some((prefix, exe)) = remember {
            self.remember_exe(prefix, exe, cx);
        }
        let (paths, home) = (self.paths.clone(), self.home.clone());
        let (tx, rx) = futures::channel::oneshot::channel();
        std::thread::spawn(move || {
            let res = match special {
                Some(settings) => run_settings_tool(&paths, &settings, &tool),
                None => run_tool_blocking(&paths, &home, &app, &tool),
            };
            let _ = tx.send(res);
        });
        cx.spawn(async move |this, cx| {
            let res = rx.await.unwrap_or_else(|_| Err(tr!("The tool was interrupted").into()));
            this.update(cx, |this, cx| {
                this.tool_busy = None;
                this.notice = Some(match res {
                    Ok(text) => Notice { text: text.into(), error: false },
                    Err(text) => Notice { text: text.into(), error: true },
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
}

/// The prefix tool behind an "Auto Install/Update ..." setting.
pub(super) fn prefix_tool(key: &str) -> Option<Tool> {
    match key {
        "autoInstallDxvk" => Some(Tool::Dxvk),
        "autoInstallDxvkNvapi" => Some(Tool::DxvkNvapi),
        "autoInstallVkd3d" => Some(Tool::Vkd3d),
        _ => None,
    }
}

enum ToolMsg {
    Progress(String),
    Done(Result<dxvk::Outcome, String>),
}

fn outcome_text(tool: Tool, outcome: &dxvk::Outcome) -> String {
    let name = tool.label();
    match outcome {
        dxvk::Outcome::Installed(version) => tr!("{name} {version} installed in the prefix.", name, version),
        dxvk::Outcome::AlreadyInstalled(version) => tr!("{name} {version} is already installed in the prefix.", name, version),
        dxvk::Outcome::Removed => tr!("{name} removed from the prefix.", name),
        dxvk::Outcome::Skipped(why) => tr!("{name} not changed in the prefix: {why}.", name, why),
    }
}

impl SettingsPanel {
    /// Prefix tools must use the same Xodus fallback as Play, even before
    /// the player has saved a version for this game.
    pub(super) fn xbox_tool_settings(&self) -> Option<GameSettings> {
        if !self.is_xbox_pc() || self.xodus_notice().is_some() {
            return None;
        }
        let mut settings = GameSettings::from_map(&self.settings, &self.home).with_xodus(self.wine_version().into());
        settings.sandbox.enabled = self.sandbox_local.get("enabled").and_then(Value::as_bool).unwrap_or(false);
        Some(settings)
    }

    /// After the switch `key` was saved as `on`: installs (or removes) the tool
    /// in the prefix on a background thread, like Heroic's `toggleDXVK` & co.
    /// Nothing happens when Heroic would not do it either (Proton, GPTK...).
    /// When the install fails the switch goes back, as in Heroic.
    pub(super) fn apply_tool_toggle(&mut self, key: &'static str, tool: Tool, on: bool, cx: &mut Context<Self>) {
        let settings = self.xbox_tool_settings().unwrap_or_else(|| GameSettings::from_map(&self.settings, &self.home));
        let Some(action) = dxvk::toggle_action(tool, &settings.wine_version, on) else { return };
        self.tool_toggle = Some(key);
        let name = tool.label();
        let wait = if action == Action::Install { tr!("Installing {name}…", name) } else { tr!("Removing {name}…", name) };
        self.notice = Some(Notice { text: wait.into(), error: false });
        let paths = self.paths.clone();
        let (tx, mut rx) = futures::channel::mpsc::unbounded();
        std::thread::spawn(move || {
            let progress_tx = tx.clone();
            let res = crate::runtime::toggle_tool_blocking(&paths, &settings, tool, action, &move |m| {
                let _ = progress_tx.unbounded_send(ToolMsg::Progress(m));
            });
            let _ = tx.unbounded_send(ToolMsg::Done(res));
        });
        cx.spawn(async move |this, cx| {
            let mut finished = false;
            while let Some(msg) = rx.next().await {
                let done = matches!(msg, ToolMsg::Done(_));
                this.update(cx, |this, cx| {
                    match msg {
                        ToolMsg::Progress(text) => this.notice = Some(Notice { text: text.into(), error: false }),
                        ToolMsg::Done(Ok(outcome)) => {
                            this.tool_toggle = None;
                            this.notice = Some(Notice { text: outcome_text(tool, &outcome).into(), error: false });
                        }
                        ToolMsg::Done(Err(e)) => {
                            this.tool_toggle = None;
                            this.set(key, Value::Bool(!on), cx);
                            let text = if action == Action::Install {
                                tr!("Could not install {name}: {error}. The setting was left unchanged.", name, error = e)
                            } else {
                                tr!("Could not remove {name}: {error}. The setting was left unchanged.", name, error = e)
                            };
                            this.notice = Some(Notice { text: text.into(), error: true });
                        }
                    }
                    cx.notify();
                })
                .ok();
                if done {
                    finished = true;
                    break;
                }
            }
            if !finished {
                // The worker died without reporting.
                this.update(cx, |this, cx| {
                    this.tool_toggle = None;
                    this.notice = Some(Notice { text: tr!("{name} stopped unexpectedly.", name).into(), error: true });
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
        cx.notify();
    }
}

/// Builds and runs a tool, waiting for it to exit. Never called by tests.
fn run_tool_blocking(paths: &heronite_data::DataPaths, home: &str, app: &str, tool: &WineTool) -> Result<String, String> {
    let map = heronite_data::game_config::load_game(paths, app, home);
    let settings = GameSettings::from_map(&map, home);
    // A new prefix is created first so shared folders get their drive letters.
    heronite_launch::shared_folders::create_prefix_first(&PlanContext::load(paths), &SystemProbe, &settings)?;
    run_settings_tool(paths, &settings, tool)
}

fn run_settings_tool(paths: &heronite_data::DataPaths, settings: &GameSettings, tool: &WineTool) -> Result<String, String> {
    let ctx = PlanContext::load(paths);
    let built = build_tool_command(&ctx, &SystemProbe, settings, tool)?;
    // While the game plays in its sandbox, the tool joins it.
    let file = match tool {
        WineTool::RunExe(path) => Some(path.as_str()),
        _ => None,
    };
    let c = &heronite_launch::sandbox::into_running(built.command.clone(), &settings.wine_prefix, file)?;
    let mut cmd = std::process::Command::new(&c.program);
    heronite_launch::wine::drop_host_certs(c, &mut cmd);
    cmd.args(&c.args)
        .envs(&c.env)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    if let Some(dir) = c.cwd.as_deref().filter(|d| Path::new(d).is_dir()) {
        cmd.current_dir(dir);
    }
    let mut child = cmd.spawn().map_err(|e| tr!("Could not start {program}: {error}", program = c.program, error = e))?;
    let status = child.wait().map_err(|e| format!("{}: {e}", c.program))?;
    let name = match tool {
        WineTool::Winecfg => Some("Winecfg"),
        WineTool::Winetricks => Some("Winetricks"),
        WineTool::RunExe(_) => None,
    };
    let mut text = match (name, status.success()) {
        (Some(name), true) => tr!("{name} finished.", name),
        (Some(name), false) => tr!("{name} exited with {status}.", name, status),
        (None, true) => tr!("The program finished.").to_string(),
        (None, false) => tr!("The program exited with {status}.", status),
    };
    for n in built.notes {
        text.push_str(&format!(" {n}."));
    }
    Ok(text)
}
