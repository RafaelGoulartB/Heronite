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
#[cfg_attr(windows, allow(dead_code))]
fn command(action: PowerAction, has: impl Fn(&str) -> bool, session: Option<&str>) -> Option<(&'static str, Vec<String>)> {
    if action == PowerAction::LogOut {
        // `systemctl` has no command for it; systemd and elogind both ship `loginctl`.
        let id = session.filter(|s| !s.is_empty()).unwrap_or("auto");
        return has("loginctl").then(|| ("loginctl", vec![action.verb().to_string(), id.to_string()]));
    }
    ["systemctl", "loginctl"].into_iter().find(|t| has(t)).map(|t| (t, vec![action.verb().to_string()]))
}

/// Blocking: runs the request and waits for logind's answer.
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

/// Blocking: asks Windows and waits for its answer (a suspend returns once the computer wakes up).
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
