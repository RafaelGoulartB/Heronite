//! Games that outlive the app.

mod detected;

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use heronite_data::game_actions::{TrackBy, Tracking};
use heronite_data::{json_store, DataPaths};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::process::{run_script, wait_for_the_prefix};
use super::reopened::{self, Followed, Rules, Wanted};
use super::session::{finish, release_mods, spawn_checkpointer, spawn_focus_watch, SessionEnd};
use super::state::{Control, Ledger, Shared};
use super::{LaunchEvent, LaunchRequest, Launcher};
use crate::log_writer::{self, GameLog, GameLogType, LogPaths};
use crate::plan::{CloudSaves, Command, LaunchPlan, PrepSpec, StopSpec};
use crate::playtime_watch::{HandOn, RunningApp, KEY_OUTSIDE_GAMES};
use crate::prepare::{Notice, Prep};
use crate::procs::{monotonic_ms, signal_tree, ticks_age, Procs, Sig};
use crate::record::{iso, Checkpointer};
use crate::trail::Trail;

/// A session picked up again; what the app needs to show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdoptedGame {
    pub app_name: String,
    pub runner: String,
    pub title: String,
    /// It was started outside Heronite ([`Launcher::follow_outside`]).
    pub outside: bool,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct RunningFile {
    #[serde(default)]
    sessions: BTreeMap<String, RunningEntry>,
    #[serde(flatten)]
    extra: Map<String, Value>,
}

/// One running game, as written to `running.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RunningEntry {
    pub(super) app_name: String,
    pub(super) runner: String,
    pub(super) title: String,
    pub(super) boot_id: String,
    /// The session row's `startedAt`, exactly: the row is found by it.
    pub(super) started_at: String,
    /// [`monotonic_ms`] when the game started: rebuilds the session clock (suspend not counted, as
    /// for a session that never stopped being tracked).
    pub(super) mono_start_ms: u64,
    /// `totalPlayed` before the session (see [`Checkpointer::resume`]).
    #[serde(default)]
    pub(super) base_total: Option<f64>,
    /// `totalPlayed` as the session last left it (see [`Checkpointer::left_at`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) left_at: Option<f64>,
    /// `awaySeconds` before the session, like `base_total`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) base_away: Option<f64>,
    /// Milliseconds of the session the game spent in the background, which are not play time (see
    /// [`crate::focus`]).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub(super) away_ms: u64,
    /// A checkpoint already stored part of the session.
    #[serde(default)]
    pub(super) written: bool,
    /// Stop patterns only reach processes started since (see [`Control`]).
    #[serde(default)]
    pub(super) since_ticks: u64,
    /// How its FPS limit changes while it runs (see [`crate::live_fps`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) live_fps: Option<crate::live_fps::LiveFps>,
    /// See [`AdoptedGame::outside`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    outside: bool,
    pub(super) tracked: Tracked,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// How the game is followed.
// One per running game, read and written now and then: size does not matter.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(super) enum Tracked {
    /// A game found by the optional process scan. Heronite owns neither its group nor its children.
    #[serde(rename_all = "camelCase")]
    Detected {
        pids: Vec<(u32, u64)>,
        only_first: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        rom: Option<String>,
    },
    /// A process group the app started; also what runs once it is gone.
    #[serde(rename_all = "camelCase")]
    Process {
        pid: u32,
        start_ticks: u64,
        #[serde(default)]
        stop: StopSpec,
        #[serde(default)]
        wait_after_exit: Option<Command>,
        #[serde(default)]
        after_script: Option<Command>,
        #[serde(default)]
        cloud_saves: Option<CloudSaves>,
        #[serde(default)]
        keep_awake: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        hold_awake: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gpu_exe: Option<String>,
        /// How the game is found once that group is gone, and what of it was running.
        #[serde(default)]
        rules: Rules,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        found: Vec<(u32, u64)>,
        /// [`monotonic_ms`] since when the program the user chose is waited for.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gone_ms: Option<u64>,
    },
    /// A Steam game: the pids Steam's logs named, with their start ticks.
    #[serde(rename_all = "camelCase")]
    Steam {
        app_id: String,
        #[serde(default)]
        pids: Vec<(u32, u64)>,
        #[serde(default)]
        opened_steam: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after_script: Option<Command>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hand_on: Option<SavedHandOn>,
    },
}

/// How a Steam game is found when a launcher of its own takes over ([`HandOn`]).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SavedHandOn {
    #[serde(default)]
    since: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    companions: Vec<String>,
    /// The launcher's processes, while only that is open: `pids` is empty then.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    launcher: Vec<(u32, u64)>,
    /// The program or folder the user chose.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    chosen: Option<String>,
    /// [`monotonic_ms`] when the last of the game's processes ended, while it is waited for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    gone_ms: Option<u64>,
    /// [`monotonic_ms`] when this was written: until then nothing of it was missed.
    #[serde(default)]
    seen_ms: u64,
    /// Only the first program Steam started is the game, by the user's choice.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    only_first: bool,
}

impl SavedHandOn {
    fn of(h: &HandOn, pids: &[(u32, u64)]) -> Self {
        Self {
            since: pids.iter().map(|(_, ticks)| *ticks).min().unwrap_or(h.since),
            companions: h.companions.clone(),
            seen_ms: monotonic_ms(),
            chosen: h.chosen.as_ref().map(|c| c.to_string_lossy().into_owned()),
            only_first: h.only_first,
            ..Default::default()
        }
    }

