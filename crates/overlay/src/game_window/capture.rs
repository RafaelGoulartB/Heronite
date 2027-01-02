//! Automatic captures require positive identification of the foreground game.
//! A window behind another one, or a desktop that cannot tell, is never a match.

#[cfg(target_os = "linux")]
mod events;
#[cfg(target_os = "linux")]
mod niri;

use heronite_platform::features::niri_session;

/// Shared between the periodic check and the last check before a save. Once
/// an interruption is detected, no concurrent save can reuse this interval.
#[derive(Clone)]
pub struct Continuity {
    #[cfg(target_os = "linux")]
    stream: std::sync::Arc<std::sync::Mutex<Option<events::Events>>>,
    #[cfg(target_os = "linux")]
    phase: events::Phase,
}

impl Continuity {
    pub fn start() -> Option<Self> {
        #[cfg(target_os = "linux")]
        if !niri_session() && supports_focus_capture() {
            let stream = std::sync::Mutex::new(Some(events::Events::open()?));
            return Some(Self { stream: std::sync::Arc::new(stream), phase: events::Phase::Gameplay });
        }
        None
    }

    pub fn unchanged(&self, _window: &Foreground) -> bool {
        #[cfg(target_os = "linux")]
        if let Ok(mut stream) = self.stream.lock() {
            if stream.as_mut().is_some_and(|events| events.quiet(_window.address, self.phase)) {
                return true;
            }
            *stream = None;
        }
        false
    }

