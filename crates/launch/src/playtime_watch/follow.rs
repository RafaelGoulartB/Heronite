//! A Steam game that was seen running, followed until it ends. On Windows a launcher of the game's
//! own may hand it on after the process Steam named is gone (see [`HandOn`]).

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::own_launcher::OwnLauncher;
use super::{LogTail, SteamWaitConfig, SteamWaitOutcome, SteamWatch};
use crate::bystanders::{is_bystander, is_one_of};
use crate::procs::Procs;
use crate::wake::Wake;

/// How the game is found again once every process Steam named is gone. Linux needs none of it:
/// there Steam names its `reaper`, which lasts as long as everything the game starts.
#[derive(Debug, Clone, Default)]
pub struct HandOn {
    /// The game's install folder: a program running from it is the game.
    pub folder: Option<PathBuf>,
    /// File names (lowercase) of the programs Heronite runs alongside the game: never the game.
    pub companions: Vec<String>,
    /// A program older than this ([`Procs::start_ticks`]) was open before the game: never the game
    /// (a mod tool in its folder). The first process Steam names raises it.
    pub since: u64,
    /// What was open of the game's own launcher when the app closed, in a session picked up again.
    pub launcher: BTreeSet<u32>,
    /// Since when that session waits for the game, if it did when the app closed.
    pub gone_since: Option<Instant>,
    /// The program or folder the user chose: that alone is the game, on Linux too.
    pub chosen: Option<PathBuf>,
    /// The processes of the other games that run, where the user chose what is this one's.
    pub others: Others,
    /// The user's choice too: the first program Steam started, and nothing after it.
    pub only_first: bool,
}

/// Tells the processes of the other games that run.
#[derive(Clone, Default)]
pub struct Others(Option<Arc<IsAnothers>>);

type IsAnothers = dyn Fn(u32, &dyn Procs) -> bool + Send + Sync;

impl Others {
    pub fn new(is_anothers: impl Fn(u32, &dyn Procs) -> bool + Send + Sync + 'static) -> Self {
        Self(Some(Arc::new(is_anothers)))
    }

    fn have(&self, pid: u32, procs: &dyn Procs) -> bool {
        self.0.as_ref().is_some_and(|is_anothers| is_anothers(pid, procs))
    }
}

impl std::fmt::Debug for Others {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "Others({})", self.0.is_some())
    }
}

impl HandOn {
    fn is_foreign(&self, pid: u32, since: u64, procs: &dyn Procs) -> bool {
        procs.started_here(pid) || procs.start_ticks(pid).is_some_and(|t| t < since) || is_one_of(procs, pid, &self.companions)
    }

    /// The programs running from the game's folder that can be the game, started since `since`.
    pub fn find_game(&self, since: u64, procs: &dyn Procs) -> Vec<u32> {
        if let Some(chosen) = &self.chosen {
            let mut pids = crate::bystanders::chosen_pids(procs, chosen, &self.companions);
            pids.retain(|pid| !self.others.have(*pid, procs));
            return pids;
        }
        let Some(folder) = &self.folder else { return Vec::new() };
        let mut pids = procs.game_pids(None, Some(&folder.to_string_lossy()));
        pids.retain(|pid| !self.is_foreign(*pid, since, procs) && !is_bystander(procs, *pid));
        pids
    }

    /// The launcher the first process Steam named left open, when that one was gone before it could
    /// be followed ([`SteamWatch::missed`]).
    pub(super) fn find_launcher(&self, watch: &SteamWatch, procs: &dyn Procs) -> BTreeSet<u32> {
        self.left_by(watch, watch.missed.iter().map(|pid| (*pid, self.since)).collect(), procs)
    }

    /// The launcher that `ended`, processes of the game `app_id` with when each started, left open
    /// while the app was closed.
    pub(crate) fn find_launcher_left_by(&self, app_id: &str, ended: HashMap<u32, u64>, procs: &dyn Procs) -> BTreeSet<u32> {
        self.left_by(&SteamWatch::new(app_id, true), ended, procs)
    }

    fn left_by(&self, watch: &SteamWatch, ended: HashMap<u32, u64>, procs: &dyn Procs) -> BTreeSet<u32> {
        let mut launcher = OwnLauncher::default();
        launcher.follow_on(ended, procs, |pid| watch.ignorable(pid, procs) || self.is_foreign(pid, self.since, procs));
        launcher.pids()
    }
}

/// What a poll of a game that was seen running found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SteamTick {
    /// Since when none of the game's processes runs while its tracking waits for another one (its
    /// own launcher may be open): not play time.
    pub gone_since: Option<Instant>,
    /// What the tracking follows from now on, for the game's log.
    pub note: Option<String>,
    /// Other processes than at the last poll are followed, in a game that may be handed on.
    pub changed: bool,
    /// Steam started the game anew, with a process that started then ([`Procs::start_ticks`]).
    pub began_again: Option<u64>,
}

