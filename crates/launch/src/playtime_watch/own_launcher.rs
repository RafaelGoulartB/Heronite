//! A game's own launcher that runs outside the game's folder. On Windows, The Witcher 3 starts in
//! three steps: the program Steam runs opens REDlauncher (installed in `%LOCALAPPDATA%`) and ends
//! within seconds, the user presses Play there, maybe minutes later, and REDlauncher starts the
//! game. In between no program of the game's folder runs, so the launcher is found as what the
//! first program left running. (On Linux Steam's `reaper` lives as long as all of them.)

use std::collections::{BTreeSet, HashMap};

use crate::procs::{program_matches, Procs};
use crate::trail::started_by;

/// Programs a game leaves open that are never its launcher: browsers (Stop would close the user's),
/// crash reporters and Windows' own.
const NEVER_A_LAUNCHER: &[&str] = &[
    "chrome",
    "msedge",
    "firefox",
    "opera",
    "brave",
    "vivaldi",
    "zen",
    "crashreportclient",
    "crashpad_handler",
    "crashreporter",
    "crashsender",
    "unitycrashhandler32",
    "unitycrashhandler64",
    "werfault",
    "explorer",
    "notepad",
    "conhost",
];

/// The launcher's programs, each with when it started ([`Procs::start_ticks`]).
#[derive(Debug, Default)]
pub(super) struct OwnLauncher {
    programs: HashMap<u32, u64>,
}

impl OwnLauncher {
    /// The launcher whose programs are `pids`.
    pub(super) fn of(pids: &BTreeSet<u32>, procs: &dyn Procs) -> Self {
        Self { programs: pids.iter().filter_map(|pid| Some((*pid, procs.start_ticks(*pid)?))).collect() }
    }

    pub(super) fn pids(&self) -> BTreeSet<u32> {
        self.programs.keys().copied().collect()
    }

    pub(super) fn is_closed(&self) -> bool {
        self.programs.is_empty()
    }

    /// Whether any of its programs still runs. Those that ended are then forgotten; the last ones
    /// are kept for [`Self::follow_on`].
    pub(super) fn still_open(&mut self, procs: &dyn Procs) -> bool {
        let runs = |pid: &u32, ticks: &u64| procs.is_alive(*pid) && procs.start_ticks(*pid) == Some(*ticks);
        let open = self.programs.iter().any(|(pid, ticks)| runs(pid, ticks));
        if open {
            self.programs.retain(|pid, ticks| runs(pid, ticks));
        }
        open
    }

    /// The launcher is now what `ended` (processes of the game, with when each started) left
    /// running, or what its own programs did: one that updates itself starts again.
    pub(super) fn follow_on(&mut self, mut ended: HashMap<u32, u64>, procs: &dyn Procs, ignored: impl Fn(u32) -> bool) {
        ended.extend(self.programs.drain());
        if ended.is_empty() {
            return;
        }
        self.programs = procs
            .parents()
            .into_iter()
            .filter_map(|(pid, parent)| {
                let born = *ended.get(&parent)?;
                let ticks = procs.start_ticks(pid)?;
                let ours = started_by(ticks, born, procs.start_ticks(parent));
                (ours && !ignored(pid) && !never_a_launcher(pid, procs)).then_some((pid, ticks))
            })
            .collect();
    }
}

