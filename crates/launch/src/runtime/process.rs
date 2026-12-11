//! Normal processes: prepare, spawn, poll until the game is gone.

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use heronite_i18n::tr;

use super::companions::Companions;
use super::sandboxed::Sandboxed;
use super::session::{add_env, apply_mods, fail, finish};
use super::spawner::ProcessHandle;
use super::state::{Control, Shared};
use super::{ExitInfo, LaunchEvent, LaunchRequest};
use crate::gpu::preference::{self, Applied, Preference, Registry, Restored};
use crate::keep_awake::Hold;
use crate::log_writer::{self, GameLog};
use crate::plan::{Command, ProcessPlan};
use crate::prepare::{Flow, Notice, Prep};
use crate::probe::Probe;
use crate::record;

/// Runs a command to completion (prefix creation, scripts, wineserver
/// --wait). A stop that arrives meanwhile ends it; one requested before it
/// started does not (the after-exit script still runs for a stopped game).
/// Returns false if tracking was aborted meanwhile.
pub(super) fn run_to_completion(shared: &Shared, control: &Control, cmd: &Command, log: Option<&Arc<GameLog>>) -> bool {
    if let Some(log) = log {
        log.info(&format!("Running: {}", log_writer::command_line_for_log(cmd)));
    }
    let mut handle = match shared.spawner.spawn_logged(cmd, log.cloned()) {
        Ok(h) => confined(shared, cmd, h),
        Err(e) => {
            log::warn!("{}: {e}", cmd.display());
            if let Some(log) = log {
                log.warning(&format!("could not start {}: {e}", cmd.program));
            }
            return true;
        }
    };
    let stopped_before = control.kill.load(Ordering::SeqCst);
    let mut killed_at: Option<Instant> = None;
    loop {
        match handle.poll() {
            Ok(None) => {}
            _ => return true,
        }
        if control.abort.load(Ordering::SeqCst) {
            return false;
        }
        if !stopped_before && control.kill.load(Ordering::SeqCst) && killed_at.is_none() {
            handle.terminate();
            killed_at = Some(Instant::now());
        }
        if killed_at.map(|t| t.elapsed() > shared.cfg.kill_grace).unwrap_or(false) {
            handle.kill();
            return true;
        }
        std::thread::sleep(shared.cfg.poll_interval.min(Duration::from_millis(50)));
    }
}