struct Hand<'a> {
    rules: &'a HandOn,
    launcher: OwnLauncher,
    run_since: Instant,
    /// A program of the game's folder is or was followed.
    handed_on: bool,
    /// The game itself ran: what it leaves open is not its launcher.
    played: bool,
    gone_since: Option<Instant>,
    /// Neither the game nor its launcher runs since then.
    idle_since: Option<Instant>,
    last_look: Option<Instant>,
    steam_named_it: bool,
}

impl<'a> Hand<'a> {
    fn new(rules: &'a HandOn, ran: Duration, procs: &dyn Procs) -> Self {
        let now = Instant::now();
        Self {
            rules,
            launcher: OwnLauncher::of(&rules.launcher, procs),
            run_since: now.checked_sub(ran).unwrap_or(now),
            handed_on: false,
            played: false,
            gone_since: rules.gone_since,
            idle_since: None,
            last_look: None,
            steam_named_it: false,
        }
    }

    fn running(&mut self, watch: &mut SteamWatch, cfg: &SteamWaitConfig) {
        if self.gone_since.take().is_some() {
            self.run_since = Instant::now();
        }
        self.idle_since = None;
        self.last_look = None;
        let launcher_like = if self.handed_on { cfg.helper } else { cfg.pre_launcher };
        if !self.played && self.run_since.elapsed() >= launcher_like {
            self.played = true;
            self.launcher = OwnLauncher::default();
            watch.take_born();
        }
    }

    /// Steam started the game anew before the session ended: its launcher may open again.
    fn begin_again(&mut self) {
        self.played = false;
        self.handed_on = false;
        self.steam_named_it = false;
        self.run_since = Instant::now();
    }

    /// Looks for the game while none of its processes is left; true once the session is over.
    fn look(&mut self, watch: &mut SteamWatch, procs: &dyn Procs, cfg: &SteamWaitConfig, note: &mut Option<String>) -> bool {
        let now = Instant::now();
        let gone_since = *self.gone_since.get_or_insert(now);
        let was_open = !self.launcher.is_closed();
        let open = self.launcher.still_open(procs);
        if was_open != open || self.last_look.is_none_or(|t| t.elapsed() >= cfg.resolve_interval) {
            self.last_look = Some(now);
            if self.find_game(watch, procs, cfg, note) {
                return false;
            }
            if !open && !self.played {
                self.find_launcher(watch, procs, note);
            }
        }
        let (client, other) = if self.played { (false, false) } else { watch.left_open(procs) };
        // For Steam the game also runs for as long as a crash reporter or a browser it opened.
        let steam_waits = !self.played && !other && procs.steam_running_app().is_some_and(|id| id.to_string() == watch.app_id);
        if steam_waits && self.launcher.is_closed() && !std::mem::replace(&mut self.steam_named_it, true) && note.is_none() {
            *note = Some("Steam still says the game runs: waiting for it".into());
        }
        if steam_waits || client || !self.launcher.is_closed() {
            self.idle_since = None;
            if gone_since.elapsed() >= cfg.launcher_wait {
                *note = Some(format!("The game did not start within {} s of its launcher", cfg.launcher_wait.as_secs()));
                return true;
            }
            return false;
        }
        if self.idle_since.get_or_insert(now).elapsed() < cfg.gone {
            return false;
        }
        // It may have started since the last look.
        !self.find_game(watch, procs, cfg, note)
    }

    fn find_game(&mut self, watch: &mut SteamWatch, procs: &dyn Procs, cfg: &SteamWaitConfig, note: &mut Option<String>) -> bool {
        let mut found = self.rules.find_game(watch.first.unwrap_or(self.rules.since), procs);
        // After the game itself, only what goes on with it: the user may have a mod editor open.
        if self.played {
            found = watch.trail.going_on(found, self.gone_since, procs);
        }
        let found = watch.adopt(&found, procs);
        if found.is_empty() {
            return false;
        }
        *note = Some(format!("Following {} from the game's folder: the process Steam started is gone", named(&found, procs)));
        self.handed_on = true;
        self.running(watch, cfg);
        true
    }

    fn find_launcher(&mut self, watch: &mut SteamWatch, procs: &dyn Procs, note: &mut Option<String>) {
        let since = watch.first.unwrap_or(self.rules.since);
        let ended = watch.take_born();
        let mut launcher = std::mem::take(&mut self.launcher);
        launcher.follow_on(ended, procs, |pid| watch.ignorable(pid, procs) || self.rules.is_foreign(pid, since, procs));
        if !launcher.is_closed() {
            let programs: Vec<u32> = launcher.pids().into_iter().collect();
            *note = Some(format!("{} is open, the game's own launcher: waiting for the game", named(&programs, procs)));
        }
        self.launcher = launcher;
    }
}

fn named(pids: &[u32], procs: &dyn Procs) -> String {
    let one = |pid: &u32| format!("{} (pid {pid})", procs.comm(*pid).unwrap_or_else(|| "a program".into()));
    pids.iter().map(one).collect::<Vec<_>>().join(", ")
}

