use gpui_kit::*;
use heronite_i18n::tr;
use heronite_launch::LaunchEvent;

use super::hub;
use super::launch::{launch, open_client};
use super::quit::{maybe_exit_idle, quit_on_launch, request_quit};
use super::window::{apply_window_flags, close_window_keep_alive, has_window, show_window};
use crate::system::cli::{Cli, LaunchRequest};
use crate::system::settings::OnGameStart;
use crate::system::single_instance::Message;
use crate::system::tray::TrayCmd;

pub(super) fn on_event(cx: &mut App, ev: LaunchEvent) {
    // When each game started running (console mode's Now Playing).
    crate::collection::note_launch_event(&ev);
    let hub = hub(cx);
    let (started, ended, settings) = {
        let mut s = hub.0.borrow_mut();
        // A game this run launched has just started (not one picked up again).
        let mut started = None;
        match &ev {
            LaunchEvent::Launching { app_name } => {
                s.running.entry(app_name.clone()).or_insert(None);
            }
            LaunchEvent::Preparing { app_name, message, cancellable } => {
                s.steps.insert(app_name.clone(), (message.clone(), *cancellable));
            }
            LaunchEvent::Running { app_name, pid } => {
                s.steps.remove(app_name);
                if s.running.insert(app_name.clone(), Some(*pid)) == Some(None) {
                    started = Some((app_name, *pid));
                }
            }
            LaunchEvent::Exited { app_name, .. } | LaunchEvent::Error { app_name, .. } => {
                s.steps.remove(app_name);
                s.running.remove(app_name);
            }
            LaunchEvent::Status { message, warning, .. } => {
                if s.window.is_none() {
                    if *warning {
                        log::warn!("{message}");
                    } else {
                        log::info!("{message}");
                    }
                }
            }
        }
        let delivered = s.subscriber.as_ref().is_some_and(|tx| tx.unbounded_send(ev.clone()).is_ok());
        let ended = matches!(ev, LaunchEvent::Exited { .. } | LaunchEvent::Error { .. });
        if !delivered {
            s.subscriber = None;
            if let LaunchEvent::Error { message, .. } = &ev {
                log::error!("{message}");
            }
        }
        (started, ended, s.settings())
    };
    // Before the post-game work, which takes the session (and its title) away.
    if !has_window(cx) {
        notify_without_window(cx, &ev);
        // Console mode's "Session ended" card waits for the window.
        crate::collection::remember_session_end(&ev);
    }
    // Window-independent consumers: post-game work and the Epic service.
    if let Some(session) = crate::services::session::get(cx) {
        session.update(cx, |s, cx| s.on_launch_event(&ev, cx));
    }
    if let Some(overlay) = crate::overlay::get(cx) {
        overlay.update(cx, |o, cx| o.on_launch_event(&ev, cx));
    }
    if let Some(replay) = crate::services::replay::get(cx) {
        replay.update(cx, |r, cx| r.on_launch_event(&ev, cx));
    }
    // A game that runs is checked live; one that ended is read again.
    if matches!(ev, LaunchEvent::Running { .. } | LaunchEvent::Exited { .. } | LaunchEvent::Error { .. }) {
        let achievements = crate::services::achievements::get(cx);
        achievements.update(cx, |a, cx| a.on_launch_event(&ev, cx));
    }
    tell_downloads(cx, &ev);
    tell_compression(cx, &ev);
    if !matches!(ev, LaunchEvent::Status { .. } | LaunchEvent::Preparing { .. }) {
        crate::quick_launch::running_changed(cx);
    }
    if let Some((app_name, pid)) = started {
        match settings.on_game_start {
            OnGameStart::StayOpen => {}
            OnGameStart::Close => quit_on_launch(cx, app_name.clone(), pid),
            OnGameStart::Minimize => {
                if crate::collection::launch_screen_covers(cx) {
                    hub.0.borrow_mut().hide_after_cover = true;
                } else if close_window_keep_alive(cx) {
                    hub.0.borrow_mut().hidden_for_game = true;
                }
            }
        }
    }
    if ended {
        // Nothing left for the launch screen to hide the window for.
        {
            let mut s = hub.0.borrow_mut();
            if s.running.is_empty() {
                s.hide_after_cover = false;
            }
        }
        restore_after_game(cx, settings.restore_after_game);
        maybe_exit_idle(cx);
    }
}

/// Console mode's launch screen left with the game running: the window closes now when minimize on launch waited for it (see [`on_event`]).
pub fn hide_after_cover(cx: &mut App) {
    let hub = hub(cx);
    {
        let mut s = hub.0.borrow_mut();
        if !std::mem::take(&mut s.hide_after_cover) || s.running.is_empty() {
            return;
        }
    }
    if close_window_keep_alive(cx) {
        hub.0.borrow_mut().hidden_for_game = true;
    }
}

