mod advanced;
mod antimicrox;
mod available;
mod changes;
mod companions;
mod console;
mod desktop;
mod fixes;
mod folds;
mod fps_limit;
mod frame_gen;
mod gamescope;
mod general;
mod gpu;
mod launch_preview;
mod layout;
pub mod logic;
mod lsfg;
mod mako;
mod other;
mod parts;
mod prefix_menu;
mod prefix_programs;
mod presets;
mod protondb;
mod replay;
mod reshade;
pub(super) mod sandbox;
mod sandbox_paths;
mod saves;
mod shared_folders;
mod steam;
mod steam_mangohud;
mod wine;
mod winetricks;

pub use mako::quality_label;

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use gpui_kit::base::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::game_config::{self, Settings};
use heronite_data::{store_folders, DataPaths};
use heronite_i18n::{n_, tr};
use heronite_wine::WineInstallation;
use serde_json::{json, Value};

use crate::theme;
use crate::ui::fields::new_input;

pub use general::GlobalView;
pub use logic::{GameFacts, Section};
pub use reshade::focus_reshade;
pub(crate) use reshade::Place as ReshadePlace;

/// What the settings are bound to.
#[derive(Clone, Debug)]
pub enum Target {
    Game(GameFacts),
    Defaults,
}

/// What the panel shows of its settings.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub enum View {
    /// The category it is on.
    #[default]
    Section,
    /// What differs from the defaults, in every category.
    Changed,
    /// What a search finds, in every category.
    Search(String),
}

pub enum PanelEvent {
    /// The panel asks its host for this category (a link to it, or a page
    /// that opens there).
    Open(Section),
}

impl EventEmitter<PanelEvent> for SettingsPanel {}

#[derive(Clone, Copy)]
enum Bind {
    Str {
        key: &'static str,
        trim: bool,
    },
    Gamescope {
        field: &'static str,
        digits: bool,
    },
    /// Scratch input (a "new row" form), never saved by itself.
    Scratch,
    SteamLine,
    Fps {
        key: &'static str,
    },
}

const RESHADE_KEYS: &str = heronite_launch::reshade::KEY_ENABLED;

fn with_reshade_keys(mut parsed: Settings, current: &Settings) -> Settings {
    parsed.extend(current.iter().filter(|(k, _)| k.starts_with(RESHADE_KEYS)).map(|(k, v)| (k.clone(), v.clone())));
    parsed
}

const fn s(key: &'static str) -> Bind {
    Bind::Str { key, trim: true }
}

const INPUTS: &[(&str, Bind, &str)] = &[
    ("launcherArgs", Bind::Str { key: "launcherArgs", trim: false }, n_!("Like -nolauncher")),
    ("winePrefix", s("winePrefix"), ""),
    ("crossoverBottle", s("wineCrossoverBottle"), ""),
    ("targetExe", s("targetExe"), n_!("Select EXE...")),
    ("beforeScript", s("beforeLaunchScriptPath"), n_!("Select script ...")),
    ("afterScript", s("afterLaunchScriptPath"), n_!("Select script ...")),
    ("language", Bind::Str { key: "language", trim: true }, n_!("Like pt-BR")),
    ("fps.limit", Bind::Fps { key: heronite_launch::fps_limit::KEY_LIMIT }, n_!("No limit")),
    ("fps.noFocus", Bind::Fps { key: heronite_launch::fps_limit::KEY_NO_FOCUS }, n_!("No limit")),
    ("savesPath", s("savesPath"), n_!("Select the exact save games folder")),
    ("umuId", s("heroniteUmuId"), n_!("Automatic")),
    ("preset.name", Bind::Scratch, n_!("Preset name")),
    ("gs.gameWidth", Bind::Gamescope { field: "gameWidth", digits: true }, ""),
    ("gs.gameHeight", Bind::Gamescope { field: "gameHeight", digits: true }, ""),
    ("gs.upscaleWidth", Bind::Gamescope { field: "upscaleWidth", digits: true }, ""),
    ("gs.upscaleHeight", Bind::Gamescope { field: "upscaleHeight", digits: true }, ""),
    ("gs.additionalOptions", Bind::Gamescope { field: "additionalOptions", digits: false }, ""),
    ("defaultInstallPath", s("defaultInstallPath"), ""),
    ("defaultWinePrefixDir", s("defaultWinePrefixDir"), ""),
    ("defaultSteamPath", s("defaultSteamPath"), ""),
    ("altLegendaryBin", s("altLegendaryBin"), n_!("Using built-in Legendary binary...")),
    ("altGogdlBin", s("altGogdlBin"), n_!("Using built-in gogdl binary...")),
    ("altNileBin", s("altNileBin"), n_!("Using built-in nile binary...")),
    ("env.key", Bind::Scratch, n_!("NAME")),
    ("env.value", Bind::Scratch, n_!("VALUE")),
    ("wrap.exe", Bind::Scratch, n_!("New Wrapper")),
    ("wrap.args", Bind::Scratch, n_!("Wrapper Arguments")),
    ("steamLine", Bind::SteamLine, n_!("Empty: Steam's defaults")),
    ("steamLaunchCommand", s(heronite_launch::steam_command::KEY), heronite_launch::steam_command::DEFAULT),
    ("select.filter", Bind::Scratch, n_!("Search\u{2026}")),
    ("wt.search", Bind::Scratch, n_!("Search components\u{2026}")),
    ("reshade.repo", Bind::Scratch, "https://github.com/…"),
];

