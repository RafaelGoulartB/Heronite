//! Launch requests (CLI, protocol URLs, tray, other instances), with or without a window,
//! and the store clients their shortcuts open (`--open-client`).

use std::sync::atomic::Ordering;
use std::sync::Arc;

use gpui_kit::*;
use heronite_data::clients::Client;
use heronite_data::{CollectionGame, Library};
use heronite_i18n::tr;

use super::quit::maybe_exit_idle;
use super::window::{close_window_keep_alive, show_window};
use super::{hub, EXIT_CODE};
use crate::services::launch_blocker::launch_blocker;
use crate::system::cli::{LaunchRequest, RUNNERS};

/// Keys of the library entries a request may mean, in search order.
pub fn candidate_keys(req: &LaunchRequest) -> Vec<String> {
    match &req.runner {
        Some(r) => vec![format!("{r}_{}", req.app_name)],
        None => RUNNERS.iter().map(|r| format!("{r}_{}", req.app_name)).collect(),
    }
}

fn find_game(lib: &Library, req: &LaunchRequest) -> Option<Arc<CollectionGame>> {
    candidate_keys(req).iter().find_map(|k| lib.get(k)).cloned()
}

/// Launches `req`. `hide`: keep the window out of it (headless launch);
/// `close_visible`: with `hide`, also close an open window (Heroic hides it)
/// when there is a tray to come back from.
pub(super) fn launch(cx: &mut App, req: LaunchRequest, hide: bool, close_visible: bool) {
    log::info!("launch request: {req:?} hide={hide}");
    if !req.args.is_empty() || req.alt_exe.is_some() {
        log::warn!("launch arguments / altExe from the URL are not supported yet and are ignored");
    }
    if hide {
        if close_visible && close_window_keep_alive(cx) {
            log::info!("window hidden for the launch");
        }
        launch_headless(cx, req);
    } else if let Some(view) = show_window(cx) {
        let _ = view.update(cx, |v, cx| v.system_launch(req, cx));
    }
}

fn launch_headless(cx: &mut App, req: LaunchRequest) {
    let data_paths = hub(cx).0.borrow().data_paths.clone();
    cx.spawn(async move |cx| {
        let (h, r) = (data_paths, req.clone());
        let found = cx
            .background_spawn(async move {
                Library::load(&h)
                    .map(|lib| find_game(&lib, &r))
                    .map_err(|e| tr!("Could not read the library: {error}", error = format!("{e:#}")))
            })
            .await;
        cx.update(|cx| on_headless_game(cx, req, found));
    })
    .detach();
}

fn fail(cx: &mut App, message: String) {
    log::error!("{message}");
    EXIT_CODE.store(1, Ordering::Relaxed);
    let hub = hub(cx);
    let view = hub.0.borrow().window.as_ref().map(|w| w.view.clone());
    match view {
        Some(view) => {
            let _ = view.update(cx, |v, cx| v.system_toast(message, true, cx));
        }
        // Nobody sees a toast; a one-shot launch exits right after, so wait
        // for the notification to be handed over. An instance that stays (in
        // the tray, the quick launcher's) does not block for it.
        None if hub.0.borrow().exit_when_idle => {
            crate::system::notify::send_and_wait("Heronite", message, std::time::Duration::from_secs(2))
        }
        None => crate::system::notify::send("Heronite", message),
    }
    maybe_exit_idle(cx);
}

fn on_headless_game(cx: &mut App, req: LaunchRequest, found: Result<Option<Arc<CollectionGame>>, String>) {
    let game = match found {
        Err(e) => return fail(cx, e),
        Ok(None) => return fail(cx, tr!("Could not find the game {name} in the library", name = req.app_name)),
        Ok(Some(g)) => g,
    };
    if !game.installed {
        // Heroic asks to install it (and shows the window for that).
        log::info!("{} is not installed: showing the window", game.title);
        if let Some(view) = show_window(cx) {
            let _ = view.update(cx, |v, cx| v.system_launch(req, cx));
        }
        return;
    }
    play_game(cx, game);
}

/// Plays the installed `game` without showing the window: launch requests,
/// the tray's recent games and the quick launcher. Problems become a toast
/// in the window when there is one, else a notification.
pub fn play_game(cx: &mut App, game: Arc<CollectionGame>) {
    let hub = hub(cx);
    let (runtime, fake, running) = {
        let s = hub.0.borrow();
        (s.runtime.clone(), s.fake_launch, s.running.contains_key(&game.app_name))
    };
    if running {
        log::info!("{} is already running", game.title);
        return;
    }
    // The Play button deals with these in its dialogs; with no window the
    // user is told instead (an update does not stop a launch here).
    if let Some(message) = launch_blocker(cx, &game).and_then(|b| b.refusal(&game.title)) {
        return fail(cx, message);
    }
    if fake {
        log::info!("[fake-launch] headless {} ({}/{})", game.title, game.runner, game.app_name);
        maybe_exit_idle(cx);
        return;
    }
    // `--no-gui` skips legendary's version check (Heroic does the same).
    let result = if game.runner == "legendary" { runtime.play_skip_version_check(&game) } else { runtime.play(&game) };
    match result {
        Ok(()) => {
            hub.0.borrow_mut().running.entry(game.app_name.clone()).or_insert(None);
        }
        Err(e) => fail(cx, tr!("Could not launch {title}: {error}", title = game.title, error = e)),
    }
}

/// Opens `client` (`--open-client`, from its shortcut), never the window.
/// `started_for_it`: this process was started only for this (it exits once
/// the client is open); otherwise the app's service opens it and follows it
/// as if opened from its page.
pub(super) fn open_client(cx: &mut App, client: Client, started_for_it: bool) {
    log::info!("open request: {}", client.name());
    if hub(cx).0.borrow().fake_launch {
        log::info!("[fake-launch] {}", client.name());
        maybe_exit_idle(cx);
        return;
    }
    if !started_for_it || !hub(cx).0.borrow().exit_when_idle {
        crate::services::clients(cx).update(cx, |s, cx| s.open_from_shortcut(client, cx));
        return;
    }
    let paths = hub(cx).0.borrow().data_paths.clone();
    // In a Flatpak the client runs in this process's sandbox, which is torn
    // down when the process exits: wait for the client there. Elsewhere it
    // outlives the app, which exits at once.
    let wait = heronite_platform::flatpak::active();
    if wait {
        hub(cx).0.borrow_mut().clients_followed += 1;
    }
    cx.spawn(async move |cx| {
        let home = crate::env::home().unwrap_or_else(|| "/".into());
        let opened = cx
            .background_spawn(async move {
                let mut child = heronite_clients::run::open(&paths, client, &home)?;
                if wait {
                    let _ = child.wait();
                }
                Ok::<(), String>(())
            })
            .await;
        cx.update(|cx| {
            if wait {
                hub(cx).0.borrow_mut().clients_followed -= 1;
            }
            match opened {
                Ok(()) => maybe_exit_idle(cx),
                Err(e) => fail(cx, tr!("Could not open {client}: {error}", client = client.name(), error = e)),
            }
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::{candidate_keys, LaunchRequest};

    #[test]
    fn candidate_keys_follow_runner_order() {
        let r = LaunchRequest { runner: Some("gog".into()), app_name: "123".into(), ..Default::default() };
        assert_eq!(candidate_keys(&r), vec!["gog_123"]);
        let r = LaunchRequest { runner: None, app_name: "Quail".into(), ..Default::default() };
        assert_eq!(candidate_keys(&r), vec!["legendary_Quail", "gog_Quail", "nile_Quail", "itch_Quail", "sideload_Quail", "zoom_Quail"]);
    }
}
