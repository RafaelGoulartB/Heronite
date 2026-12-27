//! A game that goes on once the processes Heronite started are gone: its launcher started it apart
//! and closed, its store's client started it again, or another launcher was asked for it
//! ([`crate::plan::Handoff`]).

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::state::{Control, Shared};
use crate::bystanders::{chosen_pids, is_bystander, is_one_of, stays_after_a_game};
use crate::log_writer::GameLog;
use crate::plan::ProcessPlan;
use crate::procs::{signal_tree, Procs, Sig};
use crate::trail::Trail;
use heronite_data::game_actions::TrackBy;

/// Marks everything a launch starts, whatever group or session it moves to (Linux, where the
/// environment of a process can be read).
pub const SESSION_VAR: &str = "HERONITE_SESSION";

/// While the game runs, how often other processes of it are looked for.
const LOOK_AGAIN: Duration = Duration::from_secs(5);

/// A value of [`SESSION_VAR`] of its own for each launch.
pub(super) fn session_mark(since: u64) -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    format!("{}-{since}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed))
}

/// How the game's processes are told from the others.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct Rules {
    /// Where the game another launcher was asked for runs: whatever is there is the game.
    #[serde(skip_serializing_if = "Option::is_none")]
    asked_prefix: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    asked_folder: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    asked_package: Option<String>,
    /// The game's own folder ([`ProcessPlan::game_folder`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    folder: Option<String>,
    /// The program or folder the user chose: that alone is the game.
    #[serde(skip_serializing_if = "Option::is_none")]
    chosen: Option<String>,
    /// The user's choice too: the first process alone is the game.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    only_started: bool,
    /// The launch's [`SESSION_VAR`].
    #[serde(skip_serializing_if = "Option::is_none")]
    session: Option<String>,
    /// File names (lowercase) of the programs Heronite runs alongside the game.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    companions: Vec<String>,
    /// A program of the folder older than this ([`Procs::start_ticks`]) was open before the game.
    since: u64,
}

impl Rules {
    pub(super) fn new(plan: &ProcessPlan, session: Option<String>, since: u64) -> Self {
        let companions = plan.companions.iter().filter_map(|c| c.file_name()).collect();
        if plan.tracking.by == TrackBy::Started {
            return Self { only_started: true, ..Default::default() };
        }
        if let Some(chosen) = plan.tracking.chosen() {
            return Self { chosen: Some(chosen.to_string()), companions, ..Default::default() };
        }
        // The sandbox ends with everything it runs.
        if plan.sandboxed {
            return Self::default();
        }
        // An Epic game's folder is its own: Heronite starts it, not a launcher asked for it.
        let asked = plan.handoff.as_ref().filter(|_| !plan.ask_legendary);
        Self {
            asked_prefix: asked.and_then(|h| h.prefix.clone()),
            asked_folder: asked.and_then(|h| h.folder.clone()),
            asked_package: asked.and_then(|h| h.package.clone()),
            folder: plan.game_folder.clone(),
            session,
            companions,
            since,
            ..Default::default()
        }
    }

    /// Whether the game can be told from other programs without another launcher asked for it.
    pub(super) fn tell_the_game(&self) -> bool {
        self.folder.is_some() || self.session.is_some() || self.chosen.is_some()
    }

    #[cfg(target_os = "linux")]
    pub(super) fn session(&self) -> Option<&str> {
        self.session.as_deref()
    }

    pub(super) fn only_started(&self) -> bool {
        self.only_started
    }

    /// Whether the user said what the game is: nothing else is waited for.
    pub(super) fn by_user(&self) -> bool {
        self.only_started || self.chosen.is_some()
    }

    /// What runs of the program or folder the user chose.
    pub(super) fn chosen_pids(&self, procs: &dyn Procs) -> Vec<u32> {
        self.chosen().map(|target| chosen_pids(procs, std::path::Path::new(target), &self.companions)).unwrap_or_default()
    }

    /// The program or folder the user chose.
    pub(super) fn chosen(&self) -> Option<&str> {
        self.chosen.as_deref()
    }

    /// `after`: the game was played, and only what goes on with these processes of it is the game
    /// again, among those told by its folder alone.
    fn look(&self, shared: &Shared, app_name: &str, asked: bool, after: Option<(&Trail, Option<Instant>)>) -> Vec<u32> {
        let procs = &*shared.procs;
        if self.chosen.is_some() {
            let others = OtherGames::of(&shared.sessions, app_name);
            let mut pids = self.chosen_pids(procs);
            pids.retain(|pid| !others.have(*pid, procs));
            return pids;
        }
        let mut own = self.folder.as_deref().map(|f| procs.game_pids(None, Some(f))).unwrap_or_default();
        if let Some((trail, gone_since)) = after {
            own = trail.going_on(own, gone_since, procs);
        }
        own.extend(self.session.as_deref().map(|mark| procs.session_pids(SESSION_VAR, mark)).unwrap_or_default());
        own.retain(|pid| procs.start_ticks(*pid).is_some_and(|t| t >= self.since));
        // It may have run before it was asked for: its age says nothing.
        if asked && (self.asked_prefix.is_some() || self.asked_folder.is_some()) {
            own.extend(procs.game_pids(self.asked_prefix.as_deref(), self.asked_folder.as_deref()));
        }
        own.retain(|pid| !stays_after_a_game(procs, *pid));
        if let Some(family) = self.asked_package.as_deref().filter(|_| asked) {
            own.extend(procs.package_pids(family));
        }
        if !own.is_empty() {
            let others = OtherGames::of(&shared.sessions, app_name);
            own.retain(|pid| self.may_be_the_game(*pid, procs, &others));
        }
        own.sort_unstable();
        own.dedup();
        own
    }

