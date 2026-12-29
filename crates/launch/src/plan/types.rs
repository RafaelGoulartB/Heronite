use serde::{Deserialize, Serialize};

use crate::env::Env;
use crate::settings::GameSettings;
use heronite_data::game_actions::Tracking;

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Command {
    pub program: String,
    pub args: Vec<String>,
    pub env: Env,
    pub cwd: Option<String>,
}

impl Command {
    pub fn through(mut self, runner: Option<String>) -> Self {
        if let Some(runner) = runner {
            self.args.insert(0, std::mem::replace(&mut self.program, runner));
        }
        self
    }

    pub fn display(&self) -> String {
        let mut parts = vec![self.program.clone()];
        parts.extend(self.args.iter().cloned());
        shlex::try_join(parts.iter().map(String::as_str)).unwrap_or_else(|_| parts.join(" "))
    }
}

/// Extra cleanup on Stop beyond killing the process tree (kill patterns + prefix shutdown commands).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct StopSpec {
    pub kill_patterns: Vec<String>,
    pub commands: Vec<Command>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WineRuntime {
    Umu,
    Proton,
    Wine,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProcessPlan {
    pub command: Command,
    pub stop: StopSpec,
    pub create_dirs: Vec<String>,
    /// Run sequentially to completion before `command` (e.g. prefix init).
    pub pre_commands: Vec<Command>,
    /// Run after `command` exits (e.g. `wineserver --wait`).
    pub wait_after_exit: Option<Command>,
    pub before_script: Option<Command>,
    pub after_script: Option<Command>,
    /// Path to `chmod +x` before launching (Heroic compatibility).
    pub make_executable: Option<String>,
    pub notes: Vec<String>,
    pub prep: PrepSpec,
    pub companions: Vec<CompanionPlan>,
    pub keep_awake: Option<Command>,
    /// Windows equivalent of `keep_awake`: holds an in-process wake lock.
    pub hold_awake: bool,
    /// Set when `legendary` launches via umu so `GAMEID` selects protonfixes.
    pub through_umu: bool,
    pub handoff: Option<Handoff>,
    /// Game install folder for handoff tracking; `None` if unknown or shared with other games.
    pub game_folder: Option<String>,
    /// Ubisoft Connect relaunches the game after the initial process exits.
    pub reopened_by_store: bool,
    pub tracking: Tracking,
    pub sandboxed: bool,
    /// Windows: `command` is `legendary launch ... --json`.
    pub ask_legendary: bool,
    pub gpu_preference: Option<crate::gpu::preference::Preference>,
    /// Target executable name for per-game MangoHud config lookup.
    pub game_program: Option<String>,
}

/// Tracking rules when the launch command exits immediately after delegating to another launcher or store client.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Handoff {
    pub prefix: Option<String>,
    pub folder: Option<String>,
    /// Microsoft Store package family name (`<name>_<publisher id>`).
    pub package: Option<String>,
    pub client: Option<ClientHandoff>,
    /// True when the launcher exit code is meaningless (e.g. `explorer.exe` returns 1).
    pub exit_ignored: bool,
}

/// Store client (Battle.net, EA app, etc.) that starts the game in its prefix and stays open afterward.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ClientHandoff {
    pub name: String,
    /// Lowercase client/helper executable names excluded from game tracking.
    pub programs: Vec<String>,
    /// Main client executable; if already running in the prefix, `join` is spawned instead of `command`.
    pub main: String,
    pub join: Command,
    /// Launch-settings marker ([`crate::client_game::mark`]); a client running with a different mark is restarted.
    pub mark: Option<String>,
    /// Stops the client and prefix before restart; `None` on Windows (never restarted).
    pub close: Option<Command>,
    /// Suppresses client output from the game log (e.g. GOG Galaxy logs continuously).
    pub quiet: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CompanionPlan {
    pub path: String,
    pub command: Command,
    pub delay: std::time::Duration,
    /// Run on game exit if the companion already exited after delegating to an existing instance (e.g. AntiMicroX).
    pub undo: Option<Command>,
    /// Bypass the game sandbox so the companion can reach host devices.
    pub on_host: bool,
}

