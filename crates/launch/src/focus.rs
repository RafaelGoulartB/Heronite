//! Play time only while the game's window has the focus (Settings →
//! General, off by default: [`KEY_FOCUS_ONLY`]).
//!
//! The desktop is asked which window has the focus ([`FocusProbe`]); the
//! game itself never is. Time is left out only when it is certain the game
//! is in the background: the game has a window and another window has the
//! focus ([`Focus::Other`]), for longer than the grace period. Whatever
//! cannot be told (a desktop that does not say, a game with no window yet,
//! a window whose process is not known as the game's) counts as play, so a
//! wrong answer never costs play time.

use std::collections::{BTreeSet, HashMap};
use std::time::{Duration, Instant};

use crate::procs::Procs;

/// `config.json` → `defaultSettings`: count play time only while the game's
/// window has the focus.
pub const KEY_FOCUS_ONLY: &str = "heronitePlaytimeFocusOnly";

/// What has the focus on the desktop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Active {
    /// The processes the focused window belongs to; none when no window has
    /// the focus.
    Pids(Vec<u32>),
    /// A window that counts as the game whatever its process (the in-game
    /// overlay's panel).
    Game,
}

/// The desktop's windows, asked of the window manager. `None`: this desktop
/// cannot say.
pub trait FocusProbe: Send + Sync {
    fn active(&self) -> Option<Active>;
    /// The processes with a window, minimised and other workspaces' too.
    /// Only asked when the game does not have the focus.
    fn windowed(&self) -> Option<Vec<u32>>;
}

/// Whether the game's window has the focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Game,
    /// The game has a window and another one has the focus.
    Other,
    /// It cannot be told: counts as play.
    Unknown,
}

/// How the focus is watched.
#[derive(Debug, Clone, Copy)]
pub struct FocusConfig {
    /// How often the desktop is asked.
    pub poll: Duration,
    /// The game in the background for less than this still counts: a look at
    /// another window, the focus lost for a moment while the game changes
    /// its window. Past it, the whole time in the background is left out.
    pub grace: Duration,
}

impl Default for FocusConfig {
    fn default() -> Self {
        Self { poll: Duration::from_secs(2), grace: Duration::from_secs(10) }
    }
}

/// What tells a session's processes from the others.
pub(crate) struct GameProcs<'a> {
    /// The process the session follows; a process group's leader when the
    /// app started the game.
    pub(crate) root: u32,
    /// The Steam app, whose processes run under Steam's `reaper`.
    pub(crate) steam_app: Option<&'a str>,
    /// The processes the tracking itself found (Steam's logs, a game
    /// another launcher started).
    pub(crate) pids: &'a BTreeSet<u32>,
}

impl GameProcs<'_> {
    /// Whether `pid` is one of the game's processes: one the tracking
    /// knows, in the game's process group, or started by one of them.
    /// `parents` is read once per look, and only when it is needed.
    fn owns(&self, procs: &dyn Procs, parents: &mut Option<HashMap<u32, u32>>, pid: u32) -> bool {
        let known = |p: u32| p > 1 && (p == self.root || self.pids.contains(&p));
        if pid <= 1 || pid == std::process::id() {
            return false;
        }
        if known(pid) || (self.root > 1 && procs.pgid(pid) == Some(self.root)) {
            return true;
        }
        let parents = parents.get_or_insert_with(|| procs.parents());
        let mut current = pid;
        // A pid reused as its own ancestor does not loop.
        for _ in 0..64 {
            if self.steam_app.is_some_and(|app| procs.steam_app(current).as_deref() == Some(app)) {
                return true;
            }
            match parents.get(&current) {
                Some(&parent) if known(parent) => return true,
                Some(&parent) if parent > 1 => current = parent,
                _ => return false,
            }
        }
        false
    }
}

/// Asks the desktop whether `game`'s window has the focus.
pub(crate) fn game_focus(probe: &dyn FocusProbe, procs: &dyn Procs, game: &GameProcs) -> Focus {
    let active = match probe.active() {
        Some(Active::Game) => return Focus::Game,
        Some(Active::Pids(pids)) => pids,
        None => return Focus::Unknown,
    };
    let mut parents = None;
    if active.iter().any(|pid| game.owns(procs, &mut parents, *pid)) {
        return Focus::Game;
    }
    match probe.windowed() {
        Some(windowed) if windowed.iter().any(|pid| game.owns(procs, &mut parents, *pid)) => Focus::Other,
        _ => Focus::Unknown,
    }
}

/// What a look at the focus changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Change {
    /// The game has been in the background for the grace period: its time
    /// stopped counting when it lost the focus.
    Paused,
    /// The game is back, after this long in the background.
    Resumed(Duration),
}

/// The time a session spent in the background, from the looks at the focus.
/// A stay counts once two looks, the grace period apart, both found the
/// game in the background: a look that came late proves nothing.
#[derive(Debug)]
pub(crate) struct AwayClock {
    grace: Duration,
    /// Finished stays in the background, each longer than the grace period.
    total: Duration,
    /// The stay that has not ended: the first and the latest look that
    /// found the game in the background.
    stay: Option<(Instant, Instant)>,
    /// That stay is longer than the grace period, told as [`Change::Paused`].
    paused: bool,
}

