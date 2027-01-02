//! Correlate niri's focused satellite surface with the local X11 focus.
//! There is no shared window ID. Require an unambiguous class *and* server
//! attribution of both clients; a name or a client-supplied PID never suffices.
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::Duration;
use x11rb::connection::Connection;
use x11rb::protocol::res::{ClientIdMask, ClientIdSpec, ConnectionExt as _};
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, MapState, Window};
use x11rb::rust_connection::RustConnection;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Client {
    pub pid: u32,
    xid: Window,
    manager: Window,
}

pub(super) fn resolve(proxy: u32, class: &str) -> Option<Client> {
    if class.is_empty() || class.len() > 256 || !class.is_ascii() || class.contains('\0') {
        return None;
    }
    let display = std::env::var("DISPLAY").ok()?;
    let number = display.strip_prefix(':')?.strip_suffix(".0").unwrap_or(&display[1..]);
    number.parse::<u16>().ok()?;
    if !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    // A wedged X server must neither block the screenshot worker nor spawn
    // more waiters on subsequent unlocks. Only one outstanding probe.
    static BUSY: AtomicBool = AtomicBool::new(false);
    if BUSY.swap(true, Ordering::AcqRel) {
        return None;
    }
    struct Lease;
    impl Drop for Lease {
        fn drop(&mut self) {
            BUSY.store(false, Ordering::Release);
        }
    }
    let lease = Lease;
    let class = class.to_owned();
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("niri-xres".into())
        .spawn(move || {
            let answer = probe(proxy, &class, &display);
            drop(lease);
            let _ = tx.send(answer);
        })
        .ok()?;
    rx.recv_timeout(Duration::from_millis(250)).ok()?
}

fn local_pid(conn: &RustConnection, xid: Window) -> Option<u32> {
    let mask = ClientIdMask::LOCAL_CLIENT_PID;
    let reply = conn.res_query_client_ids(&[ClientIdSpec { client: xid, mask }]).ok()?.reply().ok()?;
    let [id] = reply.ids.as_slice() else { return None };
    let [pid] = id.value.as_slice() else { return None };
    (id.spec.mask == mask && *pid > 1 && *pid <= i32::MAX as u32).then_some(*pid)
}

fn probe(proxy: u32, class: &str, display: &str) -> Option<Client> {
    let (c, screen) = RustConnection::connect(Some(display)).ok()?;
    if screen != 0 {
        return None;
    }
    let root = c.setup().roots.first()?.root;
    let version = c.res_query_version(1, 2).ok()?.reply().ok()?;
    if (version.server_major, version.server_minor) < (1, 2) {
        return None;
    }
    let atom = |name: &[u8]| Some(c.intern_atom(true, name).ok()?.reply().ok()?.atom);
    let wm = atom(b"WM_S0")?;
    let manager = c.get_selection_owner(wm).ok()?.reply().ok()?.owner;
    if manager <= 1 || local_pid(&c, manager)? != proxy {
        return None;
    }
    let active = atom(b"_NET_ACTIVE_WINDOW")?;
    let focused = || {
        let xid = c.get_input_focus().ok()?.reply().ok()?.focus;
        let prop = c.get_property(false, root, active, AtomEnum::WINDOW, 0, 1).ok()?.reply().ok()?;
        (xid > 1 && prop.bytes_after == 0 && prop.value32()?.next() == Some(xid)).then_some(xid)
    };
    let xid = focused()?;
    let pid = local_pid(&c, xid)?;
    if pid == proxy {
        return None;
    }
    let attrs = c.get_window_attributes(xid).ok()?.reply().ok()?;
    if attrs.map_state != MapState::VIEWABLE || attrs.override_redirect || c.query_tree(xid).ok()?.reply().ok()?.parent != root {
        return None;
    }
    let prop = c.get_property(false, xid, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 256).ok()?.reply().ok()?;
    if prop.format != 8 || prop.bytes_after != 0 || !matches_class(&prop.value, class) {
        return None;
    }
    if focused()? != xid || local_pid(&c, xid)? != pid || c.get_selection_owner(wm).ok()?.reply().ok()?.owner != manager {
        return None;
    }
    Some(Client { pid, xid, manager })
}

#[cfg(test)]
#[test]
fn exact_class_only_not_instance_prefix_or_trailing_data() {
    assert!(matches_class(b"wine\0steam_app_42\0", "steam_app_42"));
    for bytes in [b"steam_app_42\0wine\0".as_slice(), b"wine\0steam_app_420\0", b"wine\0steam_app_42", b"wine\0steam_app_42\0bad"] {
        assert!(!matches_class(bytes, "steam_app_42"));
    }
}

#[cfg(test)]
#[test]
fn changed_xid_or_owner_discards_a_frame_even_on_the_same_surface() {
    use super::super::{guarded_screenshot, Foreground};
    use std::cell::Cell;
    let original = Client { pid: 78, xid: 80, manager: 42 };
    for other in [Client { xid: 81, ..original }, Client { pid: 79, ..original }, Client { manager: 43, ..original }, original.clone()] {
        let first = Cell::new(true);
        let foreground = || {
            let client = if first.replace(false) { original.clone() } else { other.clone() };
            let mut focus: super::Focus = serde_json::from_str(r#"{"pid":1234,"app_id":"game"}"#).unwrap();
            focus.client = Some(client);
            Some(Foreground { toplevel: Some("7".into()), fullscreen_output: None, address: None, niri: Some(focus) })
        };
        let frame = guarded_screenshot(foreground, (), |_, _| true, |_, _| Some(vec![1]));
        assert_eq!(frame.is_some(), original == other);
    }
}

fn matches_class(raw: &[u8], class: &str) -> bool {
    let mut parts = raw.split(|b| *b == 0);
    parts.next().is_some() && parts.next() == Some(class.as_bytes()) && parts.next() == Some(&[][..]) && parts.next().is_none()
}
