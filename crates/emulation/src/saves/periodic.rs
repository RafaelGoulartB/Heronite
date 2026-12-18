//! Save backups while a game runs (`saves.intervalMinutes`, off unless
//! set): a thread per running game backs it up every interval until the
//! session ends, and the after-play backup still follows.

use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use heronite_data::settings;

use super::backup::{backup_for_game, BackupReason, SavesBackupResult, SavesGame};
use super::SavesEnv;

/// The backups of one running game.
pub struct PeriodicBackups {
    stop: Arc<Stop>,
    thread: Option<JoinHandle<()>>,
}

#[derive(Default)]
struct Stop {
    cancelled: Mutex<bool>,
    wake: Condvar,
}

impl Stop {
    fn sleep(&self, d: Duration) -> bool {
        let deadline = Instant::now() + d;
        let mut cancelled = self.cancelled.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if *cancelled {
                return false;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return true;
            }
            cancelled = self.wake.wait_timeout(cancelled, left).unwrap_or_else(|e| e.into_inner()).0;
        }
    }

    fn cancel(&self) {
        *self.cancelled.lock().unwrap_or_else(|e| e.into_inner()) = true;
        self.wake.notify_all();
    }
}

impl PeriodicBackups {
    /// Runs `job` after `first`, then after each interval it returns, on its
    /// own thread, until it returns `None` or the backups are cancelled.
    pub fn start(name: &str, first: Duration, mut job: impl FnMut() -> Option<Duration> + Send + 'static) -> std::io::Result<Self> {
        let stop = Arc::new(Stop::default());
        let s = stop.clone();
        let thread = std::thread::Builder::new().name(format!("saves-periodic-{name}")).spawn(move || {
            let mut wait = first;
            while s.sleep(wait) {
                match job() {
                    Some(next) => wait = next,
                    None => break,
                }
            }
        })?;
        Ok(Self { stop, thread: Some(thread) })
    }

    /// No more backups; returns at once (one already running ends on its own).
    pub fn cancel(&self) {
        self.stop.cancel();
    }

    /// Cancels and waits for a backup still running, so the after-play one
    /// does not find the engine busy.
    pub fn finish(mut self) {
        self.stop.cancel();
        if let Some(t) = self.thread.take() {
            if t.join().is_err() {
                log::error!("the periodic saves backup thread panicked");
            }
        }
    }
}

impl Drop for PeriodicBackups {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

/// What one periodic backup did.
#[derive(Debug, Default, PartialEq)]
pub struct PeriodicTick {
    /// `None` when no backup was tried (turned off since the game started).
    pub result: Option<SavesBackupResult>,
    /// Time to the next backup from the settings read now; `None` stops them
    /// for this session (interval or automatic backups turned off, or the
    /// game left out of them).
    pub next: Option<Duration>,
}

/// One backup while `game` runs; `current` is the interval in use, kept when
/// the settings cannot be read.
pub fn periodic_backup(env: &SavesEnv, game: &SavesGame, current: Duration) -> PeriodicTick {
    let next = match settings::load(env.paths) {
        Ok(s) => s.saves.periodic_interval_for(&game.runner, &game.app_name),
        Err(e) => {
            let error = format!("{e:#}");
            log::error!("reading the settings for the periodic backup of {}: {error}", game.title);
            return PeriodicTick { result: Some(SavesBackupResult { error: Some(error), ..Default::default() }), next: Some(current) };
        }
    };
    if next.is_none() {
        log::info!("periodic backups of {} were turned off; none until it starts again", game.title);
        return PeriodicTick::default();
    }
    let result = backup_for_game(env, game, BackupReason::Periodic);
    if let Some(e) = &result.error {
        log::error!("periodic backups of {} failed: {e}", game.title);
    }
    PeriodicTick { result: Some(result), next }
}