/// Outcome line shown under a category (tool started, sync result, errors).
#[derive(Clone)]
pub struct Notice {
    pub text: SharedString,
    pub error: bool,
}

#[derive(Default)]
pub struct SavesState {
    pub detecting: bool,
    pub detect_tried: bool,
    pub syncing: bool,
    pub mode: usize,
    pub output: Option<Vec<String>>,
    pub gog: GogSaves,
}

/// The save folders of a GOG game (GOG's cloud saves).
#[derive(Default)]
pub struct GogSaves {
    /// `None` until the first load ends.
    pub locations: Option<Result<Vec<heronite_gog::saves::SaveLocation>, String>>,
    pub loading: bool,
}

pub struct SettingsPanel {
    pub(super) paths: DataPaths,
    pub(super) home: String,
    pub(super) target: Target,
    pub(super) section: Section,
    /// The categories the host offers, in order.
    sections: Vec<Section>,
    view: View,
    /// "More options" is open.
    more_open: bool,
    /// Less used settings out of "More options" since the category was opened,
    /// because they are changed.
    raised: HashSet<layout::Setting>,
    /// The text fields no longer say what the settings hold.
    inputs_stale: bool,
    /// Which global view the General section shows (Settings page).
    pub(super) global_view: GlobalView,
    /// Effective values (defaults overlaid with the game's own).
    pub(super) settings: Settings,
    /// `None` while the Wine list loads.
    pub(super) wine_list: Option<Vec<WineInstallation>>,
    /// The prefixes on this machine, for the prefix menu (`None` while read).
    pub(super) prefix_list: Option<Vec<heronite_wine::prefixes::Prefix>>,
    /// Id of the select whose menu is open.
    pub(super) open_select: Option<&'static str>,
    /// The technical paths ("Show path") are spelled out.
    pub(super) show_paths: bool,
    /// The path whose "Copy path" was just clicked (it says "Copied"), and
    /// the wait before it reads "Copy path" again.
    pub(super) path_copied: Option<&'static str>,
    pub(super) path_copied_task: Option<Task<()>>,
    pub(super) inputs: HashMap<&'static str, Entity<InputState>>,
    pub(super) notice: Option<Notice>,
    confirm_reset: bool,
    /// Name of the Wine tool running.
    pub(super) tool_busy: Option<&'static str>,
    /// The programs the open "Run .exe in prefix" menu offers.
    pub(super) recent_exes: Vec<String>,
    /// Whether the pointer is on a "Run .exe in prefix" button (a click there toggles its menu).
    pub(super) run_exe_hover: bool,
    /// The prefix [`Self::recent_exes`] was read for (`None`: not read yet).
    pub(super) recent_exes_prefix: Option<String>,
    winetricks: Option<winetricks::WinetricksPage>,
    /// An Epic game's other ways to start.
    pub(super) launch_options: Vec<heronite_launch::launch_option::LaunchOption>,
    host_rows: console::HostRows,
    console_list: crate::console::list::ListNav,
    /// The row that had the focus, by place and id ([`Self::follow_row`]).
    console_at: Option<(usize, SharedString)>,
    console_layer: crate::console::Layer,
    console_active: bool,
    /// Setting whose DXVK/VKD3D/NVAPI install or removal is running.
    pub(super) tool_toggle: Option<&'static str>,
    /// The graphics cards and driver layers (`None` while looked at).
    pub(super) machine: Option<std::sync::Arc<heronite_launch::gpu::detect::Machine>>,
    /// What the game's Proton offers Graphics and Performance: `(its bin, features)`.
    pub(super) proton_features: Option<(String, heronite_launch::gpu::detect::ProtonFeatures)>,
    pub(super) gamescope_installed: bool,
    /// The settings opened or closed with their chevron ([`folds`]).
    folds: HashMap<&'static str, bool>,
    pub(super) mangohud_installed: bool,
    /// Game defaults' MangoHud in Steam games (Also in Steam games).
    pub(super) steam_hud: steam_mangohud::SteamHud,
    pub(super) runtimes: (bool, bool),
    /// Frame generation on this machine (`None` while looked for).
    pub(super) lsfg: Option<heronite_launch::lsfg::Install>,
    pub(super) lsfg_ui: Option<String>,
    mako: mako::MakoUi,
    fg_last: Option<heronite_launch::frame_gen::Method>,
    reshade: reshade::ReshadeUi,
    /// The umu database, for the Game fixes section (`None` while read).
    pub(super) umu: Option<fixes::UmuData>,
    /// Why the sandbox cannot run here (`None` while looked at; `Some(None)`: it can).
    pub(super) sandbox_host: Option<Option<String>>,
    /// Detailed sandbox policy controls start collapsed for a simple first view.
    pub(super) sandbox_advanced_open: bool,
    pub(super) sandbox_path_open: Option<usize>,
    pub(super) sandbox_local: serde_json::Map<String, Value>,
    /// The launch presets of every game.
    pub(super) presets: Vec<heronite_data::launch_presets::Preset>,
    pub(super) env_error: String,
    /// The environment variables edited as text (`NAME=value` lines), while open.
    pub(super) env_text: Option<Entity<gpui_kit::base::input::TextareaState>>,
    pub(super) saves: SavesState,
    steam: Option<steam::SteamState>,
    protondb: protondb::ProtonDb,
    /// Name of the Wine version new games get (marked in a game's menu).
    pub(super) global_wine: Option<String>,
    /// What the target would have without its own values (the factory values
    /// for the defaults themselves): the base of the changed marks.
    inherited: Option<Settings>,
    preview: launch_preview::PreviewState,
    debounce: HashMap<&'static str, Task<()>>,
    queue: Vec<(String, Value)>,
    writing: bool,
    _subs: Vec<Subscription>,
}