impl CompanionPlan {
    pub fn file_name(&self) -> Option<String> {
        self.path.rsplit(['/', '\\']).next().filter(|n| !n.is_empty()).map(str::to_lowercase)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SteamExtras {
    pub tracking: Tracking,
    pub before_script: Option<Command>,
    pub after_script: Option<Command>,
    pub companions: Vec<CompanionPlan>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PrepSpec {
    pub umu: bool,
    pub mako: bool,
    pub wine: Option<GameSettings>,
    pub cloud_saves: Option<CloudSaves>,
    pub first_launch: Option<FirstLaunch>,
    /// GOG Windows build: run Comet as a stand-in for GOG Galaxy while playing.
    pub galaxy: bool,
    /// Stage `EpicGamesLauncher.exe` when `USE_FAKE_EPIC_EXE` is enabled.
    pub fake_epic_exe: bool,
}

/// One-time per-prefix setup tracked via the prefix's `installed_games` file.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FirstLaunch {
    /// Store runner (`legendary`, `gog`, `nile`, or `client` for fixes-only).
    pub runner: String,
    pub app_name: String,
    pub install_path: String,
    pub platform: String,
    pub ea_managed: bool,
    pub ubisoft_managed: bool,
    pub winetricks: Vec<String>,
    pub run_in_prefix: Vec<String>,
    /// Paths relative to `drive_c` (segments ending in `*` match prefixes) deleted after winetricks installs so caches rebuild.
    pub stale_files: Vec<String>,
    pub post_install: Vec<SetupStep>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CloudSaves {
    pub runner: String,
    pub path: String,
}

impl CloudSaves {
    pub fn new(runner: &str, path: &str) -> Self {
        Self { runner: runner.to_string(), path: path.to_string() }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SetupStep {
    pub parts: Vec<String>,
    pub cwd: Option<String>,
    /// Windows: request UAC elevation immediately instead of only on `ERROR_ELEVATION_REQUIRED`.
    pub elevate: bool,
}

impl PrepSpec {
    pub fn is_empty(&self) -> bool {
        *self == PrepSpec::default()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchPlan {
    SteamUri { app_id: String, uri: String, extras: SteamExtras },
    Browser { url: String },
    Native(ProcessPlan),
    Wine { process: ProcessPlan, runtime: WineRuntime, prefix: String },
    Emulator { process: ProcessPlan, emulator: String, rom: Option<String> },
    Legendary { process: ProcessPlan, app_name: String },
    Software(heronite_data::software::Launch),
    Unavailable(String),
}

impl LaunchPlan {
    pub fn process(&self) -> Option<&ProcessPlan> {
        match self {
            LaunchPlan::Native(p)
            | LaunchPlan::Wine { process: p, .. }
            | LaunchPlan::Emulator { process: p, .. }
            | LaunchPlan::Legendary { process: p, .. } => Some(p),
            LaunchPlan::SteamUri { .. } | LaunchPlan::Browser { .. } | LaunchPlan::Software(_) | LaunchPlan::Unavailable(_) => None,
        }
    }

    pub fn process_mut(&mut self) -> Option<&mut ProcessPlan> {
        match self {
            LaunchPlan::Native(p)
            | LaunchPlan::Wine { process: p, .. }
            | LaunchPlan::Emulator { process: p, .. }
            | LaunchPlan::Legendary { process: p, .. } => Some(p),
            LaunchPlan::SteamUri { .. } | LaunchPlan::Browser { .. } | LaunchPlan::Software(_) | LaunchPlan::Unavailable(_) => None,
        }
    }

    pub fn track(&mut self, tracking: Tracking) {
        if let LaunchPlan::SteamUri { extras, .. } = self {
            extras.tracking = tracking;
        } else if let Some(process) = self.process_mut() {
            process.tracking = tracking;
        }
    }

    pub fn unavailable_reason(&self) -> Option<&str> {
        match self {
            LaunchPlan::Unavailable(r) => Some(r),
            _ => None,
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            LaunchPlan::SteamUri { .. } => "steam",
            LaunchPlan::Browser { .. } => "browser",
            LaunchPlan::Native(_) => "native",
            LaunchPlan::Wine { .. } => "wine",
            LaunchPlan::Emulator { .. } => "emulator",
            LaunchPlan::Legendary { .. } => "legendary",
            LaunchPlan::Software(_) => "software",
            LaunchPlan::Unavailable(_) => "unavailable",
        }
    }
}
