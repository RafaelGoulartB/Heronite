//! Which window has the focus and which processes have windows, for play
//! time counted only while the game has the focus (`heronite_launch::focus`).
//! Read-only: the window manager is asked, nothing is sent to any window.
//!
//! - Hyprland answers on its socket and Sway through `swaymsg`, each window
//!   with its process;
//! - an X11 window manager keeps `_NET_ACTIVE_WINDOW` and `_NET_CLIENT_LIST`
//!   on the root window. KDE and GNOME on Wayland keep them too, for the
//!   windows of X11 programs (Xwayland): with a Wayland window focused the
//!   active window is none. A game that is a Wayland program is not listed
//!   there, so its focus is not known;
//! - Windows has the foreground window and the list of top-level windows.
//!
//! Elsewhere nothing can be told (`None`): other Wayland compositors, a
//! gamescope session, and the app as a Flatpak, where the processes of the
//! desktop's windows are numbered in another namespace.

use serde_json::Value;

/// The desktop asked about the focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Watch {
    Hyprland,
    Sway,
    X11,
    Windows,
}

/// Which one runs here, `None` when none can be asked.
fn watch() -> Option<Watch> {
    if cfg!(windows) {
        return Some(Watch::Windows);
    }
    if !cfg!(target_os = "linux") {
        return None;
    }
    let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(|v| v.to_string_lossy().into_owned());
    watch_of(var, std::path::Path::new("/.flatpak-info").exists())
}

/// [`watch`] from the session's variables (Linux).
fn watch_of(var: impl Fn(&str) -> Option<String>, flatpak: bool) -> Option<Watch> {
    let desktop = var("XDG_CURRENT_DESKTOP").unwrap_or_default().to_lowercase();
    // A gamescope session shows one program at a time and is its own window manager.
    if flatpak || var("GAMESCOPE_WAYLAND_DISPLAY").is_some() || desktop.contains("gamescope") {
        return None;
    }
    if var("HYPRLAND_INSTANCE_SIGNATURE").is_some() {
        return Some(Watch::Hyprland);
    }
    if var("SWAYSOCK").is_some() {
        return Some(Watch::Sway);
    }
    var("DISPLAY")?;
    let wayland = var("WAYLAND_DISPLAY").is_some() || var("XDG_SESSION_TYPE").is_some_and(|t| t == "wayland");
    // Other compositors' Xwayland roots are not kept up to date (Hyprland's
    // names a window long gone).
    let keeps_x11_root = desktop.split(':').any(|d| matches!(d, "kde" | "gnome"));
    (!wayland || keeps_x11_root).then_some(Watch::X11)
}

/// Whether this desktop can say which window has the focus.
pub fn tells_focus() -> bool {
    watch().is_some()
}

/// The processes the focused window belongs to: none when no window has the
/// focus, `None` when the desktop cannot say (or the window's process is not
/// known). Blocking, a few milliseconds.
pub fn active_pids() -> Option<Vec<u32>> {
    match watch()? {
        Watch::Hyprland => hyprland_active(&hyprland::ask("j/activewindow")?),
        Watch::Sway => sway_active(&super::swaymsg(&["-t", "get_tree"]).ok()?),
        Watch::X11 => x11_active(),
        Watch::Windows => windows_active(),
    }
}

/// The processes with a window on the desktop, minimised ones and other
/// workspaces' included; `None` when the desktop cannot say. Blocking.
pub fn window_pids() -> Option<Vec<u32>> {
    match watch()? {
        Watch::Hyprland => hyprland_windows(&hyprland::ask("j/clients")?),
        Watch::Sway => sway_windows(&super::swaymsg(&["-t", "get_tree"]).ok()?),
        Watch::X11 => x11_windows(),
        Watch::Windows => windows_windows(),
    }
}

