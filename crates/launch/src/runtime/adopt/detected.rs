//! Sessions found by the optional process scan. A subsequent scan can find a second process
//! of the same game. Never follow the caller's process group (it could be a terminal or a store).

use std::sync::atomic::Ordering;
use std::time::Instant;

use heronite_data::{game_actions, DataPaths};

use super::{alive, refresh, reopened, AdoptedGame, Control, Launcher, RunningEntry, Shared, Sig, Tracked, KEY_OUTSIDE_GAMES};
use crate::outside::{Detected, ProgramWatch, KEY_OUTSIDE_PROGRAMS};
use crate::settings::GlobalSettings;

pub(super) fn enabled(paths: &DataPaths, entry: &RunningEntry) -> bool {
    let settings = GlobalSettings::load(paths);
    settings.flag(KEY_OUTSIDE_GAMES)
        && (!matches!(entry.tracked, Tracked::Detected { .. }) || settings.flag(KEY_OUTSIDE_PROGRAMS))
        && !game_actions::tracking_of(paths, &format!("{}_{}", entry.runner, entry.app_name)).ignore_outside
}

impl Launcher {
    /// Looks for installed games started without Heronite. Call on the watch thread, after
    /// following Steam's log so the Steam session takes precedence.
    pub fn look_for_programs(&self, watch: &mut ProgramWatch, on_adopt: &mut dyn FnMut(&AdoptedGame)) {
        for game in watch.look(&self.shared.paths, &self.shared.steam) {
            if !self.take_programs(watch, &game, on_adopt) {
                watch.retry(&game.pids);
            }
        }
    }

    /// False if a previous session is still finishing, or a new session couldn't be reserved.
    fn take_programs(&self, watch: &mut ProgramWatch, detected: &Detected, on_adopt: &mut dyn FnMut(&AdoptedGame)) -> bool {
        let Detected { game, rom, pids, previous, only_first } = detected;
        let shared = &self.shared;
        let procs = &*shared.procs;
        let others = reopened::OtherGames::of(&shared.sessions, &game.app_name);
        let mut pids = alive(procs, pids);
        // Only a live session owns its processes. A store left open on Windows can still be in
        // the job Heronite created for a game that ended hours ago.
        pids.retain(|id| {
            if others.have(id.0, procs) {
                watch.retry(&[*id]);
                return false;
            }
            true
        });
        #[cfg(target_os = "linux")]
        {
            // Some launchers detach from our process group, but retain our session mark.
            let sessions: Vec<_> = shared
                .sessions
                .lock()
                .unwrap()
                .iter()
                .filter(|(name, c)| !c.outside && *name != &game.app_name)
                .map(|(_, c)| c.clone())
                .collect();
            let marks: Vec<_> = sessions
                .iter()
                .filter_map(|c| {
                    let running = c.running.lock().unwrap();
                    let Tracked::Process { rules, .. } = &running.as_ref()?.tracked else { return None };
                    rules.session().map(str::to_owned)
                })
                .collect();
            if !marks.is_empty() {
                pids.retain(|id| {
                    if procs.env_var(id.0, reopened::SESSION_VAR).is_some_and(|mark| marks.contains(&mark)) {
                        watch.retry(&[*id]);
                        return false;
                    }
                    true
                });
            }
        }
        if pids.is_empty() {
            return true;
        }
        let current = shared.sessions.lock().unwrap().get(&game.app_name).cloned();
        if let Some(control) = current {
            let mut running = control.running.lock().unwrap();
            if control.stopped() || control.finishing.load(Ordering::SeqCst) {
                return false;
            }
            let Some(Tracked::Detected { pids: known, only_first: false, .. }) = running.as_mut().map(|e| &mut e.tracked) else {
                return true;
            };
            known.extend(pids);
            known.sort_unstable();
            known.dedup();
            drop(running);
            control.wake.notify();
            return true;
        }
        // A renderer spawned by a game the user force-cleared isn't a new launch.
        if !previous.is_empty() {
            let children = super::Trail::of(previous.iter().copied()).started(procs);
            pids.retain(|(pid, _)| !children.contains(pid));
        }
        pids.sort_by_key(|&(pid, ticks)| (ticks, pid));
        let Some(&(_, since)) = pids.first() else { return true };
        if *only_first {
            pids.truncate(1);
        }
        self.start_outside(game, since, Tracked::Detected { pids, only_first: *only_first, rom: rom.clone() }, on_adopt)
    }

    /// The ROM actually passed to the emulator, which may differ from the one selected in Play.
    pub fn detected_rom(&self, app_name: &str) -> Option<String> {
        let control = self.shared.sessions.lock().unwrap().get(app_name)?.clone();
        let entry = control.running.lock().unwrap();
        match &entry.as_ref()?.tracked {
            Tracked::Detected { rom, .. } => rom.clone(),
            _ => None,
        }
    }

    /// A global switch or a game's opt-out changed. Finish only the affected external sessions,
    /// keeping their time so far and leaving every program running.
    pub fn end_outside(&self, app_name: Option<&str>, programs_only: bool) {
        for (app, control) in self.shared.sessions.lock().unwrap().iter() {
            if control.outside && (!programs_only || !control.steam) && app_name.is_none_or(|name| app == name) {
                control.set_abort();
            }
        }
    }
}

pub(super) fn follow(shared: &Shared, control: &Control, only_first: bool) {
    let procs = &*shared.procs;
    let mut stopping: Option<Instant> = None;
    while !control.abort.load(Ordering::SeqCst) {
        let mut running = control.running.lock().unwrap();
        let Some(Tracked::Detected { pids, .. }) = running.as_mut().map(|e| &mut e.tracked) else { break };
        *pids = alive(procs, pids);
        let current: Vec<_> = pids.iter().map(|&(pid, _)| pid).collect();
        if current.is_empty() && (only_first || control.gone_since().is_some_and(|gone| gone.elapsed() >= shared.cfg.handoff.client_gone)) {
            // Publish this under the same lock that admits a newly found process.
            control.finishing.store(true, Ordering::SeqCst);
            break;
        }
        let stopping_pids = control.kill.load(Ordering::SeqCst).then(|| pids.clone());
        drop(running);
        if let Some(stopping_pids) = stopping_pids {
            if current.is_empty() {
                break;
            }
            let sig = match stopping {
                None => {
                    stopping = Some(Instant::now());
                    Some(Sig::Term)
                }
                Some(t) if t.elapsed() >= shared.cfg.kill_grace => Some(Sig::Kill),
                _ => None,
            };
            if let Some(sig) = sig {
                for (pid, ticks) in stopping_pids {
                    if procs.start_ticks(pid) == Some(ticks) {
                        procs.signal(pid, sig);
                    }
                }
                if sig == Sig::Kill {
                    break;
                }
            }
        } else {
            if let Some(&first) = current.first() {
                control.pid.store(first, Ordering::SeqCst);
                control.away_clock().set_gone(None);
            } else {
                let gone = control.gone_since().unwrap_or_else(Instant::now);
                control.away_clock().set_gone(Some(gone));
            }
            if control.set_found_pids(&current) {
                refresh(shared, control, &control.ledger.lock().unwrap());
            }
        }
        control.wake.wait_while(shared.cfg.poll_interval, || {
            !control.abort.load(Ordering::SeqCst) && (stopping.is_some() || !control.kill.load(Ordering::SeqCst))
        });
    }
    control.finishing.store(true, Ordering::SeqCst);
}
