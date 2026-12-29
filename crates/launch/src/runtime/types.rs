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
    Launching { app_name: String },
    Running { app_name: String, pid: u32 },
    Exited { app_name: String, elapsed: Duration, away: Duration, exit: Option<ExitInfo>, stopped: bool, record: Option<RecordOutcome> },
    Error { app_name: String, message: String },
    Status { app_name: String, message: String, warning: bool },
    Preparing { app_name: String, message: String, cancellable: bool },
}

/// A game that ends this soon, badly, on its own never really started.
pub const FAILED_LAUNCH_WINDOW: Duration = Duration::from_secs(30);

/// Returns the exit info if the game exited abnormally on its own within [`FAILED_LAUNCH_WINDOW`].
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
    pub poll_interval: Duration,
    pub kill_grace: Duration,
    /// Minimum session length to record (Heroic: 5 s).
    pub min_session_seconds: i64,
    pub steam: SteamWaitConfig,
    pub record: bool,
    pub handoff: HandoffConfig,
    pub focus: crate::focus::FocusConfig,
}

#[derive(Debug, Clone, Copy)]
pub struct HandoffConfig {
    /// Max runtime before exit to treat a launcher as having handed off to an existing instance.
    pub soon: Duration,
    pub wait: Duration,
    pub package_wait: Duration,
    pub reopened: Duration,
    pub store_wait: Duration,
    pub left_look: Duration,
    pub gone: Duration,
    pub client_wait: Duration,
    pub client_gone: Duration,
    /// Grace window before treating a freshly launched store client with no running processes as closed.
    pub client_settle: Duration,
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
    pub kill_steam_processes: bool,
}

pub const CHECKPOINT_INTERVAL: Duration = Duration::from_secs(120);

#[derive(Clone)]
pub struct PrepServices {
    pub probe: Arc<dyn Probe>,
    pub net: Arc<dyn Net>,
    pub cloud: Option<Arc<dyn CloudSync>>,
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

pub trait GameMods: Send + Sync {
    /// Returns `Ok(None)` when the game has no mods to apply.
    fn apply(&self, app_name: &str, runner: &str, status: &mut dyn FnMut(&str)) -> Result<Option<AppliedMods>, String>;

    /// Releases mods left applied by a prior Heronite process after an adopted session exits.
    fn release(&self, _app_name: &str, _runner: &str) {}
}

pub struct AppliedMods {
    pub env: Vec<(String, String)>,
    pub summary: String,
    /// Reverts deployed mods when dropped on session exit.
    pub guard: Box<dyn Send>,
}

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
