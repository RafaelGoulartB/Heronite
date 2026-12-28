//! The data a plan is made of: commands, stop specs, prep specs and [`LaunchPlan`].

use serde::{Deserialize, Serialize};

use crate::env::Env;
use crate::settings::GameSettings;
use heronite_data::game_actions::Tracking;

/// A process to spawn.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Command {
    pub program: String,
    pub args: Vec<String>,
    pub env: Env,
    pub cwd: Option<String>,
}

impl Command {
    /// The Flatpak's libraries and keyring are different from the host's.
    /// Translate after adding the launcher's session mark.
    pub(crate) fn on_host(self) -> Self {
        use heronite_platform::flatpak;
        if !flatpak::active() {
            return self;
        }
        let mut host = std::process::Command::new(self.program);
        host.args(self.args).envs(self.env);
        if let Some(dir) = self.cwd {
            host.current_dir(dir);
        }
        let host = flatpak::host_detached(host);
        Command {
            program: host.get_program().to_string_lossy().into_owned(),
            args: host.get_args().map(|arg| arg.to_string_lossy().into_owned()).collect(),
            ..Default::default()
        }
    }

    /// Started by `runner` (from [`crate::nixos`]), when there is one.
    pub fn through(mut self, runner: Option<String>) -> Self {
        if let Some(runner) = runner {
            self.args.insert(0, std::mem::replace(&mut self.program, runner));
        }
        self
    }

    /// Shell-quoted one-liner for logs.
    pub fn display(&self) -> String {
        let mut parts = vec![self.program.clone()];
        parts.extend(self.args.iter().cloned());
        shlex::try_join(parts.iter().map(String::as_str)).unwrap_or_else(|_| parts.join(" "))
    }
}

/// What "stop" does besides killing the tracked process tree: it terminates the programs its
/// patterns name (see [`crate::procs::program_matches`]) and shuts the Wine prefix down.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct StopSpec {
    pub kill_patterns: Vec<String>,
    pub commands: Vec<Command>,
}

/// How a Windows program is run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WineRuntime {
    /// `umu-run` with `PROTONPATH` (Proton inside the Steam Runtime).
    Umu,
    /// `proton waitforexitandrun <exe>`.
    Proton,
    /// `wine <exe>`.
    Wine,
}

/// Anything that is spawned as a child process.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProcessPlan {
    pub command: Command,
    pub stop: StopSpec,
    /// Directories to create first (the Wine prefix).
    pub create_dirs: Vec<String>,
    /// Run to completion, in order, before `command` (prefix creation).
    pub pre_commands: Vec<Command>,
    /// Run after `command` exits (`wineserver --wait`).
    pub wait_after_exit: Option<Command>,
    /// The user's script run to completion right before `command`.
    pub before_script: Option<Command>,
    /// The user's script run to completion after the game is gone.
    pub after_script: Option<Command>,
    /// Program to `chmod +x` before launching (Heroic does this too).
    pub make_executable: Option<String>,
    /// Human-readable decisions worth logging (e.g. fell back to default Wine).
    pub notes: Vec<String>,
    /// What Heroic's `prepareLaunch` / `prepareWineLaunch` and the cloud-save sync around a launch
    /// need before and after the process runs.
    pub prep: PrepSpec,
    /// Programs started while the game runs and closed with it.
    pub companions: Vec<CompanionPlan>,
    /// Holds the "do not suspend" lock while the game runs (see [`crate::keep_awake`]).
    pub keep_awake: Option<Command>,
    /// Windows' way of the same: the app itself asks the system to stay awake while the game runs
    /// (see [`crate::keep_awake::Hold`]).
    pub hold_awake: bool,
    /// legendary starts the game through umu (a Wine plan says it with [`WineRuntime::Umu`]): its
    /// `GAMEID` picks the protonfixes.
    pub through_umu: bool,
    /// Another launcher or a store client starts the game and may hand it to its own running
    /// instance (see [`Handoff`]).
    pub handoff: Option<Handoff>,
    /// The game's own folder: once `command` and what it started are gone, a program running from it
    /// is still the game (its launcher or its store started it again). `None`: not known, or shared
    /// with other games.
    pub game_folder: Option<String>,
    /// Ubisoft Connect starts the game again after its program closes.
    pub reopened_by_store: bool,
    /// What the user says of how to tell the game is running.
    pub tracking: Tracking,
    /// The game runs in the sandbox (see [`crate::sandbox`]): the programs alongside it join that
    /// sandbox.
    pub sandboxed: bool,
    /// Windows: `command` is `legendary launch ... --json`.
    pub ask_legendary: bool,
    /// Windows: the card the program asks Windows for, written right before it starts and put back
    /// after (see [`crate::gpu::preference`]).
    pub gpu_preference: Option<crate::gpu::preference::Preference>,
    /// The game's own program (a Windows `.exe`, a Linux binary), also when legendary or wrappers
    /// start it: MangoHud picks a config of the game's own by its name (see [`crate::live_fps`]).
    pub game_program: Option<String>,
}

