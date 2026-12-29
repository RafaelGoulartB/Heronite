use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::channel::mpsc::{unbounded, UnboundedReceiver};
use futures::StreamExt;
use gpui_kit::*;
use heronite_data::DataPaths;

use super::debug::debug_hooks;
use super::events::{on_event, on_message, on_tray_cmd};
use super::launch::{launch, open_client};
use super::quit::graceful_quit;
use super::window::{apply_window_flags, on_window_closed, show_window, show_window_for};
use super::{hub, Hub, State};
use crate::runtime::GameRuntime;
use crate::system::cli::Cli;
use crate::system::settings::SysSettings;
use crate::system::single_instance::Message;
use crate::system::tray;

/// How long a start with the session waits for the bar's tray before it behaves as if there were none (the bar starts alongside the app).
const TRAY_HOST_WAIT: Duration = Duration::from_secs(20);

/// Sets everything up and opens the first window (unless the invocation or the settings ask for none).
pub fn init(
    cx: &mut App,
    cli: Cli,
    started: Instant,
    messages: Option<UnboundedReceiver<Message>>,
    signals: Option<UnboundedReceiver<i32>>,
) {
    let data_paths = DataPaths::detect();
    let settings = SysSettings::load(&data_paths);
    // The tray needs the saved theme even when startup opens no window.
    crate::theme::set_appearance(heronite_data::appearance::Appearance::load(&heronite_data::AppPaths::for_data(&data_paths)));
    crate::theme::set_ext_sections(heronite_data::appearance::ExtSections::load(&heronite_data::AppPaths::for_data(&data_paths)));
    // Every window opens at the interface scale.
    crate::system::ui_scale::init();
    // Points the entry at this executable (a new AppImage may live elsewhere), or removes one left behind while the setting is off.
    let (autostart_paths, autostart_on) = (data_paths.clone(), settings.start_with_system);
    std::thread::spawn(move || {
        crate::system::autostart::sync(&autostart_paths, autostart_on);
        crate::system::protocol::sync(&autostart_paths);
        crate::system::notify::register(&autostart_paths);
        #[cfg(target_os = "linux")]
        crate::system::desktop_entry::sync(&autostart_paths);
    });
    let (runtime, events) = GameRuntime::new(data_paths.clone(), cx);
    let runtime = Arc::new(runtime);
    let adopting = runtime.clone();
    let summoning = runtime.clone();
    // Post-game work (backup, capture session) runs here, with or without a window.
    crate::services::session::init(cx, data_paths.clone(), runtime.clone());
    crate::services::hooks::init(cx, &data_paths);
    // The general extensions hear the games start and stop and run their background schedules with or without a window; `--ext-dev` folders are registered with them.
    crate::services::extensions::set_dev_folders(cli.ext_dev.clone());
    crate::services::extensions::init(cx, false);
    crate::overlay::init(cx, data_paths.clone(), runtime.clone());
    crate::services::replay::init(cx, data_paths.clone(), runtime.clone());
    // The app's Wine Manager, and the automatic update of the -latest builds.
    crate::services::proton_setup::init(cx);

    let (tray_tx, tray_rx) = unbounded();
    // Started with the session, the app may come before the bar's tray: the icon waits for it (see `wait_for_tray_host`).
    let wait_for_host = cli.autostart;
    let tray = (!settings.no_tray_icon && !crate::env::flag("HERONITE_NO_TRAY"))
        .then(|| {
            tray::spawn(
                data_paths.clone(),
                settings.dark_tray_icon,
                settings.exit_to_tray,
                settings.max_recent,
                false,
                wait_for_host,
                tray_tx.clone(),
            )
        })
        .flatten();
    let tray_pending = tray.as_ref().is_some_and(|t| !t.host_online());
    let fake_tray = crate::env::flag("HERONITE_DEBUG_FAKE_TRAY");
    let tray_alive = tray.is_some() || fake_tray;

    let debug_hidden = crate::env::flag("HERONITE_DEBUG_START_HIDDEN");
    let hide = cli.hide_window(settings.hide_window_on_protocol_launch);
    let quick_launch = cli.quick_launch || crate::quick_launch::debug_requested();
    // "Start minimized" only for the start that comes with the session.
    let start_in_tray = (cli.autostart && settings.start_in_tray && tray_alive) || debug_hidden;
    // `--console` / `--fullscreen` show the window even when it would start in the tray.
    let want_window = !hide && !quick_launch && (cli.wants_window() || !start_in_tray);
    // Nothing would keep the app reachable: show the window after all.
    let one_shot = cli.launch.is_some() || cli.open_client.is_some();
    let unreachable = !want_window && !tray_alive && !one_shot && !debug_hidden && !quick_launch;
    // Without a tray the quick launcher's start ends with it (or with the game it started).
    let exit_when_idle = (one_shot || (quick_launch && !tray_alive)) && !want_window && !start_in_tray;

    cx.set_global(Hub(Rc::new(RefCell::new(State {
        data_paths: data_paths.clone(),
        runtime,
        window: None,
        subscriber: None,
        running: HashMap::new(),
        steps: HashMap::new(),
        tray,
        fake_tray,
        exit_when_idle,
        clients_followed: 0,
        hiding: false,
        hidden_for_game: false,
        hide_after_cover: false,
        quitting: false,
        fake_launch: crate::env::flag("HERONITE_DEBUG_FAKE_LAUNCH"),
        // The first window opens fullscreen right away.
        fullscreen: cli.fullscreen && !hide,
        settings,
        settings_stamp: data_paths.global_config().metadata().and_then(|m| m.modified()).ok(),
        placement: Default::default(),
    }))));
    STARTED.with(|s| s.set(Some(started)));
    if !exit_when_idle {
        crate::services::hooks::heronite_started(cx);
    }

    cx.spawn(async move |cx| {
        let mut events = events;
        while let Some(ev) = events.next().await {
            cx.update(|cx| on_event(cx, ev));
        }
    })
    .detach();

    cx.spawn(async move |cx| {
        let mut rx = tray_rx;
        while let Some(cmd) = rx.next().await {
            cx.update(|cx| on_tray_cmd(cx, cmd));
        }
    })
    .detach();

    if let Some(mut rx) = messages {
        cx.spawn(async move |cx| {
            while let Some(msg) = rx.next().await {
                cx.update(|cx| on_message(cx, msg));
            }
        })
        .detach();
    }

    // SIGTERM / SIGINT / SIGHUP: quit without asking.
    if let Some(mut rx) = signals {
        cx.spawn(async move |cx| {
            while let Some(signal) = rx.next().await {
                cx.update(|cx| {
                    log::info!("quitting because of signal {signal}");
                    graceful_quit(cx);
                });
            }
        })
        .detach();
    }

    cx.on_window_closed(on_window_closed).detach();
    // Windows ends the process right after these callbacks at log-off or shutdown, without the graceful quit: the start guard's file goes here too (the same rule as any quit).
    cx.on_app_quit(|_| {
        crate::system::start_guard::quit("the app quit");
        async {}
    })
    .detach();

    // The Epic service (download queue, startup update check, auto-updates), the capture compression, the app's own updates and the scheduled backup belong to the app, not to the window.
    if !hub(cx).0.borrow().exit_when_idle || quick_launch {
        crate::services::downloads(cx);
        // The store clients under Wine: looks at them a few seconds from now.
        crate::services::clients(cx);
        crate::services::compression::init(cx, data_paths.clone());
        crate::services::update::init(cx, heronite_data::AppPaths::for_data(&data_paths));
        crate::services::upkeep::init(cx, data_paths.clone());
        crate::services::recomps::init(cx);
        crate::services::sync::init(cx, data_paths.clone());
        // The extension lists (their revocations) are read from the network now and then.
        crate::services::extensions::init(cx, true);
    }
    // Its keyboard shortcut works while the app runs: in the tray, and in a one-shot launch too, which takes the other invocations' requests (the overlay's and the replay's shortcuts work there as well) and may open the window, whose Settings set the shortcut through this service.
    crate::quick_launch::init(cx, &data_paths);
    // Games still running from before the app restarted; after the services above, which follow running games through the same events.
    let paths = data_paths.clone();
    let launching = cli.launch.is_some();
    let picked_up = cx.background_spawn(async move {
        let n = adopting.adopt_leftovers();
        if n > 0 {
            log::info!("following {n} game(s) left running");
        }
        crate::services::mods::startup(&paths, &adopting.running_apps(), !launching);
        if let Err(e) = heronite_launch::mako::refresh(&paths) {
            log::warn!("MAKO's launcher: {e}");
        }
        adopting
    });
    let (paths, stays) = (data_paths.clone(), !exit_when_idle && !crate::env::flag("HERONITE_DISABLE_IDLE_JOBS"));
    cx.spawn(async move |cx| {
        let runtime = picked_up.await;
        #[cfg(target_os = "linux")]
        cx.update(|cx| crate::services::controllers::start(heronite_data::AppPaths::for_data(&paths), cx));
        if stays {
            cx.update(|cx| crate::services::outside_games::init(cx, paths, runtime));
        }
    })
    .detach();

    // `--console` opens the window the way console mode wants it (fullscreen) instead of switching it while it is still being mapped.
    let opened = (want_window || unreachable) && show_window_for(cx, cli.console && !hide).is_some();
    // The start guard's file goes once this start has stayed up: from the window's first frame, or from now when no window opened.
    crate::system::start_guard::watch(cx, opened, !exit_when_idle);
    if !hide {
        apply_window_flags(cx, cli.console, false, opened);
    }
    // A controller connecting, or the button held, enters console mode (from the tray too).
    let include_present = opened && !cli.console && !crate::console::active();
    crate::console::summon::init(cx, &data_paths, summoning, include_present);
    if let Some(req) = cli.launch {
        launch(cx, req, hide, false);
    }
    if let Some(link) = cli.mod_link {
        crate::services::mods::open_link(cx, link);
    }
    if let Some(uri) = cli.ext_uri {
        super::events::open_ext_uri(cx, uri);
    }
    if let Some(callback) = cli.itch_oauth.clone() {
        let downloads = crate::services::downloads(cx);
        downloads.update(cx, |service, cx| service.itch_oauth_callback(callback, cx));
    }
    if let Some(client) = cli.open_client {
        open_client(cx, client, true);
    }
    if quick_launch {
        crate::quick_launch::open_at_start(cx);
    }
    if tray_pending {
        wait_for_tray_host(cx);
    }
    debug_hooks(cx, tray_tx);
}

/// The bar's tray was not up yet when the app started with the session.
fn wait_for_tray_host(cx: &mut App) {
    log::info!("tray icon: waiting for the bar's tray");
    cx.spawn(async move |cx| {
        let deadline = Instant::now() + TRAY_HOST_WAIT;
        loop {
            cx.background_executor().timer(Duration::from_millis(250)).await;
            let online = cx.update(|cx| hub(cx).0.borrow().tray.as_ref().is_none_or(|t| t.host_online()));
            if online {
                return;
            }
            if Instant::now() >= deadline {
                break;
            }
        }
        cx.update(|cx| {
            let hub = hub(cx);
            let (tray, show) = {
                let mut s = hub.0.borrow_mut();
                (s.tray.take(), s.window.is_none() && !s.quitting && !s.fake_tray)
            };
            log::warn!("no tray icon: the bar's tray did not show up in {}s", TRAY_HOST_WAIT.as_secs());
            if let Some(tray) = tray {
                tray.shutdown();
            }
            if show {
                show_window(cx);
            }
        });
    })
    .detach();
}

thread_local! {
    pub(super) static STARTED: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
}