    fn tracking(&self) -> Tracking {
        let by = match self.chosen {
            Some(_) => TrackBy::Chosen,
            None if self.only_first => TrackBy::Started,
            None => TrackBy::Automatic,
        };
        Tracking { by, target: self.chosen.clone().unwrap_or_default(), ..Default::default() }
    }
}

fn file_path(paths: &DataPaths) -> PathBuf {
    paths.local_library().join("running.json")
}

fn load(paths: &DataPaths) -> RunningFile {
    json_store::read::<RunningFile>(&file_path(paths)).unwrap_or_else(|e| {
        log::warn!("reading the running games: {e:#}");
        RunningFile::default()
    })
}

fn save(paths: &DataPaths, entry: &RunningEntry) {
    let res = json_store::update::<RunningFile, _>(&file_path(paths), |f| {
        f.sessions.insert(entry.app_name.clone(), entry.clone());
        Ok(())
    });
    if let Err(e) = res {
        log::warn!("saving the running game {}: {e:#}", entry.app_name);
    }
}

fn remove(paths: &DataPaths, app_name: &str) {
    let path = file_path(paths);
    if !load(paths).sessions.contains_key(app_name) {
        return;
    }
    let res = json_store::update::<RunningFile, _>(&path, |f| {
        f.sessions.remove(app_name);
        Ok(())
    });
    if let Err(e) = res {
        log::warn!("forgetting the running game {app_name}: {e:#}");
    }
}

/// Writes the session down once the game really runs (right after [`Control::set_playing`]).
pub(super) fn remember(shared: &Shared, control: &Control, req: &LaunchRequest, mut tracked: Tracked) {
    let Some(boot_id) = shared.procs.boot_id() else { return };
    let Some(&(started_at, start)) = control.clock.get() else { return };
    let mono_start_ms = ms_of(start);
    if let Tracked::Process { gone_ms, .. } = &mut tracked {
        // A restart before the first poll must preserve the wait for the chosen program.
        *gone_ms = control.gone_since().map(|_| mono_start_ms);
    }
    let mut ledger = control.ledger.lock().unwrap();
    // The base is read now, not at the first checkpoint: a crash before that
    // checkpoint must not leave the next run guessing it.
    if let Err(e) = ledger.cp.begin(&shared.paths, &req.app_name) {
        log::warn!("reading the playtime of {}: {e:#}", req.app_name);
    }
    let entry = RunningEntry {
        app_name: req.app_name.clone(),
        runner: req.runner.clone(),
        title: req.title.clone(),
        boot_id,
        started_at: iso(started_at),
        mono_start_ms,
        base_total: ledger.cp.base_total(),
        left_at: ledger.cp.left_at(),
        base_away: ledger.cp.base_away(),
        away_ms: control.times().1.as_millis() as u64,
        written: ledger.cp.has_written(),
        since_ticks: control.since_ticks,
        live_fps: control.live_fps.lock().unwrap().clone(),
        outside: false,
        tracked,
    };
    drop(ledger);
    save(&shared.paths, &entry);
    *control.running.lock().unwrap() = Some(entry);
}

/// What a process plan's session writes down (see [`remember`]).
pub(super) fn process_entry(
    shared: &Shared,
    pid: u32,
    plan: &crate::plan::ProcessPlan,
    gpu_exe: Option<String>,
    rules: Rules,
) -> Option<Tracked> {
    Some(Tracked::Process {
        pid,
        start_ticks: shared.procs.start_ticks(pid)?,
        stop: plan.stop.clone(),
        wait_after_exit: plan.wait_after_exit.clone().filter(|_| !rules.by_user()),
        after_script: plan.after_script.clone(),
        cloud_saves: plan.prep.cloud_saves.clone(),
        keep_awake: plan.keep_awake.is_some(),
        hold_awake: plan.hold_awake,
        gpu_exe,
        rules,
        found: Vec::new(),
        gone_ms: None,
    })
}

/// What a Steam session writes down (see [`remember`]).
pub(super) fn steam_entry(
    shared: &Shared,
    control: &Control,
    app_id: &str,
    opened_steam: bool,
    after_script: Option<Command>,
    hand_on: Option<&HandOn>,
) -> Tracked {
    let pids = steam_pids(&*shared.procs, &control.steam_pids.lock().unwrap());
    let hand_on = hand_on.map(|h| SavedHandOn::of(h, &pids));
    Tracked::Steam { app_id: app_id.to_string(), pids, opened_steam, after_script, hand_on }
}

fn steam_pids(procs: &dyn Procs, pids: &BTreeSet<u32>) -> Vec<(u32, u64)> {
    pids.iter().filter_map(|p| procs.start_ticks(*p).map(|t| (*p, t))).collect()
}