/// Follows a Steam game seen running with `pids` until it exits, as
/// [`super::wait_for_steam_session`] does once the game started (a session picked up again after
/// the app restarted, `ran` after it began).
#[allow(clippy::too_many_arguments)]
pub fn follow_steam_session(
    app_id: &str,
    procs: &dyn Procs,
    log_files: &dyn Fn() -> Vec<PathBuf>,
    hand_on: Option<&HandOn>,
    cfg: &SteamWaitConfig,
    abort: &AtomicBool,
    wake: &Wake,
    shared: &Mutex<BTreeSet<u32>>,
    pids: BTreeSet<u32>,
    ran: Duration,
    on_tick: &mut dyn FnMut(SteamTick),
) -> SteamWaitOutcome {
    let mut watch = SteamWatch::resume(app_id, pids, hand_on.map(|h| h.since), procs);
    let mut tails: HashMap<PathBuf, LogTail> = log_files().into_iter().map(|f| (f.clone(), LogTail::open(&f).0)).collect();
    follow(&mut watch, &mut tails, procs, cfg, hand_on, ran, abort, wake, shared, on_tick)
}

/// Until every tracked pid is gone, for [`SteamWaitConfig::gone`] when the game may be handed on,
/// and its launcher closed (or tracking is aborted). The system's processes are only looked through
/// while no tracked one is left.
#[allow(clippy::too_many_arguments)]
pub(super) fn follow(
    watch: &mut SteamWatch,
    tails: &mut HashMap<PathBuf, LogTail>,
    procs: &dyn Procs,
    cfg: &SteamWaitConfig,
    hand_on: Option<&HandOn>,
    ran: Duration,
    abort: &AtomicBool,
    wake: &Wake,
    shared: &Mutex<BTreeSet<u32>>,
    on_tick: &mut dyn FnMut(SteamTick),
) -> SteamWaitOutcome {
    if let Some((rules, chosen)) = hand_on.and_then(|h| Some((h, h.chosen.as_deref()?))) {
        let since = rules.gone_since;
        return follow_chosen(watch, tails, rules, chosen, since, procs, cfg, abort, wake, shared, on_tick);
    }
    if hand_on.is_some_and(|h| h.only_first) {
        return follow_first(watch, procs, cfg, abort, wake, shared, on_tick);
    }
    let mut hand = hand_on.map(|rules| Hand::new(rules, ran, procs));
    loop {
        if abort.load(Ordering::SeqCst) {
            return SteamWaitOutcome::Aborted;
        }
        watch.prune_dead(procs);
        if hand.is_some() {
            watch.drop_bystanders(procs);
        }
        let mut tick = SteamTick::default();
        let over = match &mut hand {
            None => watch.pids().is_empty(),
            Some(hand) if watch.pids().is_empty() => hand.look(watch, procs, cfg, &mut tick.note),
            Some(hand) => {
                // Nothing left of what was followed before.
                if hand.played && watch.pids().is_disjoint(&shared.lock().unwrap()) && watch.began_again(procs) {
                    hand.begin_again();
                    tick.began_again = watch.first;
                    tick.note = Some("Steam started the game again".into());
                }
                hand.running(watch, cfg);
                false
            }
        };
        tick.gone_since = hand.as_ref().and_then(|h| h.gone_since);
        let followed = match &hand {
            Some(hand) if watch.pids().is_empty() => hand.launcher.pids(),
            _ => watch.pids().clone(),
        };
        let before = std::mem::replace(&mut *shared.lock().unwrap(), followed.clone());
        tick.changed = hand.is_some() && before != followed;
        if !over || tick.note.is_some() {
            on_tick(tick);
        }
        if over {
            return SteamWaitOutcome::Finished;
        }
        wake.wait_while(cfg.poll_interval, || !abort.load(Ordering::SeqCst));
        read_on(tails, watch, procs);
    }
}

/// Follows the first program Steam started until it is gone, whatever Steam names after it.
fn follow_first(
    watch: &SteamWatch,
    procs: &dyn Procs,
    cfg: &SteamWaitConfig,
    abort: &AtomicBool,
    wake: &Wake,
    shared: &Mutex<BTreeSet<u32>>,
    on_tick: &mut dyn FnMut(SteamTick),
) -> SteamWaitOutcome {
    let first = watch.pids().iter().filter_map(|pid| Some((procs.start_ticks(*pid)?, *pid))).min();
    let Some((ticks, pid)) = first else { return SteamWaitOutcome::Finished };
    let changed = std::mem::replace(&mut *shared.lock().unwrap(), BTreeSet::from([pid])).len() > 1;
    let mut tick = SteamTick { changed, ..Default::default() };
    loop {
        if abort.load(Ordering::SeqCst) {
            return SteamWaitOutcome::Aborted;
        }
        if procs.start_ticks(pid) != Some(ticks) {
            return SteamWaitOutcome::Finished;
        }
        on_tick(std::mem::take(&mut tick));
        wake.wait_while(cfg.poll_interval, || !abort.load(Ordering::SeqCst));
    }
}