    fn may_be_the_game(&self, pid: u32, procs: &dyn Procs, others: &OtherGames) -> bool {
        !others.have(pid, procs) && !is_one_of(procs, pid, &self.companions) && !is_bystander(procs, pid)
    }
}

pub(super) type Sessions = std::sync::Mutex<std::collections::HashMap<String, std::sync::Arc<Control>>>;

/// The processes of the other games that run.
pub(super) struct OtherGames(BTreeSet<u32>);

impl OtherGames {
    pub(super) fn of(sessions: &Sessions, app_name: &str) -> Self {
        Self::but(sessions, |name, _| name == app_name)
    }

    /// Of every session but those `ours` tells.
    pub(super) fn but(sessions: &Sessions, ours: impl Fn(&str, &Control) -> bool) -> Self {
        let sessions = sessions.lock().unwrap();
        let others = sessions.iter().filter(|(name, control)| !ours(name, control));
        Self(others.flat_map(|(_, c)| c.known_pids().into_iter().chain([c.pid.load(Ordering::SeqCst)])).filter(|p| *p > 1).collect())
    }

    pub(super) fn have(&self, pid: u32, procs: &dyn Procs) -> bool {
        self.0.contains(&pid) || procs.pgid(pid).is_some_and(|leader| self.0.contains(&leader))
    }
}

/// Whether what is left of the group `leader` started is no game: a store's client it opened, a
/// browser, a crash reporter.
pub(super) fn only_bystanders_left(procs: &dyn Procs, leader: u32) -> bool {
    let left = procs.group_pids(leader);
    !left.is_empty() && left.iter().all(|pid| is_bystander(procs, *pid))
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Followed {
    /// Tracking was aborted meanwhile.
    Aborted,
    /// The game ran and is gone, or a stop ended it.
    Ended,
    /// The game never showed up: given up, or stopped, after this long.
    Unseen(Duration),
}

/// The game's processes found so far.
#[derive(Default)]
struct Running {
    list: Vec<(u32, u64)>,
    /// Those that ended too.
    trail: Trail,
    last_look: Option<Instant>,
}

impl Running {
    /// Forgets those that ended and, now and then, looks for others.
    fn refresh(&mut self, shared: &Shared, control: &Control, rules: &Rules, (app_name, asked): (&str, bool)) {
        let procs = &*shared.procs;
        self.list.retain(|(pid, ticks)| procs.is_alive(*pid) && procs.start_ticks(*pid) == Some(*ticks));
        if self.list.is_empty() || self.last_look.is_none_or(|t| t.elapsed() >= LOOK_AGAIN) {
            self.last_look = Some(Instant::now());
            let gone_since = self.list.is_empty().then(|| control.gone_since().unwrap_or_else(Instant::now));
            let after = tells_others(shared, control, !self.list.is_empty()).then_some((&self.trail, gone_since));
            for pid in rules.look(shared, app_name, asked, after) {
                if let Some(ticks) = procs.start_ticks(pid).filter(|t| !self.list.contains(&(pid, *t))) {
                    self.list.push((pid, ticks));
                    self.trail.add(pid, ticks);
                }
            }
        }
    }

    fn pids(&self) -> Vec<u32> {
        self.list.iter().map(|(pid, _)| *pid).collect()
    }

    /// The game runs: its time counts, and its process is the session's.
    fn show(&self, shared: &Shared, control: &Control, log: &GameLog, seen: &mut bool) {
        let Some((first, _)) = self.list.first() else { return };
        if !std::mem::replace(seen, true) {
            let name = shared.procs.comm(*first).unwrap_or_else(|| "a program".into());
            log.info(&format!("The game goes on as {name} (pid {first}); following it"));
        }
        control.away_clock().set_gone(None);
        let pid = control.pid.load(Ordering::SeqCst);
        if !self.list.iter().any(|(p, _)| *p == pid) {
            control.pid.store(*first, Ordering::SeqCst);
        }
    }
}

/// The program or folder the user chose, followed while what the launch started runs too: the
/// session is that program's, however long the launcher stays open.
pub(super) struct Chosen<'a> {
    app_name: &'a str,
    rules: &'a Rules,
    running: Running,
    pub(super) seen: bool,
}

impl<'a> Chosen<'a> {
    /// `None` when the user chose none.
    pub(super) fn new(app_name: &'a str, rules: &'a Rules) -> Option<Self> {
        rules.chosen.as_ref()?;
        Some(Self { app_name, rules, running: Running::default(), seen: false })
    }

