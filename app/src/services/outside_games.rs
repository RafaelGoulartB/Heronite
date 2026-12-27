//! Optional play time for games opened elsewhere. Steam reports its games through its log.
//! Checking running programs for other launches needs a separate opt-in.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use gpui_kit::*;
use heronite_data::DataPaths;
use heronite_launch::outside::{ProgramWatch, KEY_OUTSIDE_PROGRAMS};
use heronite_launch::playtime_watch::SteamGames;
use heronite_launch::procs::{Procs, SystemProcs};
use heronite_launch::settings::GlobalSettings;
use heronite_launch::KEY_OUTSIDE_GAMES;
use notify::{EventKind, RecursiveMode, Watcher};

use crate::runtime::GameRuntime;

/// Steam writes several lines as it starts a game: they are read together.
const QUIET: Duration = Duration::from_millis(500);

/// Windows tells of a log only once Steam closes it, so Steam's registry is asked for a running game
/// this often instead, and its logs are read while there is one. A game no session took in yet is
/// looked at again after it too.
const ASK_AGAIN: Duration = Duration::from_secs(5);

/// How often Steam's logs are looked for while there are none (it was not used here yet).
const LOOK_FOR_LOGS: Duration = Duration::from_secs(60);

struct Service {
    paths: DataPaths,
    runtime: Arc<GameRuntime>,
    watch: Option<Watch>,
}

impl Global for Service {}

/// Starts it with the app, once the games left running were picked up again.
pub fn init(cx: &mut App, paths: DataPaths, runtime: Arc<GameRuntime>) {
    cx.set_global(Service { paths, runtime, watch: None });
    apply(cx);
}

/// Follows the setting, now that it may have changed.
pub fn apply(cx: &mut App) {
    if !cx.has_global::<Service>() {
        return;
    }
    let service = cx.global_mut::<Service>();
    let settings = GlobalSettings::load(&service.paths);
    if !settings.flag(KEY_OUTSIDE_GAMES) {
        service.watch = None;
        service.runtime.end_outside(None, false);
        return;
    }
    let programs = settings.flag(KEY_OUTSIDE_PROGRAMS);
    if let Some(watch) = &service.watch {
        if watch.programs.swap(programs, Ordering::SeqCst) != programs {
            let _ = watch.tx.send(Msg::ProgramsChanged);
        }
    } else {
        service.watch = Some(Watch::start(service.runtime.clone(), programs));
    }
    if !programs {
        service.runtime.end_outside(None, true);
    }
}

/// Stop counting an excluded game immediately, and reconsider just this game on re-enabling it.
pub fn tracking_changed(cx: &App, app: String, steam: Option<String>, ignored: bool) {
    let Some(service) = cx.try_global::<Service>() else { return };
    if ignored {
        service.runtime.end_outside(Some(&app), false);
    }
    if let Some(watch) = &service.watch {
        let _ = watch.tx.send(Msg::GameChanged(app, steam));
    }
}

enum Msg {
    Changed,
    ProgramsChanged,
    GameChanged(String, Option<String>),
    Stop,
}

/// The watch; dropping it ends its thread.
struct Watch {
    tx: mpsc::Sender<Msg>,
    stopped: Arc<AtomicBool>,
    programs: Arc<AtomicBool>,
}

impl Watch {
    fn start(runtime: Arc<GameRuntime>, scan: bool) -> Self {
        let (tx, rx) = mpsc::channel();
        let events = tx.clone();
        let stopped = Arc::new(AtomicBool::new(false));
        let over = stopped.clone();
        let programs = Arc::new(AtomicBool::new(scan));
        let enabled = programs.clone();
        let spawned = std::thread::Builder::new().name("outside-games".into()).spawn(move || run(&rx, events, &runtime, &over, &enabled));
        if let Err(e) = spawned {
            log::warn!("watching Steam's logs: {e}");
        }
        Self { tx, stopped, programs }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::SeqCst);
        let _ = self.tx.send(Msg::Stop);
    }
}

fn is_log(path: &Path) -> bool {
    path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.to_ascii_lowercase().starts_with("console") && n.ends_with(".txt"))
}

