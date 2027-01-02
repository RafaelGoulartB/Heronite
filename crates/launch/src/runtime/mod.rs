//! Running plans: spawning, tracking until the game is really gone, stopping, and recording the
//! session.

mod adopt;
mod client;
mod companions;
mod epic;
mod fake;
mod galaxy;
mod process;
mod reopened;
mod sandboxed;
mod session;
mod spawner;
mod state;
mod steam;
mod types;

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use heronite_data::DataPaths;

use crate::bystanders::{chosen_pids, is_bystander};
use crate::first_launch::{EpicSetup, StoreSetup};
use crate::galaxy::GalaxyAccount;
use crate::plan::LaunchPlan;
use crate::procs::{signal_tree_but, Procs, Sig, SystemProcs};
use crate::record::Checkpointer;
use crate::steam::SteamLocator;
use session::run_session;
use state::{Control, Ledger, Shared};

pub use adopt::AdoptedGame;
pub use fake::{FakeHandleState, FakeSpawner};
pub(crate) use spawner::{is_batch, script_host};
pub use spawner::{ExitInfo, ProcessHandle, Spawner, SystemSpawner};
pub use types::{
    failed_launch, AppliedMods, GameMods, HandoffConfig, LaunchError, LaunchEvent, LaunchRequest, LauncherConfig, PrepServices,
    StopOptions, SystemInfoFn, CHECKPOINT_INTERVAL, FAILED_LAUNCH_WINDOW,
};

/// Tracks running games.
#[derive(Clone)]
pub struct Launcher {
    shared: Arc<Shared>,
}

impl Launcher {
    pub fn new(
        paths: DataPaths,
        steam: SteamLocator,
        spawner: Arc<dyn Spawner>,
        procs: Arc<dyn Procs>,
        cfg: LauncherConfig,
        events: Sender<LaunchEvent>,
    ) -> Self {
        Self {
            shared: Arc::new(Shared {
                system_info: Mutex::new(None),
                services: Mutex::new(PrepServices::default()),
                epic: Mutex::new(None),
                store_setup: Mutex::new(None),
                mods: Mutex::new(None),
                galaxy: Mutex::new(None),
                comet: Mutex::new(Default::default()),
                paths,
                spawner,
                procs,
                focus: Mutex::new(None),
                steam,
                cfg,
                checkpoint_ms: AtomicU64::new(CHECKPOINT_INTERVAL.as_millis() as u64),
                tx: Mutex::new(events),
                sessions: Default::default(),
            }),
        }
    }

    /// Replaces what launch preparation uses (network, machine, cloud saves).
    pub fn set_prep_services(&self, services: PrepServices) {
        *self.shared.services.lock().unwrap() = services;
    }

    /// Text for the "System Info" part of every launch log.
    pub fn set_system_info(&self, f: SystemInfoFn) {
        *self.shared.system_info.lock().unwrap() = Some(f);
    }

    /// What the first launch of an Epic game in a prefix asks legendary (prerequisites, EOS
    /// overlay).
    pub fn set_epic_setup(&self, epic: Arc<dyn EpicSetup>) {
        *self.shared.epic.lock().unwrap() = Some(epic);
    }

    /// What the first launch of a GOG game in a prefix asks gogdl (redistributables, the game's
    /// install scripts).
    pub fn set_store_setup(&self, store: Arc<dyn StoreSetup>) {
        *self.shared.store_setup.lock().unwrap() = Some(store);
    }

    /// What puts a game's mods in place around its sessions.
    pub fn set_game_mods(&self, mods: Arc<dyn GameMods>) {
        *self.shared.mods.lock().unwrap() = Some(mods);
    }

    /// The GOG account Comet signs in with while a GOG game runs (see [`crate::galaxy`]).
    pub fn set_galaxy_account(&self, account: Arc<dyn GalaxyAccount>) {
        *self.shared.galaxy.lock().unwrap() = Some(account);
    }

    /// What tells which window has the focus, for play time counted only while the game has it (see
    /// [`crate::focus`]).
    pub fn set_focus_probe(&self, probe: Arc<dyn crate::focus::FocusProbe>) {
        *self.shared.focus.lock().unwrap() = Some(probe);
    }