/// After a checkpoint: the base, the time in the background, whether something was written, Steam's
/// current pids.
pub(super) fn refresh(shared: &Shared, control: &Control, ledger: &Ledger) {
    let mut running = control.running.lock().unwrap();
    let Some(entry) = running.as_mut() else { return };
    entry.base_total = ledger.cp.base_total();
    entry.left_at = ledger.cp.left_at();
    entry.base_away = ledger.cp.base_away();
    entry.away_ms = control.times().1.as_millis() as u64;
    entry.written = ledger.cp.has_written();
    if let Tracked::Steam { pids, hand_on, .. } = &mut entry.tracked {
        let mut now = steam_pids(&*shared.procs, &control.steam_pids.lock().unwrap());
        // An id written down before that is another program's now is not the game's any more.
        let launcher = hand_on.iter().flat_map(|h| &h.launcher);
        let known: Vec<(u32, u64)> = pids.iter().chain(launcher).copied().collect();
        now.retain(|(pid, ticks)| known.iter().all(|(p, t)| p != pid || t == ticks));
        let gone_since = control.gone_since();
        // A moment without any pid (the launcher handing over to the game)
        // keeps the last ones known.
        match hand_on {
            Some(h) if gone_since.is_some() && !now.is_empty() => (h.launcher, *pids) = (now, Vec::new()),
            _ if !now.is_empty() => *pids = now,
            _ => {}
        }
        if let Some(h) = hand_on {
            h.seen_ms = monotonic_ms();
            h.gone_ms = gone_since.map(ms_of);
            if gone_since.is_none() {
                h.launcher.clear();
            }
        }
    }
    if let Tracked::Process { pid, found, rules, gone_ms, .. } = &mut entry.tracked {
        *gone_ms = control.gone_since().filter(|_| rules.chosen().is_some()).map(ms_of);
        let mut now = steam_pids(&*shared.procs, &control.found_pids.lock().unwrap());
        // What else the job holds is not the game when the user says what is.
        if now.is_empty() && cfg!(windows) && !rules.by_user() {
            // The job that holds them ends with this run of the app.
            let mut left = shared.procs.group_pids(*pid);
            left.retain(|pid| !crate::bystanders::is_bystander(&*shared.procs, *pid));
            now = steam_pids(&*shared.procs, &left.into_iter().collect());
        }
        if !now.is_empty() {
            *found = now;
        }
    }
    save(&shared.paths, entry);
}

/// Steam started the game anew at `since`, in the same session.
pub(super) fn began_again(control: &Control, since: u64) {
    if let Some(RunningEntry { tracked: Tracked::Steam { hand_on: Some(saved), .. }, .. }) = control.running.lock().unwrap().as_mut() {
        saved.since = since;
    }
}

/// The program or folder the user chose as the Steam game of the session.
pub(super) fn chosen_of(control: &Control) -> Option<PathBuf> {
    match &control.running.lock().unwrap().as_ref()?.tracked {
        Tracked::Steam { hand_on: Some(saved), .. } => saved.chosen.as_ref().map(PathBuf::from),
        _ => None,
    }
}

/// Whether `pid`, one of the session's as it was last written down, is another program's by now.
pub(super) fn is_reused(control: &Control, procs: &dyn Procs, pid: u32) -> bool {
    let running = control.running.lock().unwrap();
    let Some(Tracked::Steam { pids, hand_on: Some(saved), .. }) = running.as_ref().map(|e| &e.tracked) else { return false };
    let known = pids.iter().chain(&saved.launcher).find(|(p, _)| *p == pid);
    known.is_some_and(|(_, ticks)| procs.start_ticks(pid) != Some(*ticks))
}

/// The session ended: nothing to pick up any more.
pub(super) fn forget(shared: &Shared, control: &Control, app_name: &str) {
    if control.running.lock().unwrap_or_else(|e| e.into_inner()).take().is_some() {
        remove(&shared.paths, app_name);
    }
}

pub(super) fn group_running(procs: &dyn Procs, pid: u32, start_ticks: u64) -> bool {
    match procs.start_ticks(pid) {
        Some(t) => t == start_ticks,
        None => procs.group_alive(pid),
    }
}

fn still_running(procs: &dyn Procs, launcher_wait: Duration, boot_id: Option<&str>, entry: &RunningEntry) -> bool {
    if boot_id != Some(entry.boot_id.as_str()) {
        return false;
    }
    match &entry.tracked {
        Tracked::Detected { pids, .. } => !alive(procs, pids).is_empty(),
        Tracked::Process { pid, start_ticks, rules, .. } if rules.only_started() => procs.start_ticks(*pid) == Some(*start_ticks),
        // The program the user chose ran and is gone, whatever its launcher does.
        Tracked::Process { rules, found, .. } if rules.chosen().is_some() && !found.is_empty() => !alive(procs, found).is_empty(),
        Tracked::Process { pid, start_ticks, found, .. } => {
            let game_left = || procs.start_ticks(*pid).is_some() || !reopened::only_bystanders_left(procs, *pid);
            (group_running(procs, *pid, *start_ticks) && game_left()) || !alive(procs, found).is_empty()
        }
        Tracked::Steam { pids, hand_on, .. } => {
            // A launcher open for longer than the game is waited for says nothing.
            let waits = |h: &&SavedHandOn| h.gone_ms.is_none_or(|ms| since_ms(ms) < launcher_wait);
            let launcher = hand_on.iter().filter(waits).flat_map(|h| &h.launcher);
            pids.iter().chain(launcher).any(|(p, t)| procs.start_ticks(*p) == Some(*t))
        }
    }
}

/// The [`monotonic_ms`] of `t`.
fn ms_of(t: Instant) -> u64 {
    monotonic_ms().saturating_sub(t.elapsed().as_millis() as u64)
}