fn run(rx: &mpsc::Receiver<Msg>, events: mpsc::Sender<Msg>, runtime: &GameRuntime, stopped: &AtomicBool, enabled: &AtomicBool) {
    let mut locator = runtime.steam_locator();
    let told = move |ev: notify::Result<notify::Event>| {
        if ev.is_ok_and(|ev| !matches!(ev.kind, EventKind::Access(_)) && ev.paths.iter().any(|p| is_log(p))) {
            let _ = events.send(Msg::Changed);
        }
    };
    let mut watcher = match notify::recommended_watcher(told) {
        Ok(w) => Some(w),
        Err(e) => {
            log::warn!("watching Steam's logs: {e}");
            None
        }
    };
    let mut programs = None;
    let mut next = Instant::now();
    let mut folders: BTreeSet<PathBuf> = BTreeSet::new();
    let mut games = SteamGames::default();
    let mut waited_for = None;
    let mut runs = false;
    let mut find_logs = Instant::now() + LOOK_FOR_LOGS;
    while !stopped.load(Ordering::SeqCst) {
        if folders.is_empty() && Instant::now() >= find_logs {
            locator = runtime.steam_locator();
            find_logs = Instant::now() + LOOK_FOR_LOGS;
        }
        let logs = locator.log_files();
        for folder in logs.iter().filter_map(|log| log.parent()) {
            if folders.insert(folder.to_path_buf()) {
                if let Some(Err(e)) = watcher.as_mut().map(|w| w.watch(folder, RecursiveMode::NonRecursive)) {
                    log::warn!("watching {}: {e}", folder.display());
                    watcher = None;
                }
            }
        }
        let mut again = (!cfg!(windows) && folders.is_empty()).then_some(LOOK_FOR_LOGS);
        for app in games.look(&logs, &SystemProcs) {
            if stopped.load(Ordering::SeqCst) {
                return;
            }
            if runtime.follow_outside(&app, &mut waited_for) {
                games.settle(&app.app_id);
            } else {
                again = Some(ASK_AGAIN);
            }
        }
        if again != Some(ASK_AGAIN) {
            waited_for = None;
        }
        if watcher.is_none() {
            again = Some(ASK_AGAIN);
        }
        if enabled.load(Ordering::SeqCst) && !stopped.load(Ordering::SeqCst) {
            if programs.is_none() || Instant::now() >= next {
                runtime.look_for_programs(programs.get_or_insert_with(ProgramWatch::default));
                next = Instant::now() + ASK_AGAIN;
            }
            again = Some(next.saturating_duration_since(Instant::now()));
        } else {
            programs = None;
        }
        match wait(rx, &mut runs, again) {
            Msg::Stop => return,
            Msg::Changed => {}
            Msg::ProgramsChanged => programs = None,
            Msg::GameChanged(app, steam) => {
                if let Some(watch) = &mut programs {
                    watch.reconsider(&app);
                    next = Instant::now();
                }
                if let Some(id) = steam {
                    games.reconsider(&id);
                }
            }
        }
    }
}

/// Waits until Steam wrote something or `again` went by or, on Windows, while it runs a game and once
/// more after it (`runs`). A setting change also wakes the watcher.
fn wait(rx: &mpsc::Receiver<Msg>, runs: &mut bool, again: Option<Duration>) -> Msg {
    let asks = again.or_else(|| cfg!(windows).then_some(ASK_AGAIN));
    let deadline = again.map(|duration| Instant::now() + duration);
    loop {
        let msg = match asks {
            Some(time) => rx.recv_timeout(time),
            None => rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected),
        };
        match msg {
            Ok(Msg::Changed) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let ran = std::mem::replace(runs, SystemProcs.steam_running_app().is_some());
                if ran || *runs || again.is_some() {
                    return Msg::Changed;
                }
            }
            Ok(change) => return change,
            Err(mpsc::RecvTimeoutError::Disconnected) => return Msg::Stop,
        }
    }
    let deadline = deadline.unwrap_or_else(|| Instant::now() + ASK_AGAIN);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Msg::Changed;
        }
        match rx.recv_timeout(QUIET.min(left)) {
            Ok(Msg::Changed) => {}
            Ok(change) => return change,
            Err(mpsc::RecvTimeoutError::Disconnected) => return Msg::Stop,
            Err(mpsc::RecvTimeoutError::Timeout) => return Msg::Changed,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::{wait, Msg, ASK_AGAIN};

    #[test]
    fn a_settings_change_is_not_lost_while_waiting_for_steam_to_finish_writing() {
        let (tx, rx) = mpsc::channel();
        let mut running = false;
        tx.send(Msg::Changed).unwrap();
        tx.send(Msg::ProgramsChanged).unwrap();
        assert!(matches!(wait(&rx, &mut running, None), Msg::ProgramsChanged));
        tx.send(Msg::Changed).unwrap();
        tx.send(Msg::GameChanged("portal".into(), Some("400".into()))).unwrap();
        assert!(matches!(wait(&rx, &mut running, Some(ASK_AGAIN)), Msg::GameChanged(name, Some(id)) if name == "portal" && id == "400"));
        tx.send(Msg::Stop).unwrap();
        assert!(matches!(wait(&rx, &mut running, None), Msg::Stop));
    }
}
