//! Steam games: open the `steam://` URI and follow the game through Steam's logs.

use heronite_data::game_actions::{TrackBy, Tracking};
use heronite_i18n::tr;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::companions::Companions;
use super::process::{finish_aborted, run_script};
use super::reopened::OtherGames;
use super::session::{apply_mods, fail, finish};
use super::state::{Control, Shared};
use super::{LaunchEvent, LaunchRequest};
use crate::log_writer::GameLog;
use crate::plan::SteamExtras;
use crate::playtime_watch::{wait_for_steam_session, HandOn, LogMarks, Others, SteamWaitOutcome, SteamWaitSources};
use crate::prepare::Notice;
use crate::procs::{processes_matching, Procs};
use crate::record;
use crate::settings::GlobalSettings;
use crate::steam::{KEY_CLOSE_AFTER_GAME, KEY_START_SILENT};

pub(super) fn run_steam(
    shared: &Shared,
    log: &Arc<GameLog>,
    req: &LaunchRequest,
    control: &Control,
    app_id: &str,
    uri: &str,
    extras: &SteamExtras,
) {
    let probe = shared.services.lock().unwrap().probe.clone();
    let status = |n: Notice| {
        if n.warning {
            log.warning(&n.log);
        } else {
            log.info(&n.log);
        }
        let app_name = req.app_name.clone();
        shared.send(if !n.warning && !control.playing.load(Ordering::SeqCst) {
            LaunchEvent::Preparing { app_name, message: n.message, cancellable: !n.uncancellable }
        } else {
            LaunchEvent::Status { app_name, message: n.message, warning: n.warning }
        })
    };
    if let Some(script) = &extras.before_script {
        status(Notice::info("Running the script before launch...", tr!("Running the script before launch...")));
        let cancelled = || control.abort.load(Ordering::SeqCst) || control.kill.load(Ordering::SeqCst);
        if !run_script(shared, control, &*probe, script, log, &status) || cancelled() {
            return finish_aborted(shared, log, req);
        }
    }
    // Mounted before Steam is asked, held until the game ends.
    let _mods = match apply_mods(shared, log, req, control) {
        Ok(m) => m,
        Err(notice) => return fail(shared, log, req, notice),
    };
    #[cfg(target_os = "linux")]
    let _profile =
        heronite_input::Game::start(heronite_data::AppPaths::for_data(&shared.paths), format!("{}_{}", req.runner, req.app_name));
    log.info(&format!("Opening {uri}"));
    shared.send(LaunchEvent::Preparing {
        app_name: req.app_name.clone(),
        message: tr!("Waiting for Steam to start the game...").into(),
        cancellable: true,
    });
    let install = shared.steam.uri_install(app_id, &*probe);
    // Steam closes after the game, and starts silently, only when this launch
    // is what opened it.
    let opened_steam = !shared.steam.install_running(&*shared.procs, install.as_deref());
    let silent_steam = opened_steam && GlobalSettings::load(&shared.paths).flag_or(KEY_START_SILENT, true);
    // What Steam logs from here on tells whether it got the URI and whether
    // it is still preparing the launch (updates, shaders, runtime, setup).
    let marks = LogMarks::capture(&shared.steam.log_files());
    let content_marks = LogMarks::capture(&shared.steam.content_log_files());
    let sent_at = Instant::now();
    let open_result = if silent_steam {
        let root = shared.steam.install_for_app(app_id);
        shared.spawner.open_steam_silent(uri, Some(&root))
    } else {
        shared.spawner.open_steam_uri(uri, install.as_deref())
    };
    if let Err(e) = open_result {
        return fail(
            shared,
            log,
            req,
            Notice::warn(format!("could not open {uri}: {e}"), tr!("could not open {uri}: {error}", uri, error = e)),
        );
    }
    // A Steam this launch starts may update and sign in first.
    let mut cfg = shared.cfg.steam.clone();
    if opened_steam {
        cfg.start_timeout += cfg.cold_start_grace;
    }
    let mut checked_delivery = false;
    let mut logged_preparing = false;
    let console_logs = || shared.steam.log_files();
    let content_logs = || shared.steam.content_log_files();
    let manifest_updating = || shared.steam.is_app_updating(app_id);
    let client_running = || shared.steam.client_running(&*shared.procs);
    let names = extras.companions.iter().filter_map(|c| c.file_name()).collect();
    let hand_on = hand_on(shared, app_id, names, control.since_ticks, &extras.tracking);
    let sources = SteamWaitSources {
        console_logs: &console_logs,
        content_logs: &content_logs,
        console_marks: &marks,
        content_marks: &content_marks,
        manifest_updating: &manifest_updating,
        client_running: &client_running,
        hand_on: hand_on.as_ref(),
    };
    let mut announced: Option<u32> = None;
    // Started once Steam's logs show the game; their delays count from then.
    let companions: RefCell<Option<Companions>> = RefCell::new(None);
    let outcome = wait_for_steam_session(
        app_id,
        &*shared.procs,
        &sources,
        &cfg,
        &control.abort,
        &control.wake,
        &control.steam_pids,
        &mut |pid| {
            announced = Some(pid);
            log.info(&format!("Steam started the game (pid {pid})"));
            control.pid.store(pid, Ordering::SeqCst);
            // Only now do we know the game is really running: the session
            // clock starts here, not when Steam was asked to open it.
            let started_at = control.set_playing(false);
            let _ = record::mark_started(&shared.paths, &req.app_name, started_at);
            super::adopt::remember(
                shared,
                control,
                req,
                super::adopt::steam_entry(shared, control, app_id, opened_steam, extras.after_script.clone(), hand_on.as_ref()),
            );
            shared.send(LaunchEvent::Running { app_name: req.app_name.clone(), pid });
            if !extras.companions.is_empty() {
                *companions.borrow_mut() = Some(Companions::new(&extras.companions, Instant::now(), None));
            }
        },
        &mut |preparing| {
            if preparing && !logged_preparing {
                logged_preparing = true;
                log.info("Steam is preparing the game (update, shaders, or setup); waiting for it to finish");
            }
            // Windows has no other way to ask Steam than the one that was used.
            if cfg!(unix) && !silent_steam && !checked_delivery && sent_at.elapsed() >= shared.cfg.steam.delivery_check {
                checked_delivery = true;
                if !steam_got_uri(shared, &marks, uri, opened_steam) {
                    log.warning(&format!("Steam did not get {uri}; asking the Steam client directly"));
                    if let Err(e) = shared.spawner.open_with_steam(uri, sent_at) {
                        log.warning(&format!("could not ask the Steam client to open {uri}: {e}"));
                    }
                }
            }
        },
        &mut |tick| {
            shared.steam_tick(control, &tick, log);
            // Not for a game that is gone.
            if let Some(c) = companions.borrow_mut().as_mut().filter(|_| tick.gone_since.is_none()) {
                c.start_due(shared, &*probe, log, &status);
            }
        },
    );
    let mut companions = companions.into_inner();
    match outcome {
        SteamWaitOutcome::NotStarted => {
            let seconds = cfg.start_timeout.as_secs();
            let title = &req.title;
            let notice = Notice::warn(
                format!("Steam did not start {title} within {seconds}s"),
                tr!("Steam did not start {title} within {seconds}s", title, seconds),
            );
            fail(shared, log, req, notice)
        }
        SteamWaitOutcome::Finished | SteamWaitOutcome::Unseen | SteamWaitOutcome::Aborted => {
            control.finishing.store(true, Ordering::SeqCst);
            log.info("Steam game finished");
            let finished = outcome != SteamWaitOutcome::Aborted;
            if let Some(c) = companions.as_mut() {
                if finished || game_gone(shared, control) {
                    c.stop(shared, log);
                }
            }
            // The session ends here; the script after it is not playtime.
            let elapsed = control.stop_clock();
            if outcome == SteamWaitOutcome::Unseen {
                status(super::process::not_seen(&req.title));
            }
            if finished {
                if let Some(script) = &extras.after_script {
                    run_script(shared, control, &*probe, script, log, &status);
                }
            }
            finish(shared, log, req, control, elapsed, None);
            // Stopping only ends the tracking: the game may still run.
            if opened_steam && finished {
                close_steam(shared, &req.title, install.as_deref());
            }
        }
    }
}

