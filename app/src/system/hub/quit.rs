use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use gpui_kit::*;
use heronite_i18n::{tr, trn};

use super::hub;
use super::window::{close_window_keep_alive, save_placement, show_window};
use crate::system::settings::OnGameStart;

/// Games the launcher tracks, post-game work, and installs that cannot resume.
struct Pending {
    titles: Vec<String>,
    busy: bool,
    install: Option<String>,
}

impl Pending {
    fn nothing(&self) -> bool {
        self.titles.is_empty() && !self.busy && self.install.is_none()
    }
}

fn running_install(cx: &App) -> Option<String> {
    let script = crate::services::script_install::running_title(cx);
    #[cfg(target_os = "linux")]
    if crate::services::xbox_library_started(cx).is_some_and(|s| s.read(cx).building.is_some()) {
        return Some(script.map_or_else(|| "Xodus".into(), |title| format!("{title}, Xodus")));
    }
    script
}

fn pending_work(cx: &App) -> Pending {
    let hub = hub(cx);
    let (running, runtime) = {
        let s = hub.0.borrow();
        (s.running.keys().cloned().collect::<Vec<_>>(), s.runtime.clone())
    };
    let mut titles: Vec<String> =
        running.into_iter().map(|app| runtime.session_info(&app).map(|i| i.title).filter(|t| !t.is_empty()).unwrap_or(app)).collect();
    titles.sort();
    Pending { titles, busy: crate::services::session::busy(), install: running_install(cx) }
}

/// Opens the quit confirmation in the existing main window.
fn ask_quit_confirm(cx: &mut App, pending: Pending) -> bool {
    let hub = hub(cx);
    let (view, tray) = {
        let s = hub.0.borrow();
        (s.window.as_ref().map(|w| w.view.clone()), s.has_tray())
    };
    let Some(view) = view else { return false };
    view.update(cx, |v, cx| v.system_quit_confirm(pending.titles, pending.busy, pending.install, tray, cx)).is_ok()
}

/// The close button was pressed (called by the platform before the window goes away).
pub(super) fn allow_user_close(cx: &mut App) -> bool {
    let hub = hub(cx);
    let stays_alive = {
        let mut s = hub.0.borrow_mut();
        if s.quitting {
            return true;
        }
        let settings = s.settings();
        s.has_tray() && (s.hiding || settings.exit_to_tray)
    };
    if stays_alive {
        return true;
    }
    let pending = pending_work(cx);
    if pending.nothing() {
        return true;
    }
    log::info!(
        "close requested while {} game(s) run (post-game work: {}, install: {:?}): asking",
        pending.titles.len(),
        pending.busy,
        pending.install
    );
    // Never `show_window` from here: the window is being updated right now.
    ask_quit_confirm(cx, pending);
    false
}

/// Give short-lived launchers time to fail or hand off to the game. Leave the
/// normal quit path in charge of checkpointing and shutting down the tray.
pub(super) fn quit_on_launch(cx: &mut App, app_name: String, pid: u32) {
    cx.spawn(async move |cx| {
        cx.background_executor().timer(Duration::from_millis(2500)).await;
        while cx.update(|cx| {
            let hub = hub(cx);
            let mut s = hub.0.borrow_mut();
            if s.quitting || s.running.get(&app_name) != Some(&Some(pid)) || s.settings().on_game_start != OnGameStart::Close {
                return false;
            }
            let window = s.window.as_ref().and_then(|w| w.view.upgrade());
            // Another launch may still be preparing, or a previous game uploading its saves.
            if s.running.keys().any(|app| !s.runtime.game_is_playing(app))
                || window.is_some_and(|v| v.read(cx).launch_screen_waiting(&app_name))
                || crate::services::session::busy()
                || running_install(cx).is_some()
            {
                return true;
            }
            drop(s);
            graceful_quit(cx);
            false
        }) {
            cx.background_executor().timer(Duration::from_millis(500)).await;
        }
    })
    .detach();
}

/// A user's quit (tray menu, a window closed by other means).
pub fn request_quit(cx: &mut App) {
    if hub(cx).0.borrow().quitting {
        return;
    }
    let pending = pending_work(cx);
    if pending.nothing() {
        return graceful_quit(cx);
    }
    log::info!(
        "quit requested while {} game(s) run (post-game work: {}, install: {:?}): asking",
        pending.titles.len(),
        pending.busy,
        pending.install
    );
    // The window may be hidden (tray): bring it up for the question.
    let asked = show_window(cx).is_some() && ask_quit_confirm(cx, pending);
    if !asked {
        log::warn!("could not show the quit confirmation: quitting");
        graceful_quit(cx);
    }
}