pub(super) fn run_process(shared: &Shared, log: &Arc<GameLog>, req: &LaunchRequest, control: &Control, plan: &ProcessPlan) {
    for dir in &plan.create_dirs {
        if let Err(e) = shared.spawner.create_dir_all(dir) {
            log::warn!("creating {dir}: {e}");
        }
    }
    let services = shared.services.lock().unwrap().clone();
    let status = |n: Notice| {
        if n.warning {
            log.warning(&n.log);
        } else {
            log.info(&n.log);
        }
        // Until the game runs, progress is the step the launch is at.
        let app_name = req.app_name.clone();
        shared.send(if !n.warning && !control.playing.load(Ordering::SeqCst) {
            LaunchEvent::Preparing { app_name, message: n.message, cancellable: !n.uncancellable }
        } else {
            LaunchEvent::Status { app_name, message: n.message, warning: n.warning }
        })
    };
    let cancelled = || control.abort.load(Ordering::SeqCst) || control.kill.load(Ordering::SeqCst);
    let prep = Prep {
        paths: &shared.paths,
        probe: &*services.probe,
        net: &*services.net,
        spawner: &*shared.spawner,
        cloud: services.cloud.as_deref(),
        cancel: &cancelled,
        notify: &status,
    };
    // How long each step took, for the log: a slow launch shows where.
    let mut steps = Steps::new();
    // Cloud saves down, umu runtime.
    match prep.before_prefix(&req.app_name, &plan.prep) {
        Flow::Go => {}
        Flow::Cancelled => return finish_aborted(shared, log, req),
        Flow::Fail(message) => return fail(shared, log, req, message),
    }
    steps.done("cloud saves and umu");
    // A prefix whose creation was cut short is created again next time,
    // even if wineboot had already written the files that make it look done.
    let creating = plan
        .prep
        .wine
        .as_ref()
        .filter(|_| !plan.pre_commands.is_empty())
        .map(|s| std::path::Path::new(&s.wine_prefix).join(crate::wine::CREATING_MARKER));
    if let Some(marker) = &creating {
        // Written in place, a link put there from a sandbox would be followed.
        let _ = std::fs::remove_file(marker);
        if let Err(e) = std::fs::OpenOptions::new().write(true).create_new(true).open(marker) {
            log::debug!("{}: {e}", marker.display());
        }
    }
    if !plan.pre_commands.is_empty() {
        status(Notice::info("Preparing prefix...", tr!("Preparing prefix...")));
    }
    for cmd in &plan.pre_commands {
        if control.kill.load(Ordering::SeqCst) || !run_to_completion(shared, control, cmd, Some(log)) {
            return finish_aborted(shared, log, req);
        }
    }
    if control.kill.load(Ordering::SeqCst) {
        return finish_aborted(shared, log, req);
    }
    if let Some(marker) = &creating {
        let _ = std::fs::remove_file(marker);
    }
    steps.done("prefix creation");
    // Redistributables, EOS overlay and known fixes the first time the game
    // runs in this prefix.
    let epic = shared.epic.lock().unwrap().clone();
    let store = shared.store_setup.lock().unwrap().clone();
    match prep.first_launch(&plan.prep, epic.as_deref(), store.as_deref()) {
        Flow::Go => {}
        Flow::Cancelled => return finish_aborted(shared, log, req),
        Flow::Fail(message) => return fail(shared, log, req, message),
    }
    steps.done("first launch setup");
    // DXVK / VKD3D into the prefix, anti-cheat runtimes.
    match prep.after_prefix(&plan.prep) {
        Flow::Go => {}
        Flow::Cancelled => return finish_aborted(shared, log, req),
        Flow::Fail(message) => return fail(shared, log, req, message),
    }
    steps.done("Wine tools and anti-cheat runtimes");
    let fake_epic_wrapper = match prep.fake_epic_exe(&plan.prep) {
        crate::fake_epic::FakeEpicOutcome::Use(w) => Some(w),
        crate::fake_epic::FakeEpicOutcome::Skip => None,
        crate::fake_epic::FakeEpicOutcome::Cancelled => return finish_aborted(shared, log, req),
    };
    steps.done("Epic launcher wrapper");
    if cancelled() {
        // Stopped while preparing: the game must not start afterwards.
        return finish_aborted(shared, log, req);
    }
    if let Some(path) = &plan.make_executable {
        if let Err(e) = shared.spawner.make_executable(path) {
            log::warn!("chmod {path}: {e}");
        }
    }
    // After the prefix is ready, so the script can use it.
    if let Some(script) = &plan.before_script {
        status(Notice::info("Running the script before launch...", tr!("Running the script before launch...")));
        if !run_script(shared, control, &*services.probe, script, log, &status) || cancelled() {
            return finish_aborted(shared, log, req);
        }
    }
    steps.done("script before launch");
    // Last, so nothing the preparation writes into the game's folder lands in
    // the overwrite folder. Held until this function returns.
    let mods = match apply_mods(shared, log, req, control) {
        Ok(m) => m,
        Err(notice) => return fail(shared, log, req, notice),
    };
    if cancelled() {
        return finish_aborted(shared, log, req);
    }
    steps.done("mods");
    log.info(&steps.summary());
    // A store client starts the game: the session follows the game, not the command.
    if let Some((handoff, client)) = plan.handoff.as_ref().and_then(|h| Some((h, h.client.as_ref()?))) {
        let session = super::client::Session { shared, log, req, control, plan, probe: &*services.probe, prep: &prep, status: &status };
        return session.run(handoff, client);
    }
    // MangoHud's limit moves into a file of ours so the overlay can change it.
    let mut command = plan.command.clone();
    if let Some(wrapper) = fake_epic_wrapper {
        command.env.insert(crate::fake_epic::WRAPPER_ENV_KEY.into(), wrapper);
    }
    if let Some(m) = &mods {
        add_env(&mut command.env, &m.env);
    }
    // An Epic game on Windows: legendary names the program to start.
    let mut gpu_target: Option<String> = None;
    if plan.ask_legendary {
        match super::epic::ask_legendary(shared, log, req, control, &command, &status) {
            Some((game, target_exe)) => {
                command = game;
                gpu_target = Some(target_exe);
            }
            None => return,
        }
    }
    // GOG Galaxy's service, listening before the game looks for it.
    let mut comet = super::galaxy::start(shared, log, &prep, &plan.prep);
    if cancelled() {
        if let Some(comet) = comet {
            super::galaxy::stop(shared, comet, log);
        }
        return finish_aborted(shared, log, req);
    }
    let live = crate::live_fps::prepare(&mut command, &req.app_name, plan.game_program.as_deref(), &*services.probe);
    *control.live_fps.lock().unwrap() = live;
    // For the program that really starts (legendary named it above; keep the
    // real game exe even when wrapped under `EpicGamesLauncher.exe`).
    let gpu_exe = plan
        .gpu_preference
        .and_then(|p| set_gpu_preference(shared, &*services.gpu_registry, log, gpu_target.as_deref().unwrap_or(&command.program), p));
    log.info(&format!("Launching {}: {}\n", req.title, log_writer::command_line_for_log(&command)));
    log.info("Game Output:");
    let mut handle = match shared.spawner.spawn_logged(&command, Some(log.clone())) {
        Ok(h) => match plan.sandboxed {
            true => Box::new(Sandboxed::new(h, shared.procs.clone())),
            false => h,
        },
        Err(e) => {
            if let Some(comet) = comet.take() {
                super::galaxy::stop(shared, comet, log);
            }
            if let Some(exe) = &gpu_exe {
                put_back_gpu_preference(shared, &*services.gpu_registry, log, exe);
            }
            let program = &plan.command.program;
            let notice =
                Notice::warn(format!("could not start {program}: {e}"), tr!("could not start {program}: {error}", program, error = e));
            return fail(shared, log, req, notice);
        }
    };
    control.pid.store(handle.pid(), Ordering::SeqCst);
    let spawned = Instant::now();
    // The session clock starts here, not at the launch request.
    let started_at = control.set_playing();
    let _ = record::mark_started(&shared.paths, &req.app_name, started_at);
    // Written down so the next run of the app can pick the game up if this
    // one quits or crashes first.
    if let Some(tracked) = super::adopt::process_entry(shared, handle.pid(), plan, gpu_exe.clone()) {
        super::adopt::remember(shared, control, req, tracked);
    }
    shared.send(LaunchEvent::Running { app_name: req.app_name.clone(), pid: handle.pid() });
    let mut awake = plan.keep_awake.as_ref().and_then(|cmd| match shared.spawner.spawn(cmd, None) {
        Ok(h) => Some(h),
        Err(e) => {
            log.warning(&format!("Could not keep the computer awake ({}): {e}", cmd.program));
            None
        }
    });
    let held = plan.hold_awake.then(|| hold_awake(log, &req.title)).flatten();
    let mut companions = Companions::new(&plan.companions, Instant::now(), plan.sandboxed.then(|| handle.pid()));
    let prefix = plan.prep.wine.as_ref().map(|s| s.wine_prefix.clone());

    let mut terminated_at: Option<Instant> = None;
    let mut exit: Option<ExitInfo> = None;
    let mut aborted = false;
    loop {
        match handle.poll() {
            Ok(Some(info)) => {
                exit = Some(info);
                break;
            }
            Ok(None) => {}
            Err(e) => {
                log::error!("polling {}: {e}", req.app_name);
                break;
            }
        }
        if control.abort.load(Ordering::SeqCst) {
            aborted = true;
            break;
        }
        if control.kill.load(Ordering::SeqCst) {
            match terminated_at {
                None => {
                    handle.terminate();
                    terminated_at = Some(Instant::now());
                }
                Some(t) if t.elapsed() > shared.cfg.kill_grace => {
                    handle.kill();
                    // Give the kernel a moment, then stop waiting for stragglers.
                    if t.elapsed() > shared.cfg.kill_grace + Duration::from_secs(2) {
                        break;
                    }
                }
                _ => {}
            }
        }
        if terminated_at.is_none() {
            control.follow_mangohud_config();
            companions.start_due(shared, &*services.probe, log, &status);
            // The game is over but what started it waits for these programs.
            if let Some(prefix) = prefix.as_deref().filter(|_| companions.active()) {
                if companions.game_left(&*shared.procs, prefix) {
                    companions.stop(shared, log);
                }
            }
        }
        // Sleeps until the next poll unless a stop arrives first.
        let kill_pending = terminated_at.is_none();
        let wait = companions.next_due(Instant::now()).map_or(shared.cfg.poll_interval, |d| d.min(shared.cfg.poll_interval));
        control.wake.wait_while(wait, || !control.abort.load(Ordering::SeqCst) && !(kill_pending && control.kill.load(Ordering::SeqCst)));
    }

    match exit {
        Some(info) => log.info(&describe_exit(info)),
        None if aborted => log.info("Stopped tracking the game"),
        None => {}
    }
    // A launcher whose exit code says nothing did not fail by exiting.
    if plan.handoff.as_ref().is_some_and(|h| h.exit_ignored) {
        exit = exit.map(|e| ExitInfo { code: Some(0), ..e });
    }
    if !aborted && !control.kill.load(Ordering::SeqCst) {
        if let Some(prefix) = prefix.filter(|_| companions.active()) {
            aborted = follow_the_prefix(shared, control, &mut companions, &prefix, &*services.probe, log, &status);
        }
    }
    // Only a launcher that took the request (exit 0) handed the game on; one
    // that failed is a failed launch, not a game to wait for.
    let handed_on = exit.is_some_and(|e| e.code == Some(0));
    // Waiting for a game that never showed up is not play time.
    let mut unseen = Duration::ZERO;
    if let Some(handoff) = plan.handoff.as_ref().filter(|_| handed_on && !aborted && !control.kill.load(Ordering::SeqCst)) {
        if spawned.elapsed() < shared.cfg.handoff.soon {
            match follow_handoff(shared, control, handoff, log) {
                Followed::Aborted => aborted = true,
                Followed::Ended => {}
                // A stop while waiting is the user's doing, not a game Heronite
                // lost. A command that is not only a request may have run the
                // game itself, briefly: its time is counted already.
                Followed::Unseen(waited) if control.kill.load(Ordering::SeqCst) || !(handoff.exit_ignored || handoff.package.is_some()) => {
                    unseen = waited
                }
                Followed::Unseen(waited) => {
                    unseen = waited;
                    status(Notice::warn(
                        format!("The game did not show up within {} s: this session's play time is not counted", waited.as_secs()),
                        tr!("Heronite could not find {title} running, so this session's play time was not counted", title = req.title),
                    ));
                }
            }
        }
    }
    if aborted {
        companions.leave_running();
    } else {
        companions.stop(shared, log);
    }
    // Also when tracking stopped: nothing would stop it later.
    if let Some(comet) = comet {
        super::galaxy::stop(shared, comet, log);
    }
    if let Some(h) = awake.as_mut() {
        h.terminate();
    }
    if let Some(held) = held {
        held.release();
    }
    if let Some(exe) = &gpu_exe {
        put_back_gpu_preference(shared, &*services.gpu_registry, log, exe);
    }
    if !aborted && !control.kill.load(Ordering::SeqCst) {
        if let Some(cmd) = &plan.wait_after_exit {
            run_to_completion(shared, control, cmd, Some(log));
        }
    }
    // The session ends here; saving to the cloud is not playtime.
    let elapsed = control.stop_clock().saturating_sub(unseen);
    if !aborted {
        if let Some(script) = &plan.after_script {
            run_script(shared, control, &*services.probe, script, log, &status);
        }
        prep.after_exit(&req.app_name, &plan.prep);
    }
    finish(shared, log, req, control, elapsed, exit);
}

