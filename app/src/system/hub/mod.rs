mod debug;
mod events;
mod launch;
mod quit;
mod start;
mod window;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::Arc;
use std::time::SystemTime;

use futures::channel::mpsc::{unbounded, UnboundedReceiver, UnboundedSender};
use gpui_kit::*;
use heronite_data::DataPaths;
use heronite_launch::LaunchEvent;

use super::settings::SysSettings;
use super::tray::TrayHandle;
use crate::collection::CollectionView;
use crate::runtime::GameRuntime;

#[cfg(windows)]
pub use events::on_tray_cmd as run_tray_cmd;
pub use events::{hide_after_cover, stop_running};
pub use launch::{candidate_keys, find_game, play_game};
pub use quit::{
    keep_in_tray, post_game_idle, quit_anyway, relaunch_if_requested, request_quit, restart_blocker, restart_into, restart_now,
};
// The Windows setup of an update runs as the app quits.
#[cfg(windows)]
pub use quit::run_on_quit;
pub use start::init;
pub use window::{close_window, console_in_front, fullscreen_asked, has_window, show_window, summon_console, window_in_front};

/// Process exit code (non-zero when a launch from outside failed).
static EXIT_CODE: AtomicI32 = AtomicI32::new(0);

pub fn exit_code() -> i32 {
    EXIT_CODE.load(Ordering::Relaxed)
}

struct MainWindow {
    handle: AnyWindowHandle,
    view: WeakEntity<CollectionView>,
}

struct State {
    data_paths: DataPaths,
    runtime: Arc<GameRuntime>,
    window: Option<MainWindow>,
    subscriber: Option<UnboundedSender<LaunchEvent>>,
    /// Games started by this process (pid once known).
    running: HashMap<String, Option<u32>>,
    /// The step of each launch that has not started its game yet (message, cancellable), replayed to a window that opens meanwhile.
    steps: HashMap<String, (String, bool)>,
    tray: Option<TrayHandle>,
    /// `HERONITE_DEBUG_FAKE_TRAY`: behave as if a tray icon existed (measure the app closed to the tray without putting an icon in the user's bar).
    fake_tray: bool,
    /// Quit when the last game ends and no window was shown (started only to launch a game without UI).
    exit_when_idle: bool,
    /// Store clients a start for `--open-client` waits for: in a Flatpak they live in this process's sandbox, which ends with it.
    clients_followed: usize,
    /// The next window close is ours (tray / minimize on launch): stay alive.
    hiding: bool,
    /// The window was closed because a game started (minimize on launch): it may open again once no game runs.
    hidden_for_game: bool,
    /// Minimize on launch waits for console mode's launch screen: it closes the window once the game's own window is up ([`hide_after_cover`]).
    hide_after_cover: bool,
    /// The graceful quit began: no new windows, requests or quits.
    quitting: bool,
    fake_launch: bool,
    /// `--fullscreen` was asked for: every window of this run opens fullscreen.
    fullscreen: bool,
    settings: SysSettings,
    settings_stamp: Option<SystemTime>,
    /// The main window's placement, written so the next window opens as this one was left.
    placement: window::PlacementSave,
}

impl State {
    fn has_tray(&self) -> bool {
        self.tray.is_some() || self.fake_tray
    }

    /// Settings, re-read only when the file changed (a `stat` per call).
    fn settings(&mut self) -> SysSettings {
        let stamp = self.data_paths.global_config().metadata().and_then(|m| m.modified()).ok();
        if stamp != self.settings_stamp {
            self.settings = SysSettings::load(&self.data_paths);
            self.settings_stamp = stamp;
        }
        self.settings
    }
}

#[derive(Clone)]
pub struct Hub(Rc<RefCell<State>>);
impl Global for Hub {}

fn hub(cx: &App) -> Hub {
    cx.global::<Hub>().clone()
}

