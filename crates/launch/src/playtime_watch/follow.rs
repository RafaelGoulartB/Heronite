//! A Steam game that was seen running, followed until it ends. On Windows a launcher of the game's
//! own may hand it on after the process Steam named is gone (see [`HandOn`]).

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::own_launcher::{never_a_launcher, OwnLauncher};
use super::{LogTail, SteamWaitConfig, SteamWaitOutcome, SteamWatch};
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
}

impl HandOn {
    fn is_foreign(&self, pid: u32, since: u64, procs: &dyn Procs) -> bool {
        procs.started_here(pid)
            || procs.start_ticks(pid).is_some_and(|t| t < since)
            || procs.comm(pid).is_some_and(|name| self.companions.contains(&name.to_lowercase()))
    }

    /// The programs running from the game's folder that can be the game, started since `since`.
    pub fn find_game(&self, since: u64, procs: &dyn Procs) -> Vec<u32> {
        let Some(folder) = &self.folder else { return Vec::new() };
        let mut pids = procs.game_pids(None, Some(&folder.to_string_lossy()));
        pids.retain(|pid| !self.is_foreign(*pid, since, procs) && !never_a_launcher(*pid, procs));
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
        let steam_waits = !self.played && procs.steam_running_app().is_some_and(|id| id.to_string() == watch.app_id);
        if steam_waits && self.launcher.is_closed() && !std::mem::replace(&mut self.steam_named_it, true) && note.is_none() {
            *note = Some("Steam still says the game runs: waiting for it".into());
        }
        if steam_waits || !self.launcher.is_closed() {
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
    let mut hand = hand_on.map(|rules| Hand::new(rules, ran, procs));
    loop {
        if abort.load(Ordering::SeqCst) {
            return SteamWaitOutcome::Aborted;
        }
        watch.prune_dead(procs);
        let mut tick = SteamTick::default();
        let over = match &mut hand {
            None => watch.pids().is_empty(),
            Some(hand) if watch.pids().is_empty() => hand.look(watch, procs, cfg, &mut tick.note),
            Some(hand) => {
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
        for (f, t) in tails.iter_mut() {
            if let Some(chunk) = t.read_new() {
                watch.apply_chunk(&chunk, f, procs);
            }
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::playtime_watch::tests::fast_cfg;
    use crate::procs::FakeProcs;
    use std::sync::Arc;

    pub(crate) type Session = (std::thread::JoinHandle<SteamWaitOutcome>, Arc<Mutex<BTreeSet<u32>>>, Arc<Mutex<Option<Instant>>>);

    fn follow_with(procs: &Arc<FakeProcs>, hand_on: Option<HandOn>, cfg: SteamWaitConfig, pid: u32, ran: Duration) -> Session {
        let (shared, gone_since) = (Arc::new(Mutex::new(BTreeSet::new())), Arc::new(Mutex::new(None)));
        let (procs, s2, g2) = (procs.clone(), shared.clone(), gone_since.clone());
        let handle = std::thread::spawn(move || {
            let abort = AtomicBool::new(false);
            let pids = BTreeSet::from([pid]);
            let on_tick = &mut |tick: SteamTick| *g2.lock().unwrap() = tick.gone_since;
            follow_steam_session("400", &*procs, &Vec::new, hand_on.as_ref(), &cfg, &abort, &Wake::default(), &s2, pids, ran, on_tick)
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
