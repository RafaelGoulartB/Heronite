//! Games a store client starts (see [`ClientHandoff`]).

use std::collections::BTreeSet;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use heronite_i18n::tr;

use super::companions::Companions;
use super::process::{finish_aborted, hold_awake, run_script};
use super::session::{fail, finish};
use super::spawner::ProcessHandle;
use super::state::{Control, Shared};
use super::{ExitInfo, LaunchEvent, LaunchRequest};
use crate::keep_awake::Hold;
use crate::log_writer::{self, GameLog};
use crate::plan::{ClientHandoff, Handoff, ProcessPlan};
use crate::prepare::{Notice, Prep};
use crate::probe::Probe;
use crate::procs::{windows_path_under, Procs, Sig};
use crate::record;

/// A launch that has run every preparation step (`run_process`).
pub(super) struct Session<'a> {
    pub(super) shared: &'a Shared,
    pub(super) log: &'a Arc<GameLog>,
    pub(super) req: &'a LaunchRequest,
    pub(super) control: &'a Control,
    pub(super) plan: &'a ProcessPlan,
    pub(super) probe: &'a dyn Probe,
    pub(super) prep: &'a Prep<'a>,
    pub(super) status: &'a dyn Fn(Notice),
}

enum End {
    /// The game is gone (or was stopped).
    Closed,
    /// Tracking was cleared; the game and its programs are left alone.
    Aborted,
    /// Stopped before the game showed up: nothing was played.
    Stopped,
    /// The game cannot be expected any more.
    GaveUp(Notice),
}

#[derive(Default)]
struct Seen {
    game: Vec<u32>,
    client: bool,
    main: bool,
}

struct Watch<'a> {
    handoff: &'a Handoff,
    client: &'a ClientHandoff,
    ours: Vec<String>,
}

impl Watch<'_> {
    fn look(&self, procs: &dyn Procs) -> Seen {
        let mut seen = Seen::default();
        let prefix = self.handoff.prefix.as_deref().unwrap_or_default();
        let folder = self.handoff.folder.as_deref();
        for p in procs.prefix_programs(prefix, folder) {
            let name = p.name.to_lowercase();
            if self.of_client(&name) {
                seen.client = true;
                seen.main |= self.client.main.eq_ignore_ascii_case(&name);
            } else if self.ours.contains(&name) {
                continue;
            } else if match folder {
                // With the game's folder known, only what runs from it: the
                // client may run installers (redistributables) first.
                Some(f) => p.from_folder || windows_path_under(&p.path, prefix, f),
                // Without it, any program of the prefix; with no prefix either (Windows: every
                // program of the PC) nothing tells the game apart.
                None => !prefix.is_empty(),
            } {
                seen.game.push(p.pid);
            }
        }
        seen.game.sort_unstable();
        seen
    }

    fn of_client(&self, name: &str) -> bool {
        self.client.programs.iter().any(|c| c.eq_ignore_ascii_case(name))
    }

    /// The game's own settings the running client was started with (`client_game::MARK_VAR`): its
    /// main program's, else another of its programs'.
    fn started_with(&self, procs: &dyn Procs) -> Option<String> {
        let prefix = self.handoff.prefix.as_deref().unwrap_or_default();
        let mut programs = procs.prefix_programs(prefix, None);
        programs.retain(|p| self.of_client(&p.name));
        programs.sort_by_key(|p| !self.client.main.eq_ignore_ascii_case(&p.name));
        programs.iter().find_map(|p| procs.env_var(p.pid, crate::client_game::MARK_VAR))
    }

    /// Whether a program that is neither the client's nor one of this launch's runs in the prefix:
    /// another game of the client, or an installer.
    fn busy(&self, procs: &dyn Procs) -> bool {
        let prefix = self.handoff.prefix.as_deref().unwrap_or_default();
        procs.prefix_programs(prefix, None).iter().any(|p| !self.of_client(&p.name) && !self.ours.contains(&p.name.to_lowercase()))
    }
}

struct Play<'a> {
    companions: Companions<'a>,
    awake: Option<Box<dyn ProcessHandle>>,
    held: Option<Hold>,
}