/// How the game `app_id` is found again when a launcher of its own takes over from the process Steam
/// names, among the programs started since `since`.
pub(super) fn hand_on(shared: &Shared, app_id: &str, companions: Vec<String>, since: u64, tracking: &Tracking) -> Option<HandOn> {
    if let Some(chosen) = tracking.chosen().map(PathBuf::from) {
        let (sessions, app) = (shared.sessions.clone(), app_id.to_string());
        let others = Others::new(move |pid, procs| {
            OtherGames::but(&sessions, |_, control| control.steam_app.as_deref() == Some(app.as_str())).have(pid, procs)
        });
        return Some(HandOn { companions, since, chosen: Some(chosen), others, ..Default::default() });
    }
    // Where nothing hands a game on, Steam's own process lasts as long as everything it started.
    shared.cfg.steam.handed_on.then(|| match tracking.by {
        TrackBy::Started => HandOn { only_first: true, ..Default::default() },
        _ => HandOn { folder: shared.steam.install_dir(app_id), companions, since, ..Default::default() },
    })
}

fn steam_got_uri(shared: &Shared, marks: &LogMarks, uri: &str, opened_steam: bool) -> bool {
    if opened_steam {
        return shared.steam.client_running(&*shared.procs);
    }
    let files = shared.steam.log_files();
    files.is_empty() || marks.steam_received(&files, uri)
}

