//! "Keep the computer awake" (`heroniteKeepAwake`, on unless turned off): while the game runs, the
//! system is told not to suspend or go idle, as a video player does.

use std::io;

use crate::plan::{Command, LaunchPlan};
use crate::probe::Probe;
use crate::settings::GameSettings;

pub const KEY: &str = "heroniteKeepAwake";

/// The lock holder for `title`, `None` without logind's tool.
pub fn command(probe: &dyn Probe, title: &str, launcher_pid: u32) -> Option<Command> {
    let program = ["systemd-inhibit", "elogind-inhibit"].into_iter().find_map(|t| probe.which(t))?;
    let args = [
        "--what=idle:sleep".to_string(),
        "--who=Heronite".into(),
        format!("--why={title} is running"),
        "--mode=block".into(),
        "tail".into(),
        format!("--pid={launcher_pid}"),
        "-f".into(),
        "/dev/null".into(),
    ];
    Some(Command { program, args: args.into(), ..Default::default() })
}

/// The computer kept awake from inside the app, until dropped (Windows; a plan with
/// [`ProcessPlan::hold_awake`](crate::plan::ProcessPlan::hold_awake)).
pub struct Hold {
    #[cfg(windows)]
    _awake: heronite_platform::power::KeepAwake,
}

impl Hold {
    /// Starts holding for `title`'s game.
    pub fn new(title: &str) -> io::Result<Hold> {
        #[cfg(windows)]
        {
            heronite_platform::power::KeepAwake::hold(&format!("{title} is running")).map(|_awake| Hold { _awake })
        }
        #[cfg(not(windows))]
        {
            let _ = title;
            Err(io::ErrorKind::Unsupported.into())
        }
    }

    /// Lets the computer sleep again (dropping the hold does the same).
    pub fn release(self) {}
}

/// Adds the lock (Linux) or the request to hold (Windows) to a plan that runs a process, when the
/// game asks for it.
pub fn attach(plan: &mut LaunchPlan, probe: &dyn Probe, title: &str, settings: &GameSettings) {
    if !settings.keep_awake {
        return;
    }
    let Some(process) = plan.process_mut() else { return };
    if cfg!(windows) {
        process.hold_awake = true;
        return;
    }
    match command(probe, title, std::process::id()) {
        Some(cmd) => process.keep_awake = Some(cmd),
        None => process.notes.push("keep awake: neither systemd-inhibit nor elogind-inhibit is installed".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probe::FakeProbe;

    #[test]
    fn the_lock_waits_for_the_launcher() {
        let probe = FakeProbe::new("/h").with_bin("systemd-inhibit", "/usr/bin/systemd-inhibit");
        let c = command(&probe, "Control", 42).unwrap();
        assert_eq!(c.program, "/usr/bin/systemd-inhibit");
        assert_eq!(c.args[0], "--what=idle:sleep");
        assert_eq!(c.args[2], "--why=Control is running");
        assert_eq!(&c.args[4..], ["tail", "--pid=42", "-f", "/dev/null"]);
        let elogind = FakeProbe::new("/h").with_bin("elogind-inhibit", "/usr/bin/elogind-inhibit");
        assert_eq!(command(&elogind, "x", 1).unwrap().program, "/usr/bin/elogind-inhibit");
        assert!(command(&FakeProbe::new("/h"), "x", 1).is_none());
    }
}
