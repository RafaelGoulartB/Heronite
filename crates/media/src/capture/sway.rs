//! Sway through `swaymsg`: which output has the focus, so a capture shows
//! one display. Only the JSON parsing is unit-tested.

use heronite_data::proc::Run;
use serde::Deserialize;
use std::process::Command;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(2);

pub fn is_sway_session() -> bool {
    std::env::var_os("SWAYSOCK").is_some_and(|v| !v.is_empty())
}

/// Name of the focused output (`swaymsg -t get_outputs`).
pub fn focused_output() -> Result<String, String> {
    let mut cmd = Command::new("swaymsg");
    cmd.args(["-r", "-t", "get_outputs"]);
    let mut cmd = heronite_platform::flatpak::host(cmd);
    let out = Run::new().timeout(TIMEOUT).run(&mut cmd).map_err(|e| format!("swaymsg: {e}"))?;
    if !out.success() {
        return Err(format!("swaymsg get_outputs failed: {}", out.stderr_text().trim()));
    }
    focused_in(&out.stdout_text())
}

#[derive(Deserialize)]
struct Output {
    name: String,
    #[serde(default = "yes")]
    active: bool,
    #[serde(default)]
    focused: bool,
}

fn yes() -> bool {
    true
}

/// The focused output in `get_outputs`, else the first active one.
fn focused_in(json: &str) -> Result<String, String> {
    let outputs: Vec<Output> = serde_json::from_str(json).map_err(|e| format!("get_outputs: {e}"))?;
    let active = || outputs.iter().filter(|o| o.active);
    active().find(|o| o.focused).or_else(|| active().next()).map(|o| o.name.clone()).ok_or_else(|| "Sway reported no active output".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_focused_output() {
        let json = r#"[
          {"id": 3, "type": "output", "name": "eDP-1", "active": true, "focused": false},
          {"id": 4, "type": "output", "name": "DP-1", "active": false, "focused": false},
          {"id": 5, "type": "output", "name": "HDMI-A-1", "active": true, "focused": true}
        ]"#;
        assert_eq!(focused_in(json).unwrap(), "HDMI-A-1");
        // None focused (a moment between outputs): the first active one.
        let none = r#"[{"name": "DP-1", "active": false}, {"name": "eDP-1", "active": true, "focused": false}]"#;
        assert_eq!(focused_in(none).unwrap(), "eDP-1");
        assert!(focused_in(r#"[{"name": "DP-1", "active": false}]"#).is_err());
        assert!(focused_in("[]").is_err());
        assert!(focused_in("Error: unable to connect").is_err());
    }
}
