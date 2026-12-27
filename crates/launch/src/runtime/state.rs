//! Shared state of the launcher and of one tracked session.

use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use chrono::Utc;
use heronite_data::DataPaths;

use super::{GameMods, LaunchEvent, LauncherConfig, PrepServices, Spawner, SystemInfoFn};
use crate::bystanders::is_bystander;
use crate::first_launch::{EpicSetup, StoreSetup};
use crate::focus::{AwayClock, FocusProbe, GameProcs};
use crate::galaxy::GalaxyAccount;
use crate::log_writer::GameLog;
use crate::plan::StopSpec;
use crate::playtime_watch::SteamTick;
use crate::procs::Procs;
use crate::record::{Checkpointer, PlayRecord};
use crate::steam::SteamLocator;
use crate::wake::Wake;

pub(super) struct Control {
    /// Stop tracking (force clear, or the end of a stop).
    pub(super) abort: AtomicBool,
    /// Kill the tracked process tree.
    pub(super) kill: AtomicBool,
    /// Record the session when tracking ends (default true).
    pub(super) record: AtomicBool,
    /// Steam games are tracked through logs; stopping only ends tracking.
    pub(super) steam: bool,
    /// This session can be ended by turning off external play time tracking.
    pub(super) outside: bool,
    /// A Steam game's app id: its processes run under Steam's `reaper`.
    pub(super) steam_app: Option<String>,
    pub(super) pid: AtomicU32,
    pub(super) stop: StopSpec,
    pub(super) steam_pids: Arc<Mutex<BTreeSet<u32>>>,
    /// The processes of a game another launcher or a store client started, as its tracking finds
    /// them.
    pub(super) found_pids: Mutex<BTreeSet<u32>>,
    pub(super) title: String,
    pub(super) runner: String,
    /// When the game really started; preparing the prefix, cloud saves, scripts or Steam's start-up
    /// is not playtime.
    pub(super) clock: OnceLock<(chrono::DateTime<Utc>, Instant)>,
    /// The time the game spent in the background, which is not play time (see [`crate::focus`]).
    pub(super) away: Mutex<AwayClock>,
    /// The session's times once it ended ([`Self::stop_clock`]): how long the game ran, and how
    /// much of it in the background.
    pub(super) ended: OnceLock<(Duration, Duration)>,
    /// When the launch began, in `/proc` start-time ticks: stop patterns only reach processes
    /// started since.
    pub(super) since_ticks: u64,
    /// The game is running (the session has playtime to checkpoint).
    pub(super) playing: AtomicBool,
    /// The game is gone, but helpers or wineserver can outlive it until the clock stops.
    pub(super) finishing: AtomicBool,
    /// A Steam game itself was seen running, not just a launcher it is waited for in.
    pub(super) ran: AtomicBool,
    pub(super) ledger: Mutex<Ledger>,
    /// Notified whenever `abort`, `kill`, `playing` or `ledger.finished` change, so the tracking
    /// threads sleep instead of polling them.
    pub(super) wake: Wake,
    /// What `running.json` holds for this session, once the game runs (see [`super::adopt`]).
    pub(super) running: Mutex<Option<super::adopt::RunningEntry>>,
    /// How the limit can change while the game runs (see [`crate::live_fps`]).
    pub(super) live_fps: Mutex<Option<crate::live_fps::LiveFps>>,
}

impl Control {
    /// Copies a change of the user's MangoHud config into the game's, while it runs (see
    /// [`crate::live_fps::follow_user_config`]).
    pub(super) fn follow_mangohud_config(&self) {
        let live = self.live_fps.lock().unwrap().clone();
        if let Some(live) = live {
            crate::live_fps::follow_user_config(&live);
        }
    }

    pub(super) fn set_abort(&self) {
        self.abort.store(true, Ordering::SeqCst);
        self.wake.notify();
    }

    pub(super) fn set_kill(&self) {
        self.kill.store(true, Ordering::SeqCst);
        self.wake.notify();
    }

    /// Start the session. When only the launcher is known to be running, keep the clock
    /// paused from the outset, including while the session is saved to disk.
    pub(super) fn set_playing(&self, waiting_for_game: bool) -> chrono::DateTime<Utc> {
        let (started_at, start) = *self.clock.get_or_init(|| (Utc::now(), Instant::now()));
        if waiting_for_game {
            self.away_clock().set_gone(Some(start));
        }
        self.playing.store(true, Ordering::SeqCst);
        self.wake.notify();
        started_at
    }

    /// Takes in what a poll of a Steam game found; true when what the next run of the app needs to
    /// know of it changed.
    fn take_steam_tick(&self, tick: &SteamTick, procs: &dyn Procs, log: &GameLog) -> bool {
        if let Some(note) = &tick.note {
            log.info(note);
        }
        if let Some(since) = tick.began_again {
            super::adopt::began_again(self, since);
        }
        if tick.gone_since.is_none() {
            self.ran.store(true, Ordering::SeqCst);
        }
        let turned = self.away_clock().set_gone(tick.gone_since);
        if tick.changed && tick.gone_since.is_none() {
            // The process the session began with may be gone, or be the store client that starts the game.
            let pids = self.steam_pids.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let now = self.pid.load(Ordering::SeqCst);
            if !pids.contains(&now) || is_bystander(procs, now) {
                // The program the user chose can have a browser's name.
                let itself = pids.first().filter(|_| !pids.contains(&now));
                if let Some(pid) = pids.iter().find(|pid| !is_bystander(procs, **pid)).or(itself) {
                    self.pid.store(*pid, Ordering::SeqCst);
                }
            }
        }
        turned || tick.changed
    }