    /// Time played so far in a running game's session, and the time in the background left out of
    /// it (see [`crate::focus`]).
    pub fn played(&self, app_name: &str) -> Option<(Duration, Duration)> {
        let s = self.shared.sessions.lock().unwrap();
        let (ran, away) = s.get(app_name).filter(|c| c.playing.load(Ordering::SeqCst))?.times();
        Some((ran - away, away))
    }

    /// Saves the playtime of every running game right now (before the app quits).
    pub fn checkpoint_all(&self) -> usize {
        let running: Vec<(String, Arc<Control>)> =
            self.shared.sessions.lock().unwrap().iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        let n = running.iter().filter(|(_, c)| c.playing.load(Ordering::SeqCst)).count();
        for (app_name, control) in &running {
            self.shared.checkpoint(control, app_name);
        }
        n
    }

    /// Real processes, default timings.
    pub fn system(paths: DataPaths, steam: SteamLocator, events: Sender<LaunchEvent>) -> Self {
        let procs: Arc<dyn Procs> = Arc::new(SystemProcs);
        Self::new(paths, steam, Arc::new(SystemSpawner::new(procs.clone())), procs, LauncherConfig::default(), events)
    }

    pub fn is_running(&self, app_name: &str) -> bool {
        self.shared.sessions.lock().unwrap().contains_key(app_name)
    }

    /// A live game, excluding preparation, a pending handoff and post-game work.
    pub fn game_is_playing(&self, app_name: &str) -> bool {
        self.shared.sessions.lock().unwrap().get(app_name).is_some_and(|c| {
            c.playing.load(Ordering::SeqCst)
                && !c.finishing.load(Ordering::SeqCst)
                && c.ended.get().is_none()
                && !c.stopped()
                && c.gone_since().is_none()
        })
    }

    pub fn running_apps(&self) -> Vec<String> {
        let mut v: Vec<String> = self.shared.sessions.lock().unwrap().keys().cloned().collect();
        v.sort();
        v
    }

    /// Pid of the tracked process, once known.
    pub fn pid_of(&self, app_name: &str) -> Option<u32> {
        let s = self.shared.sessions.lock().unwrap();
        s.get(app_name).map(|c| c.pid.load(Ordering::SeqCst)).filter(|p| *p != 0)
    }

    /// Only the tracked Steam launch, never a store metadata hint or a name.
    pub fn capture_steam_app(&self, app_name: &str, pid: u32) -> Option<String> {
        let sessions = self.shared.sessions.lock().ok()?;
        let c = sessions.get(app_name)?;
        if !c.steam || pid <= 1 || c.pid.load(Ordering::SeqCst) != pid {
            return None;
        }
        c.steam_app.clone()
    }

    /// How the FPS limit of a running game can change, if it can.
    pub fn live_fps(&self, app_name: &str) -> Option<crate::live_fps::LiveFps> {
        let s = self.shared.sessions.lock().unwrap();
        s.get(app_name).and_then(|c| c.live_fps.lock().unwrap().clone())
    }