impl SettingsPanel {
    pub fn new(paths: DataPaths, target: Target, section: Section, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let home = crate::env::home().unwrap_or_else(|| "/".into());
        let sandbox_local = match &target {
            Target::Game(f) => game_config::game_overrides(&paths, &f.app_name)
                .get(heronite_launch::sandbox::KEY)
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default(),
            Target::Defaults => Default::default(),
        };
        let steam_app = match &target {
            Target::Game(f) => f.steam_app_id.clone(),
            Target::Defaults => None,
        };
        // Windows: only Steam's launch options are Steam's; the rest is ours.
        let steam_line_only = matches!(&target, Target::Game(f) if f.run_kind == logic::RunKind::SteamDirect);
        let steam_settings = steam_app.is_some() && !steam_line_only;
        // A store client's game: the client's settings under the game's own.
        let of_client = match &target {
            Target::Game(f) => f.client.map(|c| heronite_launch::client_game::load(&paths, c, &f.app_name, &home)),
            Target::Defaults => None,
        };
        let (client_settings, client_inherited) = of_client.map(|s| (s.settings, s.inherited)).unzip();
        let settings = match &target {
            _ if client_settings.is_some() => client_settings.unwrap_or_default(),
            // Filled from Steam once it is read; ReShade's keys are ours.
            Target::Game(f) if steam_settings => {
                let mut s = heronite_steam::options::defaults();
                s.extend(game_config::load_game(&paths, &f.app_name, &home).into_iter().filter(|(k, _)| k.starts_with(RESHADE_KEYS)));
                s
            }
            Target::Game(f) => game_config::load_game(&paths, &f.app_name, &home),
            Target::Defaults => game_config::load_global(&paths, &home),
        };
        let mut inputs = HashMap::new();
        let mut subs = Vec::new();
        for (id, bind, placeholder) in INPUTS {
            let initial = bound_text(&settings, bind);
            let input = new_input(window, cx, &initial, tr(placeholder));
            if !matches!(bind, Bind::Scratch) {
                let id: &'static str = id;
                let digits = matches!(bind, Bind::Gamescope { digits: true, .. } | Bind::Fps { .. });
                subs.push(cx.subscribe_in(&input, window, move |this, state, ev: &InputEvent, window, cx| match ev {
                    InputEvent::Change => {
                        if matches!(bind, Bind::SteamLine) {
                            return;
                        }
                        if digits {
                            let text = state.read(cx).value().to_string();
                            let clean = logic::digits_only(&text);
                            if clean != text {
                                state.update(cx, |s, cx| s.set_value(clean, window, cx));
                            }
                        }
                        this.schedule_commit(id, cx);
                        cx.notify();
                    }
                    InputEvent::Blur | InputEvent::PressEnter { .. } => {
                        this.debounce.remove(id);
                        this.commit(id, cx);
                    }
                    _ => {}
                }));
            }
            if *id == "select.filter" || *id == "wt.search" {
                // The open menu narrows as the search changes.
                subs.push(cx.subscribe_in(&input, window, |_, _, ev: &InputEvent, _, cx| {
                    if matches!(ev, InputEvent::Change) {
                        cx.notify();
                    }
                }));
            }
            inputs.insert(*id, input);
        }
        let inherited = match &target {
            _ if client_inherited.is_some() => client_inherited,
            _ if steam_settings => Some(heronite_steam::options::defaults()),
            Target::Game(_) => Some(game_config::default_game_settings(&game_config::load_global(&paths, &home), false, &home)),
            Target::Defaults => Some(game_config::factory_defaults(&home)),
        };
        let sections = match &target {
            Target::Game(f) => f.sections(),
            Target::Defaults => logic::default_sections().to_vec(),
        };
        let tools = paths.tools_dir();
        let runtimes = (tools.join("runtimes/battleye_runtime").exists(), tools.join("runtimes/eac_runtime").exists());
        let mut this = Self {
            paths,
            home,
            target,
            section,
            sections,
            view: View::default(),
            // `HERONITE_DEBUG_MORE_OPTIONS=1`: "More options" starts open.
            more_open: crate::env::flag("HERONITE_DEBUG_MORE_OPTIONS"),
            raised: HashSet::new(),
            inputs_stale: false,
            global_view: GlobalView::default(),
            settings,
            wine_list: None,
            prefix_list: None,
            // `HERONITE_DEBUG_SHOW_PATHS=1`: the paths start shown.
            show_paths: crate::env::flag("HERONITE_DEBUG_SHOW_PATHS"),
            path_copied: None,
            path_copied_task: None,
            // `HERONITE_DEBUG_OPEN_SELECT=steam-tool|wine-version|fps-method|gpu-device`: that menu starts open.
            open_select: match crate::env::value("HERONITE_DEBUG_OPEN_SELECT").as_deref() {
                Some("steam-tool") => Some("steam-tool"),
                Some("wine-version") => Some("wine-version"),
                Some("fps-method") => Some("fps-method"),
                Some("gpu-device") => Some("gpu-device"),
                _ => None,
            },
            inputs,
            notice: None,
            // `HERONITE_DEBUG_ASK_RESET=1`: "Reset this category" starts asked (screenshots).
            confirm_reset: crate::env::flag("HERONITE_DEBUG_ASK_RESET"),
            tool_busy: None,
            recent_exes: Vec::new(),
            run_exe_hover: false,
            recent_exes_prefix: None,
            winetricks: None,
            launch_options: Vec::new(),
            tool_toggle: None,
            machine: None,
            proton_features: None,
            // `HERONITE_DEBUG_GAMESCOPE=1`: as if gamescope were installed (`=open`: and its settings shown).
            gamescope_installed: crate::env::flag("HERONITE_DEBUG_GAMESCOPE")
                || heronite_launch::Probe::which(&heronite_launch::SystemProbe, "gamescope").is_some(),
            folds: (crate::env::value("HERONITE_DEBUG_GAMESCOPE").as_deref() == Some("open"))
                .then_some((folds::GAMESCOPE, true))
                .into_iter()
                .collect(),
            // `HERONITE_DEBUG_NO_MANGOHUD=1`: as if MangoHud were not installed.
            steam_hud: Default::default(),
            mangohud_installed: !crate::env::flag("HERONITE_DEBUG_NO_MANGOHUD")
                && heronite_launch::Probe::which(&heronite_launch::SystemProbe, "mangohud").is_some(),
            runtimes,
            lsfg: None,
            lsfg_ui: None,
            mako: Default::default(),
            fg_last: None,
            reshade: Default::default(),
            umu: None,
            sandbox_host: None,
            sandbox_advanced_open: false,
            sandbox_path_open: None,
            sandbox_local,
            presets: Vec::new(),
            env_error: String::new(),
            env_text: None,
            saves: SavesState::default(),
            steam: steam_app.map(|id| steam::SteamState::new(id, steam_line_only)),
            protondb: protondb::ProtonDb::Off,
            global_wine: None,
            inherited,
            preview: Default::default(),
            debounce: HashMap::new(),
            queue: Vec::new(),
            writing: false,
            host_rows: Default::default(),
            console_list: Default::default(),
            console_layer: Default::default(),
            console_at: None,
            console_active: true,
            _subs: subs,
        };
        let wine = this.facts().is_some_and(|f| matches!(f.run_kind, logic::RunKind::Steam | logic::RunKind::Wine));
        if wine && !this.is_xbox_pc() {
            this.load_protondb(cx);
        }
        if this.facts().is_some_and(|f| f.run_kind == logic::RunKind::Wine) {
            this.global_wine = Some(logic::wine_of(&game_config::load_global(&this.paths, &this.home)).name);
        }
        this.load_lsfg(cx);
        this.load_mako(cx);
        // `HERONITE_DEBUG_STEAM_MANGOHUD=1`: Game defaults bring the Steam games in line as they open.
        if crate::env::flag("HERONITE_DEBUG_STEAM_MANGOHUD") {
            this.steam_mangohud_changed(heronite_launch::mangohud::steam::KEY, cx);
        }
        if this.section == Section::Graphics {
            this.load_reshade(false, cx);
        }
        this.load_gpu(cx);
        this.load_presets(cx);
        if this.facts().is_some_and(|f| f.run_kind == logic::RunKind::Wine) && !this.is_xbox_pc() {
            this.load_umu(cx);
        }
        if this.sections.contains(&Section::Sandbox) {
            this.load_sandbox_host(cx);
        }
        if this.steam_line_only() {
            this.load_steam(cx);
            this.watch_steam(cx);
        }
        if this.is_steam() {
            // Debug settings are applied once Steam was read.
            this.load_steam(cx);
            this.watch_steam(cx);
            return this;
        }
        this.load_wine_list(cx);
        if let Some(app) = this.facts().filter(|f| f.runner == "legendary").map(|f| f.app_name.clone()) {
            this.launch_options = heronite_epic::launch_options::list(&this.paths, &app);
        }
        if this.facts().is_some_and(|f| f.is_gog()) {
            // A manual sync runs in the service: redraw when it starts and ends.
            let service = crate::services::downloads(cx);
            this._subs.push(cx.observe(&service, |_, _, cx| cx.notify()));
        }
        if this.is_game() && !this.native() {
            this.load_prefix_list(cx);
        }
        this.maybe_detect_saves(window, cx);
        this.apply_debug_settings(cx);
        // `HERONITE_DEBUG_ENV_TEXT=1`: the variables start open as text.
        if crate::env::flag("HERONITE_DEBUG_ENV_TEXT") {
            this.open_env_text(window, cx);
        }
        // `HERONITE_DEBUG_PREVIEW=1`: "How the game starts" starts open.
        if crate::env::flag("HERONITE_DEBUG_PREVIEW") && this.has_preview() {
            this.open_preview(cx);
        }
        // `HERONITE_DEBUG_WINETRICKS=1`: the Winetricks page starts open.
        if crate::env::flag("HERONITE_DEBUG_WINETRICKS") && this.is_game() {
            this.open_winetricks(window, cx);
        }
        this.note_tray_at_start();
        this
    }