/// The program the user chose may have started while the app was closed: the wait ended then.
fn chosen_started_since(shared: &Shared, entry: &mut RunningEntry) {
    let Tracked::Process { rules, found, gone_ms, .. } = &mut entry.tracked else { return };
    let Some(gone) = *gone_ms else { return };
    let now = steam_pids(&*shared.procs, &rules.chosen_pids(&*shared.procs).into_iter().collect());
    let Some(runs_for) = now.iter().map(|(_, ticks)| ticks_age(*ticks)).max() else { return };
    entry.away_ms += since_ms(gone).saturating_sub(runs_for).as_millis() as u64;
    (*found, *gone_ms) = (now, None);
}

/// The time since the [`monotonic_ms`] `ms`.
fn since_ms(ms: u64) -> Duration {
    Duration::from_millis(monotonic_ms().saturating_sub(ms))
}

/// Whether the computer did not start again since the session began. Windows' boot id says nothing.
fn same_boot(entry: &RunningEntry) -> bool {
    let Ok(started_at) = DateTime::parse_from_rfc3339(&entry.started_at) else { return false };
    let since = (Utc::now() - started_at.with_timezone(&Utc)).num_milliseconds();
    let ran = monotonic_ms() as i64 - entry.mono_start_ms as i64;
    (since - ran).abs() < 120_000
}

/// Whether a Steam game whose own launcher was open when the app closed, or was about to open, can
/// still be followed: the game started from it since (`entry` then names it), or it is still to come:
/// Steam says so, or the launcher is open.
fn still_waited_for(shared: &Shared, boot_id: Option<&str>, entry: &mut RunningEntry) -> bool {
    if boot_id != Some(entry.boot_id.as_str()) || !same_boot(entry) {
        return false;
    }
    let Tracked::Steam { app_id, pids, hand_on: Some(saved), .. } = &mut entry.tracked else { return false };
    if saved.gone_ms.is_none() && !alive(&*shared.procs, pids).is_empty() {
        return false;
    }
    // Its processes may have ended any time after the app last saw them.
    let gone_ms = saved.gone_ms.unwrap_or(saved.seen_ms.max(entry.mono_start_ms));
    let gone_for = since_ms(gone_ms);
    let cfg = &shared.cfg.steam;
    let Some(rules) = super::steam::hand_on(shared, app_id, saved.companions.clone(), saved.since, &saved.tracking()) else {
        return false;
    };
    // What ran for longer than a program that opens a launcher was the game.
    let was_the_game = gone_ms.saturating_sub(entry.mono_start_ms + entry.away_ms) >= cfg.pre_launcher.as_millis() as u64;
    let mut found = rules.find_game(saved.since, &*shared.procs);
    // The program the user chose is the game whoever started it.
    if was_the_game && saved.chosen.is_none() {
        found = Trail::of(pids.iter().copied()).going_on(found, None, &*shared.procs);
    }
    let found = steam_pids(&*shared.procs, &found.into_iter().collect());
    if let Some(runs_for) = found.iter().map(|(_, ticks)| ticks_age(*ticks)).max() {
        let waited = gone_for.saturating_sub(runs_for);
        if waited <= cfg.launcher_wait {
            *pids = found;
            saved.launcher.clear();
            saved.gone_ms = None;
            entry.away_ms += waited.as_millis() as u64;
            return true;
        }
    }
    if gone_for >= cfg.launcher_wait || was_the_game {
        return false;
    }
    let ended = pids.iter().chain(&saved.launcher).copied().collect();
    let launcher = match alive(&*shared.procs, &saved.launcher) {
        open if !open.is_empty() => open,
        _ => steam_pids(&*shared.procs, &rules.find_launcher_left_by(app_id, ended, &*shared.procs)),
    };
    let waits = !launcher.is_empty() || shared.procs.steam_running_app().is_some_and(|id| id.to_string() == *app_id);
    if waits {
        saved.launcher = launcher;
        saved.gone_ms = Some(gone_ms);
    }
    waits
}

/// Those of `pids` that still run: an id can be another program's by now.
fn alive(procs: &dyn Procs, pids: &[(u32, u64)]) -> Vec<(u32, u64)> {
    pids.iter().copied().filter(|(p, t)| procs.is_alive(*p) && procs.start_ticks(*p) == Some(*t)).collect()
}