/// Holds the computer awake for `title`'s game until the guard is dropped
/// (Windows); a refusal goes to the game's log.
pub(super) fn hold_awake(log: &GameLog, title: &str) -> Option<Hold> {
    Hold::new(title).inspect_err(|e| log.warning(&format!("Could not keep the computer awake: {e}"))).ok()
}

/// Asks Windows for `preference`'s card for `program`, right before it
/// starts. Returns the value's name when Heronite wrote it (it is put back
/// after the game); problems go to the game's log and the game starts anyway.
pub(super) fn set_gpu_preference(
    shared: &Shared,
    reg: &dyn Registry,
    log: &GameLog,
    program: &str,
    preference: Preference,
) -> Option<String> {
    let Some(exe) = preference::target_exe(program) else {
        log.warning(&format!("GPU preference: {program} is not a full path to a program; Windows' own choice applies"));
        return None;
    };
    match preference::apply(reg, &preference::ledger_path(&shared.paths), &exe, preference) {
        Ok(Applied::Wrote { data, previous }) => {
            let was = previous.as_deref().map_or_else(|| "no value".to_string(), |p| format!("{p:?}"));
            log.info(&format!("GPU preference of {exe}: {data:?} until the game ends (was {was})"));
            Some(exe)
        }
        Ok(Applied::AlreadySet) => {
            log.info(&format!("GPU preference of {exe}: Windows already has this choice"));
            None
        }
        Err(e) => {
            log.warning(&format!("Could not set the GPU preference of {exe}: {e:#}"));
            None
        }
    }
}