impl AwayClock {
    pub(crate) fn new(grace: Duration) -> Self {
        Self::resume(grace, Duration::ZERO)
    }

    /// A session that already spent `total` in the background.
    pub(crate) fn resume(grace: Duration, total: Duration) -> Self {
        Self { grace, total, stay: None, paused: false }
    }

    /// Takes a look at the focus in.
    pub(crate) fn observe(&mut self, now: Instant, focus: Focus) -> Option<Change> {
        if focus == Focus::Other {
            let (since, latest) = self.stay.get_or_insert((now, now));
            *latest = now;
            if !self.paused && now.saturating_duration_since(*since) >= self.grace {
                self.paused = true;
                return Some(Change::Paused);
            }
            return None;
        }
        let (since, latest) = self.stay.take()?;
        if !std::mem::take(&mut self.paused) {
            return None;
        }
        // Up to the last look that found it there: the game came back some
        // time after it.
        let stay = latest.saturating_duration_since(since);
        self.total += stay;
        Some(Change::Resumed(stay))
    }

    /// The time in the background so far, a stay that still lasts included
    /// once it is longer than the grace period. That stay runs to now, but
    /// no further than the grace period past the last look that found it:
    /// looks that stopped coming (a desktop that hangs) prove nothing.
    pub(crate) fn away(&self, now: Instant) -> Duration {
        match self.stay {
            Some((since, latest)) if self.paused => self.total + now.min(latest + self.grace).saturating_duration_since(since),
            _ => self.total,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::procs::FakeProcs;
    use std::sync::Mutex;

    const GRACE: Duration = Duration::from_secs(10);

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    #[test]
    fn a_short_look_at_another_window_still_counts() {
        let t0 = Instant::now();
        let mut clock = AwayClock::new(GRACE);
        assert_eq!(clock.observe(t0, Focus::Other), None);
        assert_eq!(clock.observe(t0 + secs(8), Focus::Other), None);
        assert_eq!(clock.away(t0 + secs(8)), Duration::ZERO);
        assert_eq!(clock.observe(t0 + secs(9), Focus::Game), None);
        assert_eq!(clock.away(t0 + secs(60)), Duration::ZERO);
    }

    #[test]
    fn a_long_stay_in_the_background_is_left_out_from_its_start() {
        let t0 = Instant::now();
        let mut clock = AwayClock::new(GRACE);
        assert_eq!(clock.observe(t0, Focus::Game), None);
        assert_eq!(clock.observe(t0 + secs(2), Focus::Other), None);
        assert_eq!(clock.away(t0 + secs(11)), Duration::ZERO, "no look says it yet");
        assert_eq!(clock.observe(t0 + secs(12), Focus::Other), Some(Change::Paused));
        assert_eq!(clock.observe(t0 + secs(14), Focus::Other), None, "told once");
        assert_eq!(clock.away(t0 + secs(20)), secs(18), "it still lasts");
        assert_eq!(clock.away(t0 + secs(300)), secs(22), "no look came since: the grace period past the last one");
        assert_eq!(clock.observe(t0 + secs(60), Focus::Other), None);
        // Back some time after the last look that found it in the background.
        assert_eq!(clock.observe(t0 + secs(62), Focus::Game), Some(Change::Resumed(secs(58))));
        assert_eq!(clock.away(t0 + secs(100)), secs(58));
        // A second stay adds up.
        clock.observe(t0 + secs(100), Focus::Other);
        assert_eq!(clock.observe(t0 + secs(120), Focus::Other), Some(Change::Paused));
        assert_eq!(clock.observe(t0 + secs(130), Focus::Game), Some(Change::Resumed(secs(20))));
        assert_eq!(clock.away(t0 + secs(200)), secs(78));
    }

    #[test]
    fn a_look_that_comes_late_proves_no_stay() {
        // In the background at one look, back at the next, long after: when
        // it came back is not known, so nothing is left out.
        let t0 = Instant::now();
        let mut clock = AwayClock::new(GRACE);
        clock.observe(t0, Focus::Other);
        assert_eq!(clock.away(t0 + secs(11)), Duration::ZERO);
        assert_eq!(clock.observe(t0 + secs(12), Focus::Game), None);
        assert_eq!(clock.away(t0 + secs(13)), Duration::ZERO);
    }

    #[test]
    fn what_cannot_be_told_counts_as_play() {
        let t0 = Instant::now();
        let mut clock = AwayClock::new(GRACE);
        assert_eq!(clock.observe(t0, Focus::Unknown), None);
        assert_eq!(clock.away(t0 + secs(600)), Duration::ZERO);
        // The desktop stops answering during a stay: the stay ends there.
        clock.observe(t0 + secs(600), Focus::Other);
        assert_eq!(clock.observe(t0 + secs(620), Focus::Other), Some(Change::Paused));
        assert_eq!(clock.observe(t0 + secs(630), Focus::Unknown), Some(Change::Resumed(secs(20))));
        assert_eq!(clock.away(t0 + secs(900)), secs(20));
    }

    #[test]
    fn a_session_picked_up_again_keeps_its_time_in_the_background() {
        let t0 = Instant::now();
        let mut clock = AwayClock::resume(GRACE, secs(300));
        assert_eq!(clock.away(t0), secs(300));
        clock.observe(t0, Focus::Other);
        clock.observe(t0 + secs(10), Focus::Other);
        assert_eq!(clock.away(t0 + secs(20)), secs(320));
    }

    /// A desktop with the windows a test gives it.
    #[derive(Default)]
    struct Desktop {
        active: Mutex<Option<Active>>,
        windowed: Mutex<Option<Vec<u32>>>,
    }

    impl Desktop {
        fn with(active: Option<Active>, windowed: Option<&[u32]>) -> Self {
            Self { active: Mutex::new(active), windowed: Mutex::new(windowed.map(<[u32]>::to_vec)) }
        }
    }

    impl FocusProbe for Desktop {
        fn active(&self) -> Option<Active> {
            self.active.lock().unwrap().clone()
        }
        fn windowed(&self) -> Option<Vec<u32>> {
            self.windowed.lock().unwrap().clone()
        }
    }

    /// 100 is the game's launcher (the root), 101 the game it started, 200
    /// another program, 300 a game Steam's `reaper` (250) runs.
    fn procs() -> FakeProcs {
        let procs = FakeProcs::new();
        procs.start(100, "launcher", None);
        procs.start(101, "game", Some(100));
        procs.start(200, "browser", None);
        procs.start(250, "reaper", None);
        procs.start(300, "steamgame", Some(250));
        procs.set_steam_app(250, "620");
        procs
    }

    fn focus(desktop: &Desktop, procs: &FakeProcs, root: u32, steam_app: Option<&str>, pids: &[u32]) -> Focus {
        let pids: BTreeSet<u32> = pids.iter().copied().collect();
        game_focus(desktop, procs, &GameProcs { root, steam_app, pids: &pids })
    }

    #[test]
    fn the_game_has_the_focus_when_the_focused_window_is_one_of_its_processes() {
        let procs = procs();
        let pids = |p: &[u32]| Some(Active::Pids(p.to_vec()));
        assert_eq!(focus(&Desktop::with(pids(&[100]), None), &procs, 100, None, &[]), Focus::Game);
        assert_eq!(focus(&Desktop::with(pids(&[101]), None), &procs, 100, None, &[]), Focus::Game, "a process it started");
        assert_eq!(focus(&Desktop::with(pids(&[200, 101]), None), &procs, 100, None, &[]), Focus::Game, "a window of two processes");
        assert_eq!(focus(&Desktop::with(Some(Active::Game), None), &procs, 100, None, &[]), Focus::Game, "the overlay's panel");
        // A game the tracking found, not started by the root.
        assert_eq!(focus(&Desktop::with(pids(&[200]), None), &procs, 100, None, &[200]), Focus::Game);
        // A process of the game's group whose parent is gone.
        procs.start(102, "orphan", None);
        procs.set_group(102, 100);
        assert_eq!(focus(&Desktop::with(pids(&[102]), None), &procs, 100, None, &[]), Focus::Game);
        // What Steam's reaper for this app runs, and no other app's.
        assert_eq!(focus(&Desktop::with(pids(&[300]), None), &procs, 0, Some("620"), &[]), Focus::Game);
        assert_eq!(focus(&Desktop::with(pids(&[300]), Some(&[300])), &procs, 0, Some("400"), &[]), Focus::Unknown);
    }

    #[test]
    fn the_game_is_in_the_background_only_when_it_has_a_window_and_another_has_the_focus() {
        let procs = procs();
        let other = || Some(Active::Pids(vec![200]));
        assert_eq!(focus(&Desktop::with(other(), Some(&[200, 101])), &procs, 100, None, &[]), Focus::Other);
        assert_eq!(
            focus(&Desktop::with(Some(Active::Pids(vec![])), Some(&[101])), &procs, 100, None, &[]),
            Focus::Other,
            "no window focused"
        );
        assert_eq!(focus(&Desktop::with(other(), Some(&[200])), &procs, 100, None, &[]), Focus::Unknown, "the game has no window yet");
        assert_eq!(focus(&Desktop::with(other(), None), &procs, 100, None, &[]), Focus::Unknown, "the windows cannot be listed");
        assert_eq!(focus(&Desktop::with(None, Some(&[101])), &procs, 100, None, &[]), Focus::Unknown, "the desktop cannot say");
        // Heronite's own window is never the game's, whatever started it.
        let me = std::process::id();
        procs.start(me, "heronite", Some(100));
        assert_eq!(focus(&Desktop::with(Some(Active::Pids(vec![me])), Some(&[me])), &procs, 100, None, &[]), Focus::Unknown);
    }
}
