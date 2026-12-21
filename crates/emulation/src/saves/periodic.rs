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

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;

    use heronite_data::models::SavesPath;
    use heronite_data::DataPaths;
    use heronite_launch::probe::FakeProbe;

    use crate::saves::BACKUP_IN_FLIGHT_LOCK;
    use crate::settings_ext::{set_saves_auto_backup, set_saves_game_paths, set_saves_settings, SavesSettingsPatch};

    fn setup(dir: &Path, with_save: bool) -> (DataPaths, FakeProbe) {
        let home = dir.join("home");
        fs::create_dir_all(home.join("saves")).unwrap();
        let paths = DataPaths::at(dir.join("data"));
        let probe = FakeProbe::new(&home.to_string_lossy());
        set_saves_game_paths(
            &paths,
            "sideload",
            "g",
            &[SavesPath { root: "home".into(), path: "saves".into(), extra: Default::default() }],
        )
        .unwrap();
        // Isolate from the real Ludusavi config (XDG_CONFIG_HOME may point at
        // the user's actual backups folder).
        set_saves_settings(
            &paths,
            &SavesSettingsPatch { backup_path: Some(dir.join("backups").to_string_lossy().into_owned()), ..Default::default() },
        )
        .unwrap();
        if with_save {
            fs::write(home.join("saves/slot1.sav"), b"save").unwrap();
        }
        (paths, probe)
    }

    fn game() -> SavesGame {
        SavesGame { app_name: "g".into(), title: "Game".into(), runner: "sideload".into(), steam_app_id: None }
    }

    #[test]
    fn start_runs_the_job_after_first_and_stops_when_it_returns_none() {
        let (tx, rx) = mpsc::channel();
        let calls = Arc::new(AtomicUsize::new(0));
        let count = calls.clone();
        let backups = PeriodicBackups::start("one", Duration::from_millis(5), move || {
            assert_eq!(count.fetch_add(1, Ordering::SeqCst), 0);
            let _ = tx.send(());
            None
        })
        .unwrap();
        rx.recv_timeout(Duration::from_secs(2)).expect("the first tick should run");
        backups.finish();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_next_interval_schedules_another_tick() {
        let (tx, rx) = mpsc::channel();
        let calls = Arc::new(AtomicUsize::new(0));
        let count = calls.clone();
        let backups = PeriodicBackups::start("repeat", Duration::from_millis(1), move || {
            let n = count.fetch_add(1, Ordering::SeqCst) + 1;
            let _ = tx.send(n);
            (n < 2).then(|| Duration::from_millis(5))
        })
        .unwrap();
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), 1);
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), 2);
        backups.finish();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn finish_wakes_a_sleeping_job_without_running_it() {
        let calls = Arc::new(AtomicUsize::new(0));
        let count = calls.clone();
        let backups = PeriodicBackups::start("cancel", Duration::from_secs(60), move || {
            count.fetch_add(1, Ordering::SeqCst);
            None
        })
        .unwrap();
        let started = Instant::now();
        backups.finish();
        assert!(started.elapsed() < Duration::from_secs(2), "finish must not wait for the first interval");
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn periodic_backup_returns_the_interval_and_runs_a_periodic_backup() {
        let _serial = BACKUP_IN_FLIGHT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let (paths, probe) = setup(dir.path(), true);
        let env = SavesEnv::new(&paths, &probe);
        let game = game();

        // No interval configured: nothing is tried and the loop stops.
        let tick = periodic_backup(&env, &game, Duration::from_secs(60));
        assert_eq!(tick, PeriodicTick::default());

        set_saves_settings(&paths, &SavesSettingsPatch { interval_minutes: Some(Some(1)), ..Default::default() }).unwrap();
        let tick = periodic_backup(&env, &game, Duration::from_secs(60));
        assert_eq!(tick.next, Some(Duration::from_secs(5 * 60)), "1 minute is clamped to the 5 minute minimum");
        let result = tick.result.expect("an interval should run a backup");
        assert!(result.ran, "{result:?}");
        assert_eq!(result.files, Some(1));
        let manifest = crate::saves::manifest::read_manifest(&std::path::PathBuf::from(result.backup_path.unwrap())).unwrap();
        assert_eq!(manifest.mode, "periodic");
    }

    #[test]
    fn periodic_backup_stops_when_the_interval_or_automatic_backups_are_off() {
        let _serial = BACKUP_IN_FLIGHT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let (paths, probe) = setup(dir.path(), true);
        let env = SavesEnv::new(&paths, &probe);
        let game = game();
        set_saves_settings(
            &paths,
            &SavesSettingsPatch { interval_minutes: Some(Some(10)), mode: Some("manual".into()), ..Default::default() },
        )
        .unwrap();
        let tick = periodic_backup(&env, &game, Duration::from_secs(60));
        assert_eq!(tick, PeriodicTick::default(), "manual mode without an override stops periodic backups");

        set_saves_auto_backup(&paths, "sideload", "g", true).unwrap();
        let tick = periodic_backup(&env, &game, Duration::from_secs(60));
        assert_eq!(tick.next, Some(Duration::from_secs(600)));
        assert!(tick.result.unwrap().ran);

        set_saves_settings(&paths, &SavesSettingsPatch { mode: Some("off".into()), ..Default::default() }).unwrap();
        assert_eq!(periodic_backup(&env, &game, Duration::from_secs(600)), PeriodicTick::default());

        set_saves_settings(&paths, &SavesSettingsPatch { mode: Some("auto".into()), interval_minutes: Some(None), ..Default::default() })
            .unwrap();
        assert_eq!(periodic_backup(&env, &game, Duration::from_secs(600)), PeriodicTick::default());
    }

    #[test]
    fn periodic_backup_reports_settings_errors_and_keeps_the_current_interval() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        fs::create_dir_all(paths.collection_settings().parent().unwrap()).unwrap();
        fs::write(paths.collection_settings(), b"{ broken").unwrap();
        let probe = FakeProbe::new(&dir.path().join("home").to_string_lossy());
        let env = SavesEnv::new(&paths, &probe);
        let current = Duration::from_secs(180);
        let tick = periodic_backup(&env, &game(), current);
        assert_eq!(tick.next, Some(current));
        let result = tick.result.unwrap();
        assert!(!result.ran);
        assert!(result.error.as_deref().is_some_and(|e| e.contains("settings.json")));
    }
}