impl Launcher {
    /// Picks up the games a previous run of the app left running (see the module docs).
    pub fn adopt(&self, on_adopt: &mut dyn FnMut(&AdoptedGame)) -> usize {
        let shared = &self.shared;
        let file = load(&shared.paths);
        // The GPU preferences of games that still run go back when they end; the others (a game
        // that ended while the app was closed, a launch the app died in) go back now.
        let mut gpu_exes: Vec<String> = Vec::new();
        let put_back_gpu = |running: &[String]| {
            let reg = shared.services.lock().unwrap().gpu_registry.clone();
            let file = crate::gpu::preference::ledger_path(&shared.paths);
            let still = |exe: &str| running.iter().any(|r| r.eq_ignore_ascii_case(exe));
            for (exe, done) in crate::gpu::preference::restore_all_except(&*reg, &file, &still) {
                log::info!("GPU preference of {exe} after a session that ended without the app: {done:?}");
            }
        };
        if file.sessions.is_empty() {
            put_back_gpu(&gpu_exes);
            return 0;
        }
        let boot_id = shared.procs.boot_id();
        let mut adopted = 0;
        for (app_name, mut entry) in file.sessions {
            if shared.sessions.lock().unwrap().contains_key(&app_name) {
                gpu_exes.extend(gpu_exe_of(&entry));
                continue;
            }
            if entry.outside && !detected::enabled(&shared.paths, &entry) {
                log::info!("{} was started outside Heronite, which no longer counts: not followed again", entry.title);
                remove(&shared.paths, &app_name);
                continue;
            }
            chosen_started_since(shared, &mut entry);
            // First: its launcher may still run beside the game it started meanwhile.
            let waited_for = still_waited_for(shared, boot_id.as_deref(), &mut entry);
            if !waited_for && !still_running(&*shared.procs, shared.cfg.steam.launcher_wait, boot_id.as_deref(), &entry) {
                log::info!("{} ended while the app was closed; its playtime is kept up to the last checkpoint", entry.title);
                remove(&shared.paths, &app_name);
                continue;
            }
            gpu_exes.extend(gpu_exe_of(&entry));
            log::info!("{} is still running: following it again", entry.title);
            adopted += usize::from(self.pick_up(entry, false, on_adopt));
        }
        put_back_gpu(&gpu_exes);
        adopted
    }

    /// Whether a session of `app` there is already takes it in; `None` without one. One whose game is gone
    /// may be about to end, so it is asked again.
    pub fn takes_in(&self, app: &RunningApp) -> Option<bool> {
        let sessions = self.shared.sessions.lock().unwrap();
        let control = sessions.values().find(|c| c.steam_app.as_deref() == Some(app.app_id.as_str()))?;
        if control.stopped() || control.finishing.load(Ordering::SeqCst) {
            return Some(false);
        }
        let followed = control.steam_pids.lock().unwrap().clone();
        Some(match control.gone_since() {
            // What it waits in for the game's first start is this launch.
            Some(_) => !control.ran.load(Ordering::SeqCst) && !followed.is_disjoint(&app.pids),
            None => !control.playing.load(Ordering::SeqCst) || followed.iter().any(|pid| self.shared.procs.is_alive(*pid)),
        })
    }

    /// Follows a Steam game that runs already and that Heronite did not start: its session begins
    /// now. False while neither the game nor its launcher is found.
    pub fn follow_outside(
        &self,
        game: &AdoptedGame,
        app: &RunningApp,
        tracking: &Tracking,
        on_adopt: &mut dyn FnMut(&AdoptedGame),
    ) -> bool {
        let shared = &self.shared;
        let app_id = app.app_id.as_str();
        if tracking.ignore_outside {
            return true;
        }
        if let Some(taken) = self.takes_in(app) {
            return taken;
        }
        if let Some(current) = shared.sessions.lock().unwrap().get(&game.app_name) {
            return !current.stopped() && !current.finishing.load(Ordering::SeqCst);
        }
        let others = reopened::OtherGames::of(&shared.sessions, &game.app_name);
        if app.pids.iter().any(|pid| others.have(*pid, &*shared.procs)) {
            // Steam may have been opened by another game. Retry once its session has ended.
            return false;
        }
        let mut pids = steam_pids(&*shared.procs, &app.pids);
        let mut since = pids.iter().map(|(_, ticks)| *ticks).min().unwrap_or(app.since);
        let mut rules = super::steam::hand_on(shared, app_id, Vec::new(), since, tracking);
        // What Steam started is gone: it opened the game, or the game's own launcher.
        let mut launcher = Vec::new();
        if let Some(rules) = rules.as_mut().filter(|_| pids.is_empty()) {
            if rules.only_first {
                return true;
            }
            let ended: HashMap<u32, u64> = app.ended.union(&app.pids).map(|pid| (*pid, since)).collect();
            pids = steam_pids(&*shared.procs, &rules.find_game(since, &*shared.procs).into_iter().collect());
            // The user may have opened a mod tool of the same folder as Steam started the game.
            if rules.chosen.is_none() && pids.iter().any(|(_, ticks)| *ticks < app.named) {
                let its = Trail::of(ended.clone()).started(&*shared.procs);
                pids.retain(|(pid, ticks)| *ticks >= app.named || its.contains(pid));
            }
            launcher = steam_pids(&*shared.procs, &rules.find_launcher_left_by(app_id, ended, &*shared.procs));
            // The game is still to come, if it is not among these.
            since = app.named;
            rules.since = since;
        }
        if pids.is_empty() && launcher.is_empty() {
            return false;
        }
        let in_launcher = pids.is_empty();
        let hand_on = rules.map(|h| SavedHandOn {
            launcher: if in_launcher { launcher } else { Vec::new() },
            gone_ms: in_launcher.then(monotonic_ms),
            since,
            ..SavedHandOn::of(&h, &pids)
        });
        let tracked = Tracked::Steam { app_id: app_id.to_string(), hand_on, pids, opened_steam: false, after_script: None };
        self.start_outside(game, since, tracked, on_adopt);
        true
    }