/// Whether `pid` runs one of the programs a game leaves open: neither its launcher nor the game.
pub(crate) fn never_a_launcher(pid: u32, procs: &dyn Procs) -> bool {
    procs.comm(pid).is_some_and(|name| NEVER_A_LAUNCHER.iter().any(|b| program_matches(&name, b)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::playtime_watch::follow::tests::{follow_on_thread, wait_for, Session};
    use crate::playtime_watch::tests::fast_cfg;
    use crate::playtime_watch::{SteamWaitConfig, SteamWaitOutcome};
    use crate::procs::FakeProcs;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    const FOLDER: Option<&str> = Some("/games/The Witcher 3");
    const PRELAUNCHER: u32 = 4242;
    const LAUNCHER: u32 = 4300;
    const GAME: u32 = 4400;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// The program Steam runs, with the launcher it opened; `GAME` is of the game's folder.
    fn prelauncher_and_launcher() -> Arc<FakeProcs> {
        let procs = Arc::new(FakeProcs::new());
        procs.start(PRELAUNCHER, "REDprelauncher.exe", None);
        procs.start(LAUNCHER, "REDlauncher.exe", Some(PRELAUNCHER));
        procs.set_game_pids(&[GAME]);
        procs
    }

    /// A session that follows `pid`, `ran` after it began.
    fn follow(procs: &Arc<FakeProcs>, cfg: SteamWaitConfig, pid: u32, ran: Duration) -> Session {
        let session = follow_on_thread(procs, FOLDER, cfg, pid, ran);
        wait_for("the process Steam started", || *session.1.lock().unwrap() == BTreeSet::from([pid]));
        session
    }

    /// The same once Steam's program ended and only the launcher it opened runs.
    fn follow_to_the_launcher(procs: &Arc<FakeProcs>, cfg: SteamWaitConfig) -> Session {
        let session = follow(procs, cfg, PRELAUNCHER, Duration::ZERO);
        procs.exit(PRELAUNCHER);
        wait_for("the launcher", || *session.1.lock().unwrap() == BTreeSet::from([LAUNCHER]));
        session
    }

    #[test]
    fn a_launcher_outside_the_folder_keeps_the_session_until_the_game_and_not_after_it() {
        let procs = prelauncher_and_launcher();
        let (handle, shared, gone_since) = follow(&procs, fast_cfg(), PRELAUNCHER, Duration::ZERO);
        std::thread::sleep(ms(100));
        assert_eq!(procs.scans(), 0, "nothing is looked through while Steam's process runs");
        procs.exit(PRELAUNCHER);
        wait_for("the launcher", || *shared.lock().unwrap() == BTreeSet::from([LAUNCHER]));
        std::thread::sleep(ms(300));
        assert!(!handle.is_finished(), "the user is in the launcher");

        procs.start(GAME, "witcher3.exe", Some(LAUNCHER));
        wait_for("the game", || *shared.lock().unwrap() == BTreeSet::from([GAME]));
        let scans = procs.scans();
        std::thread::sleep(ms(100));
        assert_eq!(procs.scans(), scans, "nothing is looked through while the game runs");
        assert_eq!(*gone_since.lock().unwrap(), None, "the session goes on as one");

        let ended = Instant::now();
        procs.exit(GAME);
        assert_eq!(handle.join().unwrap(), SteamWaitOutcome::Finished);
        assert!(procs.is_alive(LAUNCHER), "it stayed open");
        assert!(gone_since.lock().unwrap().is_some_and(|t| t >= ended));
    }

    #[test]
    fn the_game_is_not_looked_for_at_every_poll_while_the_launcher_is_open() {
        let procs = prelauncher_and_launcher();
        let (handle, ..) = follow_to_the_launcher(&procs, SteamWaitConfig { resolve_interval: Duration::from_secs(60), ..fast_cfg() });
        std::thread::sleep(ms(200));
        assert_eq!(procs.scans(), 2, "one look for the game, one for the launcher");
        procs.exit(LAUNCHER);
        assert_eq!(handle.join().unwrap(), SteamWaitOutcome::Finished);
    }

    #[test]
    fn a_launcher_closed_without_playing_ends_the_session_and_is_not_play_time() {
        let procs = prelauncher_and_launcher();
        let (handle, _, gone_since) = follow_to_the_launcher(&procs, fast_cfg());
        std::thread::sleep(ms(200));
        let closed = Instant::now();
        procs.exit(LAUNCHER);
        assert_eq!(handle.join().unwrap(), SteamWaitOutcome::Finished);
        assert!(closed.elapsed() >= fast_cfg().gone, "the game may still show up after it");
        assert!(gone_since.lock().unwrap().is_some_and(|t| t + ms(150) < closed), "since the program Steam runs ended");
    }

    #[test]
    fn a_launcher_that_starts_again_is_still_waited_for() {
        let procs = prelauncher_and_launcher();
        let (handle, shared, _) = follow_to_the_launcher(&procs, fast_cfg());
        procs.start(LAUNCHER + 1, "REDlauncher.exe", Some(LAUNCHER));
        procs.exit(LAUNCHER);
        wait_for("the launcher started again", || *shared.lock().unwrap() == BTreeSet::from([LAUNCHER + 1]));
        procs.start(GAME, "witcher3.exe", Some(LAUNCHER + 1));
        wait_for("the game", || *shared.lock().unwrap() == BTreeSet::from([GAME]));
        std::thread::sleep(fast_cfg().helper * 3);
        procs.exit(GAME);
        assert_eq!(handle.join().unwrap(), SteamWaitOutcome::Finished);
    }

    #[test]
    fn a_program_a_game_leaves_open_does_not_keep_the_session() {
        // Played past the bound, and picked up again just before its end.
        for (pre_launcher, played, ran) in [(ms(50), ms(150), ms(0)), (ms(5000), ms(0), ms(5000))] {
            let procs = Arc::new(FakeProcs::new());
            procs.start(GAME, "game.exe", None);
            procs.start(5000, "Updater.exe", Some(GAME));
            let cfg = SteamWaitConfig { pre_launcher, ..fast_cfg() };
            let (handle, ..) = follow(&procs, cfg, GAME, ran);
            std::thread::sleep(played);
            procs.exit(GAME);
            assert_eq!(handle.join().unwrap(), SteamWaitOutcome::Finished);
            assert!(procs.is_alive(5000));
        }
    }

    #[test]
    fn a_setup_program_of_the_folder_does_not_end_the_wait_for_the_game() {
        let procs = prelauncher_and_launcher();
        let cfg = SteamWaitConfig { helper: Duration::from_secs(10), ..fast_cfg() };
        let (handle, shared, gone_since) = follow_to_the_launcher(&procs, cfg);
        procs.set_game_pids(&[GAME, 4350]);
        procs.start(4350, "DXSETUP.exe", Some(LAUNCHER));
        wait_for("the setup", || *shared.lock().unwrap() == BTreeSet::from([4350]));
        procs.exit(4350);
        wait_for("the launcher again", || *shared.lock().unwrap() == BTreeSet::from([LAUNCHER]));
        std::thread::sleep(fast_cfg().gone * 3);
        assert!(!handle.is_finished() && gone_since.lock().unwrap().is_some());
        procs.start(GAME, "witcher3.exe", Some(LAUNCHER));
        wait_for("the game", || *shared.lock().unwrap() == BTreeSet::from([GAME]));
        procs.exit(GAME);
        procs.exit(LAUNCHER);
        assert_eq!(handle.join().unwrap(), SteamWaitOutcome::Finished);
    }

    #[test]
    fn the_wait_for_a_launcher_has_an_end() {
        let procs = prelauncher_and_launcher();
        let cfg = SteamWaitConfig { launcher_wait: ms(200), ..fast_cfg() };
        let (handle, _, gone_since) = follow_to_the_launcher(&procs, cfg.clone());
        assert_eq!(handle.join().unwrap(), SteamWaitOutcome::Finished);
        assert!(gone_since.lock().unwrap().is_some_and(|t| t.elapsed() >= cfg.launcher_wait));
        assert!(procs.is_alive(LAUNCHER));
    }

    fn left_running(procs: &FakeProcs, ended: &[(u32, u64)]) -> BTreeSet<u32> {
        let mut launcher = OwnLauncher::default();
        launcher.follow_on(ended.iter().copied().collect(), procs, |_| false);
        launcher.pids()
    }

    #[test]
    fn children_of_another_process_with_the_same_id_are_not_the_launcher() {
        let procs = FakeProcs::new();
        for (pid, ticks) in [(20, 99), (21, 100), (22, 180), (23, 200), (24, 250)] {
            procs.start(pid, "x.exe", Some(10));
            procs.set_start_ticks(pid, ticks);
        }
        procs.start(30, "x.exe", Some(11));
        assert_eq!(left_running(&procs, &[(10, 100)]), [21, 22, 23, 24].into(), "20 is older than its parent");
        procs.start(10, "other.exe", None);
        procs.set_start_ticks(10, 200);
        assert_eq!(left_running(&procs, &[(10, 100)]), [21, 22].into(), "the others are of the process that has the id now");
    }

    #[test]
    fn a_launcher_whose_id_went_to_another_process_is_closed() {
        let procs = FakeProcs::new();
        procs.start(20, "launcher.exe", Some(10));
        procs.set_start_ticks(20, 150);
        let mut launcher = OwnLauncher::default();
        launcher.follow_on([(10, 100)].into(), &procs, |_| false);
        assert!(launcher.still_open(&procs));
        procs.set_start_ticks(20, 300);
        assert!(!launcher.still_open(&procs));
    }

    #[test]
    fn steam_heronite_and_browsers_are_never_the_launcher() {
        let procs = Arc::new(FakeProcs::new());
        procs.start(PRELAUNCHER, "game.exe", None);
        let others = ["steam.exe", "steamwebhelper.exe", "GameOverlayUI64.exe", "steam", "chrome.exe", "msedge.exe", "Heronite.exe"];
        for (i, name) in others.into_iter().enumerate() {
            let pid = if name == "Heronite.exe" { std::process::id() } else { 100 + i as u32 };
            procs.start(pid, name, Some(PRELAUNCHER));
        }
        let (handle, shared, _) = follow(&procs, fast_cfg(), PRELAUNCHER, Duration::ZERO);
        procs.exit(PRELAUNCHER);
        assert_eq!(handle.join().unwrap(), SteamWaitOutcome::Finished);
        assert!(shared.lock().unwrap().is_empty());
    }
}
