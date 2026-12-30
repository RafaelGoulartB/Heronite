//! An Epic game on Windows (`ProcessPlan::ask_legendary`): legendary signs in and names the game's
//! program before it starts (see [`crate::legendary_windows`]).

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use heronite_i18n::tr;

use super::process::ProcessEnd;
use super::state::{Control, Shared};
use super::{ExitInfo, LaunchRequest};
use crate::legendary_windows::{self as lw, Failure, Resolved};
use crate::log_writer::GameLog;
use crate::plan::{Command, Handoff};
use crate::prepare::Notice;

/// What legendary said starts the game.
pub(super) enum Asked {
    /// The game's program and its path.
    Game(Command, String),
    /// The EA app or Ubisoft Connect, from its link: the session follows the game's folder.
    Client(Command, Box<Handoff>),
    /// The launch was stopped, legendary failed, or the store's app was
    /// asked for a game whose folder is not known (its play time is not followed).
    Ended(ProcessEnd),
}

pub(super) fn ask_legendary(
    shared: &Shared,
    log: &Arc<GameLog>,
    req: &LaunchRequest,
    control: &Control,
    command: &Command,
    chosen: Option<&str>,
    status: &dyn Fn(Notice),
) -> Asked {
    status(Notice::info("Logging in to Epic Games...", tr!("Logging in to Epic Games...")));
    log.info(&format!("Asking legendary how {} starts: {}", req.title, command.display()));
    let cancelled = || control.abort.load(Ordering::SeqCst) || control.kill.load(Ordering::SeqCst);
    match lw::resolve(command, &cancelled) {
        Ok(Resolved::Game { command, target_exe }) => Asked::Game(command, target_exe),
        Ok(Resolved::Link(uri)) => {
            let store = lw::link_client(&uri);
            let client = store.name();
            if !lw::link_handler_installed(&uri) {
                let notice = Notice::warn(
                    format!("{client} is not installed: it opens this game"),
                    tr!("{client} opens this game, and it is not installed. Install {client}, then play again.", client),
                );
                return Asked::Ended(ProcessEnd::Failed(notice));
            }
            let epic = shared.epic.lock().unwrap().clone();
            // What the user chose says where the game is too.
            let folder = epic.and_then(|e| e.managed_folder(&req.title, &uri)).or_else(|| chosen.map(str::to_string));
            if let Some(folder) = folder {
                log.info(&format!("{client} starts the game, in {folder}"));
                let (command, handoff) = crate::clients::linked(store, &uri, folder);
                return Asked::Client(command, Box::new(handoff));
            }
            if let Err(e) = shared.spawner.open_uri(&uri) {
                let notice =
                    Notice::warn(format!("Could not open {client}: {e}"), tr!("Could not open {client}: {error}", client, error = e));
                return Asked::Ended(ProcessEnd::Failed(notice));
            }
            log.info(&format!("{client} was asked to start the game; its folder is not known, so its play time is not followed"));
            status(Notice::info(format!("{client} starts the game"), tr!("{client} starts the game", client)));
            Asked::Ended(ProcessEnd::Exited(Duration::ZERO, Some(ExitInfo { code: Some(0), signal: None })))
        }
        Err(Failure::Cancelled) => Asked::Ended(ProcessEnd::Stopped),
        Err(Failure::Message(message)) => Asked::Ended(ProcessEnd::Failed(Notice::warn(message.clone(), message))),
    }
}