/// The processes of the game `app_id` when a Flatpak Steam runs `pids` (what its log names): it
/// starts its games through Flatpak's portal, in a sandbox beside its own, so they do not descend
/// from those. They share its process ids and carry the app's id in their environment.
pub(super) fn flatpak_game_pids(procs: &dyn Procs, pids: &[u32], app_id: &str) -> Vec<u32> {
    let sandbox = procs.sandboxed_steam_pids();
    if !sandbox.values().any(|p| pids.contains(p)) {
        return Vec::new();
    }
    let mut game: Vec<u32> =
        sandbox.into_values().filter(|p| !pids.contains(p) && procs.env_var(*p, "SteamAppId").as_deref() == Some(app_id)).collect();
    game.sort_unstable();
    game
}

fn game_gone(shared: &Shared, control: &Control) -> bool {
    let pids: Vec<u32> = control.steam_pids.lock().unwrap().iter().copied().collect();
    let deadline = Instant::now() + shared.cfg.kill_grace;
    loop {
        if pids.iter().all(|p| !shared.procs.is_alive(*p)) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Whether Steam says a game runs. It takes a moment to notice that the last one ended.
fn steam_runs_a_game(shared: &Shared) -> bool {
    let deadline = Instant::now() + shared.cfg.steam.gone * 2;
    while shared.procs.steam_running_app().is_some() {
        if Instant::now() >= deadline {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

/// Closes Steam (opened for `title`, which just ended; `install` tells which when several are
/// installed) when the setting asks for it, unless it is still needed: another Steam game this app
/// follows, or any game Steam runs (its `reaper`, or what it says on Windows), started from Steam
/// itself meanwhile.
pub(super) fn close_steam(shared: &Shared, title: &str, install: Option<&Path>) {
    if !GlobalSettings::load(&shared.paths).flag(KEY_CLOSE_AFTER_GAME) || !shared.steam.install_running(&*shared.procs, install) {
        return;
    }
    let ours = shared.sessions.lock().unwrap().values().any(|c| c.steam);
    if ours || !processes_matching("reaper", 0).is_empty() || steam_runs_a_game(shared) {
        log::info!("Steam stays open after {title}: a game still uses it");
        return;
    }
    log::info!("closing Steam, opened for {title}");
    if let Err(e) = shared.spawner.open_steam_uri("steam://exit", install) {
        log::warn!("could not close Steam: {e}");
    }
}