/// The confirmation's "Quit anyway".
pub fn quit_anyway(cx: &mut App) {
    graceful_quit(cx);
}

/// The confirmation's "Keep running in tray": the window goes, the app and the games stay.
pub fn keep_in_tray(cx: &mut App) {
    // The click that asked is being handled inside the window: close it after.
    cx.defer(|cx| {
        if !close_window_keep_alive(cx) {
            log::warn!("could not hide the window to the tray");
        }
    });
}

/// What to start once the app has quit: the updated AppImage, or this app again.
static RELAUNCH: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Work for the moment the app has quit, before a restart ([`run_on_quit`]).
pub type OnQuit = Box<dyn FnOnce(bool) -> bool + Send>;

static ON_QUIT: Mutex<Option<OnQuit>> = Mutex::new(None);

/// Sets (or clears) what runs once the app has quit: the Windows setup of a downloaded update, which waits for this process to end.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn run_on_quit(work: Option<OnQuit>) {
    *ON_QUIT.lock().unwrap_or_else(|e| e.into_inner()) = work;
}

/// What a restart would leave behind now: a running game or post-game work (`None` = the app can restart).
pub fn restart_blocker(cx: &App) -> Option<String> {
    cx.try_global::<super::Hub>()?;
    let Pending { titles, busy, install } = pending_work(cx);
    match titles.as_slice() {
        [] if busy => Some(tr!("Saving after your game").into()),
        [] => install.map(|title| tr!("{title} is being installed", title)),
        [one] => Some(tr!("{title} is running", title = one)),
        _ => Some(trn!(titles.len(), "{n} game is running", "{n} games are running")),
    }
}

/// Quits gracefully and starts `appimage` (the installed update, or this app) at the end.
pub fn restart_into(appimage: PathBuf, cx: &mut App) {
    if hub(cx).0.borrow().quitting {
        return;
    }
    if let Some(why) = restart_blocker(cx) {
        log::warn!("restart for the update refused: {why}");
        return;
    }
    log::info!("restarting into {}", appimage.display());
    *RELAUNCH.lock().unwrap_or_else(|e| e.into_inner()) = Some(appimage);
    graceful_quit(cx);
}

/// Quits gracefully and starts this app again (a setting it reads only at start changed): the AppImage it runs from, else its executable.
pub fn restart_now(cx: &mut App) {
    match crate::system::own_exe::own_executable() {
        Some(exe) => restart_into(exe, cx),
        None => log::warn!("restart: this app's executable was not found"),
    }
}

/// Runs the [`run_on_quit`] work, then starts the updated AppImage (or this app) if a restart asked for it and that work did not.
pub fn relaunch_if_requested() {
    let path = RELAUNCH.lock().unwrap_or_else(|e| e.into_inner()).take();
    let work = ON_QUIT.lock().unwrap_or_else(|e| e.into_inner()).take();
    if work.is_some_and(|run| run(path.is_some())) {
        return;
    }
    let Some(path) = path else { return };
    match heronite_update::relaunch::relaunch(&path) {
        Ok(pid) => log::info!("started {} (pid {pid})", path.display()),
        Err(e) => log::error!("could not start {}: {e}", path.display()),
    }
}

/// How long the Epic queue gets to stop its process after the pause request.
const EPIC_STOP_WAIT: Duration = Duration::from_secs(5);
/// A quit that has not finished by then is forced (a stuck step).
const QUIT_WATCHDOG: Duration = Duration::from_secs(15);

