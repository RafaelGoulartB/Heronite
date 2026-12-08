//! Suspend, restart and shut down the computer, or log out (console mode's
//! Power menu).
//!
//! On Linux it goes through logind like a desktop's own power menu:
//! `systemctl` (systemd), else `loginctl` (elogind). Neither needs root for
//! the active local session: polkit decides, and a blocked request (another
//! user logged in, an app inhibiting shutdown) fails with logind's message. A
//! shutdown ends the app with SIGTERM, which runs the graceful quit
//! (`signals`), so the playtime of running games is saved. Log out ends the
//! login session with `loginctl terminate-session` (users may end their own
//! without polkit), and the display manager shows its login screen again.
//! An app in the session's scope gets the same SIGTERM; one started as a
//! user service (uwsm, systemd-managed desktops) ends with the compositor's
//! connection instead, keeping the playtime of its last checkpoint.
//!
//! On Windows it does what the Start menu does (`heronite_platform::power`):
//! sleep through `SetSuspendState`, restart, shut down and sign out through
//! `shutdown.exe`. The session's end reaches the window, which quits the app
//! the same graceful way.

#[cfg(not(windows))]
use std::process::{Command, Stdio};

#[cfg(not(windows))]
use heronite_i18n::tr;
#[cfg(not(windows))]
use heronite_launch::Probe;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerAction {
    Suspend,
    Reboot,
    PowerOff,
    LogOut,
}

#[cfg_attr(windows, allow(dead_code))]
impl PowerAction {
    /// The `systemctl` / `loginctl` command (log out: `loginctl`'s only).
    fn verb(self) -> &'static str {
        match self {
            Self::Suspend => "suspend",
            Self::Reboot => "reboot",
            Self::PowerOff => "poweroff",
            Self::LogOut => "terminate-session",
        }
    }
}

/// The command for `action` with the first tool found on `$PATH`.
/// `session`: the login session to end for [`PowerAction::LogOut`]
/// (`XDG_SESSION_ID`); without it, `auto` (logind's name for the caller's
/// session, else the user's graphical one).
#[cfg_attr(windows, allow(dead_code))]
fn command(action: PowerAction, has: impl Fn(&str) -> bool, session: Option<&str>) -> Option<(&'static str, Vec<String>)> {
    if action == PowerAction::LogOut {
        // `systemctl` has no command for it; systemd and elogind both ship `loginctl`.
        let id = session.filter(|s| !s.is_empty()).unwrap_or("auto");
        return has("loginctl").then(|| ("loginctl", vec![action.verb().to_string(), id.to_string()]));
    }
    ["systemctl", "loginctl"].into_iter().find(|t| has(t)).map(|t| (t, vec![action.verb().to_string()]))
}

/// Blocking: runs the request and waits for logind's answer. `Err`: why it
/// was refused, for the user.
///
/// `HERONITE_DEBUG_POWER_DRY=1` only logs the command (for trying the menu).
#[cfg(not(windows))]
pub fn run(action: PowerAction) -> Result<(), String> {
    let probe = heronite_launch::SystemProbe;
    let session = std::env::var("XDG_SESSION_ID").ok();
    let Some((tool, args)) = command(action, |t| probe.which(t).is_some(), session.as_deref()) else {
        return Err(tr!("Neither systemctl nor loginctl was found, so Heronite cannot ask the system to do this.").into());
    };
    let line = format!("{tool} {}", args.join(" "));
    if crate::env::flag("HERONITE_DEBUG_POWER_DRY") {
        log::info!("power (dry run): {line}");
        return Ok(());
    }
    log::info!("power: {line}");
    let out = Command::new(tool).args(&args).stdin(Stdio::null()).output().map_err(|e| format!("{tool}: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
    Err(if err.is_empty() { format!("{line}: {}", out.status) } else { err })
}

/// Blocking: asks Windows and waits for its answer (a suspend returns once
/// the computer wakes up). `Err`: why it was refused, for the user.
///
/// `HERONITE_DEBUG_POWER_DRY=1` only logs what it would do.
#[cfg(windows)]
pub fn run(action: PowerAction) -> Result<(), String> {
    use heronite_platform::power::{self, Shutdown};

    if crate::env::flag("HERONITE_DEBUG_POWER_DRY") {
        log::info!("power (dry run): {action:?}");
        return Ok(());
    }
    log::info!("power: {action:?}");
    let res = match action {
        PowerAction::Suspend => power::suspend(),
        PowerAction::Reboot => power::shutdown(Shutdown::Restart),
        PowerAction::PowerOff => power::shutdown(Shutdown::PowerOff),
        PowerAction::LogOut => power::shutdown(Shutdown::SignOut),
    };
    res.map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::{command, PowerAction};

    fn cmd(tool: &'static str, args: &[&str]) -> Option<(&'static str, Vec<String>)> {
        Some((tool, args.iter().map(|a| a.to_string()).collect()))
    }

    #[test]
    fn systemctl_first_then_loginctl() {
        assert_eq!(command(PowerAction::PowerOff, |_| true, None), cmd("systemctl", &["poweroff"]));
        assert_eq!(command(PowerAction::Suspend, |t| t == "loginctl", None), cmd("loginctl", &["suspend"]));
        assert_eq!(command(PowerAction::Reboot, |_| false, None), None);
    }

    #[test]
    fn log_out_ends_the_session_heronite_started_in() {
        assert_eq!(command(PowerAction::LogOut, |_| true, Some("3")), cmd("loginctl", &["terminate-session", "3"]));
        // Not in the environment: logind picks the caller's or the graphical session.
        assert_eq!(command(PowerAction::LogOut, |_| true, None), cmd("loginctl", &["terminate-session", "auto"]));
        assert_eq!(command(PowerAction::LogOut, |_| true, Some("")), cmd("loginctl", &["terminate-session", "auto"]));
        // `systemctl` cannot do it.
        assert_eq!(command(PowerAction::LogOut, |t| t == "systemctl", Some("3")), None);
    }
}
