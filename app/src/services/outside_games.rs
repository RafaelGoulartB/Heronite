//! Steam games started outside Heronite (from Steam, a shortcut), whose sessions count too when the
//! user turned it on (Settings → General). Steam's logs say which run
//! ([`heronite_launch::playtime_watch::SteamGames`]); nothing is looked at while Steam writes nothing.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

use gpui_kit::*;
use heronite_data::DataPaths;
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
    let on = GlobalSettings::load(&service.paths).flag(KEY_OUTSIDE_GAMES);
    if on == service.watch.is_some() {
        return;
    }
    log::info!("Counting Steam games started outside Heronite: {on}");
    service.watch = on.then(|| Watch::start(service.runtime.clone()));
    if !on {
        service.runtime.end_outside();
    }
}

enum Msg {
    Changed,
    Stop,
}

/// The watch; dropping it ends its thread.
struct Watch {
    tx: mpsc::Sender<Msg>,
    stopped: Arc<AtomicBool>,
}

impl Watch {
    fn start(runtime: Arc<GameRuntime>) -> Self {
        let (tx, rx) = mpsc::channel();
        let events = tx.clone();
        let stopped = Arc::new(AtomicBool::new(false));
        let over = stopped.clone();
        let spawned = std::thread::Builder::new().name("outside-games".into()).spawn(move || run(&rx, events, &runtime, &over));
        if let Err(e) = spawned {
            log::warn!("watching Steam's logs: {e}");
        }
        Self { tx, stopped }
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

fn run(rx: &mpsc::Receiver<Msg>, events: mpsc::Sender<Msg>, runtime: &GameRuntime, stopped: &AtomicBool) {
    let mut locator = runtime.steam_locator();
    let told = move |ev: notify::Result<notify::Event>| {
        if ev.is_ok_and(|ev| !matches!(ev.kind, EventKind::Access(_)) && ev.paths.iter().any(|p| is_log(p))) {
            let _ = events.send(Msg::Changed);
        }
    };
    let mut watcher = match notify::recommended_watcher(told) {
        Ok(w) => w,
        Err(e) => {
            log::warn!("watching Steam's logs: {e}");
            return;
        }
    };
    let mut folders: BTreeSet<PathBuf> = BTreeSet::new();
    let mut games = SteamGames::default();
    let mut waited_for = None;
    let mut runs = false;
    loop {
        if folders.is_empty() {
            locator = runtime.steam_locator();
        }
        let logs = locator.log_files();
        for folder in logs.iter().filter_map(|log| log.parent()) {
            if folders.insert(folder.to_path_buf()) {
                if let Err(e) = watcher.watch(folder, RecursiveMode::NonRecursive) {
                    log::warn!("watching {}: {e}", folder.display());
                }
            }
        }
        let mut again = (!cfg!(windows) && folders.is_empty()).then_some(LOOK_FOR_LOGS);
        for app in games.look(&logs, &SystemProcs) {
            if runtime.follow_outside(&app, &mut waited_for) {
                games.settle(&app.app_id);
            } else {
                again = Some(ASK_AGAIN);
            }
            // Turned off meanwhile: the sessions there were ended then, not one that began since.
            if stopped.load(Ordering::SeqCst) {
                runtime.end_outside();
                return;
            }
        }
        if again != Some(ASK_AGAIN) {
            waited_for = None;
        }
        if !wait(rx, &mut runs, again) {
            return;
        }
    }
}

/// Waits until Steam wrote something or `again` went by or, on Windows, while it runs a game and once
/// more after it (`runs`); false when the watch is over.
fn wait(rx: &mpsc::Receiver<Msg>, runs: &mut bool, again: Option<Duration>) -> bool {
    let asks = if cfg!(windows) { Some(ASK_AGAIN) } else { again };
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
                    return true;
                }
            }
            Ok(Msg::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => return false,
        }
    }
    loop {
        match rx.recv_timeout(QUIET) {
            Ok(Msg::Changed) => {}
            Ok(Msg::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => return false,
            Err(mpsc::RecvTimeoutError::Timeout) => return true,
        }
    }
}
