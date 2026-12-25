//! Tells a program that goes on with a game (started by it, or as it closed to start again) from one
//! the user opened beside it from the same folder, such as a mod editor.

use std::collections::{BTreeSet, HashMap};
use std::time::{Duration, Instant};

use crate::procs::{ticks_age, Procs};

/// A game that starts itself again overlaps with its new process at most this long.
const OVERLAP: Duration = Duration::from_secs(10);

/// The game's processes seen so far, those that ended too, each with when it started
/// ([`Procs::start_ticks`]).
#[derive(Debug, Clone, Default)]
pub(crate) struct Trail(HashMap<u32, u64>);

impl Trail {
    pub(crate) fn of(processes: impl IntoIterator<Item = (u32, u64)>) -> Self {
        Self(processes.into_iter().collect())
    }

    pub(crate) fn add(&mut self, pid: u32, ticks: u64) {
        self.0.insert(pid, ticks);
    }

    pub(crate) fn has(&self, pid: u32, ticks: u64) -> bool {
        self.0.get(&pid) == Some(&ticks)
    }

    pub(crate) fn without(&self, pids: &BTreeSet<u32>) -> Self {
        Self(self.0.iter().filter(|(pid, _)| !pids.contains(pid)).map(|(pid, ticks)| (*pid, *ticks)).collect())
    }

    /// Those of `pids` that go on with the game: its own, what they started, and what started about
    /// when the last of them ended (`gone_since`; while one runs, or when nobody saw it, nothing did).
    pub(crate) fn going_on(&self, pids: Vec<u32>, gone_since: Option<Instant>, procs: &dyn Procs) -> Vec<u32> {
        // Every process is looked through only when one of these is new.
        let mut started: Option<BTreeSet<u32>> = None;
        let as_it_ended = |ticks: u64| gone_since.is_some_and(|gone| ticks_age(ticks).saturating_sub(gone.elapsed()) <= OVERLAP);
        let mut goes_on = |pid: &u32| {
            let Some(ticks) = procs.start_ticks(*pid) else { return false };
            self.has(*pid, ticks) || as_it_ended(ticks) || started.get_or_insert_with(|| self.started(procs)).contains(pid)
        };
        pids.into_iter().filter(|pid| goes_on(pid)).collect()
    }

    /// Everything the game's processes started that runs, however far down.
    pub(crate) fn started(&self, procs: &dyn Procs) -> BTreeSet<u32> {
        let parents: Vec<(u32, u32, u64)> =
            procs.parents().into_iter().filter_map(|(pid, parent)| Some((pid, parent, procs.start_ticks(pid)?))).collect();
        let mut known = self.0.clone();
        let mut started = BTreeSet::new();
        loop {
            let mut more = false;
            for (pid, parent, ticks) in &parents {
                let ours = known.get(parent).is_some_and(|born| started_by(*ticks, *born, procs.start_ticks(*parent)));
                if ours && started.insert(*pid) {
                    known.insert(*pid, *ticks);
                    more = true;
                }
            }
            if !more {
                return started;
            }
        }
    }
}

/// Whether a process that started at `ticks` is a child of the one that started at `born`, by its
/// parent's id. Windows reuses the ids of processes that ended and leaves them in their children:
/// a child older than `born` is of an earlier process, one no older than `now`, when the process
/// that has the id now started, is of that one.
pub(crate) fn started_by(ticks: u64, born: u64, now: Option<u64>) -> bool {
    ticks >= born && now.is_none_or(|now| now == born || ticks < now)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::procs::{boot_ticks_now, FakeProcs};

    #[test]
    fn what_the_game_started_or_became_goes_on_and_what_the_user_opened_does_not() {
        let procs = FakeProcs::new();
        // The game (10) ended; its launcher (11) runs and started the game anew (12).
        procs.start(11, "launcher.exe", Some(10));
        procs.start(12, "game.exe", Some(11));
        procs.start(13, "editor.exe", None);
        // The game's new process, started as it closed.
        procs.start(14, "game.exe", None);
        procs.set_start_ticks(14, boot_ticks_now());
        let trail = Trail::of([(10, 0)]);
        assert_eq!(trail.going_on(vec![11, 12, 13, 14], Some(Instant::now()), &procs), [11, 12, 14]);
        assert_eq!(trail.going_on(vec![11, 12, 13, 14], None, &procs), [11, 12]);
        let looks = procs.scans();
        assert_eq!(Trail::of([(12, 0)]).going_on(vec![12], None, &procs), [12]);
        assert_eq!(procs.scans(), looks, "nothing is looked through for what is known");
    }
}