/// Opens the window again once the last game it was closed for ended (with `restore`; else it stays in the tray until asked for).
fn restore_after_game(cx: &mut App, restore: bool) {
    let hub = hub(cx);
    {
        let mut s = hub.0.borrow_mut();
        if !s.hidden_for_game || !s.running.is_empty() {
            return;
        }
        s.hidden_for_game = false;
        if !restore || s.quitting {
            return;
        }
    }
    log::info!("game ended: opening the window again");
    show_window(cx);
}

/// The Epic service must not update a game while it is played (it queues the update once the game exits).
fn tell_downloads(cx: &mut App, ev: &LaunchEvent) {
    let Some(downloads) = crate::services::try_downloads(cx) else { return };
    let (app_name, running) = match ev {
        LaunchEvent::Launching { app_name } | LaunchEvent::Running { app_name, .. } => (app_name, true),
        LaunchEvent::Exited { app_name, .. } | LaunchEvent::Error { app_name, .. } => (app_name, false),
        LaunchEvent::Status { .. } | LaunchEvent::Preparing { .. } => return,
    };
    downloads.update(cx, |d, cx| d.game_running(app_name, running, cx));
}

fn tell_compression(cx: &mut App, ev: &LaunchEvent) {
    let Some(compression) = crate::services::compression::get(cx) else { return };
    let (app_name, running) = match ev {
        LaunchEvent::Launching { app_name } | LaunchEvent::Running { app_name, .. } => (app_name, true),
        LaunchEvent::Exited { app_name, .. } | LaunchEvent::Error { app_name, .. } => (app_name, false),
        LaunchEvent::Status { .. } | LaunchEvent::Preparing { .. } => return,
    };
    compression.update(cx, |c, cx| c.set_game_running(app_name, running, cx));
}

/// With the window closed to the tray nobody sees toasts: problems of a launch (it failed, cloud saves could not be synced, the game closed right after starting, with its cause when the diagnosis knows it) become notifications.
fn notify_without_window(cx: &App, ev: &LaunchEvent) {
    match ev {
        LaunchEvent::Exited { app_name, elapsed, away, exit, stopped, .. } => {
            // How long the game ran, its time in the background included.
            let ran = *elapsed + *away;
            // A game that ended well within seconds says nothing.
            let Some(failed) = heronite_launch::failed_launch(*exit, *stopped, ran) else { return };
            let title = hub(cx).0.borrow().runtime.session_info(app_name).map_or_else(|| app_name.clone(), |s| s.title);
            let paths = hub(cx).0.borrow().data_paths.clone();
            let (app_name, ended) = (app_name.clone(), crate::diagnosis::Ended { elapsed: ran, exit: *exit });
            let spawned = std::thread::Builder::new().name("launch-diagnosis".into()).spawn(move || {
                let lib = heronite_data::Library::load_with(&paths, true).ok();
                let game = lib.as_ref().and_then(|l| l.games.iter().find(|g| g.app_name == app_name));
                let report = game.and_then(|g| crate::diagnosis::gather(&paths, g, Some(ended), None));
                let text = match report {
                    Some(r) if r.opens_by_itself() => crate::diagnosis::text::summary(&r),
                    _ => crate::runtime::failed_launch_message(&title, failed),
                };
                crate::system::notify::send("Heronite", text);
            });
            if let Err(e) = spawned {
                log::warn!("launch diagnosis: {e}");
            }
        }
        LaunchEvent::Error { message, .. } => crate::system::notify::send("Heronite", message.clone()),
        LaunchEvent::Status { message, warning: true, .. } => crate::system::notify::send("Heronite", message.clone()),
        _ => {}
    }
}

pub fn on_tray_cmd(cx: &mut App, cmd: TrayCmd) {
    log::info!("tray: {cmd:?}");
    match cmd {
        TrayCmd::Show => show_from_tray(cx),
        TrayCmd::Toggle => {
            let open = hub(cx).0.borrow().window.is_some();
            if open {
                close_window_keep_alive(cx);
            } else {
                show_from_tray(cx);
            }
        }
        TrayCmd::Quit => request_quit(cx),
        TrayCmd::Launch(app_name) => launch(cx, LaunchRequest { app_name, ..Default::default() }, true, false),
        #[cfg(windows)]
        TrayCmd::Menu(menu) => {
            let (x, y) = (menu.x, menu.y);
            let native: std::rc::Rc<dyn Fn(&mut App)> = std::rc::Rc::new(move |cx| {
                if let Some(tray) = hub(cx).0.borrow().tray.as_ref() {
                    tray.show_native_menu(x, y);
                }
            });
            if let Err(e) = crate::system::tray::open_menu(cx, &menu, native.clone()) {
                log::warn!("tray: Heronite's menu did not open ({e:#}); the Windows one instead");
                native(cx);
            }
        }
    }
}

/// [`show_window`] for the tray.
fn show_from_tray(cx: &mut App) {
    let opening = hub(cx).0.borrow().window.is_none();
    show_window(cx);
    if cfg!(windows) && opening {
        let handle = hub(cx).0.borrow().window.as_ref().map(|w| w.handle);
        if let Some(handle) = handle {
            handle.update(cx, |_, window, _| window.activate_window()).ok();
        }
    }
}