/// Ends the app in order, without asking, and never blocks the UI thread: stop accepting second invocations, save the running games' playtime, pause the Epic queue (its element stays queued and resumes at the next start), shut the tray, then end the loop.
pub(super) fn graceful_quit(cx: &mut App) {
    let hub = hub(cx);
    let (runtime, tray) = {
        let mut s = hub.0.borrow_mut();
        if s.quitting {
            return;
        }
        s.quitting = true;
        (s.runtime.clone(), s.tray.take())
    };
    log::info!("quitting");
    // A quit (a restart for an update too) is no failed start, however soon it comes: the start guard's file goes before anything that may hang (unless an extension's boot intro has covered the window all along).
    crate::system::start_guard::quit("quitting");
    // The window stays open while the app quits: a move or resize still waiting for its timer is written now.
    save_placement(cx);
    crate::system::signals::quit_started();
    // A second process from now on finds no socket instead of a dying listener.
    crate::system::single_instance::close_active();
    if let Some(t) = tray {
        t.shutdown();
    }
    #[cfg(target_os = "linux")]
    let controller_paths = heronite_data::AppPaths::for_data(&hub.0.borrow().data_paths);
    // Stops the current encode at once; the next start resumes the queue.
    crate::services::compression::shutdown(cx);
    #[cfg(target_os = "linux")]
    if let Some(cancel) = crate::services::xbox_library_started(cx).and_then(|s| s.read(cx).building.clone()) {
        cancel.request();
    }
    // The replay recorder ends (it saves nothing).
    crate::services::replay::shutdown(cx);
    // A cloud upload stops; the next start sends what it had not.
    crate::services::sync::shutdown(cx);
    // MangoHud's HUD shows again where the in-game overlay hid it (below).
    let mangohud = crate::overlay::take_mangohud_record(cx);
    let hotkeys = [crate::overlay::take_hotkey(cx), crate::services::replay::take_hotkey(cx), crate::quick_launch::take_hotkey(cx)];
    // Running extensions hear `shutdown`, then their processes end (below).
    let extensions = crate::services::extensions::shutdown_handle(cx);
    let stop_hook = crate::services::hooks::heronite_stopping(cx);
    let downloads = crate::services::try_downloads(cx);
    if let Some(d) = &downloads {
        // Only asks (legendary gets SIGTERM); waited for below.
        d.update(cx, |d, _| d.pause_for_shutdown());
    }
    // If a step hangs, the process still ends.
    let _ = std::thread::Builder::new().name("quit-watchdog".into()).spawn(|| {
        std::thread::sleep(QUIT_WATCHDOG);
        log::error!("the quit did not finish in {QUIT_WATCHDOG:?}: exiting");
        relaunch_if_requested();
        std::process::exit(0);
    });
    cx.spawn(async move |cx| {
        // First, so no slow step below can leave it out.
        if let Some(start) = stop_hook {
            cx.background_spawn(async move { start() }).await;
        }
        // Removes the overlay's and the replay's keyboard shortcuts from the desktop.
        if hotkeys.iter().any(Option::is_some) {
            cx.background_spawn(async move { drop(hotkeys) }).await;
        }
        if let Some(record) = mangohud {
            cx.background_spawn(async move { heronite_overlay::mangohud::restore_recorded(&record) }).await;
        }
        let saved = cx.background_spawn(async move { runtime.checkpoint_all() }).await;
        #[cfg(target_os = "linux")]
        cx.background_spawn(async move { heronite_input::shutdown(&controller_paths) }).await;
        if let Some(manager) = extensions {
            cx.background_spawn(async move { crate::services::extensions::shutdown_blocking(&manager) }).await;
        }
        if saved > 0 {
            log::info!("saved the playtime of {saved} running game(s)");
        }
        if let Some(d) = downloads {
            let deadline = Instant::now() + EPIC_STOP_WAIT;
            while !cx.update(|cx| d.read(cx).queue_idle()) {
                if Instant::now() >= deadline {
                    log::warn!("the Epic queue did not stop in {EPIC_STOP_WAIT:?}; legendary is stopped when the app exits");
                    break;
                }
                cx.background_executor().timer(Duration::from_millis(50)).await;
            }
        }
        log::info!("goodbye");
        cx.update(|cx| cx.quit());
    })
    .detach();
}

/// The post-game work of a session finished: a headless launch can exit now.
pub fn post_game_idle(cx: &mut App) {
    maybe_exit_idle(cx);
}

pub(super) fn maybe_exit_idle(cx: &mut App) {
    let hub = hub(cx);
    let idle = {
        let s = hub.0.borrow();
        s.exit_when_idle && s.window.is_none() && s.running.is_empty() && s.clients_followed == 0 && !crate::services::session::busy()
    } && !crate::quick_launch::busy(cx);
    if idle {
        log::info!("nothing left to follow and no window was shown: exiting");
        graceful_quit(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::{relaunch_if_requested, run_on_quit, ON_QUIT, RELAUNCH};
    use std::sync::{Arc, Mutex};

    #[test]
    fn the_quit_work_runs_once_and_can_take_over_the_restart() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let record = |takes_over: bool| {
            let seen = seen.clone();
            Some(Box::new(move |restart: bool| {
                seen.lock().unwrap().push(restart);
                takes_over
            }) as super::OnQuit)
        };
        run_on_quit(record(false));
        relaunch_if_requested();
        relaunch_if_requested();
        assert_eq!(*seen.lock().unwrap(), [false]);

        run_on_quit(record(true));
        *RELAUNCH.lock().unwrap() = Some("C:/nonexistent/heronite-rs.exe".into());
        relaunch_if_requested();
        assert_eq!(*seen.lock().unwrap(), [false, true]);
        assert!(RELAUNCH.lock().unwrap().is_none() && ON_QUIT.lock().unwrap().is_none());

        run_on_quit(record(true));
        run_on_quit(None);
        relaunch_if_requested();
        assert_eq!(seen.lock().unwrap().len(), 2, "cleared");
    }
}