    pub(super) fn away_clock(&self) -> std::sync::MutexGuard<'_, AwayClock> {
        self.away.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Since when the game's tracking waits for it with none of its processes left.
    pub(super) fn gone_since(&self) -> Option<Instant> {
        self.away_clock().gone_since()
    }

    pub(super) fn started_at(&self) -> Option<chrono::DateTime<Utc>> {
        self.clock.get().map(|(at, _)| *at)
    }

    /// How long the game has run and how much of that in the background, which is not play time;
    /// zeros if it never started.
    pub(super) fn times(&self) -> (Duration, Duration) {
        self.ended.get().copied().unwrap_or_else(|| self.times_running())
    }

    /// The session ends here: what runs after the game (scripts, cloud saves) is neither play time
    /// nor time in the background.
    pub(super) fn stop_clock(&self) -> Duration {
        let (ran, away) = *self.ended.get_or_init(|| self.times_running());
        ran - away
    }

    fn times_running(&self) -> (Duration, Duration) {
        let Some((_, t0)) = self.clock.get() else { return (Duration::ZERO, Duration::ZERO) };
        self.away_clock().times(*t0)
    }

    /// What tells this session's processes from the others.
    pub(super) fn game_procs<'a>(&'a self, pids: &'a BTreeSet<u32>) -> GameProcs<'a> {
        GameProcs { root: self.pid.load(Ordering::SeqCst), steam_app: self.steam_app.as_deref(), pids }
    }

    /// The processes the tracking itself found for the game.
    pub(super) fn known_pids(&self) -> BTreeSet<u32> {
        let mut pids = self.steam_pids.lock().unwrap_or_else(|e| e.into_inner()).clone();
        pids.extend(self.found_pids.lock().unwrap_or_else(|e| e.into_inner()).iter().copied());
        pids
    }

    /// The game's processes, as a hand-off's tracking just found them; whether they changed.
    pub(super) fn set_found_pids(&self, pids: &[u32]) -> bool {
        let mut found = self.found_pids.lock().unwrap_or_else(|e| e.into_inner());
        let changed = found.len() != pids.len() || !pids.iter().all(|p| found.contains(p));
        if changed {
            *found = pids.iter().copied().collect();
        }
        changed
    }

    /// The user stopped the session (stop, or force clear).
    pub(super) fn stopped(&self) -> bool {
        self.abort.load(Ordering::SeqCst) || self.kill.load(Ordering::SeqCst)
    }
}

/// What was persisted of the session so far.
pub(super) struct Ledger {
    pub(super) cp: Checkpointer,
    /// The final write was made; later checkpoints are no-ops.
    pub(super) finished: bool,
}

pub(super) struct Shared {
    pub(super) system_info: Mutex<Option<SystemInfoFn>>,
    pub(super) services: Mutex<PrepServices>,
    pub(super) epic: Mutex<Option<Arc<dyn EpicSetup>>>,
    pub(super) store_setup: Mutex<Option<Arc<dyn StoreSetup>>>,
    pub(super) mods: Mutex<Option<Arc<dyn GameMods>>>,
    pub(super) galaxy: Mutex<Option<Arc<dyn GalaxyAccount>>>,
    /// The Comet the running GOG games share.
    pub(super) comet: Mutex<super::galaxy::Slot>,
    pub(super) paths: DataPaths,
    pub(super) spawner: Arc<dyn Spawner>,
    pub(super) procs: Arc<dyn Procs>,
    /// Which window has the focus; without it every game counts as played the whole time it runs.
    pub(super) focus: Mutex<Option<Arc<dyn FocusProbe>>>,
    pub(super) steam: SteamLocator,
    pub(super) cfg: LauncherConfig,
    /// Milliseconds between playtime checkpoints.
    pub(super) checkpoint_ms: AtomicU64,
    pub(super) tx: Mutex<Sender<LaunchEvent>>,
    pub(super) sessions: Arc<Mutex<HashMap<String, Arc<Control>>>>,
}

impl Shared {
    /// Saves the playtime of a running session so far (see [`record::Checkpointer`]).
    pub(super) fn checkpoint(&self, control: &Control, app_name: &str) {
        if !self.cfg.record || !control.record.load(Ordering::SeqCst) || !control.playing.load(Ordering::SeqCst) {
            return;
        }
        let mut ledger = control.ledger.lock().unwrap();
        if ledger.finished {
            return;
        }
        let Some(started_at) = control.started_at() else {
            return;
        };
        let (ran, away) = control.times();
        let rec = PlayRecord {
            app_name: app_name.to_string(),
            title: control.title.clone(),
            runner: control.runner.clone(),
            started_at,
            ended_at: started_at + chrono::Duration::milliseconds(ran.as_millis() as i64),
        };
        ledger.cp.set_away(away);
        if let Err(e) = ledger.cp.write(&self.paths, &rec, self.cfg.min_session_seconds) {
            log::warn!("saving the playtime of {app_name}: {e:#}");
        }
        super::adopt::refresh(self, control, &ledger);
    }

    /// Takes in what a poll of a running Steam game found.
    pub(super) fn steam_tick(&self, control: &Control, tick: &SteamTick, log: &GameLog) {
        if control.take_steam_tick(tick, &*self.procs, log) {
            // The next run of the app follows what is open now.
            super::adopt::refresh(self, control, &control.ledger.lock().unwrap());
        }
    }

    pub(super) fn send(&self, ev: LaunchEvent) {
        let _ = self.tx.lock().unwrap_or_else(|e| e.into_inner()).send(ev);
    }
}