/// How to find a game another launcher started when the command that asked for it returns at once
/// (Lutris already open passes the request to its window and exits): the session follows the
/// processes running from the game's folder or as Windows programs in its Wine prefix.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Handoff {
    pub prefix: Option<String>,
    pub folder: Option<String>,
    /// A Microsoft Store game: the family name of its package (`<name>_<publisher id>`).
    pub package: Option<String>,
    /// A store client starts the game: the session follows the game, not the command.
    pub client: Option<ClientHandoff>,
    /// The command's exit code says nothing: `explorer.exe` returns 1 after passing the request on.
    pub exit_ignored: bool,
}

/// A Windows store client (Battle.net, the EA app...) that starts the game in its own Wine prefix
/// and stays open after the game ends, maybe started long before it was asked for the game.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ClientHandoff {
    /// The client's brand, for the log and messages ("Battle.net").
    pub name: String,
    /// Lowercase program names of the client and its helpers (`Client::programs()`): never the
    /// game.
    pub programs: Vec<String>,
    /// The client's main program (`Client::main_program()`): while it runs in the prefix, `join` is
    /// spawned instead of the command.
    pub main: String,
    /// Asks the client that already runs to start the game.
    pub join: Command,
    /// The game's own settings the client is started with ([`crate::client_game::mark`]); `None`:
    /// the client's alone. A client running with another mark is closed and started again.
    pub mark: Option<String>,
    /// Ends the client and every program in its prefix, before it starts again. `None`: the client
    /// is never restarted (Windows, where it runs as it is).
    pub close: Option<Command>,
    /// The client's output stays out of the game's log: a client the launch starts keeps writing
    /// there for as long as it runs (GOG Galaxy writes its whole log).
    pub quiet: bool,
}

/// A program run alongside the game (see [`crate::companions`]).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CompanionPlan {
    /// The file the user picked (the command may run it through Wine).
    pub path: String,
    pub command: Command,
    /// Time after the game started.
    pub delay: std::time::Duration,
    /// Run when the game ends if the program had already exited by itself: it handed its work to an
    /// instance of itself that was running before the game and stays, as AntiMicroX does.
    pub undo: Option<Command>,
    /// Starts on the host even when the game runs in the sandbox: the program needs the devices the
    /// sandbox hides.
    pub on_host: bool,
}

impl CompanionPlan {
    /// The program's file name, lowercase: what tells it from the game's processes.
    pub fn file_name(&self) -> Option<String> {
        self.path.rsplit(['/', '\\']).next().filter(|n| !n.is_empty()).map(str::to_lowercase)
    }
}

/// What Heronite runs around a Steam game it opens, on Windows (see [`crate::steam_extras`]).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SteamExtras {
    /// What the user says of how to tell the game is running.
    pub tracking: Tracking,
    pub before_script: Option<Command>,
    pub after_script: Option<Command>,
    pub companions: Vec<CompanionPlan>,
}