    fn start_outside(&self, game: &AdoptedGame, since: u64, tracked: Tracked, on_adopt: &mut dyn FnMut(&AdoptedGame)) -> bool {
        let shared = &self.shared;
        let Some(boot_id) = shared.procs.boot_id() else { return false };
        let mut cp = Checkpointer::default();
        if let Err(e) = cp.begin(&shared.paths, &game.app_name) {
            log::warn!("reading the playtime of {}: {e:#}", game.app_name);
        }
        let started_at = Utc::now();
        let entry = RunningEntry {
            app_name: game.app_name.clone(),
            runner: game.runner.clone(),
            title: game.title.clone(),
            boot_id,
            started_at: iso(started_at),
            mono_start_ms: monotonic_ms(),
            base_total: cp.base_total(),
            base_away: cp.base_away(),
            left_at: cp.left_at(),
            away_ms: 0,
            written: false,
            since_ticks: since,
            live_fps: None,
            outside: true,
            tracked,
        };
        self.pick_up(entry, true, on_adopt)
    }

    /// Goes on with the session `entry` describes.
    fn pick_up(&self, entry: RunningEntry, new: bool, on_adopt: &mut dyn FnMut(&AdoptedGame)) -> bool {
        let shared = self.shared.clone();
        let app_name = entry.app_name.clone();
        let control = Arc::new(adopted_control(&entry, &*shared.procs, shared.cfg.focus));
        match shared.sessions.lock().unwrap().entry(app_name.clone()) {
            Entry::Occupied(_) => return false,
            Entry::Vacant(slot) => slot.insert(control.clone()),
        };
        // Check again after reserving the slot. If a switch changed during a long scan,
        // either we see it here or end_outside sees our session.
        if new && !detected::enabled(&shared.paths, &entry) {
            shared.sessions.lock().unwrap().remove(&app_name);
            return false;
        }
        // Start the follower before reporting success. It only begins once the game is registered.
        let (tx, rx) = std::sync::mpsc::channel();
        let (watch, session) = (shared.clone(), control.clone());
        let spawned = std::thread::Builder::new().name(format!("adopted-{app_name}")).spawn(move || {
            if let Ok(entry) = rx.recv() {
                run_adopted(watch, entry, session);
            }
        });
        if let Err(e) = spawned {
            shared.sessions.lock().unwrap().remove(&app_name);
            log::error!("following {app_name} again: {e}");
            return false;
        }
        // A launch from Play may have won the slot. Never overwrite its running.json entry.
        if new {
            let _ = crate::record::mark_started(&shared.paths, &app_name, control.started_at().unwrap());
            save(&shared.paths, &entry);
            log::info!("{} was started outside Heronite: following it", entry.title);
        }
        on_adopt(&AdoptedGame {
            app_name: app_name.clone(),
            runner: entry.runner.clone(),
            title: entry.title.clone(),
            outside: entry.outside,
        });
        shared.send(LaunchEvent::Running { app_name: app_name.clone(), pid: control.pid.load(Ordering::SeqCst) });
        tx.send(entry).is_ok()
    }
}

fn gpu_exe_of(entry: &RunningEntry) -> Option<String> {
    match &entry.tracked {
        Tracked::Process { gpu_exe, .. } => gpu_exe.clone(),
        Tracked::Detected { .. } | Tracked::Steam { .. } => None,
    }
}

fn adopted_control(entry: &RunningEntry, procs: &dyn Procs, focus: crate::focus::FocusConfig) -> Control {
    let started_at = DateTime::parse_from_rfc3339(&entry.started_at).map(|d| d.with_timezone(&Utc)).unwrap_or_else(|_| Utc::now());
    let played = Duration::from_millis(monotonic_ms().saturating_sub(entry.mono_start_ms));
    let t0 = Instant::now().checked_sub(played).unwrap_or_else(Instant::now);
    let (pid, stop, steam_pids, steam_app, gone_ms) = match &entry.tracked {
        Tracked::Detected { pids, .. } => {
            let pid = alive(procs, pids).first().map(|(pid, _)| *pid).unwrap_or_default();
            (pid, StopSpec::default(), BTreeSet::new(), None, None)
        }
        Tracked::Process { pid, stop, gone_ms, .. } => (*pid, stop.clone(), BTreeSet::new(), None, *gone_ms),
        Tracked::Steam { pids, app_id, hand_on, .. } => {
            let launcher = hand_on.iter().flat_map(|h| &h.launcher);
            let all: Vec<(u32, u64)> = pids.iter().chain(launcher).copied().collect();
            let set: BTreeSet<u32> = alive(procs, &all).into_iter().map(|(p, _)| p).collect();
            let gone_ms = hand_on.as_ref().and_then(|h| h.gone_ms);
            (set.iter().next().copied().unwrap_or(0), StopSpec::default(), set, Some(app_id.clone()), gone_ms)
        }
    };
    let gone_since = gone_ms.and_then(|ms| Instant::now().checked_sub(Duration::from_millis(monotonic_ms().saturating_sub(ms))));
    // The time the app was closed counts as play: nothing watched the focus.
    let mut away = crate::focus::AwayClock::resume(focus.grace, Duration::from_millis(entry.away_ms));
    away.set_gone(gone_since);
    Control {
        abort: AtomicBool::new(false),
        kill: AtomicBool::new(false),
        record: AtomicBool::new(true),
        steam: steam_app.is_some(),
        outside: entry.outside,
        steam_app,
        pid: AtomicU32::new(pid),
        stop,
        steam_pids: Arc::new(Mutex::new(steam_pids)),
        found_pids: Mutex::new(BTreeSet::new()),
        title: entry.title.clone(),
        runner: entry.runner.clone(),
        clock: OnceLock::from((started_at, t0)),
        away: Mutex::new(away),
        ended: Default::default(),
        since_ticks: entry.since_ticks,
        playing: AtomicBool::new(true),
        finishing: AtomicBool::new(false),
        ran: AtomicBool::new(gone_ms.is_none()),
        ledger: Mutex::new(Ledger {
            cp: Checkpointer::resume(entry.base_total, entry.base_away, entry.left_at, entry.written).outside(entry.outside),
            finished: false,
        }),
        wake: Default::default(),
        running: Mutex::new(Some(entry.clone())),
        live_fps: Mutex::new(entry.live_fps.clone().map(crate::live_fps::LiveFps::current)),
    }
}