    /// Starts the game in the background; progress arrives as [`LaunchEvent`]s.
    pub fn launch(&self, req: LaunchRequest) -> Result<(), LaunchError> {
        if let LaunchPlan::Unavailable(reason) = &req.plan {
            return Err(LaunchError::Unavailable(reason.clone()));
        }
        let stop = req.plan.process().map(|p| p.stop.clone()).unwrap_or_default();
        let control = Arc::new(Control {
            abort: AtomicBool::new(false),
            kill: AtomicBool::new(false),
            record: AtomicBool::new(true),
            steam: matches!(req.plan, LaunchPlan::SteamUri { .. }),
            outside: false,
            steam_app: match &req.plan {
                LaunchPlan::SteamUri { app_id, .. } => Some(app_id.clone()),
                _ => None,
            },
            pid: AtomicU32::new(0),
            stop,
            steam_pids: Arc::new(Mutex::new(BTreeSet::new())),
            found_pids: Mutex::new(BTreeSet::new()),
            title: req.title.clone(),
            runner: req.runner.clone(),
            clock: Default::default(),
            away: Mutex::new(crate::focus::AwayClock::new(self.shared.cfg.focus.grace)),
            ended: Default::default(),
            since_ticks: crate::procs::boot_ticks_now(),
            playing: AtomicBool::new(false),
            finishing: AtomicBool::new(false),
            ran: AtomicBool::new(false),
            ledger: Mutex::new(Ledger { cp: Checkpointer::default(), finished: false }),
            wake: Default::default(),
            running: Mutex::new(None),
            live_fps: Mutex::new(None),
        });
        {
            let mut sessions = self.shared.sessions.lock().unwrap();
            if sessions.contains_key(&req.app_name) {
                return Err(LaunchError::AlreadyRunning);
            }
            sessions.insert(req.app_name.clone(), control.clone());
        }
        self.shared.send(LaunchEvent::Launching { app_name: req.app_name.clone() });
        let shared = self.shared.clone();
        std::thread::Builder::new()
            .name(format!("launch-{}", req.app_name))
            .spawn(move || run_session(shared, req, control))
            .map_err(|e| LaunchError::Unavailable(e.to_string()))?;
        Ok(())
    }

    /// Stops a game: kills its process tree (not for Steam games unless asked), runs the plan's
    /// stop commands and `pkill` patterns.
    pub fn stop(&self, app_name: &str) -> bool {
        self.stop_with(app_name, StopOptions::default())
    }

    pub fn stop_with(&self, app_name: &str, opts: StopOptions) -> bool {
        let Some(control) = self.shared.sessions.lock().unwrap().get(app_name).cloned() else {
            return false;
        };
        let mut steam_pids: Vec<u32> = control.steam_pids.lock().unwrap().iter().copied().collect();
        if opts.kill_steam_processes {
            let procs = &*self.shared.procs;
            steam_pids.retain(|pid| !adopt::is_reused(&control, procs, *pid));
            let apart = control.steam_app.as_deref().map(|app| steam::flatpak_game_pids(procs, &steam_pids, app)).unwrap_or_default();
            // A browser the game or its launcher opened is the user's. Where nothing hands a game on, all
            // that Steam's own process holds has to close, or Steam goes on with the game.
            let spares = self.shared.cfg.steam.handed_on || control.gone_since().is_some();
            let target = spares.then(|| adopt::chosen_of(&control)).flatten();
            let chosen = target.map(|target| chosen_pids(procs, &target, &[])).unwrap_or_default();
            let left_open = |pid: u32| spares && is_bystander(procs, pid) && !chosen.contains(&pid);
            for pid in steam_pids.into_iter().chain(apart).filter(|pid| !left_open(*pid)) {
                signal_tree_but(procs, pid, Sig::Term, &left_open);
            }
        }
        if control.steam {
            // Heronite's stop only ends tracking for Steam games.
            control.set_abort();
        } else {
            control.set_kill();
        }
        let spawner = self.shared.spawner.clone();
        let stop = control.stop.clone();
        let since = control.since_ticks;
        // Off the caller's thread: wineserver -k / pkill can take a moment.
        std::thread::spawn(move || {
            for pattern in &stop.kill_patterns {
                if pattern.len() >= 3 {
                    spawner.kill_pattern(pattern, since);
                }
            }
            for cmd in &stop.commands {
                if let Ok(mut h) = spawner.spawn(cmd, None) {
                    let deadline = Instant::now() + Duration::from_secs(15);
                    while Instant::now() < deadline {
                        if !matches!(h.poll(), Ok(None)) {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(50));
                    }
                }
            }
        });
        true
    }

    /// "Force clear playing": forget the game without killing anything.
    pub fn force_clear(&self, app_name: &str) -> bool {
        self.force_clear_with(app_name, true)
    }

    pub fn force_clear_with(&self, app_name: &str, record: bool) -> bool {
        let Some(control) = self.shared.sessions.lock().unwrap().get(app_name).cloned() else {
            return false;
        };
        control.record.store(record, Ordering::SeqCst);
        control.set_abort();
        true
    }
}