/// Puts back the value [`set_gpu_preference`] wrote, unless it changed since.
pub(super) fn put_back_gpu_preference(shared: &Shared, reg: &dyn Registry, log: &GameLog, exe: &str) {
    match preference::restore(reg, &preference::ledger_path(&shared.paths), exe) {
        Ok(Restored::PutBack) => log.info(&format!("GPU preference of {exe}: put back")),
        Ok(Restored::Removed) => log.info(&format!("GPU preference of {exe}: removed again")),
        Ok(Restored::LeftAlone) => log.info(&format!("GPU preference of {exe}: changed in Windows meanwhile, left as it is")),
        Ok(Restored::Nothing) => {}
        Err(e) => log.warning(&format!("Could not put back the GPU preference of {exe}: {e:#}")),
    }
}

/// `handle` followed until its sandbox ends, when `cmd` starts one.
fn confined(shared: &Shared, cmd: &Command, handle: Box<dyn ProcessHandle>) -> Box<dyn ProcessHandle> {
    match crate::sandbox::is_wrapped(cmd) {
        true => Box::new(Sandboxed::new(handle, shared.procs.clone())),
        false => handle,
    }
}

/// The duration of each preparation step.
struct Steps {
    start: Instant,
    last: Instant,
    done: Vec<(&'static str, Duration)>,
}

impl Steps {
    fn new() -> Self {
        let now = Instant::now();
        Self { start: now, last: now, done: Vec::new() }
    }