    fn apply_debug_settings(&mut self, cx: &mut Context<Self>) {
        let Some(spec) = crate::env::value("HERONITE_DEBUG_SETTINGS_SET") else { return };
        for pair in spec.split(',') {
            if let Some((k, v)) = pair.split_once('=') {
                // JSON when it parses, else a plain string (no quotes through the shell).
                let value = serde_json::from_str::<Value>(v).unwrap_or_else(|_| Value::String(v.to_string()));
                match k.trim().strip_prefix("gamescope.") {
                    Some(field) => self.set_gamescope(field, value, cx),
                    None => self.set(k.trim(), value, cx),
                }
            }
        }
    }

    /// Shows category `section` (closing open menus).
    pub fn set_section(&mut self, section: Section, window: &mut Window, cx: &mut Context<Self>) {
        if self.section != section || self.view != View::Section {
            self.section = section;
            self.view = View::Section;
            self.close_menus();
            self.maybe_detect_saves(window, cx);
            if section == Section::Graphics {
                self.need_reshade(cx);
            }
            cx.notify();
        }
    }

    /// Shows "Changed", the results of a search, or the category again.
    pub fn set_view(&mut self, view: View, cx: &mut Context<Self>) {
        if self.view != view {
            if matches!(view, View::Search(_)) {
                self.need_reshade(cx);
            }
            self.view = view;
            // What was closed may hold what is listed now.
            if self.view != View::Section {
                self.folds.retain(|_, open| *open);
            }
            self.close_menus();
            cx.notify();
        }
    }

