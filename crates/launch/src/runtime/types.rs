//! Public types of the launcher API: requests, events, errors, configuration.

use heronite_i18n::tr;
use std::sync::Arc;
use std::time::Duration;

use super::ExitInfo;
use crate::net::{Net, SystemNet};
use crate::plan::LaunchPlan;
use crate::playtime_watch::SteamWaitConfig;
use crate::prepare::CloudSync;
use crate::probe::{Probe, SystemProbe};
use crate::record::{RecordOutcome, MIN_SESSION_SECONDS};

#[derive(Debug, Clone, PartialEq)]
pub enum LaunchEvent {
    /// Accepted; the process (or the Steam URI) is being started.
    Launching { app_name: String },
    /// The game process exists.
    Running { app_name: String, pid: u32 },
    /// The game is gone (or tracking was cleared).
    Exited { app_name: String, elapsed: Duration, away: Duration, exit: Option<ExitInfo>, stopped: bool, record: Option<RecordOutcome> },
    /// Spawning failed, Steam never started the game, or recording failed.
    Error { app_name: String, message: String },
    /// Progress or a non-fatal problem while the launch is prepared or finished ("Preparing
    /// prefix...", "Downloading DXVK...", a cloud save error).
    Status { app_name: String, message: String, warning: bool },
    /// The step the launch is at before the game starts ("Preparing prefix...", "Installing
    /// Redistributables (EPIC)", "Waiting for Steam to start the game...").
    Preparing { app_name: String, message: String, cancellable: bool },
}

/// A game that ends this soon, badly, on its own never really started.
pub const FAILED_LAUNCH_WINDOW: Duration = Duration::from_secs(30);

/// The exit of a game that crashed right after starting: not stopped by the user, killed by a
/// signal or with a non-zero code, within [`FAILED_LAUNCH_WINDOW`].
pub fn failed_launch(exit: Option<ExitInfo>, stopped: bool, ran: Duration) -> Option<ExitInfo> {
    exit.filter(|e| !stopped && ran < FAILED_LAUNCH_WINDOW && (e.signal.is_some() || e.code.is_some_and(|c| c != 0)))
}

#[derive(Debug, Clone)]
pub struct LaunchRequest {
    pub app_name: String,
    pub runner: String,
    pub title: String,
    pub plan: LaunchPlan,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchError {
    Unavailable(String),
    AlreadyRunning,
}

impl std::fmt::Display for LaunchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LaunchError::Unavailable(r) => f.write_str(&tr!("cannot launch: {reason}", reason = r)),
            LaunchError::AlreadyRunning => f.write_str(tr!("this game is already running")),
        }
    }
}

impl std::error::Error for LaunchError {}

#[derive(Debug, Clone)]
pub struct LauncherConfig {
    /// How often a running process is polled.
    pub poll_interval: Duration,
    /// After SIGTERM, how long before SIGKILL.
    pub kill_grace: Duration,
    /// Sessions shorter than this are not stored (Heroic: 5 s).
    pub min_session_seconds: i64,
    pub steam: SteamWaitConfig,
    /// Write timestamps / sessions / recent games on exit.
    pub record: bool,
    pub handoff: HandoffConfig,
    pub focus: crate::focus::FocusConfig,
}

/// Following a game another launcher took over (`plan::Handoff`).
#[derive(Debug, Clone, Copy)]
pub struct HandoffConfig {
    /// A launcher that returns this soon passed the game on to its open window; one that ran longer
    /// ran the game itself.
    pub soon: Duration,
    /// How long the game has to show up after the hand-off.
    pub wait: Duration,
    /// The same for a Microsoft Store game (`plan::Handoff::package`): its launcher and anti-cheat
    /// can take longer before the game runs.
    pub package_wait: Duration,
    /// A game whose program closed at once, and that nobody else was asked for: how long another
    /// program of its folder may take to show up.
    pub reopened: Duration,
    /// The same when Ubisoft Connect starts it again: it may update and sign in first.
    pub store_wait: Duration,
    /// How often what a game's program left running is looked at.
    pub left_look: Duration,
    /// Gone this long: the game is over (a game restarting itself shows up again within it).
    pub gone: Duration,
    /// A game a store client starts (`plan::ClientHandoff`): how long it has to show up.
    pub client_wait: Duration,
    /// Gone this long: the game is over (some games restart through their launcher).
    pub client_gone: Duration,
    /// After the client was asked, how long before a client with none of its programs running
    /// counts as closed instead of starting.
    pub client_settle: Duration,
    /// How long a client may take to close before it starts again with a game's own settings.
    pub client_close: Duration,
}