    /// Looks at it; true once it ran and is gone.
    pub(super) fn poll(&mut self, shared: &Shared, control: &Control, log: &GameLog) -> bool {
        self.running.refresh(shared, control, self.rules, (self.app_name, false));
        let mut changed = control.set_found_pids(&self.running.pids());
        let mut over = false;
        if self.running.list.is_empty() {
            let gone_since = control.gone_since().unwrap_or_else(Instant::now);
            // Written down too: the wait is not play time for the next run of the app either.
            changed |= control.away_clock().set_gone(Some(gone_since));
            over = self.seen && gone_since.elapsed() >= shared.cfg.handoff.gone;
        } else {
            self.running.show(shared, control, log, &mut self.seen);
        }
        if changed {
            super::adopt::refresh(shared, control, &control.ledger.lock().unwrap());
        }
        over
    }

    pub(super) fn into_known(self) -> Vec<(u32, u64)> {
        self.running.list
    }
}

/// What to follow: the game may take `wait` to show up; `known` runs already (a session picked up
/// again).
pub(super) struct Wanted<'a> {
    pub(super) app_name: &'a str,
    pub(super) rules: &'a Rules,
    /// Another launcher took the request for the game.
    pub(super) asked: bool,
    pub(super) wait: Duration,
    pub(super) known: Vec<(u32, u64)>,
    /// The process Heronite started, which ended.
    pub(super) first: Option<(u32, u64)>,
    /// The game ran before.
    pub(super) seen: bool,
    /// What the launch started, when it still runs: the wait only begins after it.
    pub(super) group: Option<(u32, u64)>,
}

/// A game still starts its programs for this long.
const STARTING: Duration = Duration::from_secs(30);

/// Whether a program of the game's folder has to go on with the game ([`Trail`]) to be it: once what
/// ran so far ran for longer than a launcher does, or, while it still runs, once it started.
pub(super) fn tells_others(shared: &Shared, control: &Control, runs: bool) -> bool {
    let (ran, away) = control.times();
    let launcher = shared.cfg.steam.pre_launcher;
    ran.saturating_sub(away) >= if runs { launcher.min(STARTING) } else { launcher }
}

/// Follows the game until it is gone. The time without it is not play time: the session's clock
/// stands still.
pub(super) fn follow(shared: &Shared, control: &Control, log: &GameLog, wanted: Wanted) -> Followed {
    let Wanted { app_name, rules, asked, wait, known, first, seen, group } = wanted;
    let procs = &*shared.procs;
    let started = Instant::now();
    let mut waiting_since = started;
    let mut seen = seen || !known.is_empty();
    let mut running = Running { trail: Trail::of(known.iter().copied().chain(first)), list: known, last_look: None };
    let mut terminated_at: Option<Instant> = None;
    loop {
        if control.abort.load(Ordering::SeqCst) {
            return Followed::Aborted;
        }
        running.refresh(shared, control, rules, (app_name, asked));
        let group = group.filter(|(pid, ticks)| super::adopt::group_running(procs, *pid, *ticks)).map(|(pid, _)| pid);
        let pids = running.pids();
        let changed = control.set_found_pids(&pids);
        if control.kill.load(Ordering::SeqCst) {
            let sig = match terminated_at {
                None => {
                    terminated_at = Some(Instant::now());
                    Some(Sig::Term)
                }
                Some(t) if t.elapsed() > shared.cfg.kill_grace => Some(Sig::Kill),
                _ => None,
            };
            if let Some(sig) = sig {
                pids.iter().for_each(|pid| procs.signal(*pid, sig));
                if let Some(group) = group {
                    signal_tree(procs, group, sig);
                    procs.signal_group(group, sig);
                }
            }
            if (pids.is_empty() && group.is_none()) || sig == Some(Sig::Kill) {
                return if seen { Followed::Ended } else { Followed::Unseen(waiting_since.elapsed()) };
            }
        } else if !pids.is_empty() {
            running.show(shared, control, log, &mut seen);
        } else {
            let limit = if seen { shared.cfg.handoff.gone } else { wait };
            if limit.is_zero() && group.is_none() {
                return Followed::Unseen(Duration::ZERO);
            }
            let gone_since = control.gone_since().unwrap_or_else(Instant::now);
            control.away_clock().set_gone(Some(gone_since));
            if group.is_some() {
                waiting_since = Instant::now();
            }
            if seen && gone_since.elapsed() >= limit {
                return Followed::Ended;
            }
            if !seen && group.is_none() && waiting_since.elapsed() >= limit {
                return Followed::Unseen(waiting_since.elapsed());
            }
        }
        if changed {
            super::adopt::refresh(shared, control, &control.ledger.lock().unwrap());
        }
        let kill_pending = terminated_at.is_none();
        control.wake.wait_while(shared.cfg.poll_interval, || {
            !control.abort.load(Ordering::SeqCst) && !(kill_pending && control.kill.load(Ordering::SeqCst))
        });
    }
}