impl Session<'_> {
    pub(super) fn run(&self, handoff: &Handoff, client: &ClientHandoff) {
        let (shared, log, control, plan) = (self.shared, self.log, self.control, self.plan);
        let cfg = shared.cfg.handoff;
        let name = client.name.as_str();
        let ours = plan
            .companions
            .iter()
            .filter_map(|c| std::path::Path::new(&c.path).file_name())
            .map(|n| n.to_string_lossy().to_lowercase())
            .collect();
        let watch = Watch { handoff, client, ours };
        if control.stopped() {
            return finish_aborted(shared, log, self.req);
        }

        // A client that already runs gets the request; one that does not is started with it.
        let mut open = watch.look(&*shared.procs).main;
        // The game gets the environment its client was started with: a client that runs with
        // other settings than this game's starts again.
        if let Some(close) = client.close.as_ref().filter(|_| open && watch.started_with(&*shared.procs) != client.mark) {
            match self.close_client(&watch, close) {
                Ok(()) => open = false,
                Err(Some(notice)) => return fail(shared, log, self.req, notice),
                Err(None) => return finish_aborted(shared, log, self.req),
            }
        }
        let command = if open { &client.join } else { &plan.command };
        if open {
            log.info(&format!("{name} is already open: asking it to start the game"));
        }
        (self.status)(Notice::info(
            format!("Waiting for {name} to start the game..."),
            tr!("Waiting for {client} to start the game…", client = name),
        ));
        log.info(&format!("Launching {} through {name}: {}\n", self.req.title, log_writer::command_line_for_log(command)));
        log.info("Game Output:");
        let mut handle = match shared.spawner.spawn_logged(command, (!client.quiet).then(|| log.clone())) {
            Ok(h) => h,
            Err(e) => {
                let program = &command.program;
                let notice =
                    Notice::warn(format!("could not start {program}: {e}"), tr!("could not start {program}: {error}", program, error = e));
                return fail(shared, log, self.req, notice);
            }
        };
        let spawned = Instant::now();

        let mut play: Option<Play> = None;
        let mut exit: Option<ExitInfo> = None;
        let mut gone_since: Option<Instant> = None;
        let mut stopping: Option<Instant> = None;
        let mut termed = BTreeSet::new();
        let end = loop {
            if control.abort.load(Ordering::SeqCst) {
                break End::Aborted;
            }
            if exit.is_none() {
                match handle.poll() {
                    Ok(Some(info)) => {
                        log.info(&format!("The command {}", describe(info)));
                        exit = Some(info);
                    }
                    Ok(None) => {}
                    Err(e) => {
                        log::error!("polling {}: {e}", self.req.app_name);
                        exit = Some(ExitInfo::default());
                    }
                }
            }
            let seen = watch.look(&*shared.procs);
            control.set_found_pids(&seen.game);
            if play.is_none() && !seen.game.is_empty() {
                play = Some(self.game_started(seen.game[0]));
            }
            if control.kill.load(Ordering::SeqCst) {
                // Only the game: the client stays open.
                if stopping.is_none() {
                    log.info("Stopping: asking the game's programs to close");
                }
                let kill_due = stopping.get_or_insert_with(Instant::now).elapsed() > shared.cfg.kill_grace;
                for pid in &seen.game {
                    if kill_due {
                        shared.procs.signal(*pid, Sig::Kill);
                    } else if termed.insert(*pid) {
                        shared.procs.signal(*pid, Sig::Term);
                    }
                }
                if seen.game.is_empty() || kill_due {
                    break if play.is_some() { End::Closed } else { End::Stopped };
                }
            } else if let Some(play) = play.as_mut() {
                if seen.game.is_empty() {
                    if gone_since.get_or_insert_with(Instant::now).elapsed() >= cfg.client_gone {
                        log.info("The game closed");
                        break End::Closed;
                    }
                } else {
                    gone_since = None;
                    play.companions.start_due(shared, self.probe, log, self.status);
                }
            } else if let Some(notice) = self.given_up(name, spawned, exit, &seen) {
                break End::GaveUp(notice);
            }
            let kill_pending = stopping.is_none();
            let wait = play
                .as_ref()
                .and_then(|p| p.companions.next_due(Instant::now()))
                .map_or(shared.cfg.poll_interval, |d| d.min(shared.cfg.poll_interval));
            control
                .wake
                .wait_while(wait, || !control.abort.load(Ordering::SeqCst) && !(kill_pending && control.kill.load(Ordering::SeqCst)));
        };

        // The command is not waited for, killed or signalled: it may be the client.
        let Some(mut play) = play else {
            return match end {
                End::GaveUp(notice) => fail(shared, log, self.req, notice),
                _ => finish_aborted(shared, log, self.req),
            };
        };
        let aborted = matches!(end, End::Aborted);
        if aborted {
            play.companions.leave_running();
        } else {
            play.companions.stop(shared, log);
        }
        if let Some(h) = play.awake.as_mut() {
            h.terminate();
        }
        play.held = None;
        // The session ends when the game did, not when its grace ran out;
        // saving to the cloud is not playtime either.
        let gone = gone_since.filter(|_| !aborted).map_or(Duration::ZERO, |t| t.elapsed());
        let elapsed = control.stop_clock().saturating_sub(gone);
        if !aborted {
            if let Some(script) = &plan.after_script {
                run_script(shared, control, self.probe, script, log, self.status);
            }
            self.prep.after_exit(&self.req.app_name, &plan.prep);
        }
        finish(shared, log, self.req, control, elapsed, None);
    }

    /// Ends the client and waits until none of its programs is left. `Err(None)`: stopped by the
    /// user meanwhile.
    fn close_client(&self, watch: &Watch, close: &crate::plan::Command) -> Result<(), Option<Notice>> {
        let (shared, log, control) = (self.shared, self.log, self.control);
        let name = watch.client.name.as_str();
        // Closing the client ends every program in its prefix.
        if watch.busy(&*shared.procs) {
            return Err(Some(Notice::warn(
                format!("{name} runs with other settings than this game's, and something else runs in its prefix: not restarted"),
                tr!("{client} has to start again to use this game's settings. Close the game it is running first.", client = name),
            )));
        }
        (self.status)(Notice::info(
            format!("Restarting {name} to use this game's settings..."),
            tr!("Restarting {client} to use this game's settings…", client = name),
        ));
        log.info(&format!("{name} runs with other settings than this game's: closing it ({})", log_writer::command_line_for_log(close)));
        let mut handle = shared.spawner.spawn_logged(close, Some(log.clone())).map_err(|e| {
            Some(Notice::warn(format!("could not close {name}: {e}"), tr!("Could not close {client}: {error}", client = name, error = e)))
        })?;
        let deadline = Instant::now() + shared.cfg.handoff.client_close;
        loop {
            if control.stopped() {
                return Err(None);
            }
            let ended = !matches!(handle.poll(), Ok(None));
            if ended && !watch.look(&*shared.procs).client {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(Some(Notice::warn(
                    format!("{name} did not close in time"),
                    tr!("{client} did not close in time", client = name),
                )));
            }
            control.wake.wait_while(shared.cfg.poll_interval, || !control.stopped());
        }
    }

    fn game_started(&self, pid: u32) -> Play<'_> {
        let (shared, log, control, plan) = (self.shared, self.log, self.control, self.plan);
        log.info(&format!("The game started (pid {pid})"));
        control.pid.store(pid, Ordering::SeqCst);
        let started_at = control.set_playing();
        let _ = record::mark_started(&shared.paths, &self.req.app_name, started_at);
        // The next run of the app can pick the game up if this one quits
        // first. It follows one process, the game's oldest.
        if let Some(tracked) = super::adopt::process_entry(shared, pid, plan, None) {
            super::adopt::remember(shared, control, self.req, tracked);
        }
        shared.send(LaunchEvent::Running { app_name: self.req.app_name.clone(), pid });
        let awake = plan.keep_awake.as_ref().and_then(|cmd| match shared.spawner.spawn(cmd, None) {
            Ok(h) => Some(h),
            Err(e) => {
                log.warning(&format!("Could not keep the computer awake ({}): {e}", cmd.program));
                None
            }
        });
        let held = plan.hold_awake.then(|| hold_awake(log, &self.req.title)).flatten();
        Play { companions: Companions::new(&plan.companions, Instant::now(), None), awake, held }
    }

    fn given_up(&self, name: &str, spawned: Instant, exit: Option<ExitInfo>, seen: &Seen) -> Option<Notice> {
        let cfg = self.shared.cfg.handoff;
        if spawned.elapsed() >= cfg.client_wait {
            let waited = cfg.client_wait.as_secs();
            let waited = if waited >= 60 { format!("{} min", waited / 60) } else { format!("{waited} s") };
            return Some(Notice::warn(
                format!("The game did not start within {waited}"),
                tr!("{client} did not start the game", client = name),
            ));
        }
        // The command may be the client, still starting.
        let exit = exit.filter(|_| !seen.client)?;
        if exit.signal.is_some() || exit.code.is_some_and(|c| c != 0) {
            return Some(Notice::warn(
                format!("{name} {} before the game started", describe(exit)),
                tr!("{client} closed with an error before it started the game", client = name),
            ));
        }
        (spawned.elapsed() >= cfg.client_settle).then(|| {
            Notice::warn(
                format!("{name} was closed before the game started"),
                tr!("{client} was closed before it started the game", client = name),
            )
        })
    }
}

fn describe(info: ExitInfo) -> String {
    match (info.code, info.signal) {
        (Some(c), _) => format!("exited with code {c}"),
        (None, Some(s)) => format!("was terminated by signal {s}"),
        _ => "ended".to_string(),
    }
}
