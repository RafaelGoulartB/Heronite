use std::cell::{Cell, OnceCell};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;

use rustix::pipe::{pipe_with, PipeFlags};
use serde_json::{json, Value};

use super::*;
use crate::game_window::capture;

thread_local! {
    static SERVER: OnceCell<mpsc::Sender<(Vec<u8>, File)>> = const { OnceCell::new() };
    static COMPOSITOR: Cell<i32> = const { Cell::new(20) };
}

pub(in super::super) fn active() -> bool {
    SERVER.with(|server| server.get().is_some())
}

pub(in super::super) fn compositor() -> Option<Pid> {
    Pid::from_raw(COMPOSITOR.get())
}

pub(in super::super) fn respond(request: &[u8]) -> Option<File> {
    SERVER.with(|server| {
        let pending = server.get()?;
        let (client, peer) = pipe_with(PipeFlags::NONBLOCK | PipeFlags::CLOEXEC).unwrap();
        pending.send((request.to_vec(), File::from(peer))).unwrap();
        Some(File::from(client))
    })
}

struct Server {
    runtime: tempfile::TempDir,
    pending: mpsc::Receiver<(Vec<u8>, File)>,
    events: Option<File>,
}

impl Server {
    fn new(pending: mpsc::Receiver<(Vec<u8>, File)>) -> Self {
        let runtime = tempfile::tempdir().unwrap();
        fs::set_permissions(runtime.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let socket = runtime.path().join("niri.sock");
        for key in ["WAYLAND_SOCKET", "SWAYSOCK", "HYPRLAND_INSTANCE_SIGNATURE", "GAMESCOPE_WAYLAND_DISPLAY"] {
            std::env::remove_var(key);
        }
        std::env::set_var("XDG_CURRENT_DESKTOP", "niri");
        std::env::set_var("XDG_RUNTIME_DIR", runtime.path());
        std::env::set_var("WAYLAND_DISPLAY", "wayland-test");
        std::env::set_var("NIRI_SOCKET", socket);
        // There is no grim, desktop or command-line IPC client in this fixture.
        std::env::set_var("PATH", runtime.path());
        Self { runtime, pending, events: None }
    }

    fn request(&self) -> (Value, File) {
        let (line, writer) = self.pending.recv_timeout(Duration::from_secs(2)).expect("missing request");
        assert!(line.ends_with(b"\n"));
        (serde_json::from_slice(&line).unwrap(), writer)
    }

    fn subscribe(&mut self, initial: &str) {
        let (request, mut stream) = self.request();
        assert_eq!(request, "EventStream");
        stream.write_all(initial.as_bytes()).unwrap();
        self.events = Some(stream);
    }

    fn answer(&self, name: &str, line: &str) {
        let (request, mut socket) = self.request();
        assert_eq!(request, name);
        writeln!(socket, "{line}").unwrap();
    }

    fn version(&self) {
        self.answer("Version", r#"{"Ok":{"Version":"26.12"}}"#);
    }

    fn focus(&self, window: &str) {
        self.answer("FocusedWindow", &reply(window));
    }

    fn ready(&mut self) {
        self.subscribe(&snapshot(WINDOW));
        self.version();
        self.focus(WINDOW);
    }

    fn action(&self) -> (PathBuf, File) {
        let (action, socket) = self.request();
        let path = PathBuf::from(action["Action"]["ScreenshotWindow"]["path"].as_str().unwrap());
        assert_eq!(
            action,
            json!({"Action":{"ScreenshotWindow":{
                "id":4294967350_u64, "write_to_disk":true, "send_notification":false, "show_pointer":false, "path":path
            }}})
        );
        assert!(path.is_absolute() && path.starts_with(self.runtime.path()) && !path.exists());
        let parent = path.parent().unwrap();
        assert_ne!(parent, self.runtime.path());
        assert_eq!(fs::metadata(parent).unwrap().permissions().mode() & 0o777, 0o700);
        (path, socket)
    }

    fn event(&mut self, event: Value) {
        writeln!(self.events.as_mut().unwrap(), "{event}").unwrap();
    }
}

fn simulate(capture: impl FnOnce() -> Option<Vec<u8>> + Send, script: impl FnOnce(&mut Server)) -> Option<Vec<u8>> {
    let (tx, rx) = mpsc::channel();
    let mut server = Server::new(rx);
    std::thread::scope(|scope| {
        let client = scope.spawn(move || {
            SERVER.with(|server| server.set(tx).unwrap());
            capture()
        });
        script(&mut server);
        let frame = client.join().unwrap();
        assert!(matches!(server.pending.try_recv(), Err(mpsc::TryRecvError::Disconnected)), "unexpected IPC request");
        assert_eq!(fs::read_dir(server.runtime.path()).unwrap().count(), 0, "leftover screenshot");
        frame
    })
}

fn native() -> Option<Vec<u8>> {
    capture::native_niri_screenshot(|| capture::foreground(1234, None), || true)
}

#[test]
fn settings_require_the_full_event_protocol_but_no_focused_game() {
    if !heronite_testing::alone(concat!(module_path!(), "::settings_require_the_full_event_protocol_but_no_focused_game")) {
        return;
    }
    let probe = || capture::supported().then(Vec::new);
    assert!(simulate(probe, |server| {
        server.subscribe(&snapshot(""));
        server.focus("null");
    })
    .is_some());

    // niri 26.04 stops after CastsChanged and keeps the subscription open.
    let old = snapshot(WINDOW).replace("{\"TouchpadToggled\":{\"on\":true}}\n", "");
    assert!(simulate(probe, |server| server.subscribe(&old)).is_none());
}

#[test]
fn native_uses_the_approved_window_and_waits_for_its_own_event_even_without_grim() {
    if !heronite_testing::alone(concat!(module_path!(), "::native_uses_the_approved_window_and_waits_for_its_own_event_even_without_grim"))
    {
        return;
    }
    let frame = simulate(native, |server| {
        server.ready();
        let (path, mut action) = server.action();
        action.write_all(HANDLED.as_bytes()).unwrap();
        drop(action);
        server.event(json!({"ScreenshotCaptured":{"path":null}}));
        server.event(json!({"ScreenshotCaptured":{"path":"/some/other/window.png"}}));
        fs::write(&path, png()).unwrap();
        server.event(json!({"ScreenshotCaptured":{"path":path}}));
        server.focus(WINDOW);
    });
    assert_eq!(frame, Some(png()));
}

#[test]
fn absent_grim_and_a_failed_window_read_never_request_native_ipc() {
    if !heronite_testing::alone(concat!(module_path!(), "::absent_grim_and_a_failed_window_read_never_request_native_ipc")) {
        return;
    }
    let frame = simulate(
        || {
            capture::screenshot(
                || capture::foreground(1234, None),
                || true,
                |window| {
                    assert_eq!(window.toplevel.as_deref(), Some("4294967350"));
                    assert_eq!(window.fullscreen_output, None);
                    None
                },
            )
        },
        |server| {
            server.subscribe(&snapshot(WINDOW));
            server.focus(WINDOW);
        },
    );
    assert!(frame.is_none());
}

#[test]
fn native_skips_the_action_without_permission_a_live_guard_supported_version_and_game_pid() {
    if !heronite_testing::alone(concat!(
        module_path!(),
        "::native_skips_the_action_without_permission_a_live_guard_supported_version_and_game_pid"
    )) {
        return;
    }
    assert!(simulate(|| capture::native_niri_screenshot(|| panic!("unauthorized query"), || false), |_| {}).is_none());
    let invalid = snapshot(WINDOW).replace("TouchpadToggled", "Unexpected");
    assert!(simulate(native, |server| server.subscribe(&invalid)).is_none());
    for response in [r#"{"Ok":{"Version":"25.11"}}"#, r#"{"Ok":{"Version":"unknown"}}"#, r#"{"Err":"unavailable"}"#] {
        assert!(simulate(native, |server| {
            server.subscribe(&snapshot(WINDOW));
            server.answer("Version", response);
        })
        .is_none());
    }
    for window in [
        "null".into(),
        WINDOW.replace("4294967350", "0"),
        WINDOW.replace("4294967350", "9"),
        WINDOW.replace("1234", "2345"),
        WINDOW.replace("true", "false"),
    ] {
        let frame = simulate(
            || capture::native_niri_screenshot(|| super::super::foreground(|pid| pid == 1234), || true),
            |server| {
                server.subscribe(&snapshot(WINDOW));
                server.version();
                server.focus(&window);
            },
        );
        assert!(frame.is_none());
    }
    let allowed = AtomicBool::new(true);
    let frame = simulate(
        || capture::native_niri_screenshot(|| capture::foreground(1234, None), || allowed.load(Ordering::SeqCst)),
        |server| {
            server.subscribe(&snapshot(WINDOW));
            server.version();
            allowed.store(false, Ordering::SeqCst);
            server.focus(WINDOW);
        },
    );
    assert!(frame.is_none());
}

#[test]
fn an_occupied_destination_cancels_the_action_before_niri_can_write() {
    if !heronite_testing::alone(concat!(module_path!(), "::an_occupied_destination_cancels_the_action_before_niri_can_write")) {
        return;
    }
    for occupied in ["parent link", "file link", "file"] {
        assert!(simulate(native, |server| {
            server.subscribe(&snapshot(WINDOW));
            server.version();
            let (request, mut socket) = server.request();
            assert_eq!(request, "FocusedWindow");
            let dir = fs::read_dir(server.runtime.path()).unwrap().next().unwrap().unwrap().path();
            let path = dir.join("window.png");
            match occupied {
                "parent link" => {
                    fs::remove_dir(&dir).unwrap();
                    std::os::unix::fs::symlink(server.runtime.path(), dir).unwrap();
                }
                "file link" => std::os::unix::fs::symlink(dir.join("missing"), path).unwrap(),
                _ => fs::write(path, png()).unwrap(),
            }
            writeln!(socket, "{}", reply(WINDOW)).unwrap();
        })
        .is_none());
    }
}

#[test]
fn an_unverified_compositor_cannot_authorize_either_capture_method() {
    if !heronite_testing::alone(concat!(module_path!(), "::an_unverified_compositor_cannot_authorize_either_capture_method")) {
        return;
    }
    assert!(simulate(
        || {
            COMPOSITOR.set(0);
            assert!(!capture::supported());
            assert!(native().is_none());
            capture::screenshot(|| capture::foreground(1234, None), || true, |_| panic!("unverified capture"))
        },
        |_| {},
    )
    .is_none());
}

#[test]
fn a_replaced_ipc_server_cannot_inherit_an_earlier_version_check() {
    if !heronite_testing::alone(concat!(module_path!(), "::a_replaced_ipc_server_cannot_inherit_an_earlier_version_check")) {
        return;
    }
    let frame = simulate(
        || {
            capture::native_niri_screenshot(
                || {
                    let window = capture::foreground(1234, None)?;
                    COMPOSITOR.set(21);
                    Some(window)
                },
                || true,
            )
        },
        Server::ready,
    );
    assert!(frame.is_none());
}

#[test]
fn both_focus_replies_must_come_from_the_subscribed_compositor() {
    if !heronite_testing::alone(concat!(module_path!(), "::both_focus_replies_must_come_from_the_subscribed_compositor")) {
        return;
    }
    for changed in [1, 2] {
        let frame = simulate(
            || {
                let query = Cell::new(0);
                capture::native_niri_screenshot(
                    || {
                        query.set(query.get() + 1);
                        COMPOSITOR.set(if query.get() == changed { 21 } else { 20 });
                        let window = capture::foreground(1234, None);
                        COMPOSITOR.set(20);
                        window
                    },
                    || true,
                )
            },
            |server| {
                server.ready();
                if changed == 2 {
                    let (path, mut action) = server.action();
                    fs::write(&path, png()).unwrap();
                    server.event(json!({"ScreenshotCaptured":{"path":path}}));
                    action.write_all(HANDLED.as_bytes()).unwrap();
                    drop(action);
                    server.focus(WINDOW);
                }
            },
        );
        assert!(frame.is_none());
    }
}

#[test]
fn the_action_needs_a_single_ack_and_the_event_stream_must_stay_live() {
    if !heronite_testing::alone(concat!(module_path!(), "::the_action_needs_a_single_ack_and_the_event_stream_must_stay_live")) {
        return;
    }
    for ack in ["", "{\"Err\":\"denied\"}\n", "{\"Ok\":\"Other\"}\n", HANDLED.trim_end(), &HANDLED.repeat(2)] {
        let frame = simulate(native, |server| {
            server.ready();
            let (path, mut action) = server.action();
            fs::write(&path, png()).unwrap();
            server.event(json!({"ScreenshotCaptured":{"path":path}}));
            action.write_all(ack.as_bytes()).unwrap();
        });
        assert!(frame.is_none());
    }
    for interrupted in [None, Some(json!({"WindowFocusChanged":{"id":9}})), Some(json!({"ScreenshotCaptured":{"path":null}}))] {
        let frame = simulate(native, |server| {
            server.ready();
            let (path, mut action) = server.action();
            fs::write(&path, png()).unwrap();
            if let Some(event) = interrupted {
                server.event(event);
            }
            drop(server.events.take());
            action.write_all(HANDLED.as_bytes()).unwrap();
        });
        assert!(frame.is_none());
    }
}

#[test]
fn a_matching_event_cannot_override_lost_focus_disconnection_or_revoked_permission() {
    if !heronite_testing::alone(concat!(
        module_path!(),
        "::a_matching_event_cannot_override_lost_focus_disconnection_or_revoked_permission"
    )) {
        return;
    }
    for change in ["switch", "post query", "disconnect", "revoke", "none"] {
        let allowed = AtomicBool::new(true);
        let frame = simulate(
            || capture::native_niri_screenshot(|| capture::foreground(1234, None), || allowed.load(Ordering::SeqCst)),
            |server| {
                server.ready();
                let (path, mut action) = server.action();
                fs::write(&path, png()).unwrap();
                // Include events buffered before the action acknowledgement.
                server.event(json!({"ScreenshotCaptured":{"path":path}}));
                match change {
                    "switch" => {
                        server.event(json!({"WindowFocusChanged":{"id":null}}));
                        server.event(json!({"WindowFocusChanged":{"id":4294967350_u64}}));
                    }
                    "disconnect" => drop(server.events.take()),
                    "revoke" => allowed.store(false, Ordering::SeqCst),
                    _ => {}
                }
                action.write_all(HANDLED.as_bytes()).unwrap();
                drop(action);
                if change == "post query" {
                    server.focus(&WINDOW.replace("4294967350", "99"));
                } else {
                    server.focus(WINDOW);
                }
            },
        );
        assert_eq!(frame, (change == "none").then(png), "{change}");
    }
}

#[test]
fn a_finished_file_alone_does_not_complete_the_action_or_survive_timeout() {
    if !heronite_testing::alone(concat!(module_path!(), "::a_finished_file_alone_does_not_complete_the_action_or_survive_timeout")) {
        return;
    }
    let started = Instant::now();
    let frame = simulate(native, |server| {
        server.ready();
        let (path, mut action) = server.action();
        fs::write(path, png()).unwrap();
        action.write_all(HANDLED.as_bytes()).unwrap();
        server.event(json!({"ScreenshotCaptured":{"path":"/a/different/file.png"}}));
    });
    assert!(frame.is_none());
    assert!(started.elapsed() < Duration::from_secs(5));
}