fn run_adopted(shared: Arc<Shared>, entry: RunningEntry, control: Arc<Control>) {
    #[cfg(target_os = "linux")]
    let _profile = (!entry.outside).then(|| {
        heronite_input::Game::start(heronite_data::AppPaths::for_data(&shared.paths), format!("{}_{}", entry.runner, entry.app_name))
    });
    let _end = SessionEnd::new(shared.clone(), &entry.app_name, &entry.title, control.clone());
    spawn_checkpointer(shared.clone(), entry.app_name.clone(), control.clone());
    // `finish` only reads the names.
    let req = LaunchRequest {
        app_name: entry.app_name.clone(),
        runner: entry.runner.clone(),
        title: entry.title.clone(),
        plan: LaunchPlan::Unavailable(String::new()),
    };
    let (disabled_globally, verbose, _) = log_writer::launch_log_switches(&shared.paths, &entry.app_name);
    let path = LogPaths::for_data(&shared.paths).game(&entry.app_name, &entry.runner, GameLogType::Launch);
    // The game still writes to its log: it is appended to, never archived.
    let log = GameLog::continuing(path, disabled_globally || !verbose);
    log.info(if entry.outside {
        "Started outside Heronite; following the game"
    } else {
        "The app was restarted; following the game again"
    });
    spawn_focus_watch(shared.clone(), entry.app_name.clone(), control.clone(), log.clone());
    match &entry.tracked {
        Tracked::Detected { only_first, .. } => {
            detected::follow(&shared, &control, *only_first);
            finish(&shared, &log, &req, &control, control.stop_clock(), None);
        }
        Tracked::Process {
            pid,
            start_ticks,
            wait_after_exit,
            after_script,
            cloud_saves,
            keep_awake,
            hold_awake,
            gpu_exe,
            rules,
            found,
            ..
        } => {
            let services = shared.services.lock().unwrap().clone();
            let status = |n: Notice| {
                if n.warning {
                    log.warning(&n.log);
                } else {
                    log.info(&n.log);
                }
                shared.send(LaunchEvent::Status { app_name: entry.app_name.clone(), message: n.message, warning: n.warning })
            };
            let spec = PrepSpec { cloud_saves: cloud_saves.clone(), ..Default::default() };
            // Keep the title locked even if recovering the folder locks fails.
            let mut locks = Vec::new();
            let save_lock = matches!(entry.runner.as_str(), "gog" | "legendary").then(|| {
                locks.push(crate::cloud::game_lock(&shared.paths, &entry.runner, &entry.app_name)?);
                if let Some(saves) = spec.cloud_saves.as_ref().filter(|s| s.session.verified()) {
                    return saves.session.resume(&shared.paths, &entry.runner, &entry.app_name);
                }
                let active = services.cloud.as_ref().and_then(|cloud| cloud.local_scope(&entry.runner, &entry.app_name));
                locks.extend(crate::cloud::check_launch(&shared.paths, &entry.runner, &entry.app_name, false, active.as_ref())?);
                Ok(())
            });
            // The lock held for the previous run died with it.
            let mut awake = keep_awake
                .then(|| crate::keep_awake::command(&*services.probe, &entry.title, std::process::id()))
                .flatten()
                .and_then(|cmd| shared.spawner.spawn(&cmd, None).ok());
            let held = hold_awake.then(|| super::process::hold_awake(&log, &entry.title)).flatten();
            // The user's program is followed beside what the launch started, not after it.
            let mut aborted = rules.chosen().is_none() && follow_group(&shared, &control, *pid, *start_ticks, rules.only_started());
            let mut known = alive(&*shared.procs, found);
            if rules.chosen().is_some() {
                let chosen = rules.chosen_pids(&*shared.procs);
                known.retain(|(pid, _)| chosen.contains(pid));
            }
            if !aborted && !control.kill.load(Ordering::SeqCst) && (!known.is_empty() || rules.tell_the_game()) {
                // Another launcher's game is only followed when it was seen before.
                let group = rules.chosen().map(|_| (*pid, *start_ticks));
                let (asked, seen, first) = (!known.is_empty(), !found.is_empty(), Some((*pid, *start_ticks)));
                let wanted = Wanted { app_name: &entry.app_name, rules, asked, wait: Duration::ZERO, known, first, seen, group };
                aborted = reopened::follow(&shared, &control, &log, wanted) == Followed::Aborted;
            }
            control.finishing.store(true, Ordering::SeqCst);
            if let Some(h) = awake.as_mut() {
                h.terminate();
            }
            if let Some(held) = held {
                held.release();
            }
            if let Some(exe) = gpu_exe {
                super::process::put_back_gpu_preference(&shared, &*services.gpu_registry, &log, exe);
            }
            let stopped = control.kill.load(Ordering::SeqCst);
            if !aborted && !stopped {
                wait_for_the_prefix(&shared, &control, wait_after_exit.as_ref(), &log);
            }
            let elapsed = control.stop_clock();
            if !aborted {
                if let Some(script) = after_script {
                    run_script(&shared, &control, &*services.probe, script, &log, &status);
                }
                let cancelled = || control.abort.load(Ordering::SeqCst) || control.kill.load(Ordering::SeqCst);
                let prep = Prep {
                    paths: &shared.paths,
                    probe: &*services.probe,
                    net: &*services.net,
                    spawner: &*shared.spawner,
                    cloud: services.cloud.as_deref(),
                    cancel: &cancelled,
                    notify: &status,
                };
                if let Some(Err(err)) = save_lock {
                    status(Notice::warn(format!("Save lock: {err}"), err.to_string()));
                } else {
                    prep.after_exit(&entry.app_name, &spec);
                }
            }
            if !aborted {
                release_mods(&shared, &log, &entry.app_name, &entry.runner);
            }
            // Release both the resumed session and the fallback folder locks
            // before exposing the game to a new launch or manual sync.
            drop(spec);
            drop(locks);
            finish(&shared, &log, &req, &control, elapsed, None);
        }
        Tracked::Steam { app_id, opened_steam, after_script, hand_on, .. } => {
            let locator = shared.steam.clone();
            let mut launcher: BTreeSet<u32> = hand_on.iter().flat_map(|h| &h.launcher).map(|(p, _)| *p).collect();
            launcher.retain(|p| control.steam_pids.lock().unwrap().contains(p));
            let seeded: BTreeSet<u32> = control.steam_pids.lock().unwrap().difference(&launcher).copied().collect();
            let hand_on = hand_on
                .as_ref()
                .and_then(|saved| super::steam::hand_on(&shared, app_id, saved.companions.clone(), saved.since, &saved.tracking()))
                .map(|h| HandOn { launcher, gone_since: control.gone_since(), ..h });
            let outcome = crate::playtime_watch::follow_steam_session(
                app_id,
                &*shared.procs,
                &move || locator.log_files(),
                hand_on.as_ref(),
                &shared.cfg.steam,
                &control.abort,
                &control.wake,
                &control.steam_pids,
                seeded,
                control.times().0,
                &mut |tick| shared.steam_tick(&control, &tick, &log),
            );
            log.info("Steam game finished");
            let finished = outcome != crate::playtime_watch::SteamWaitOutcome::Aborted;
            let elapsed = control.stop_clock();
            // Heronite put no mods in place for a game it did not start.
            if finished && !entry.outside {
                release_mods(&shared, &log, &entry.app_name, &entry.runner);
            }
            if let Some(script) = after_script.as_ref().filter(|_| finished) {
                let probe = shared.services.lock().unwrap().probe.clone();
                let status = |n: Notice| {
                    if n.warning {
                        log.warning(&n.log);
                    } else {
                        log.info(&n.log);
                    }
                    shared.send(LaunchEvent::Status { app_name: entry.app_name.clone(), message: n.message, warning: n.warning })
                };
                run_script(&shared, &control, &*probe, script, &log, &status);
            }
            finish(&shared, &log, &req, &control, elapsed, None);
            if *opened_steam && finished {
                let probe = shared.services.lock().unwrap().probe.clone();
                super::steam::close_steam(&shared, &entry.title, shared.steam.uri_install(app_id, &*probe).as_deref());
            }
        }
    }
}