/// A window's process in a compositor's JSON (`-1` or missing: not known).
fn pid_of(window: &Value) -> Option<u32> {
    window["pid"].as_u64().and_then(|pid| u32::try_from(pid).ok()).filter(|pid| *pid > 0)
}

/// `hyprctl activewindow -j`: the window, or `{}` when none has the focus.
fn hyprland_active(json: &str) -> Option<Vec<u32>> {
    let window = serde_json::from_str::<Value>(json).ok()?;
    let window = window.as_object()?;
    if window.is_empty() {
        return Some(Vec::new());
    }
    pid_of(&Value::Object(window.clone())).map(|pid| vec![pid])
}

/// `hyprctl clients -j`: every mapped window, whatever its workspace.
fn hyprland_windows(json: &str) -> Option<Vec<u32>> {
    let clients = serde_json::from_str::<Value>(json).ok()?;
    Some(clients.as_array()?.iter().filter(|c| c["mapped"].as_bool().unwrap_or(true)).filter_map(pid_of).collect())
}

/// Every node of `swaymsg -t get_tree`, containers and windows alike.
fn sway_nodes(node: &Value, out: &mut Vec<Value>) {
    for key in ["nodes", "floating_nodes"] {
        for child in node[key].as_array().into_iter().flatten() {
            sway_nodes(child, out);
        }
    }
    out.push(node.clone());
}

/// The focused node of sway's tree: a window (with its process) or, with no
/// window focused, a workspace.
fn sway_active(tree: &str) -> Option<Vec<u32>> {
    let mut nodes = Vec::new();
    sway_nodes(&serde_json::from_str::<Value>(tree).ok()?, &mut nodes);
    let Some(focused) = nodes.iter().find(|n| n["focused"].as_bool() == Some(true)) else { return Some(Vec::new()) };
    let window = matches!(focused["type"].as_str(), Some("con" | "floating_con")) && focused["nodes"].as_array().is_none_or(Vec::is_empty);
    if !window {
        return Some(Vec::new());
    }
    pid_of(focused).map(|pid| vec![pid])
}

fn sway_windows(tree: &str) -> Option<Vec<u32>> {
    let mut nodes = Vec::new();
    sway_nodes(&serde_json::from_str::<Value>(tree).ok()?, &mut nodes);
    Some(nodes.iter().filter_map(pid_of).collect())
}

#[cfg(target_os = "linux")]
mod hyprland {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;
    use std::path::PathBuf;
    use std::time::Duration;

    /// Hyprland's answer to `request` on its socket (what `hyprctl` talks
    /// to: no program is started for a look every couple of seconds), or
    /// through `hyprctl` when the socket is not where it is expected.
    pub(super) fn ask(request: &str) -> Option<String> {
        socket(request).or_else(|| {
            let args: Vec<&str> = match request.strip_prefix("j/") {
                Some(command) => vec![command, "-j"],
                None => vec![request],
            };
            super::super::hyprctl(&args).ok()
        })
    }

    fn socket(request: &str) -> Option<String> {
        let instance = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE")?;
        let path = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?).join("hypr").join(instance).join(".socket.sock");
        let mut stream = UnixStream::connect(path).ok()?;
        let wait = Some(Duration::from_secs(2));
        stream.set_read_timeout(wait).ok()?;
        stream.set_write_timeout(wait).ok()?;
        stream.write_all(request.as_bytes()).ok()?;
        let mut answer = String::new();
        stream.read_to_string(&mut answer).ok()?;
        Some(answer)
    }
}

#[cfg(not(target_os = "linux"))]
mod hyprland {
    pub(super) fn ask(_request: &str) -> Option<String> {
        None
    }
}

#[cfg(target_os = "linux")]
fn x11_active() -> Option<Vec<u32>> {
    x11::ask(x11::Root::active)
}

#[cfg(target_os = "linux")]
fn x11_windows() -> Option<Vec<u32>> {
    x11::ask(x11::Root::windows)
}