    pub fn view(&self) -> &View {
        &self.view
    }

    /// The categories the host offers (fewer than the game has: the sandbox of
    /// a game that is not in it).
    pub fn set_sections(&mut self, sections: Vec<Section>) {
        self.sections = sections;
    }

    fn close_menus(&mut self) {
        self.more_open = false;
        self.raised.clear();
        self.console_at = None;
        self.open_select = None;
        self.notice = None;
        self.confirm_reset = false;
        self.env_error.clear();
    }

    fn need_reshade(&mut self, cx: &mut Context<Self>) {
        if self.reshade.overview.is_none() {
            self.load_reshade(false, cx);
        }
    }

    pub(super) fn is_game(&self) -> bool {
        matches!(self.target, Target::Game(_))
    }

    pub(super) fn facts(&self) -> Option<&GameFacts> {
        match &self.target {
            Target::Game(f) => Some(f),
            Target::Defaults => None,
        }
    }

    /// The store client that starts the game (`logic::RunKind::Client`).
    pub(super) fn client(&self) -> Option<heronite_data::clients::Client> {
        self.facts().and_then(|f| f.client)
    }

    /// What a client's game can set, and where the rest is.
    pub(super) fn client_note(&self) -> Option<String> {
        let client = self.client()?.name();
        Some(tr!(
            "{client} starts this game with what is set here. When {client} is open with other settings, Heronite restarts it first. The Wine version and the prefix are set in Stores and apps → {client}.",
            client
        ))
    }