/// Follows the program or folder the user chose until it ran and is gone, whatever else of the game
/// stays open. It is waited for while the processes Steam named run and [`SteamWaitConfig::chosen`]
/// after them.
#[allow(clippy::too_many_arguments)]
fn follow_chosen(
    watch: &mut SteamWatch,
    tails: &mut HashMap<PathBuf, LogTail>,
    rules: &HandOn,
    chosen: &Path,
    waiting_since: Option<Instant>,
    procs: &dyn Procs,
    cfg: &SteamWaitConfig,
    abort: &AtomicBool,
    wake: &Wake,
    shared: &Mutex<BTreeSet<u32>>,
    on_tick: &mut dyn FnMut(SteamTick),
) -> SteamWaitOutcome {
    // The launcher that was open when the app closed is waited in like what Steam starts.
    watch.adopt(&rules.launcher.iter().copied().collect::<Vec<_>>(), procs);
    let mut running: Vec<(u32, u64)> = Vec::new();
    let mut last_look: Option<Instant> = None;
    let mut seen = false;
    let mut gone_since = waiting_since;
    let mut steam_gone: Option<Instant> = None;
    loop {
        if abort.load(Ordering::SeqCst) {
            return SteamWaitOutcome::Aborted;
        }
        watch.prune_dead(procs);
        running.retain(|(pid, ticks)| procs.is_alive(*pid) && procs.start_ticks(*pid) == Some(*ticks));
        let every = if running.is_empty() { cfg.poll_interval * 2 } else { cfg.poll_interval * 10 };
        if last_look.is_none_or(|t| t.elapsed() >= every) {
            last_look = Some(Instant::now());
            for pid in rules.find_game(0, procs) {
                if let Some(ticks) = procs.start_ticks(pid).filter(|t| !running.contains(&(pid, *t))) {
                    running.push((pid, ticks));
                }
            }
        }
        let mut tick = SteamTick::default();
        let mut over = false;
        if let Some((first, _)) = running.first() {
            if !std::mem::replace(&mut seen, true) {
                tick.note = Some(format!("Following {}, chosen in the game's settings", named(&[*first], procs)));
            }
            gone_since = None;
        } else {
            let since = *gone_since.get_or_insert_with(Instant::now);
            if seen {
                over = since.elapsed() >= cfg.gone;
            } else if watch.pids().is_empty() {
                over = steam_gone.get_or_insert_with(Instant::now).elapsed() >= cfg.chosen;
                if over {
                    tick.note = Some(format!("{} did not run", chosen.display()));
                }
            } else {
                steam_gone = None;
            }
        }
        tick.gone_since = gone_since;
        // Stop closes the launcher too while only that is open.
        let followed = if running.is_empty() { watch.pids().clone() } else { running.iter().map(|(pid, _)| *pid).collect() };
        tick.changed = std::mem::replace(&mut *shared.lock().unwrap(), followed.clone()) != followed;
        if !over || tick.note.is_some() {
            on_tick(tick);
        }
        if over {
            return if seen { SteamWaitOutcome::Finished } else { SteamWaitOutcome::Unseen };
        }
        wake.wait_while(cfg.poll_interval, || !abort.load(Ordering::SeqCst));
        // What Steam starts next may be the launcher the program is waited for in.
        read_on(tails, watch, procs);
    }
}