/// Work around a launch that needs the network, the tools folder or the Wine prefix (run by
/// [`crate::prepare`] on the launch thread).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PrepSpec {
    /// The umu runtime is wanted but not installed: download it first.
    pub umu: bool,
    /// MAKO frame generation is used but not installed, or its launcher settings files are missing:
    /// put them in place first (see [`crate::mako::ensure`]).
    pub mako: bool,
    /// Effective settings of a game run through Wine/Proton: drives the DXVK / DXVK-NVAPI / VKD3D
    /// install into the prefix and the EAC / BattlEye runtime downloads.
    pub wine: Option<GameSettings>,
    /// Set when `autoSyncSaves` is on: cloud saves are downloaded before the game starts and
    /// uploaded after it exits.
    pub cloud_saves: Option<CloudSaves>,
    /// Epic game run through Wine: what Heroic does the first time the game starts in its prefix
    /// (`legendarySetup`, `installFixes`).
    pub first_launch: Option<FirstLaunch>,
    /// A GOG game's Windows build: Comet stands in for GOG Galaxy's service while it runs (see
    /// [`crate::galaxy`]).
    pub galaxy: bool,
    /// Epic game with `USE_FAKE_EPIC_EXE` enabled: download and stage `EpicGamesLauncher.exe` so
    /// `LEGENDARY_WRAPPER_EXE` can run the game under it (see [`crate::fake_epic`]).
    pub fake_epic_exe: bool,
}

/// What a game needs the first time it runs in a Wine prefix (the prefix remembers it in its
/// `installed_games` file), ported from `legendarySetup` and `installFixes`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FirstLaunch {
    /// `legendary`, `gog`, `nile`, or `client` (a store client's game: only the fixes run): which
    /// store's setup runs.
    pub runner: String,
    pub app_name: String,
    pub install_path: String,
    /// `install.platform` of the game.
    pub platform: String,
    pub ea_managed: bool,
    pub ubisoft_managed: bool,
    /// `known_fixes.json` (or the fixes of a store client's game): winetricks verbs.
    pub winetricks: Vec<String>,
    /// `known_fixes.json`: programs (relative to the install folder) to run in the prefix.
    pub run_in_prefix: Vec<String>,
    /// Files the game built before the winetricks verbs were in (a shader cache), relative to the
    /// prefix's `drive_c`; a part ending in `*` matches every name that starts with the rest. They
    /// are deleted once the verbs installed, so the game builds them again.
    pub stale_files: Vec<String>,
    /// Installers the store names for the game (Amazon's `PostInstall`), run before the store setup
    /// asks for more ([`crate::first_launch::StoreSetup`]).
    pub post_install: Vec<SetupStep>,
}

/// What a cloud save sync around a launch works on.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CloudSaves {
    /// `legendary` or `gog`: the store that keeps the saves.
    pub runner: String,
    /// Epic: the `savesPath` folder.
    pub path: String,
}

impl CloudSaves {
    pub fn new(runner: &str, path: &str) -> Self {
        Self { runner: runner.to_string(), path: path.to_string() }
    }
}

/// A Windows program run during the first-launch setup: in the prefix through Wine, or as it is on
/// Windows ([`crate::native_setup`]).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SetupStep {
    /// Program (a full path, or a built-in such as `msiexec`) and its arguments.
    pub parts: Vec<String>,
    /// Folder it starts in.
    pub cwd: Option<String>,
    /// Windows: started through the administrator prompt right away (others go through it only when
    /// Windows refuses to start them without).
    pub elevate: bool,
}

impl PrepSpec {
    pub(crate) fn xodus(&self) -> bool {
        self.wine.as_ref().is_some_and(|s| s.xodus)
    }

    pub fn is_empty(&self) -> bool {
        *self == PrepSpec::default()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchPlan {
    /// Open `steam://rungameid/<id>`; the game process is found in Steam's logs.
    SteamUri { app_id: String, uri: String, extras: SteamExtras },
    /// Open a web page in the user's default browser.
    Browser { url: String },
    /// A Linux program started directly (with Heroic's wrappers and env).
    Native(ProcessPlan),
    /// A Windows program through umu/Proton/Wine.
    Wine { process: ProcessPlan, runtime: WineRuntime, prefix: String },
    /// An emulator with its ROM.
    Emulator { process: ProcessPlan, emulator: String, rom: Option<String> },
    /// `legendary launch <app>` (Epic).
    Legendary { process: ProcessPlan, app_name: String },
    /// A software tool: opened and left alone (see [`crate::software`]).
    Software(heronite_data::software::Launch),
    /// Cannot be launched; the string says why.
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

    /// Follows the game the way the user says.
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

    /// Short stable label for logs and UI ("steam", "native", ...).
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