impl Default for HandoffConfig {
    fn default() -> Self {
        Self {
            soon: Duration::from_secs(20),
            wait: Duration::from_secs(45),
            package_wait: Duration::from_secs(90),
            // On Linux what a launcher starts is told by its environment, and runs already.
            reopened: Duration::from_secs(if cfg!(windows) { 10 } else { 0 }),
            store_wait: Duration::from_secs(90),
            left_look: Duration::from_secs(3),
            gone: Duration::from_secs(5),
            client_wait: Duration::from_secs(600),
            client_gone: Duration::from_secs(10),
            client_settle: Duration::from_secs(15),
            client_close: Duration::from_secs(30),
        }
    }
}

impl Default for LauncherConfig {
    fn default() -> Self {
        Self {
            poll_interval: Duration::from_secs(1),
            kill_grace: Duration::from_secs(5),
            min_session_seconds: MIN_SESSION_SECONDS,
            steam: SteamWaitConfig::default(),
            record: true,
            handoff: HandoffConfig::default(),
            focus: Default::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct StopOptions {
    /// Steam games: also SIGTERM the game processes found in Steam's logs.
    pub kill_steam_processes: bool,
}

/// How often a running game's playtime is saved.
pub const CHECKPOINT_INTERVAL: Duration = Duration::from_secs(120);

/// What the pre-launch preparation talks to (replaceable for tests and the app: the Epic crate
/// provides the cloud saves).
#[derive(Clone)]
pub struct PrepServices {
    pub probe: Arc<dyn Probe>,
    pub net: Arc<dyn Net>,
    pub cloud: Option<Arc<dyn CloudSync>>,
    /// Windows' per-program GPU preferences (`crate::gpu::preference`); a `FakeRegistry` in tests.
    pub gpu_registry: Arc<dyn crate::gpu::preference::Registry>,
}

impl Default for PrepServices {
    fn default() -> Self {
        Self {
            probe: Arc::new(SystemProbe),
            net: Arc::new(SystemNet),
            cloud: None,
            gpu_registry: Arc::new(crate::gpu::preference::SystemRegistry),
        }
    }
}

/// The mods of a game, put in place around its session (the app provides it, see
/// `heronite_mods::apply`).
pub trait GameMods: Send + Sync {
    /// `Ok(None)`: the game has no mods to apply.
    fn apply(&self, app_name: &str, runner: &str, status: &mut dyn FnMut(&str)) -> Result<Option<AppliedMods>, String>;

    /// A game this run did not start has ended (it was picked up again after the app restarted):
    /// its mods were applied by the earlier run, whose guard is gone, so take them away.
    fn release(&self, _app_name: &str, _runner: &str) {}
}

/// Mods in place for one session.
pub struct AppliedMods {
    /// Wrap the final game command, after preparation and other launchers.
    /// A Steam URI must arrange the same prefix in Steam's launch options.
    pub command_prefix: Vec<String>,
    /// Variables added to the game's command (`WINEDLLOVERRIDES` of the mod loaders), merged with
    /// the command's own by the launcher.
    pub env: Vec<(String, String)>,
    /// One line for the game's log.
    pub summary: String,
    /// Dropped when the session ends: takes the mods away again.
    pub guard: Box<dyn Send>,
}

/// `formatSystemInfo` for the log header (the app provides it).
pub type SystemInfoFn = Arc<dyn Fn() -> String + Send + Sync>;

#[cfg(test)]
mod tests {
    use super::*;

    fn exit(code: Option<i32>, signal: Option<i32>) -> Option<ExitInfo> {
        Some(ExitInfo { code, signal })
    }

    #[test]
    fn only_a_quick_bad_exit_nobody_asked_for_is_a_failed_launch() {
        let quick = Duration::from_secs(3);
        assert!(failed_launch(exit(Some(1), None), false, quick).is_some());
        assert!(failed_launch(exit(None, Some(11)), false, quick).is_some());
        assert!(failed_launch(exit(Some(0), None), false, quick).is_none());
        assert!(failed_launch(exit(None, None), false, quick).is_none());
        assert!(failed_launch(None, false, quick).is_none());
        assert!(failed_launch(exit(None, Some(15)), true, quick).is_none());
        assert!(failed_launch(exit(Some(1), None), false, FAILED_LAUNCH_WINDOW).is_none());
    }
}