fn read_on(tails: &mut HashMap<PathBuf, LogTail>, watch: &mut SteamWatch, procs: &dyn Procs) {
    for (log, tail) in tails.iter_mut() {
        if let Some(chunk) = tail.read_new() {
            watch.apply_chunk(&chunk, log, procs);
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::playtime_watch::tests::fast_cfg;
    use crate::procs::FakeProcs;

    pub(crate) type Session = (std::thread::JoinHandle<SteamWaitOutcome>, Arc<Mutex<BTreeSet<u32>>>, Arc<Mutex<Option<Instant>>>);

    fn follow_with(procs: &Arc<FakeProcs>, hand_on: Option<HandOn>, cfg: SteamWaitConfig, pid: u32, ran: Duration) -> Session {
        follow_reading(procs, Vec::new(), hand_on, cfg, pid, ran)
    }

    fn follow_reading(
        procs: &Arc<FakeProcs>,
        logs: Vec<PathBuf>,
        hand_on: Option<HandOn>,
        cfg: SteamWaitConfig,
        pid: u32,
        ran: Duration,
    ) -> Session {
        let (shared, gone_since) = (Arc::new(Mutex::new(BTreeSet::new())), Arc::new(Mutex::new(None)));
        let (procs, s2, g2) = (procs.clone(), shared.clone(), gone_since.clone());
        let handle = std::thread::spawn(move || {
            let abort = AtomicBool::new(false);
            let pids = BTreeSet::from([pid]);
            let on_tick = &mut |tick: SteamTick| *g2.lock().unwrap() = tick.gone_since;
            follow_steam_session(
                "400",
                &*procs,
                &|| logs.clone(),
                hand_on.as_ref(),
                &cfg,
                &abort,
                &Wake::default(),
                &s2,
                pids,
                ran,
                on_tick,
            )
        });
        (handle, shared, gone_since)
    }

    /// Follows the game Steam started as `pid`, `ran` ago (with `folder` as its install folder), on
    /// a thread. Returns also what it follows, and since when none of it is the game.
    pub(crate) fn follow_on_thread(procs: &Arc<FakeProcs>, folder: Option<&str>, cfg: SteamWaitConfig, pid: u32, ran: Duration) -> Session {
        follow_with(procs, Some(HandOn { folder: folder.map(PathBuf::from), ..Default::default() }), cfg, pid, ran)
    }

    pub(crate) fn wait_for(what: &str, cond: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !cond() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_launcher_that_hands_the_game_on_keeps_the_session() {
        let procs = Arc::new(FakeProcs::new());
        procs.start(4242, "REDprelauncher.exe", None);
        procs.start(4300, "witcher3.exe", Some(4242));
        procs.add_game_pid_in("/games/The Witcher 3/bin", 4300);
        procs.start(4301, "other.exe", None);
        procs.add_game_pid_in("/games/The Witcher 3 Tools", 4301);
        let cfg = SteamWaitConfig { gone: Duration::from_millis(100), ..fast_cfg() };
        let (handle, shared, gone_since) = follow_on_thread(&procs, Some("/games/The Witcher 3"), cfg, 4242, Duration::ZERO);
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(*shared.lock().unwrap(), BTreeSet::from([4242]), "the folder is not looked through while Steam's process runs");
        procs.exit(4242);
        wait_for("the game from the folder", || *shared.lock().unwrap() == BTreeSet::from([4300]));
        std::thread::sleep(Duration::from_millis(300));
        assert!(!handle.is_finished(), "the game still runs");
        assert_eq!(*gone_since.lock().unwrap(), None);
        let ended = Instant::now();
        procs.exit(4300);
        assert_eq!(handle.join().unwrap(), SteamWaitOutcome::Finished);
        assert!(ended.elapsed() >= Duration::from_millis(100));
        assert!(gone_since.lock().unwrap().is_some_and(|t| t >= ended), "the wait after it is told apart");
    }

    #[test]
    fn a_game_that_shows_up_soon_after_its_launcher_ended_is_followed() {
        let procs = Arc::new(FakeProcs::new());
        procs.start(4242, "launcher.exe", None);
        procs.set_game_pids(&[4300]);
        let cfg = SteamWaitConfig { gone: Duration::from_millis(500), ..fast_cfg() };
        let (handle, shared, gone_since) = follow_on_thread(&procs, Some("/games/Game"), cfg, 4242, Duration::ZERO);
        wait_for("the launcher", || *shared.lock().unwrap() == BTreeSet::from([4242]));
        procs.exit(4242);
        wait_for("the launcher gone", || shared.lock().unwrap().is_empty());
        procs.start(4300, "game.exe", None);
        wait_for("the game", || *shared.lock().unwrap() == BTreeSet::from([4300]));
        wait_for("the time to count again", || gone_since.lock().unwrap().is_none());
        assert!(!handle.is_finished());
        procs.exit(4300);
        assert_eq!(handle.join().unwrap(), SteamWaitOutcome::Finished);
    }

    #[test]
    fn without_another_process_the_session_ends_after_the_grace_and_at_once_where_nothing_hands_it_on() {
        for (hand_on, gone) in [(Some(HandOn::default()), 80), (None, 0)] {
            let procs = Arc::new(FakeProcs::new());
            procs.start(4242, "game.exe", None);
            // Not looked for without the game's folder.
            procs.start(4300, "other.exe", None);
            procs.set_game_pids(&[4300]);
            let cfg = SteamWaitConfig { gone: Duration::from_millis(80), ..fast_cfg() };
            let (handle, shared, gone_since) = follow_with(&procs, hand_on, cfg, 4242, Duration::ZERO);
            wait_for("the game", || !shared.lock().unwrap().is_empty());
            let ended = Instant::now();
            procs.exit(4242);
            assert_eq!(handle.join().unwrap(), SteamWaitOutcome::Finished);
            assert!(ended.elapsed() >= Duration::from_millis(gone));
            assert_eq!(gone_since.lock().unwrap().is_some(), gone > 0);
        }
    }

    /// A game (4242) that ran for a while, and what makes Steam's log name another process.
    fn follow_a_game(procs: &Arc<FakeProcs>, cfg: &SteamWaitConfig, ran: Duration) -> (Session, impl Fn(u32), tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("console_log.txt");
        std::fs::write(&log, "").unwrap();
        procs.start(4242, "game.exe", None);
        procs.set_start_ticks(4242, 100);
        let hand_on = HandOn { folder: Some("/games/g".into()), ..Default::default() };
        let session = follow_reading(procs, vec![log.clone()], Some(hand_on), cfg.clone(), 4242, ran);
        wait_for("the game", || *session.1.lock().unwrap() == BTreeSet::from([4242]));
        std::thread::sleep(cfg.poll_interval * 2);
        let name = move |pid: u32| {
            use std::io::Write;
            let line = format!("Game process added : AppID 400 \"x\", ProcID {pid}\n");
            std::fs::File::options().append(true).open(&log).unwrap().write_all(line.as_bytes()).unwrap();
        };
        (session, name, dir)
    }

    /// Closed and started again from Steam at once, before the session ended.
    #[test]
    fn a_game_steam_starts_again_goes_through_its_launcher_again() {
        // Its end was seen, or not even that.
        for (seen, poll) in [(true, 10), (false, 120)] {
            let procs = Arc::new(FakeProcs::new());
            let start = |pid: u32, name: &str, parent: Option<u32>, ticks: u64| {
                procs.start(pid, name, parent);
                procs.set_start_ticks(pid, ticks);
            };
            procs.set_game_pids(&[3000, 4242, 4600]);
            let cfg = SteamWaitConfig { gone: Duration::from_millis(400), poll_interval: Duration::from_millis(poll), ..fast_cfg() };
            let ((handle, shared, gone_since), steam_names, _dir) = follow_a_game(&procs, &cfg, cfg.pre_launcher);
            start(3000, "editor.exe", None, 150);
            start(3001, "Updater.exe", Some(4242), 160);
            procs.exit(4242);
            if seen {
                wait_for("its end", || gone_since.lock().unwrap().is_some());
            }
            start(4500, "prelauncher.exe", None, 200);
            steam_names(4500);
            wait_for("the new launch", || *shared.lock().unwrap() == BTreeSet::from([4500]));
            start(4501, "launcher.exe", Some(4500), 210);
            procs.exit(4500);
            wait_for("its launcher", || *shared.lock().unwrap() == BTreeSet::from([4501]));
            std::thread::sleep(cfg.gone * 2);
            assert!(!handle.is_finished(), "the user is in the launcher; the editor and the updater are of before");
            start(4600, "game.exe", Some(4501), 220);
            wait_for("the game again", || *shared.lock().unwrap() == BTreeSet::from([4600]));
            std::thread::sleep(cfg.poll_interval * 3 + cfg.helper * 5);
            procs.exit(4600);
            assert_eq!(handle.join().unwrap(), SteamWaitOutcome::Finished);
        }
    }

    #[test]
    fn a_program_the_game_starts_as_it_ends_is_not_another_launch() {
        // Another one is told by what started it, a crash reporter by its name; that one is not waited for.
        for (name, parent) in [("setup.exe", Some(4242)), ("CrashReportClient.exe", Some(77))] {
            let procs = Arc::new(FakeProcs::new());
            let cfg = SteamWaitConfig { gone: Duration::from_millis(400), ..fast_cfg() };
            let ((handle, shared, _), steam_names, _dir) = follow_a_game(&procs, &cfg, cfg.pre_launcher);
            procs.exit(4242);
            for (pid, name, parent) in [(4500, name, parent), (4501, "Updater.exe", Some(4500))] {
                procs.start(pid, name, parent);
                procs.set_start_ticks(pid, 200);
            }
            steam_names(4500);
            if name == "setup.exe" {
                wait_for("it", || *shared.lock().unwrap() == BTreeSet::from([4500]));
                procs.exit(4500);
            }
            assert_eq!(handle.join().unwrap(), SteamWaitOutcome::Finished);
            assert!(procs.is_alive(4501) && shared.lock().unwrap().is_empty(), "Stop must not close them");
        }
    }

    /// Steam's program opened Ubisoft Connect, where the user signs in.
    #[test]
    fn a_store_client_left_open_is_waited_in_for_the_game_and_is_not_play_time() {
        for game_comes in [true, false] {
            let procs = Arc::new(FakeProcs::new());
            procs.set_game_pids(&[4400]);
            let ((handle, shared, gone_since), steam_names, _dir) = follow_a_game(&procs, &fast_cfg(), Duration::ZERO);
            procs.start(4300, "upc.exe", Some(4242));
            procs.set_start_ticks(4300, 110);
            procs.set_program_path(4300, r"C:\Program Files (x86)\Ubisoft\Ubisoft Game Launcher\upc.exe");
            procs.start(4301, "UplayWebCore.exe", Some(4300));
            steam_names(4300);
            wait_for("the client", || *shared.lock().unwrap() == BTreeSet::from([4242, 4300]));
            procs.exit(4242);
            wait_for("the wait", || gone_since.lock().unwrap().is_some());
            std::thread::sleep(fast_cfg().gone * 4);
            assert!(!handle.is_finished() && shared.lock().unwrap().is_empty(), "Stop leaves it open");
            if game_comes {
                procs.start(4400, "ACS.exe", Some(4300));
                procs.set_start_ticks(4400, 120);
                wait_for("the game", || *shared.lock().unwrap() == BTreeSet::from([4400]));
                std::thread::sleep(fast_cfg().helper * 5);
                procs.exit(4400);
            } else {
                procs.exit(4300);
            }
            assert_eq!(handle.join().unwrap(), SteamWaitOutcome::Finished);
        }
    }

    /// It ended as soon as it started. Steam says that it runs for as long as what it left open does.
    #[test]
    fn a_browser_or_crash_reporter_left_open_is_not_waited_for() {
        for name in ["chrome.exe", "CrashReportClient.exe"] {
            let procs = Arc::new(FakeProcs::new());
            procs.set_steam_running_app(Some(400));
            let ((handle, shared, _), steam_names, _dir) = follow_a_game(&procs, &fast_cfg(), Duration::ZERO);
            procs.start(4300, name, Some(4242));
            steam_names(4300);
            wait_for("both", || *shared.lock().unwrap() == BTreeSet::from([4242, 4300]));
            let ended = Instant::now();
            procs.exit(4242);
            assert_eq!(handle.join().unwrap(), SteamWaitOutcome::Finished);
            assert!(ended.elapsed() < Duration::from_secs(4) && procs.is_alive(4300) && shared.lock().unwrap().is_empty());
        }
    }

    #[test]
    fn a_mod_tool_opened_before_the_game_and_a_companion_are_never_the_game() {
        let procs = Arc::new(FakeProcs::new());
        for (pid, name, ticks) in [(3000, "ScriptMerger.exe", 90), (4242, "game.exe", 100), (4500, "Trainer.exe", 120)] {
            procs.start(pid, name, None);
            procs.set_start_ticks(pid, ticks);
        }
        procs.set_game_pids(&[3000, 4242, 4500]);
        let hand_on =
            HandOn { folder: Some("/games/Game".into()), companions: vec!["trainer.exe".into()], since: 100, ..Default::default() };
        let (handle, shared, _) = follow_with(&procs, Some(hand_on), fast_cfg(), 4242, Duration::ZERO);
        wait_for("the game", || *shared.lock().unwrap() == BTreeSet::from([4242]));
        procs.exit(4242);
        assert_eq!(handle.join().unwrap(), SteamWaitOutcome::Finished);
        assert!(shared.lock().unwrap().is_empty(), "Stop must not close them");
    }

    #[test]
    fn a_mod_editor_opened_while_the_game_ran_does_not_go_on_after_it() {
        let procs = Arc::new(FakeProcs::new());
        procs.start(4242, "game.exe", None);
        let cfg = SteamWaitConfig { pre_launcher: Duration::from_millis(100), ..fast_cfg() };
        let (handle, shared, _) = follow_on_thread(&procs, Some("/games/g"), cfg, 4242, Duration::ZERO);
        procs.start(4300, "editor.exe", None);
        // Started by the game itself: it goes on.
        procs.start(4301, "game-dx12.exe", Some(4242));
        for pid in [4300, 4301] {
            procs.add_game_pid_in("/games/g", pid);
        }
        std::thread::sleep(Duration::from_millis(300));
        procs.exit(4242);
        wait_for("the game's own process", || *shared.lock().unwrap() == BTreeSet::from([4301]));
        procs.exit(4301);
        assert_eq!(handle.join().unwrap(), SteamWaitOutcome::Finished);
        assert!(procs.is_alive(4300));
    }

    #[test]
    fn a_launcher_that_was_already_open_is_waited_for_while_steam_says_the_game_runs() {
        let procs = Arc::new(FakeProcs::new());
        procs.start(4300, "REDlauncher.exe", None);
        procs.start(4242, "REDprelauncher.exe", None);
        procs.set_steam_running_app(Some(400));
        procs.set_game_pids(&[4400]);
        let (handle, shared, gone_since) = follow_on_thread(&procs, Some("/games/The Witcher 3"), fast_cfg(), 4242, Duration::ZERO);
        wait_for("Steam's process", || *shared.lock().unwrap() == BTreeSet::from([4242]));
        procs.exit(4242);
        std::thread::sleep(fast_cfg().gone * 4);
        assert!(!handle.is_finished() && gone_since.lock().unwrap().is_some(), "waited for, and not play time");
        procs.start(4400, "witcher3.exe", Some(4300));
        wait_for("the game", || *shared.lock().unwrap() == BTreeSet::from([4400]));
        std::thread::sleep(fast_cfg().helper * 3);
        // What Steam says is not waited for after the game ran: it can be left over from a crash.
        procs.exit(4400);
        assert_eq!(handle.join().unwrap(), SteamWaitOutcome::Finished);
    }

    #[test]
    fn the_program_the_user_chose_is_the_session_whatever_the_launcher_does() {
        let procs = Arc::new(FakeProcs::new());
        procs.start(4242, "launcher.exe", None);
        let chosen = Some(PathBuf::from("/games/w3/bin/witcher3.exe"));
        let (handle, shared, gone_since) =
            follow_with(&procs, Some(HandOn { chosen, ..Default::default() }), fast_cfg(), 4242, Duration::ZERO);
        wait_for("the wait for it", || gone_since.lock().unwrap().is_some());
        assert_eq!(*shared.lock().unwrap(), BTreeSet::from([4242]), "Stop closes the launcher meanwhile");
        procs.start(4400, "witcher3.exe", None);
        procs.set_program_path(4400, "/games/w3/bin/witcher3.exe");
        wait_for("the game", || *shared.lock().unwrap() == BTreeSet::from([4400]));
        assert_eq!(*gone_since.lock().unwrap(), None);
        procs.exit(4400);
        assert_eq!(handle.join().unwrap(), SteamWaitOutcome::Finished);
        assert!(procs.is_alive(4242), "the launcher stays open");
    }

    #[test]
    fn a_launcher_open_since_before_a_restart_is_waited_in_for_the_chosen_program() {
        let procs = Arc::new(FakeProcs::new());
        procs.start(4300, "launcher.exe", None);
        let chosen = Some(PathBuf::from("/games/w3/witcher3.exe"));
        let hand_on = HandOn { chosen, launcher: [4300].into(), gone_since: Some(Instant::now()), ..Default::default() };
        let cfg = SteamWaitConfig { chosen: Duration::from_millis(100), ..fast_cfg() };
        // 4242, which Steam started, is gone.
        let (handle, shared, _) = follow_with(&procs, Some(hand_on), cfg, 4242, Duration::ZERO);
        std::thread::sleep(Duration::from_millis(400));
        assert!(!handle.is_finished(), "the user is in the launcher");
        assert_eq!(*shared.lock().unwrap(), BTreeSet::from([4300]), "Stop closes it meanwhile");
        procs.start(4400, "witcher3.exe", None);
        procs.set_program_path(4400, "/games/w3/witcher3.exe");
        wait_for("the game", || *shared.lock().unwrap() == BTreeSet::from([4400]));
        procs.exit(4400);
        assert_eq!(handle.join().unwrap(), SteamWaitOutcome::Finished);
    }

    #[test]
    fn another_games_program_in_the_chosen_folder_is_not_this_game() {
        let procs = Arc::new(FakeProcs::new());
        procs.start(4242, "steam-game.exe", None);
        for (pid, path) in [(10, "/games/a/a.exe"), (11, "/games/b/b.exe")] {
            procs.start(pid, "x", None);
            procs.set_program_path(pid, path);
        }
        let others = Others::new(|pid, _| pid == 10);
        let hand_on = HandOn { chosen: Some("/games".into()), others, ..Default::default() };
        let (handle, shared, _) = follow_with(&procs, Some(hand_on), fast_cfg(), 4242, Duration::ZERO);
        wait_for("its own program alone", || *shared.lock().unwrap() == BTreeSet::from([11]));
        procs.exit(11);
        assert_eq!(handle.join().unwrap(), SteamWaitOutcome::Finished);
    }

    #[test]
    fn only_the_first_program_steam_starts_is_the_game_when_the_user_says_so() {
        let procs = Arc::new(FakeProcs::new());
        procs.start(4242, "game.exe", None);
        let hand_on = HandOn { only_first: true, ..Default::default() };
        let (handle, shared, _) = follow_with(&procs, Some(hand_on), fast_cfg(), 4242, Duration::ZERO);
        wait_for("it", || *shared.lock().unwrap() == BTreeSet::from([4242]));
        procs.start(4300, "launcher.exe", Some(4242));
        std::thread::sleep(Duration::from_millis(100));
        procs.exit(4242);
        assert_eq!(handle.join().unwrap(), SteamWaitOutcome::Finished);
        assert_eq!(*shared.lock().unwrap(), BTreeSet::from([4242]), "the launcher it left open was never followed");
    }

    #[test]
    fn a_chosen_program_that_never_runs_is_not_waited_for_without_end() {
        let procs = Arc::new(FakeProcs::new());
        procs.start(4242, "game.exe", None);
        let hand_on = HandOn { chosen: Some("/games/other.exe".into()), ..Default::default() };
        let cfg = SteamWaitConfig { chosen: Duration::from_millis(150), ..fast_cfg() };
        let (handle, _, gone_since) = follow_with(&procs, Some(hand_on), cfg, 4242, Duration::ZERO);
        std::thread::sleep(Duration::from_millis(400));
        assert!(!handle.is_finished(), "while what Steam started runs, it may still start it");
        procs.exit(4242);
        assert_eq!(handle.join().unwrap(), SteamWaitOutcome::Unseen);
        assert!(gone_since.lock().unwrap().is_some_and(|t| t.elapsed() >= Duration::from_millis(500)), "none of it is play time");
    }

    #[test]
    fn a_process_whose_id_went_to_another_program_is_gone() {
        let procs = Arc::new(FakeProcs::new());
        procs.start(4242, "game.exe", None);
        procs.set_start_ticks(4242, 100);
        let (handle, shared, _) = follow_on_thread(&procs, None, fast_cfg(), 4242, Duration::ZERO);
        wait_for("the game", || !shared.lock().unwrap().is_empty());
        procs.set_start_ticks(4242, 200);
        assert_eq!(handle.join().unwrap(), SteamWaitOutcome::Finished);
        assert!(shared.lock().unwrap().is_empty(), "Stop must not close it");
    }

    #[test]
    fn steam_and_our_own_processes_are_never_taken_for_the_game() {
        let procs = FakeProcs::new();
        procs.start(9, "steam.exe", None);
        procs.start(10, "steamwebhelper", None);
        procs.start(11, "game.exe", None);
        let mut watch = SteamWatch::new("400", true);
        assert_eq!(watch.adopt(&[9, 10, std::process::id(), 11, 12], &procs), vec![11]);
        assert!(watch.started());
        assert!(watch.adopt(&[11], &procs).is_empty(), "already followed");
    }
}