/// The games started by this process that still run (their app names).
pub fn running_games(cx: &App) -> std::collections::HashSet<String> {
    cx.try_global::<Hub>().map(|h| h.0.borrow().running.keys().cloned().collect()).unwrap_or_default()
}

/// The pid of the running game `app_name` started by this process, once known.
pub fn game_pid(cx: &App, app_name: &str) -> Option<u32> {
    cx.try_global::<Hub>().and_then(|h| h.0.borrow().runtime.pid_of(app_name))
}

/// The open window's Collection, without bringing the window up.
pub fn main_view(cx: &App) -> Option<WeakEntity<CollectionView>> {
    cx.try_global::<Hub>().and_then(|h| h.0.borrow().window.as_ref().map(|w| w.view.clone()))
}

/// Runs `f` on the open window's Collection, with its window, without bringing it up.
pub fn update_main<R>(cx: &mut App, f: impl FnOnce(&mut CollectionView, &mut Window, &mut Context<CollectionView>) -> R) -> Option<R> {
    let (handle, view) = cx.try_global::<Hub>().and_then(|h| h.0.borrow().window.as_ref().map(|w| (w.handle, w.view.clone())))?;
    handle.update(cx, |_, window, cx| view.update(cx, |v, cx| f(v, window, cx)).ok()).ok().flatten()
}

/// The last game has stopped, but its Exited event waits for post-game save sync.
/// Honor the usual restore preference a little earlier if this sync needs a decision.
pub(crate) fn restore_for_save_choice(cx: &mut App, app: &str) -> bool {
    let Some(hub) = cx.try_global::<Hub>().cloned() else { return false };
    {
        let mut s = hub.0.borrow_mut();
        if !s.hidden_for_game
            || s.window.is_some()
            || s.quitting
            || !s.settings().restore_after_game
            || s.running.len() != 1
            || !s.running.contains_key(app)
        {
            return false;
        }
    }
    if show_window(cx).is_none() {
        return false;
    }
    hub.0.borrow_mut().hidden_for_game = false;
    true
}

/// Quits if the app was started only for something that is over (a launch without a window, the quick launcher with no tray to stay in).
pub fn exit_if_idle(cx: &mut App) {
    if cx.has_global::<Hub>() {
        quit::maybe_exit_idle(cx);
    }
}

/// Whether the app has a tray icon to stay in with its window closed.
pub fn has_tray(cx: &App) -> bool {
    cx.try_global::<Hub>().is_some_and(|h| h.0.borrow().has_tray())
}

/// Rebuilds the tray menu (its labels follow the interface language).
pub fn refresh_tray(cx: &App) {
    if let Some(hub) = cx.try_global::<Hub>() {
        if let Some(tray) = &hub.0.borrow().tray {
            tray.refresh();
        }
    }
}

/// Called by `CollectionView::new`: the shared runtime plus a fresh stream of launch events (games already running are announced first).
pub fn attach_runtime(data_paths: &DataPaths, cx: &mut App) -> (Arc<GameRuntime>, UnboundedReceiver<LaunchEvent>) {
    let Some(hub) = cx.try_global::<Hub>().cloned() else {
        let (runtime, rx) = GameRuntime::new(data_paths.clone(), cx);
        return (Arc::new(runtime), rx);
    };
    let (tx, rx) = unbounded();
    let mut s = hub.0.borrow_mut();
    for (app_name, pid) in &s.running {
        let _ = tx.unbounded_send(LaunchEvent::Launching { app_name: app_name.clone() });
        if let Some((message, cancellable)) = s.steps.get(app_name) {
            let (message, cancellable) = (message.clone(), *cancellable);
            let _ = tx.unbounded_send(LaunchEvent::Preparing { app_name: app_name.clone(), message, cancellable });
        }
        if let Some(pid) = pid {
            let _ = tx.unbounded_send(LaunchEvent::Running { app_name: app_name.clone(), pid: *pid });
        }
    }
    s.subscriber = Some(tx);
    (s.runtime.clone(), rx)
}