fn follow_group(shared: &Shared, control: &Control, pid: u32, start_ticks: u64, alone: bool) -> bool {
    let procs = &*shared.procs;
    let mut terminated_at: Option<Instant> = None;
    let mut left_looked = Instant::now();
    loop {
        if !group_running(procs, pid, start_ticks) || (alone && procs.start_ticks(pid).is_none()) {
            return false;
        }
        // Its first process is gone, and the rest of the group is no game.
        if procs.start_ticks(pid).is_none() && left_looked.elapsed() >= shared.cfg.handoff.left_look {
            left_looked = Instant::now();
            if reopened::only_bystanders_left(procs, pid) {
                return false;
            }
        }
        if control.abort.load(Ordering::SeqCst) {
            return true;
        }
        if control.kill.load(Ordering::SeqCst) {
            // The same as a spawned game's handle: the tree, then the group.
            let sig = match terminated_at {
                None => {
                    terminated_at = Some(Instant::now());
                    Some(Sig::Term)
                }
                Some(t) if t.elapsed() > shared.cfg.kill_grace => {
                    if t.elapsed() > shared.cfg.kill_grace + Duration::from_secs(2) {
                        return false;
                    }
                    Some(Sig::Kill)
                }
                _ => None,
            };
            if let Some(sig) = sig {
                signal_tree(procs, pid, sig);
                procs.signal_group(pid, sig);
            }
        }
        let kill_pending = terminated_at.is_none();
        if kill_pending {
            control.follow_mangohud_config();
        }
        control.wake.wait_while(shared.cfg.poll_interval, || {
            !control.abort.load(Ordering::SeqCst) && !(kill_pending && control.kill.load(Ordering::SeqCst))
        });
    }
}
