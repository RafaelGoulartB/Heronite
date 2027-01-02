//! Which window has the focus and which processes have windows, for play
//! time counted only while the game has the focus (`heronite_launch::focus`).
//! Read-only: Hyprland's socket, `swaymsg`, the X11 root's `_NET_ACTIVE_WINDOW`
//! (also kept by KDE/GNOME for Xwayland windows) and Windows' foreground window.
//! Other compositors, gamescope and the Flatpak app (another pid namespace) get `None`.

use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Watch {
    Hyprland,
    Sway,
    X11,
    Windows,
}

fn watch() -> Option<Watch> {
    if cfg!(windows) {
        return Some(Watch::Windows);
    }
    if !cfg!(target_os = "linux") {
        return None;
    }
    watch_of(session_var, &observable_desktop()?)
}

fn session_var(name: &str) -> Option<String> {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(|v| v.to_string_lossy().into_owned())
}

/// Focus tracking and automatic screenshots both need the compositor's PID namespace.
pub(super) fn observable_desktop() -> Option<String> {
    let desktop = session_var("XDG_CURRENT_DESKTOP").unwrap_or_default().to_lowercase();
    let flatpak = std::path::Path::new("/.flatpak-info").exists();
    allowed(flatpak, session_var("GAMESCOPE_WAYLAND_DISPLAY").is_some(), &desktop).then_some(desktop)
}

fn allowed(flatpak: bool, gamescope: bool, desktop: &str) -> bool {
    // A gamescope session shows one program at a time and is its own window manager.
    !flatpak && !gamescope && !desktop.contains("gamescope")
}

/// [`watch`] from the session's variables (Linux).
fn watch_of(var: impl Fn(&str) -> Option<String>, desktop: &str) -> Option<Watch> {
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

fn pid_of(window: &Value) -> Option<u32> {
    window["pid"].as_u64().and_then(|pid| u32::try_from(pid).ok()).filter(|pid| *pid > 0)
}

fn hyprland_active(json: &str) -> Option<Vec<u32>> {
    let window = serde_json::from_str::<Value>(json).ok()?;
    let window = window.as_object()?;
    if window.is_empty() {
        return Some(Vec::new());
    }
    pid_of(&Value::Object(window.clone())).map(|pid| vec![pid])
}

fn hyprland_windows(json: &str) -> Option<Vec<u32>> {
    let clients = serde_json::from_str::<Value>(json).ok()?;
    Some(clients.as_array()?.iter().filter(|c| c["mapped"].as_bool().unwrap_or(true)).filter_map(pid_of).collect())
}

fn sway_nodes(node: &Value, out: &mut Vec<Value>) {
    for key in ["nodes", "floating_nodes"] {
        for child in node[key].as_array().into_iter().flatten() {
            sway_nodes(child, out);
        }
    }
    out.push(node.clone());
}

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

/// Sends a read-only JSON/text request to Hyprland's IPC socket, falling back
/// to `hyprctl` if the socket is unavailable.
pub(crate) fn hyprland_ask(request: &str) -> Option<String> {
    hyprland::ask(request)
}

#[cfg(target_os = "linux")]
mod hyprland {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;
    use std::path::PathBuf;
    use std::time::Duration;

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

    /// A connection for one look only: holding one would keep a compositor's
    /// Xwayland alive after its last X11 program is gone.
    pub(super) struct Root {
        conn: RustConnection,
        root: Window,
        active: u32,
        client_list: u32,
        wm_pid: u32,
        resources: bool,
    }

    /// Connects and runs `ask`. On Wayland only while Xwayland already runs, so
    /// a look never starts it.
    pub(super) fn ask<T>(ask: impl FnOnce(&Root) -> Result<Option<T>, String>) -> Option<T> {
        if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()) && !xwayland_runs() {
            return None;
        }
        Root::connect().and_then(|root| ask(&root)).unwrap_or_else(|e| {
            log::debug!("X11 focus: {e}");
            None
        })
    }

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

        /// The client's pid as the server sees it (X-Resource), since a sandboxed
        /// program knows itself by another number; else `_NET_WM_PID`.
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

    #[test]
    fn capture_and_playtime_exclude_gamescope_and_the_launchers_flatpak() {
        assert!(allowed(false, false, "niri"));
        assert!(!allowed(true, false, "niri"));
        assert!(!allowed(false, true, "niri"));
        assert!(!allowed(false, false, "gamescope:niri"));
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
}