    fn done(&mut self, step: &'static str) {
        let now = Instant::now();
        self.done.push((step, now - self.last));
        self.last = now;
    }

    /// "Prepared in 1.24 s (Wine tools and anti-cheat runtimes 1.20 s)":
    /// the steps that took a noticeable time.
    fn summary(&self) -> String {
        let total = self.last - self.start;
        let slow: Vec<String> = self
            .done
            .iter()
            .filter(|(_, d)| *d >= Duration::from_millis(10))
            .map(|(s, d)| format!("{s} {:.2} s", d.as_secs_f64()))
            .collect();
        if slow.is_empty() {
            format!("Prepared in {:.2} s", total.as_secs_f64())
        } else {
            format!("Prepared in {:.2} s ({})", total.as_secs_f64(), slow.join(", "))
        }
    }
}

/// How following a handed-off game ended (see [`follow_handoff`]).
enum Followed {
    /// Tracking was aborted meanwhile.
    Aborted,
    /// The game ran and is gone, or a stop ended it.
    Ended,
    /// The game never showed up: given up, or stopped, after this long.
    Unseen(Duration),
}

/// Follows a game another launcher took over (see [`Handoff`]): waits for it
/// to show up, then until it is gone. A stop ends its processes.
///
/// [`Handoff`]: crate::plan::Handoff
fn follow_handoff(shared: &Shared, control: &Control, handoff: &crate::plan::Handoff, log: &Arc<GameLog>) -> Followed {
    let started = Instant::now();
    let wait = if handoff.package.is_some() { shared.cfg.handoff.package_wait } else { shared.cfg.handoff.wait };
    let mut seen = false;
    let mut gone_since: Option<Instant> = None;
    let mut terminated_at: Option<Instant> = None;
    loop {
        if control.abort.load(Ordering::SeqCst) {
            return Followed::Aborted;
        }
        let mut pids = shared.procs.game_pids(handoff.prefix.as_deref(), handoff.folder.as_deref());
        if let Some(family) = handoff.package.as_deref() {
            pids.extend(shared.procs.package_pids(family));
            pids.sort_unstable();
            pids.dedup();
        }
        control.set_found_pids(&pids);
        if control.kill.load(Ordering::SeqCst) {
            let sig = match terminated_at {
                None => {
                    terminated_at = Some(Instant::now());
                    Some(crate::procs::Sig::Term)
                }
                Some(t) if t.elapsed() > shared.cfg.kill_grace => Some(crate::procs::Sig::Kill),
                _ => None,
            };
            for pid in &pids {
                if let Some(sig) = sig {
                    shared.procs.signal(*pid, sig);
                }
            }
            if pids.is_empty() || sig == Some(crate::procs::Sig::Kill) {
                return if seen { Followed::Ended } else { Followed::Unseen(started.elapsed()) };
            }
        } else if !pids.is_empty() {
            if !seen {
                log.info("The launcher handed the game to its open window; following the game");
            }
            seen = true;
            gone_since = None;
        } else if seen {
            if gone_since.get_or_insert_with(Instant::now).elapsed() >= shared.cfg.handoff.gone {
                return Followed::Ended;
            }
        } else if started.elapsed() > wait {
            return Followed::Unseen(started.elapsed());
        }
        control.wake.wait_while(shared.cfg.poll_interval, || !control.abort.load(Ordering::SeqCst) && !control.kill.load(Ordering::SeqCst));
    }
}

/// Keeps the session (and the programs alongside the game) going while the
/// game still runs in its prefix after the process that started it exited.
/// Returns true when tracking was aborted meanwhile.
fn follow_the_prefix(
    shared: &Shared,
    control: &Control,
    companions: &mut Companions,
    prefix: &str,
    probe: &dyn Probe,
    log: &Arc<GameLog>,
    status: &dyn Fn(Notice),
) -> bool {
    while companions.game_may_run(&*shared.procs, prefix) {
        if control.abort.load(Ordering::SeqCst) {
            return true;
        }
        if control.kill.load(Ordering::SeqCst) {
            return false;
        }
        companions.start_due(shared, probe, log, status);
        let wait = companions.next_due(Instant::now()).map_or(shared.cfg.poll_interval, |d| d.min(shared.cfg.poll_interval));
        control.wake.wait_while(wait, || !control.abort.load(Ordering::SeqCst) && !control.kill.load(Ordering::SeqCst));
    }
    false
}

/// Runs one of the game's scripts to completion. Its exit code is ignored and
/// a missing script is only reported, as in Heroic: the game still runs.
/// Returns false if tracking was aborted meanwhile.
pub(super) fn run_script(
    shared: &Shared,
    control: &Control,
    probe: &dyn Probe,
    script: &Command,
    log: &Arc<GameLog>,
    status: &dyn Fn(Notice),
) -> bool {
    let program = &script.program;
    if !probe.exists(program) {
        status(Notice::warn(format!("Script not found: {program}"), tr!("Script not found: {program}", program)));
        return true;
    }
    if !probe.is_executable(program) {
        if let Err(e) = shared.spawner.make_executable(program) {
            log::warn!("chmod {program}: {e}");
        }
    }
    run_to_completion(shared, control, script, Some(log))
}

pub(super) fn finish_aborted(shared: &Shared, log: &GameLog, req: &LaunchRequest) {
    log.info("Launch stopped before the game started");
    log.close();
    // Stopped before the game even started: nothing was played.
    shared.sessions.lock().unwrap().remove(&req.app_name);
    shared.send(LaunchEvent::Exited {
        app_name: req.app_name.clone(),
        elapsed: Duration::ZERO,
        away: Duration::ZERO,
        exit: None,
        stopped: true,
        record: None,
    });
}

fn describe_exit(info: ExitInfo) -> String {
    match (info.code, info.signal) {
        (Some(c), _) => format!("Game process exited with code {c}"),
        (None, Some(s)) => format!("Game process was terminated by signal {s}"),
        _ => "Game process ended".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::mpsc::channel;
    use std::sync::Arc;
    use std::time::Duration;

    use heronite_data::DataPaths;
    use sha2::{Digest, Sha256};

    use crate::fake_epic::{self, PREFIX_WIN_PATH, WRAPPER_ENV_KEY};
    use crate::net::FakeNet;
    use crate::plan::{Command, LaunchPlan, PrepSpec, ProcessPlan};
    use crate::playtime_watch::SteamWaitConfig;
    use crate::probe::FakeProbe;
    use crate::procs::FakeProcs;
    use crate::runtime::{FakeSpawner, LaunchEvent, LaunchRequest, Launcher, LauncherConfig, PrepServices};
    use crate::settings::{GameSettings, WineVersion};
    use crate::steam::SteamLocator;

    #[test]
    fn fake_epic_exe_stages_wrapper_and_sets_env_on_spawned_command() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("heronite"));
        fs::create_dir_all(paths.games_config_dir()).unwrap();
        let pfx = dir.path().join("pfx");
        fs::create_dir_all(pfx.join("pfx/drive_c/windows")).unwrap();

        let body = b"MZ-runtime-wrapper-bytes";
        let pin: String = Sha256::digest(body).iter().map(|b| format!("{b:02x}")).collect();
        let _pin_guard = fake_epic::override_pin_for_test(&pin);

        let spawner = Arc::new(FakeSpawner::default());
        let procs = Arc::new(FakeProcs::default());
        let (tx, rx) = channel();
        let steam = SteamLocator {
            home: dir.path().join("home"),
            steam_path: dir.path().join("home/.steam/steam"),
            system_roots: vec![],
            platform_roots: vec![],
        };
        let cfg = LauncherConfig {
            poll_interval: Duration::from_millis(10),
            kill_grace: Duration::from_millis(200),
            min_session_seconds: 0,
            steam: SteamWaitConfig::default(),
            record: false,
            handoff: Default::default(),
            focus: Default::default(),
        };
        let launcher = Launcher::new(paths.clone(), steam, spawner.clone(), procs, cfg, tx);
        let net = Arc::new(FakeNet::online().with_file(&fake_epic::download_url(), body.to_vec()));
        launcher.set_prep_services(PrepServices {
            probe: Arc::new(FakeProbe::new("/h")),
            net,
            cloud: None,
            gpu_registry: Arc::new(crate::gpu::preference::FakeRegistry::default()),
        });

        let wine = GameSettings {
            wine_prefix: pfx.to_string_lossy().into_owned(),
            wine_version: WineVersion { kind: "proton".into(), ..Default::default() },
            ..Default::default()
        };
        let process = ProcessPlan {
            command: Command { program: "/lg/legendary".into(), args: vec!["launch".into(), "GTAV".into()], ..Default::default() },
            prep: PrepSpec { fake_epic_exe: true, wine: Some(wine), ..Default::default() },
            ..Default::default()
        };
        launcher
            .launch(LaunchRequest {
                app_name: "GTAV".into(),
                runner: "legendary".into(),
                title: "GTA V Enhanced".into(),
                plan: LaunchPlan::Legendary { process, app_name: "GTAV".into() },
            })
            .unwrap();

        loop {
            match rx.recv_timeout(Duration::from_secs(5)).expect("event") {
                LaunchEvent::Running { .. } => break,
                LaunchEvent::Error { message, .. } => panic!("unexpected error: {message}"),
                _ => {}
            }
        }
        let spawned = spawner.spawned();
        assert_eq!(spawned.len(), 1);
        assert_eq!(spawned[0].env.get(WRAPPER_ENV_KEY).map(String::as_str), Some(PREFIX_WIN_PATH));
        assert_eq!(fs::read(pfx.join("pfx/drive_c/windows/command/EpicGamesLauncher.exe")).unwrap(), body);
        spawner.finish(0, 0);
        loop {
            if matches!(rx.recv_timeout(Duration::from_secs(5)).expect("event"), LaunchEvent::Exited { .. }) {
                break;
            }
        }
    }
}