    pub(super) fn flag(&self, key: &str, default: bool) -> bool {
        match self.settings.get(key) {
            Some(Value::Bool(b)) => *b,
            Some(Value::Null) | None => default,
            Some(Value::Number(n)) => n.as_f64().is_some_and(|x| x != 0.0),
            Some(Value::String(s)) => !s.is_empty(),
            Some(_) => true,
        }
    }

    pub(super) fn text(&self, key: &str) -> String {
        value_text(self.settings.get(key))
    }

    pub(super) fn number(&self, key: &str) -> Option<i64> {
        self.settings.get(key).and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
    }

    pub(super) fn wine_version(&self) -> WineInstallation {
        let current = logic::wine_of(&self.settings);
        if !self.is_xbox_pc() {
            return current;
        }
        let list = self.wine_list.as_deref().unwrap_or_default();
        list.iter().find(|w| w.bin == current.bin).or_else(|| list.first()).cloned().unwrap_or_default()
    }

    fn is_xbox_pc(&self) -> bool {
        self.facts().and_then(|f| f.game.as_ref()).is_some_and(|g| g.is_xbox_pc())
    }

    fn xodus_notice(&self) -> Option<&'static str> {
        if !self.is_xbox_pc() {
            return None;
        }
        match self.wine_list.as_deref() {
            None => Some(tr!("Loading\u{2026}")),
            Some([]) => Some(tr!("Add Xodus Wine or Proton in Settings → Wine and Proton to play this game.")),
            Some(_) => None,
        }
    }

    /// The `gamescope` object over Heroic's defaults.
    pub(super) fn gamescope(&self) -> serde_json::Map<String, Value> {
        let mut g = match json!({
            "enableUpscaling": false,
            "enableLimiter": false,
            "enableForceGrabCursor": false,
            "windowType": "fullscreen",
            "gameWidth": "",
            "gameHeight": "",
            "upscaleHeight": "",
            "upscaleWidth": "",
            "upscaleMethod": "fsr",
            "enableHdr": false,
            "sharpness": "",
            "fpsLimiter": "",
            "fpsLimiterNoFocus": "",
            "additionalOptions": ""
        }) {
            Value::Object(o) => o,
            _ => unreachable!(),
        };
        if let Some(Value::Object(saved)) = self.settings.get("gamescope") {
            for (k, v) in saved {
                g.insert(k.clone(), v.clone());
            }
        }
        g
    }

    pub(super) fn input(&self, id: &str) -> Entity<InputState> {
        self.inputs.get(id).cloned().unwrap_or_else(|| panic!("unknown input {id}"))
    }

    pub(super) fn input_text(&self, id: &str, cx: &App) -> String {
        self.input(id).read(cx).value().to_string()
    }

    pub(super) fn set_input(&mut self, id: &str, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.input(id);
        input.update(cx, |s, cx| s.set_value(text.to_string(), window, cx));
    }

    pub(super) fn set(&mut self, key: &str, value: Value, cx: &mut Context<Self>) {
        if self.settings.get(key) == Some(&value) {
            return;
        }
        // The two launch actions are mutually exclusive. Save both switches together.
        if value == true {
            use crate::system::settings::{KEY_CLOSE_ON_LAUNCH, KEY_MINIMIZE_ON_LAUNCH};
            let other = match key {
                KEY_CLOSE_ON_LAUNCH => Some(KEY_MINIMIZE_ON_LAUNCH),
                KEY_MINIMIZE_ON_LAUNCH => Some(KEY_CLOSE_ON_LAUNCH),
                _ => None,
            };
            if let Some(other) = other.filter(|k| self.flag(k, false)) {
                return self.set_all(vec![(other, Value::Bool(false)), (key, value)], cx);
            }
        }
        if self.is_steam() {
            // Not in Steam's line but in the game's config here: its
            // overrides are written into the line on their own.
            if key.starts_with(RESHADE_KEYS) {
                self.settings.insert(key.to_string(), value.clone());
                self.queue.push((key.to_string(), value));
                self.flush(cx);
                return cx.notify();
            }
            return self.steam_set(key, value, cx);
        }
        self.settings.insert(key.to_string(), value.clone());
        self.queue.push((key.to_string(), value));
        self.flush(cx);
        self.steam_mangohud_changed(key, cx);
        if key == "wineVersion" {
            self.load_proton_features(cx);
        }
        if key == "startWithSystem" {
            let on = self.flag(key, false);
            let paths = self.paths.clone();
            cx.background_spawn(async move { crate::system::autostart::sync(&paths, on) }).detach();
            // "Start minimized" only means something with it.
            if !on {
                self.set("startInTray", Value::Bool(false), cx);
            }
        }
        self.refresh_preview(cx);
        cx.notify();
    }

    /// [`set`](Self::set) for several keys, saved together (a Steam game's
    /// launch options are rebuilt once).
    pub(super) fn set_all(&mut self, values: Vec<(&str, Value)>, cx: &mut Context<Self>) {
        let mut changed: Vec<(&str, Value)> = values.into_iter().filter(|(k, v)| self.settings.get(*k) != Some(v)).collect();
        if self.is_steam() {
            // As in `set`: not in Steam's line but in the game's config.
            for (k, v) in changed.extract_if(.., |(k, _)| k.starts_with(RESHADE_KEYS)) {
                self.settings.insert(k.to_string(), v.clone());
                self.queue.push((k.to_string(), v));
            }
            self.flush(cx);
            cx.notify();
        }
        let Some((last_key, last)) = changed.pop() else { return };
        if self.is_steam() {
            if self.steam_fields_editable() {
                for (k, v) in changed {
                    self.settings.insert(k.to_string(), v);
                }
            }
            return self.steam_set(last_key, last, cx);
        }
        let mut keys = Vec::new();
        for (k, v) in changed.into_iter().chain([(last_key, last)]) {
            self.settings.insert(k.to_string(), v.clone());
            self.queue.push((k.to_string(), v));
            keys.push(k);
        }
        self.flush(cx);
        for k in keys {
            self.steam_mangohud_changed(k, cx);
        }
        self.refresh_preview(cx);
        cx.notify();
    }

    pub(super) fn toggle(&mut self, key: &'static str, default: bool, cx: &mut Context<Self>) {
        let tool = wine::prefix_tool(key);
        if tool.is_some() && self.tool_toggle.is_some() {
            return;
        }
        let now = self.flag(key, default);
        self.set(key, Value::Bool(!now), cx);
        if let Some(tool) = tool {
            self.apply_tool_toggle(key, tool, !now, cx);
        }
    }

    pub(super) fn set_gamescope(&mut self, field: &str, value: Value, cx: &mut Context<Self>) {
        let mut g = self.gamescope();
        g.insert(field.to_string(), value);
        self.set("gamescope", Value::Object(g), cx);
    }

    fn flush(&mut self, cx: &mut Context<Self>) {
        if self.writing || self.queue.is_empty() {
            return;
        }
        self.writing = true;
        let mut batch = std::mem::take(&mut self.queue);
        if self.is_game() && !self.is_steam() {
            if let Some(base) = &self.inherited {
                changes::game_edits(&mut batch, &self.settings, base);
            }
        }
        let (paths, home) = (self.paths.clone(), self.home.clone());
        let app = self.facts().map(|f| (f.app_name.clone(), f.client));
        let itch_folder_changed = app.is_none()
            && batch.iter().any(|(key, _)| key == "defaultInstallPath")
            && store_folders::own(&self.settings, store_folders::ITCH, &home).is_none();
        let outside_games = batch
            .iter()
            .any(|(key, _)| matches!(key.as_str(), heronite_launch::KEY_OUTSIDE_GAMES | heronite_launch::outside::KEY_OUTSIDE_PROGRAMS));
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    match app {
                        Some((app, Some(client))) => heronite_launch::client_game::save(&paths, client, &app, &home, &batch),
                        Some((app, None)) => game_config::set_game_settings(&paths, &app, &home, &batch),
                        None => game_config::set_global_settings(&paths, &home, &batch),
                    }
                })
                .await;
            if itch_folder_changed && res.is_ok() {
                cx.update(|cx| crate::services::downloads(cx).update(cx, |s, cx| s.itch_scan_folder(true, cx)));
            }
            if outside_games && res.is_ok() {
                cx.update(crate::services::outside_games::apply);
            }
            this.update(cx, |this, cx| {
                this.writing = false;
                if let Err(err) = res {
                    this.notice =
                        Some(Notice { text: tr!("Could not save settings: {err}", err = format!("{err:#}")).into(), error: true });
                }
                this.flush(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn schedule_commit(&mut self, id: &'static str, cx: &mut Context<Self>) {
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(600)).await;
            this.update(cx, |this, cx| {
                this.debounce.remove(id);
                this.commit(id, cx);
            })
            .ok();
        });
        self.debounce.insert(id, task);
    }

    /// Saves the text of input `id` into its setting.
    pub(super) fn commit(&mut self, id: &'static str, cx: &mut Context<Self>) {
        let Some((_, bind, _)) = INPUTS.iter().find(|(i, _, _)| *i == id) else { return };
        let raw = self.input_text(id, cx);
        match *bind {
            Bind::Str { key, trim } => {
                let v = if trim { raw.trim().to_string() } else { raw };
                if v != self.text(key) {
                    self.set(key, Value::String(v), cx);
                }
            }
            Bind::Gamescope { field, digits } => {
                let v = if digits { logic::digits_only(&raw) } else { raw };
                let current = value_text(self.gamescope().get(field));
                if v != current {
                    self.set_gamescope(field, Value::String(v), cx);
                }
            }
            Bind::Fps { key } => {
                let n: u32 = logic::digits_only(&raw).parse().unwrap_or(0);
                self.update_fps(cx, |f| match key {
                    heronite_launch::fps_limit::KEY_NO_FOCUS => f.no_focus = n,
                    _ => f.limit = n,
                });
            }
            Bind::SteamLine => self.steam_commit_line(raw, cx),
            Bind::Scratch => {}
        }
    }

    fn reload_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for (id, bind, _) in INPUTS {
            if !matches!(bind, Bind::Scratch | Bind::SteamLine) {
                let text = bound_text(&self.settings, bind);
                if self.input_text(id, cx) != text {
                    self.set_input(id, &text, window, cx);
                }
            }
        }
    }

    /// The builds or the default one may have changed in the Wine Manager.
    pub fn refresh_wine(&mut self, cx: &mut Context<Self>) {
        self.load_wine_list(cx);
        if self.is_game() || self.writing || !self.queue.is_empty() {
            return;
        }
        let (paths, home) = (self.paths.clone(), self.home.clone());
        cx.spawn(async move |this, cx| {
            let saved = cx.background_spawn(async move { game_config::load_global(&paths, &home).remove("wineVersion") }).await;
            this.update(cx, |this, cx| {
                if let Some(wine) = saved.filter(|_| !this.writing && this.queue.is_empty()) {
                    this.settings.insert("wineVersion".into(), wine);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn load_wine_list(&mut self, cx: &mut Context<Self>) {
        let list = if self.is_xbox_pc() { heronite_wine::list_xodus_installations } else { heronite_wine::list_installations };
        // Debug captures only keep the first frames: load in place there.
        if crate::env::flag("HERONITE_DEBUG_DIALOG") {
            self.wine_list = Some(list(&self.paths));
            return;
        }
        let paths = self.paths.clone();
        cx.spawn(async move |this, cx| {
            let list = cx.background_spawn(async move { list(&paths) }).await;
            this.update(cx, |this, cx| {
                this.wine_list = Some(list);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

fn bound_text(settings: &Settings, bind: &Bind) -> String {
    match bind {
        Bind::Str { key, .. } => value_text(settings.get(*key)),
        Bind::Gamescope { field, .. } => value_text(settings.get("gamescope").and_then(|g| g.get(*field))),
        Bind::Fps { key } => {
            let f = heronite_launch::fps_limit::FpsLimit::from_map(settings);
            let n = if *key == heronite_launch::fps_limit::KEY_NO_FOCUS { f.no_focus } else { f.limit };
            if n == 0 {
                String::new()
            } else {
                n.to_string()
            }
        }
        Bind::Scratch | Bind::SteamLine => String::new(),
    }
}

pub(super) fn value_text(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

impl Render for SettingsPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_steam_inputs(window, cx);
        if std::mem::take(&mut self.inputs_stale) {
            self.reload_inputs(window, cx);
        }
        if self.view != View::Section {
            self.maybe_detect_saves(window, cx);
        }
        if crate::console::active() {
            return self.render_console(window, cx);
        }
        let content = match (&self.view, self.section) {
            (View::Changed | View::Search(_), _) => self.flat_view(cx),
            (_, Section::General) => self.general_tab(window, cx),
            _ if self.shows_winetricks() => self.winetricks_tab(cx),
            _ => self.section_view(cx),
        };
        // The Settings page says nothing about saving: every setting there saves at once.
        let mut footer = div()
            .flex()
            .flex_wrap()
            .gap_x(px(24.))
            .px(px(6.))
            .pt(px(10.))
            .text_size(px(12.))
            .text_color(theme::text_dim())
            .child(tr!("Settings are saved automatically"));
        if let Some(f) = self.facts() {
            footer = footer.child(format!("AppName: {}", f.app_name));
        }
        let notice = self.notice.clone().map(|n| {
            div()
                .px(px(14.))
                .py(px(10.))
                .rounded(px(theme::R_INPUT))
                .bg(if n.error { theme::danger_fill() } else { theme::card_fill() })
                .border_1()
                .border_color(theme::card_border())
                .text_size(px(13.))
                .line_height(px(18.))
                .text_color(if n.error { theme::danger_text() } else { theme::success() })
                .child(n.text)
        });
        let client_note = self.client_note().map(|text| parts::help(&text).px(px(6.)).pb(px(4.)));
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .children(client_note)
            .child(content)
            .children(notice)
            .when(self.is_game(), |d| d.child(footer))
            .into_any_element()
    }
}

/// `HERONITE_DEBUG_DIALOG_H=<px>`: taller settings dialogs for captures.
pub fn debug_dialog_height() -> Option<f32> {
    crate::env::parse("HERONITE_DEBUG_DIALOG_H")
}