#[cfg(not(target_os = "linux"))]
fn x11_active() -> Option<Vec<u32>> {
    None
}

#[cfg(not(target_os = "linux"))]
fn x11_windows() -> Option<Vec<u32>> {
    None
}

#[cfg(windows)]
fn windows_active() -> Option<Vec<u32>> {
    Some(heronite_platform::window_focus::foreground_pid().into_iter().collect())
}

#[cfg(windows)]
fn windows_windows() -> Option<Vec<u32>> {
    Some(heronite_platform::window_focus::window_pids())
}

#[cfg(not(windows))]
fn windows_active() -> Option<Vec<u32>> {
    None
}

#[cfg(not(windows))]
fn windows_windows() -> Option<Vec<u32>> {
    None
}

/// The X11 root window's `_NET_ACTIVE_WINDOW` and `_NET_CLIENT_LIST`, each
/// window with the process of the program that made it.
#[cfg(target_os = "linux")]
mod x11 {
    use std::sync::atomic::{AtomicU32, Ordering};

    use x11rb::connection::Connection;
    use x11rb::protocol::res::{ClientIdMask, ClientIdSpec, ConnectionExt as _};
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, Window};
    use x11rb::rust_connection::RustConnection;

    /// A connection for one look, with what is asked of its root. None is
    /// kept: a Wayland compositor closes its Xwayland once the last X11
    /// program is gone, and a connection of ours would hold it open.
    pub(super) struct Root {
        conn: RustConnection,
        root: Window,
        active: u32,
        client_list: u32,
        wm_pid: u32,
        /// The server tells a window's process itself (the X-Resource
        /// extension, 1.2 or newer).
        resources: bool,
    }

    /// Connects and runs `ask`. On Wayland only while Xwayland runs: the
    /// compositor starts it for the first program that connects, and it is
    /// not for a look at the focus to start it (with no Xwayland, the game
    /// is no X11 program either).
    pub(super) fn ask<T>(ask: impl FnOnce(&Root) -> Result<Option<T>, String>) -> Option<T> {
        if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()) && !xwayland_runs() {
            return None;
        }
        Root::connect().and_then(|root| ask(&root)).unwrap_or_else(|e| {
            log::debug!("X11 focus: {e}");
            None
        })
    }

    /// Whether an `Xwayland` runs. The one found is looked at first the next
    /// time, before every process is read again.
    fn xwayland_runs() -> bool {
        static LAST: AtomicU32 = AtomicU32::new(0);
        let is_xwayland = |pid: u32| std::fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|c| c.trim() == "Xwayland");
        let last = LAST.load(Ordering::Relaxed);
        if last != 0 && is_xwayland(last) {
            return true;
        }
        let Ok(dir) = std::fs::read_dir("/proc") else { return false };
        let found = dir.flatten().filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok()).find(|pid| is_xwayland(*pid));
        LAST.store(found.unwrap_or(0), Ordering::Relaxed);
        found.is_some()
    }

    fn err(e: impl std::fmt::Display) -> String {
        e.to_string()
    }

    impl Root {
        fn connect() -> Result<Self, String> {
            let (conn, screen) = RustConnection::connect(None).map_err(err)?;
            let root = conn.setup().roots.get(screen).ok_or("no screen")?.root;
            let atom = |name: &[u8]| -> Result<u32, String> { Ok(conn.intern_atom(false, name).map_err(err)?.reply().map_err(err)?.atom) };
            let (active, client_list, wm_pid) = (atom(b"_NET_ACTIVE_WINDOW")?, atom(b"_NET_CLIENT_LIST")?, atom(b"_NET_WM_PID")?);
            // Without a window manager that keeps the active window, nothing can be told.
            let supported = atom(b"_NET_SUPPORTED")?;
            let hints = conn.get_property(false, root, supported, AtomEnum::ATOM, 0, u32::MAX).map_err(err)?.reply().map_err(err)?;
            if !hints.value32().is_some_and(|mut atoms| atoms.any(|a| a == active)) {
                return Err("the window manager does not keep _NET_ACTIVE_WINDOW".into());
            }
            let version = conn.res_query_version(1, 2).ok().and_then(|c| c.reply().ok());
            let resources = version.is_some_and(|v| (v.server_major, v.server_minor) >= (1, 2));
            Ok(Self { conn, root, active, client_list, wm_pid, resources })
        }

        fn root_windows(&self, property: u32) -> Result<Vec<Window>, String> {
            let reply =
                self.conn.get_property(false, self.root, property, AtomEnum::WINDOW, 0, u32::MAX).map_err(err)?.reply().map_err(err)?;
            Ok(reply.value32().map(Iterator::collect).unwrap_or_default())
        }

        /// The process of the program that made `window`: the one its
        /// connection comes from, as the server sees it (a sandboxed program
        /// knows itself by another number), else the one it says.
        fn pid(&self, window: Window) -> Result<Option<u32>, String> {
            if self.resources {
                let spec = ClientIdSpec { client: window, mask: ClientIdMask::LOCAL_CLIENT_PID };
                // A window closed meanwhile is an error of the request, not of the connection.
                if let Ok(reply) = self.conn.res_query_client_ids(&[spec]).map_err(err)?.reply() {
                    if let Some(pid) = reply.ids.iter().find_map(|id| id.value.first().copied()).filter(|pid| *pid > 0) {
                        return Ok(Some(pid));
                    }
                }
            }
            let reply = self.conn.get_property(false, window, self.wm_pid, AtomEnum::CARDINAL, 0, 1).map_err(err)?.reply();
            Ok(reply.ok().and_then(|r| r.value32()?.next()).filter(|pid| *pid > 0))
        }

        /// The window manager keeps the property ([`Self::connect`]): none,
        /// or no window in it, is no window with the focus.
        pub(super) fn active(&self) -> Result<Option<Vec<u32>>, String> {
            match self.root_windows(self.active)?.first().copied().filter(|w| *w != 0) {
                None => Ok(Some(Vec::new())),
                Some(window) => Ok(self.pid(window)?.map(|pid| vec![pid])),
            }
        }

        pub(super) fn windows(&self) -> Result<Option<Vec<u32>>, String> {
            let mut pids = Vec::new();
            for window in self.root_windows(self.client_list)? {
                pids.extend(self.pid(window)?);
            }
            Ok(Some(pids))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(vars: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |name| vars.iter().find(|(k, _)| *k == name).map(|(_, v)| v.to_string())
    }

    #[test]
    fn knows_which_desktops_tell_the_focus() {
        let hyprland = &[("HYPRLAND_INSTANCE_SIGNATURE", "x"), ("WAYLAND_DISPLAY", "wayland-1"), ("DISPLAY", ":0")];
        assert_eq!(watch_of(env(hyprland), false), Some(Watch::Hyprland));
        assert_eq!(watch_of(env(&[("SWAYSOCK", "/run/sway.sock"), ("WAYLAND_DISPLAY", "wayland-1")]), false), Some(Watch::Sway));
        assert_eq!(
            watch_of(env(&[("DISPLAY", ":0"), ("XDG_SESSION_TYPE", "x11"), ("XDG_CURRENT_DESKTOP", "XFCE")]), false),
            Some(Watch::X11)
        );
        // KDE and GNOME on Wayland keep the root window of their X11 programs up to date.
        let kde = &[("DISPLAY", ":0"), ("WAYLAND_DISPLAY", "wayland-0"), ("XDG_CURRENT_DESKTOP", "KDE")];
        assert_eq!(watch_of(env(kde), false), Some(Watch::X11));
        let gnome = &[("DISPLAY", ":0"), ("XDG_SESSION_TYPE", "wayland"), ("XDG_CURRENT_DESKTOP", "ubuntu:GNOME")];
        assert_eq!(watch_of(env(gnome), false), Some(Watch::X11));
        // Other compositors do not.
        let cosmic = &[("DISPLAY", ":0"), ("WAYLAND_DISPLAY", "wayland-1"), ("XDG_CURRENT_DESKTOP", "COSMIC")];
        assert_eq!(watch_of(env(cosmic), false), None);
        assert_eq!(watch_of(env(&[("WAYLAND_DISPLAY", "wayland-0"), ("XDG_CURRENT_DESKTOP", "KDE")]), false), None, "no Xwayland");
        // A gamescope session, and the app as a Flatpak.
        assert_eq!(watch_of(env(&[("DISPLAY", ":0"), ("XDG_CURRENT_DESKTOP", "gamescope")]), false), None);
        assert_eq!(watch_of(env(&[("DISPLAY", ":0"), ("GAMESCOPE_WAYLAND_DISPLAY", "gamescope-0")]), false), None);
        assert_eq!(watch_of(env(hyprland), true), None);
        assert_eq!(watch_of(env(&[]), false), None);
    }

    #[test]
    fn reads_hyprlands_focused_window_and_its_windows() {
        assert_eq!(hyprland_active(r#"{"address": "0xa", "pid": 100}"#), Some(vec![100]));
        assert_eq!(hyprland_active("{}"), Some(vec![]), "no window has the focus");
        assert_eq!(hyprland_active(r#"{"address": "0xa", "pid": -1}"#), None, "a window whose process is not known");
        assert_eq!(hyprland_active("Invalid"), None);
        assert_eq!(hyprland_active("[]"), None);
        let clients = r#"[
            {"address": "0xa", "mapped": true, "pid": 100},
            {"address": "0xb", "mapped": false, "pid": 200},
            {"address": "0xc", "mapped": true, "pid": -1},
            {"address": "0xd", "pid": 300}
        ]"#;
        assert_eq!(hyprland_windows(clients), Some(vec![100, 300]));
        assert_eq!(hyprland_windows("[]"), Some(vec![]));
        assert_eq!(hyprland_windows("nope"), None);
    }

    #[test]
    fn reads_sways_focused_window_and_its_windows() {
        let tree = |focused_ws: bool, focused_win: bool, pid: &str| {
            format!(
                r#"{{"id": 1, "type": "root", "focused": false, "nodes": [
                    {{"id": 2, "type": "output", "focused": false, "nodes": [
                        {{"id": 3, "type": "workspace", "focused": {focused_ws}, "nodes": [
                            {{"id": 30, "type": "con", "pid": 200, "focused": false, "nodes": []}}
                        ], "floating_nodes": [
                            {{"id": 31, "type": "floating_con", {pid} "focused": {focused_win}, "nodes": []}}
                        ]}}
                    ]}}
                ]}}"#
            )
        };
        assert_eq!(sway_active(&tree(false, true, r#""pid": 201,"#)), Some(vec![201]));
        assert_eq!(sway_active(&tree(true, false, r#""pid": 201,"#)), Some(vec![]), "an empty workspace has the focus");
        assert_eq!(sway_active(&tree(false, false, r#""pid": 201,"#)), Some(vec![]));
        assert_eq!(sway_active(&tree(false, true, "")), None, "a window whose process is not known");
        assert_eq!(sway_active("not json"), None);
        let mut pids = sway_windows(&tree(false, true, r#""pid": 201,"#)).unwrap();
        pids.sort_unstable();
        assert_eq!(pids, [200, 201]);
    }

    /// What this desktop says, for a look by hand:
    /// `cargo test -p heronite-overlay -- --ignored --nocapture this_desktop`.
    #[test]
    #[ignore = "asks the running desktop; prints its answer"]
    fn this_desktop() {
        println!("watch: {:?}", watch());
        println!("active: {:?}", active_pids());
        println!("windows: {:?}", window_pids());
    }
}