/// `heronite://stop`: closes the game when it runs here (a Sunshine stream of it ended); anything else running is left alone.
fn stop_game(cx: &mut App, req: &crate::system::cli::LaunchRequest) {
    stop_running(cx, &req.app_name);
}

/// Closes the game `app_name` when it runs here (`heronite://stop`, the quick launcher).
pub fn stop_running(cx: &mut App, app_name: &str) {
    let hub = hub(cx);
    let (running, runtime) = {
        let s = hub.0.borrow();
        (s.running.contains_key(app_name), s.runtime.clone())
    };
    if !running {
        log::info!("stop request for {app_name}: not running");
        return;
    }
    log::info!("stop request: closing {app_name}");
    if !runtime.stop(app_name) {
        runtime.force_clear(app_name);
    }
}

/// `heronite://screenshot`: captures the running game like the screenshot shortcut does, and says why when there is nothing to capture (the key that asked is bound outside the app: silence would look like a broken bind).
fn take_screenshot(cx: &mut App) {
    use heronite_media::capture::{CaptureOutcome, SkipReason};
    let Some(capture) = crate::services::session::capture_of(cx) else {
        log::info!("screenshot request: no game was started");
        crate::system::notify::send("Heronite", tr!("No game to capture"));
        return;
    };
    log::info!("screenshot request");
    cx.background_spawn(async move {
        match capture.capture_requested() {
            // The service shows what it saved and why a capture failed.
            CaptureOutcome::Saved(_) | CaptureOutcome::Failed(_) | CaptureOutcome::Skipped(SkipReason::Busy) => {}
            CaptureOutcome::Skipped(SkipReason::FolderNotConfigured) => {
                crate::system::notify::send(
                    "Heronite",
                    tr!("Choose a screenshots folder in {place}", place = crate::pages::settings::Section::Screenshots.place()),
                );
            }
            CaptureOutcome::Skipped(_) => crate::system::notify::send("Heronite", tr!("No game to capture")),
        }
    })
    .detach();
}

/// `heronite://ext/<id>/...`: handed to the extension `id` as a `uri` event (never as a user's gesture).
pub(super) fn open_ext_uri(cx: &mut App, uri: crate::system::cli::ExtUri) {
    log::info!("address for the extension {}: /{}", uri.ext_id, uri.path);
    let service = crate::services::extensions::extensions_service(cx);
    service.update(cx, |s, cx| s.open_uri(&uri.ext_id, &uri.path, uri.query, cx));
}

pub(super) fn on_message(cx: &mut App, msg: Message) {
    if hub(cx).0.borrow().quitting {
        log::info!("request from another invocation ignored: quitting");
        return;
    }
    // The activation token is a credential: logged only as there or not.
    // OAuthCallback also redacts its fields when formatted.
    let logged = Message { activation_token: msg.activation_token.as_ref().map(|_| "…".into()), ..msg.clone() };
    log::info!("request from another invocation: {logged:?}");
    if let Some(callback) = msg.itch_oauth.clone() {
        let downloads = crate::services::downloads(cx);
        downloads.update(cx, |service, cx| service.itch_oauth_callback(callback, cx));
    }
    if let Some(req) = &msg.stop {
        stop_game(cx, req);
        if msg.launch.is_none() {
            return;
        }
    }
    if msg.quick_launch {
        // An older instance reads this as a plain start and shows its window.
        crate::quick_launch::toggle_with(cx, msg.activation_token.clone());
        if msg.launch.is_none() && msg.open_client.is_none() {
            return;
        }
    }
    if let Some(uri) = msg.ext_uri.clone() {
        open_ext_uri(cx, uri);
        if msg.launch.is_none() && msg.open_client.is_none() {
            return;
        }
    }
    if msg.screenshot {
        take_screenshot(cx);
        if msg.launch.is_none() && msg.open_client.is_none() {
            return;
        }
    }
    let hide_setting = hub(cx).0.borrow_mut().settings().hide_window_on_protocol_launch;
    let cli = Cli { launch: msg.launch.clone(), open_client: msg.open_client, no_gui: msg.no_gui, ..Default::default() };
    let hide = cli.hide_window(hide_setting);
    if !hide {
        apply_window_flags(cx, msg.console, msg.fullscreen, false);
    }
    if let Some(client) = msg.open_client {
        open_client(cx, client, false);
    }
    if let Some(link) = msg.mod_link {
        show_window(cx);
        crate::services::mods::open_link(cx, link);
        return;
    }
    match msg.launch {
        // A shortcut of a store client asks for the client only.
        None if msg.open_client.is_some() => {}
        // Heroic's `second-instance`: show the window unless the launch hides it.
        None => {
            show_window(cx);
        }
        Some(req) => launch(cx, req, hide, true),
    }
}