    /// A desktop notice may open a layer once we request the replay.
    /// On Hyprland, overlap two subscriptions so the ongoing gameplay
    /// check stays strict and cannot consume this request's focus events.
    pub fn pending_replay(&self, window: &Foreground) -> Option<Self> {
        #[cfg(target_os = "linux")]
        if window.address.is_some() {
            let mut request = Self::start()?;
            if !request.unchanged(window) || !self.unchanged(window) {
                return None;
            }
            request.phase = events::Phase::RecorderReply;
            return Some(request);
        }
        self.unchanged(window).then(|| self.clone())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Foreground {
    /// Only present when the game covers this entire output.
    pub fullscreen_output: Option<String>,
    #[cfg(target_os = "linux")]
    pub toplevel: Option<String>,
    #[cfg(target_os = "linux")]
    address: Option<u64>,
    // Match the owner and focus timestamp as well as the toplevel ID.
    #[cfg(target_os = "linux")]
    niri: Option<niri::Focus>,
    #[cfg(windows)]
    pub window: std::num::NonZeroIsize,
}

/// Read a frame only while the game is in front and the unlock is still
/// eligible. A focus check can itself outlive the session.
pub fn screenshot(
    foreground: impl Fn() -> Option<Foreground>,
    authorized: impl Fn() -> bool,
    read: impl FnOnce(&Foreground) -> Option<Vec<u8>>,
) -> Option<Vec<u8>> {
    #[cfg(target_os = "linux")]
    if niri_session() {
        return niri::grim(foreground, authorized, read);
    }
    guarded_screenshot(foreground, (), |_, _| authorized(), |window, _| read(window))
}

/// Only for an explicit opt-in. niri replaces the clipboard at capture time,
/// even when the post-capture checks subsequently reject the frame.
#[cfg(target_os = "linux")]
pub use niri::native_niri_screenshot;

fn guarded_screenshot<S>(
    foreground: impl Fn() -> Option<Foreground>,
    mut state: S,
    mut authorized: impl FnMut(&Foreground, &mut S) -> bool,
    read: impl FnOnce(&Foreground, &mut S) -> Option<Vec<u8>>,
) -> Option<Vec<u8>> {
    let Some(window) = foreground() else {
        log::debug!("achievements: no verified foreground game window");
        return None;
    };
    #[cfg(target_os = "linux")]
    let guard = if window.toplevel.is_none() {
        let guard = Continuity::start()?;
        if foreground()? != window {
            return None;
        }
        Some(guard)
    } else {
        None
    };
    if !authorized(&window, &mut state) {
        return None;
    }
    let frame = read(&window, &mut state)?;
    if foreground().as_ref() != Some(&window) || !authorized(&window, &mut state) {
        log::debug!("achievements: the game or session changed while reading the frame");
        return None;
    }
    #[cfg(target_os = "linux")]
    if guard.is_some_and(|g| !g.unchanged(&window)) {
        log::debug!("achievements: the fullscreen game was interrupted during capture");
        return None;
    }
    Some(frame)
}

/// Whether this desktop can identify a capture target. A particular game may
/// still have no matching window. Called off the UI thread.
pub fn supported() -> bool {
    #[cfg(target_os = "linux")]
    if niri_session() {
        return niri::supported();
    }
    supports_focus_capture()
}

fn supports_focus_capture() -> bool {
    use super::Desktop;
    matches!(super::desktop(), Some(Desktop::Hyprland | Desktop::Sway | Desktop::Windows)) && super::tells_focus()
}

pub fn foreground(pid: u32, steam_app_id: Option<&str>) -> Option<Foreground> {
    if pid <= 1 || (!niri_session() && !supports_focus_capture()) {
        return None;
    }
    find(pid, steam_app_id)
}

#[cfg(windows)]
fn find(pid: u32, _: Option<&str>) -> Option<Foreground> {
    use heronite_platform::window_focus::foreground_of;
    let window = foreground_of(&[pid]).or_else(|| {
        let procs: Vec<_> = heronite_platform::process::snapshot().into_iter().map(|p| (p.pid, p.parent)).collect();
        foreground_of(&super::process_tree(&procs, pid))
    })?;
    Some(Foreground { window, fullscreen_output: None })
}

#[cfg(not(any(windows, target_os = "linux")))]
fn find(_: u32, _: Option<&str>) -> Option<Foreground> {
    None
}

#[cfg(target_os = "linux")]
fn find(pid: u32, steam_app_id: Option<&str>) -> Option<Foreground> {
    use super::{hyprland_ask, Desktop};
    let mut cache = crate::procs::ProcCache::default();
    let game = |owner| cache.belongs_to_game(owner, Some(pid), steam_app_id);
    if niri_session() {
        return niri::foreground(game);
    }
    match super::desktop()? {
        Desktop::Hyprland => hyprland(&hyprland_ask("j/activewindow")?, game, || hyprland_ask("j/monitors")),
        Desktop::Sway => sway(&super::swaymsg(&["-r", "-t", "get_tree"]).ok()?, game),
        _ => None,
    }
}

#[cfg(target_os = "linux")]
fn owner(window: &serde_json::Value) -> Option<u32> {
    u32::try_from(window["pid"].as_u64()?).ok().filter(|p| *p > 1)
}

#[cfg(target_os = "linux")]
fn hyprland(window: &str, mut game: impl FnMut(u32) -> bool, monitors: impl FnOnce() -> Option<String>) -> Option<Foreground> {
    use serde_json::Value;
    let w: Value = serde_json::from_str(window).ok()?;
    if !game(owner(&w)?) || w["mapped"] != true || w["hidden"] != false || w["visible"] == false {
        return None;
    }
    let address = w["address"].as_str().and_then(events::address);
    let toplevel = w["stableId"].as_str().filter(|id| !id.is_empty()).map(str::to_owned);
    // Hyprland's maximized windows (1) still leave panels on screen.
    let fullscreen_output = (|| {
        if !matches!(w["fullscreen"].as_i64(), Some(2 | 3)) {
            return None;
        }
        let id = w["monitor"].as_i64()?;
        let monitors: Value = serde_json::from_str(&monitors()?).ok()?;
        let m = monitors.as_array()?.iter().find(|m| m["id"].as_i64() == Some(id) && m["dpmsStatus"] != false)?;
        m["name"].as_str().filter(|name| !name.is_empty()).map(str::to_owned)
    })();
    (toplevel.is_some() || fullscreen_output.is_some()).then_some(Foreground { toplevel, fullscreen_output, address, niri: None })
}

#[cfg(target_os = "linux")]
fn sway(tree: &str, mut game: impl FnMut(u32) -> bool) -> Option<Foreground> {
    use serde_json::Value;
    fn walk<'a>(node: &'a Value, output: Option<&'a str>, game: &mut dyn FnMut(u32) -> bool) -> Option<&'a str> {
        let output = if node["type"] == "output" { node["name"].as_str() } else { output };
        if node["focused"] == true && node["visible"] != false && node["fullscreen_mode"] == 1 && game(owner(node)?) {
            return output.filter(|o| !o.is_empty() && !o.starts_with("__"));
        }
        ["nodes", "floating_nodes"].iter().filter_map(|k| node[*k].as_array()).flatten().find_map(|child| walk(child, output, game))
    }
    let root: Value = serde_json::from_str(tree).ok()?;
    Some(Foreground { toplevel: None, address: None, niri: None, fullscreen_output: Some(walk(&root, None, &mut game)?.to_owned()) })
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_inherited_niri_socket_does_not_gate_a_hyprland_window_capture() {
        if !heronite_testing::alone(concat!(module_path!(), "::an_inherited_niri_socket_does_not_gate_a_hyprland_window_capture")) {
            return;
        }
        std::env::set_var("XDG_CURRENT_DESKTOP", "Hyprland");
        std::env::set_var("NIRI_SOCKET", "stale");
        let w = r#"{"pid":18,"mapped":true,"hidden":false,"stableId":"game","fullscreen":0}"#;
        let current = || hyprland(w, |pid| pid == 18, || panic!("not fullscreen"));
        let frame = screenshot(
            current,
            || true,
            |window| {
                assert_eq!(window.toplevel.as_deref(), Some("game"));
                assert!(window.fullscreen_output.is_none());
                Some(vec![42])
            },
        );
        assert_eq!(frame, Some(vec![42]));
        assert!(screenshot(current, || false, |_| panic!("unauthorized")).is_none());
    }

    #[test]
    fn the_focused_process_and_fullscreen_output_must_both_match_for_replay() {
        let mut w = json!({"pid":18,"mapped":true,"hidden":false,"monitor":2,"stableId":"game","address":"0x64","fullscreen":1});
        let find = |w: &serde_json::Value| hyprland(&w.to_string(), |pid| pid == 18, || Some(r#"[{"id":2,"name":"DP-2"}]"#.into()));
        assert_eq!(find(&w), Some(Foreground { toplevel: Some("game".into()), address: Some(100), niri: None, fullscreen_output: None }));
        w["fullscreen"] = json!(2);
        assert_eq!(find(&w).unwrap().fullscreen_output.as_deref(), Some("DP-2"));
        w["hidden"] = json!(true);
        assert!(find(&w).is_none());
        w["hidden"] = json!(false);
        w["pid"] = json!(19);
        assert!(find(&w).is_none());
        assert!(find(&json!({})).is_none());
        assert!(foreground(1, None).is_none());
    }

    #[test]
    fn sway_requires_the_games_own_focused_fullscreen_window() {
        let find = |full, focus| {
            let tree = json!({"type":"output","name":"DP-3","nodes":[
                {"pid":15,"focused":true,"fullscreen_mode":1},
                {"pid":16,"focused":focus,"fullscreen_mode":full}
            ]});
            sway(&tree.to_string(), |pid| pid == 16)
        };
        assert!(find(0, true).is_none());
        assert!(find(1, false).is_none());
        assert_eq!(find(1, true).unwrap().fullscreen_output.as_deref(), Some("DP-3"));
    }
}
