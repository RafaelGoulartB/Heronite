use std::io::{self, BufReader, Cursor, Read};

use super::*;

pub(super) mod ipc;

pub(super) fn png() -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, 2, 1);
    encoder.set_color(png::ColorType::Rgb);
    encoder.write_header().unwrap().write_image_data(&[1, 2, 3, 4, 5, 6]).unwrap();
    bytes
}

const WINDOW: &str = r#"{"id":4294967350,"pid":1234,"is_focused":true,"workspace_id":5,"focus_timestamp":null}"#;
const HANDLED: &str = "{\"Ok\":\"Handled\"}\n";

fn reply(window: &str) -> String {
    format!(r#"{{"Ok":{{"FocusedWindow":{window}}}}}"#)
}

fn focused(window: &str) -> Option<Option<Window>> {
    read_focus(format!("{}\n", reply(window)).as_bytes())
}

fn target(window: &str) -> Option<Foreground> {
    focused(window)??.target(|pid| pid == 1234)
}

#[test]
fn only_a_complete_version_reply_can_identify_niris_window_path_protocol() {
    let supports = |data: &str| native::supports_path(data.as_bytes());
    for version in [
        "26.12",
        "26.12.0",
        "26.12 (git commit 1234567)",
        "26.12.1 (unknown commit)",
        "26.12 (916ab0a-iris1)",
        "26.12 (916ab0a)",
        "26.12.1 (916ab0abcf2f5cb1021fd9c8e10689c01908aa54)",
    ] {
        let line = format!("{{\"Ok\":{{\"Version\":\"{version}\"}}}}\n");
        assert!(supports(&line), "{version}");
        assert!(!supports(line.trim_end()));
        assert!(!supports(&line.repeat(2)));
        assert!(!supports(&format!("{}{}\n", line.trim_end(), " ".repeat(MAX_BURST as usize))));
    }
    for version in ["", "25.11", "26.11.9", "26.120", "26.12-rc1", "26.12.", "26.12.0-rc1", "git", "25.11 (26.12)", "26.12 garbage"] {
        assert!(!supports(&format!("{{\"Ok\":{{\"Version\":\"{version}\"}}}}\n")), "{version}");
    }
    for version in [
        "26.12 (rc1)",
        "26.12 (25.11)",
        "26.12 (git commit )",
        "26.12 (unknown commit) (25.11)",
        "26.12 (916ab0)",
        "26.12 (916ab0x)",
        "26.12 (916ab0a-)",
        "26.04 (916ab0a)",
    ] {
        assert!(!supports(&format!("{{\"Ok\":{{\"Version\":\"{version}\"}}}}\n")), "{version}");
    }
    for response in [
        r#"{"Ok":{"Version":26.12}}"#,
        r#"{"Ok":{"Version":"26.12","Version":"25.11"}}"#,
        r#"{"Ok":{"Version":"26.12"},"Err":"denied"}"#,
        r#"{"Err":"26.12"}"#,
        r#"{"Ok":"Handled"}"#,
        r#"{"Version":"26.12"}"#,
    ] {
        assert!(!supports(&format!("{response}\n")), "{response}");
    }
}

#[test]
fn niri_settings_can_recognize_a_session_without_a_game() {
    assert!(matches!(focused("null"), Some(None)));
    for reply in [
        r#"{"Ok":{}}"#,
        r#"{"Ok":{"Windows":[]}}"#,
        r#"{"Err":"denied"}"#,
        r#"{"Ok":{"FocusedWindow":null},"Err":"denied"}"#,
        r#"{"Ok":{"FocusedWindow":{"id":5,"is_focused":true}}}"#,
        r#"{"Ok":{"FocusedWindow":{"id":5,"pid":0,"is_focused":true}}}"#,
        r#"{"Ok":{"FocusedWindow":{"id":5,"pid":1234,"is_focused":false}}}"#,
        r#"{"Ok":{"FocusedWindow":[5,1234,true]}}"#,
        r#"{"FocusedWindow":null}"#,
        "null",
        "not json",
    ] {
        assert!(read_focus(format!("{reply}\n").as_bytes()).is_none(), "{reply}");
    }
}

#[test]
fn a_missing_or_stale_socket_never_selects_an_output_or_a_replay() {
    if !heronite_testing::alone(concat!(module_path!(), "::a_missing_or_stale_socket_never_selects_an_output_or_a_replay")) {
        return;
    }
    use super::super::{screenshot, Continuity};

    let dir = tempfile::tempdir().unwrap();
    std::env::remove_var("HYPRLAND_INSTANCE_SIGNATURE");
    std::env::remove_var("SWAYSOCK");
    std::env::remove_var("WAYLAND_SOCKET");
    std::env::set_var("XDG_RUNTIME_DIR", dir.path());
    std::env::set_var("XDG_CURRENT_DESKTOP", "niri");
    std::env::set_var("WAYLAND_DISPLAY", "wayland-test");
    std::env::remove_var("NIRI_SOCKET");
    for path in [None, Some("".into()), Some("relative.sock".into()), Some(dir.path().join("missing.sock"))] {
        if let Some(path) = path {
            std::env::set_var("NIRI_SOCKET", path);
        }
        assert!(!super::super::supported());
        assert!(Continuity::start().is_none());
        assert!(super::super::foreground(1234, Some("620")).is_none());
        assert!(screenshot(|| panic!("missing subscription"), || true, |_| panic!("unexpected capture")).is_none());
    }
    assert!(!crate::game_window::supported(), "capture support must not advertise Back to game");
    assert!(!crate::game_window::tells_focus(), "playtime has no niri watcher");
    for name in ["HYPRLAND_INSTANCE_SIGNATURE", "SWAYSOCK"] {
        std::env::set_var(name, "outer");
        assert!(!super::super::supported(), "a stale niri socket cannot select the outer session");
        std::env::remove_var(name);
    }
}

#[test]
fn a_nested_session_cannot_use_another_niri_displays_window_ids() {
    let runtime = Path::new("/run/test");
    let socket = runtime.join("niri.wayland-5.1234.sock");
    let matches = |display: &str| same_display(&socket, &runtime.join(display));
    assert!(matches("/run/test/wayland-5"));
    assert!(!matches("/run/outer/wayland-5"));
    assert!(matches("wayland-5"));
    assert!(!matches("wayland-50"));
    assert!(!matches("wayland-2"));
    assert!(!matches(""));
    assert!(!same_display(Path::new("relative.sock"), Path::new("wayland-5")));
}

#[test]
fn a_focused_reply_must_be_a_single_complete_bounded_line() {
    let ok = reply(WINDOW);
    let read = |data: String| read_focus(BufReader::new(Cursor::new(data)));
    assert!(read(format!("{ok}\n")).flatten().is_some());
    let split = BufReader::with_capacity(ok.len() + 1, Cursor::new(format!("{ok}\n{ok}\n")));
    assert!(read_focus(split).is_none(), "a second reply in the next read");
    assert!(read(ok.clone()).is_none());
    assert!(read(format!("{ok}\n{ok}\n")).is_none());
    assert!(read(format!("{ok}{}\n", " ".repeat(MAX_BURST as usize))).is_none());
}

#[test]
fn a_silent_stream_cannot_renew_its_deadline() {
    let (_peer, stream) = UnixStream::pair().unwrap();
    stream.set_nonblocking(true).unwrap();
    let mut socket = Socket {
        stream: File::from(OwnedFd::from(stream)),
        compositor: Pid::from_raw(20).unwrap(),
        deadline: Some(Instant::now() + Duration::from_millis(20)),
    };
    let mut buf = [0; 1];
    assert_eq!(socket.read(&mut buf).unwrap_err().kind(), io::ErrorKind::TimedOut);
    assert_eq!(socket.read(&mut buf).unwrap_err().kind(), io::ErrorKind::TimedOut);
}

#[test]
fn niri_foreground_is_a_decimal_window_id_even_in_fullscreen() {
    let window = target(WINDOW).unwrap();
    assert_eq!(window.toplevel.as_deref(), Some("4294967350"));
    assert_eq!(window.fullscreen_output, None);
    let fullscreen = r#"{"id":4294967350,"pid":1234,"is_focused":true,"title":"Sky","app_id":null,"is_fullscreen":true,"output":"DP-1"}"#;
    assert_eq!(target(fullscreen).unwrap(), window);
    let other = focused(&WINDOW.replace("1234", "1235")).unwrap().unwrap().target(|_| true);
    assert_ne!(Some(window), other, "another owner, even one in the same game");
}

#[test]
fn a_new_focus_timestamp_is_a_switch_even_if_the_focus_event_has_not_arrived() {
    let focused_at = |secs| format!(r#"{{"id":4294967350,"pid":1234,"is_focused":true,"focus_timestamp":{{"secs":{secs},"nanos":0}}}}"#);
    let original = focused_at(10);
    let changed = focused_at(11);
    let pending = snapshot(&original);
    let mut stream = BufReader::new(Subscription { pending: pending.as_bytes(), during_capture: &[] });
    let mut guard = initial_focus(&mut stream).unwrap().unwrap().guard(stream);
    assert!(guard.uninterrupted(&target(&original).unwrap()));
    assert!(!guard.uninterrupted(&target(&changed).unwrap()));
    assert_ne!(target(&original), target(&changed));
    assert!(target(&original.replace("\"secs\"", "\"bad\"")).is_none());
}

#[test]
fn a_matching_title_or_app_id_never_replaces_a_focused_game_process() {
    for window in [
        "null",
        "{}",
        r#"{"id":7,"title":"Sky","app_id":"steam_app_1234","pid":2345,"is_focused":true}"#,
        r#"{"id":7,"pid":1234}"#,
        r#"{"id":7,"pid":1234,"is_focused":false}"#,
        r#"{"id":7,"pid":1234,"is_focused":1}"#,
        r#"{"pid":1234,"is_focused":true}"#,
        r#"{"id":0,"pid":1234,"is_focused":true}"#,
        r#"{"id":-1,"pid":1234,"is_focused":true}"#,
        r#"{"id":"7","pid":1234,"is_focused":true}"#,
        r#"{"id":18446744073709551616,"pid":1234,"is_focused":true}"#,
        r#"{"id":7,"pid":5678,"pid":1234,"is_focused":true}"#,
        r#"{"id":7,"is_focused":true}"#,
        r#"{"id":7,"pid":null,"is_focused":true}"#,
    ] {
        assert!(target(window).is_none(), "{window}");
    }
    for pid in ["-1", "0", "1", "4294967296", "1.5", r#""1234""#] {
        let found = focused(&WINDOW.replace("1234", pid)).flatten().and_then(|w| w.target(|_| true));
        assert!(found.is_none(), "{pid}");
    }
}

// The queue is empty once between these two bursts. EOF would mean disconnection.
struct Subscription<'a> {
    pending: &'a [u8],
    during_capture: &'a [u8],
}

impl Read for Subscription<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pending.is_empty() {
            self.pending = std::mem::take(&mut self.during_capture);
            return Err(io::ErrorKind::WouldBlock.into());
        }
        self.pending.read(buf)
    }
}

fn snapshot(window: &str) -> String {
    format!(
        "{HANDLED}{}\n{}\n{}\n{}\n{}\n{}\n{}\n",
        r#"{"WorkspacesChanged":{"workspaces":[]}}"#,
        format_args!(r#"{{"WindowsChanged":{{"windows":[{window}]}}}}"#),
        r#"{"KeyboardLayoutsChanged":{"keyboard_layouts":{"names":["us"],"current_idx":0}}}"#,
        r#"{"OverviewOpenedOrClosed":{"is_open":false}}"#,
        r#"{"ConfigLoaded":{"failed":false}}"#,
        r#"{"CastsChanged":{"casts":[]}}"#,
        r#"{"TouchpadToggled":{"on":true}}"#,
    )
}

fn uninterrupted(events: &str) -> bool {
    let mut stream = BufReader::new(Subscription { pending: events.as_bytes(), during_capture: &[] });
    let Some(Some(initial)) = initial_focus(&mut stream) else { return false };
    initial.guard(stream).uninterrupted(&target(WINDOW).unwrap())
}

#[test]
fn native_waits_for_screenshot_captured_with_the_exact_requested_path() {
    let window = focused(WINDOW).unwrap().unwrap();
    let path = "/run/test/private/window.png";
    let event = |path| format!("{{\"ScreenshotCaptured\":{{\"path\":{path}}}}}\n");
    let done = event(r#""/run/test/private/window.png""#);
    let wait = |events: &str| {
        let mut reader = BufReader::with_capacity(3, Cursor::new(events));
        read_events(&mut reader, &window, Some(path))
    };
    assert!(wait(&done));
    for unrelated in [event("null"), event(r#""/run/test/other/window.png""#), event(r#""/run/test/private/./window.png""#)] {
        assert!(!wait(&unrelated));
        assert!(wait(&format!("{unrelated}{done}")));
    }
    let update = format!("{{\"WindowOpenedOrChanged\":{{\"window\":{WINDOW}}}}}\n");
    assert!(wait(&format!("{update}{done}")));
    assert!(!wait(""));
    assert!(!wait(done.trim_end()));
    for interrupted in [
        done.replace("ScreenshotCaptured", "ScreenshotTaken"),
        event("42"),
        event(r#""/run/test/private/window.png","path":null"#),
        done.replace("\"path\"", "\"file\""),
        done.replace(&format!("{{\"path\":\"{path}\"}}"), &format!("[\"{path}\"]")),
        update.replace("1234", "1235"),
        "{\"WindowFocusChanged\":{\"id\":4}}\n{\"WindowFocusChanged\":{\"id\":4294967350}}\n".into(),
        "{\"WindowClosed\":{\"id\":4294967350}}\n".into(),
        event("null").repeat(256),
        event(&format!("\"{}\"", "x".repeat(MAX_BURST as usize))),
    ] {
        assert!(!wait(&format!("{interrupted}{done}")));
    }
    let mut empty = BufReader::new(Subscription { pending: &[], during_capture: &[] });
    assert!(!read_events(&mut empty, &window, Some(path)));
}

#[test]
fn niri_requires_the_subscription_ack_and_an_unambiguous_matching_initial_focus() {
    let ok = snapshot(WINDOW);
    assert!(uninterrupted(&ok));
    let without_layouts = ok.lines().filter(|line| !line.contains("KeyboardLayoutsChanged")).collect::<Vec<_>>().join("\n");
    assert!(uninterrupted(&format!("{without_layouts}\n")));
    let background = r#"{"id":33,"pid":null,"is_focused":false,"title":"Sky"}"#;
    assert!(uninterrupted(&snapshot(&format!("{background},{WINDOW}"))));
    let mut invalid = ok.replace(r#""workspaces":[]"#, r#""workspaces":[{"name":"!"}]"#).into_bytes();
    let marker = invalid.iter().position(|byte| *byte == b'!').unwrap();
    invalid[marker] = 0xff;
    assert!(initial_focus(&mut invalid.as_slice()).is_none(), "invalid UTF-8 in an ignored field");
    for bad in [
        ok.replace(HANDLED, ""),
        ok.replace("Handled", "Error"),
        ok.replace("{\"ConfigLoaded\":{\"failed\":false}}\n", ""),
        ok.replace("{\"CastsChanged\":{\"casts\":[]}}\n", ""),
        ok.replace("{\"TouchpadToggled\":{\"on\":true}}\n", ""),
        ok.replace("OverviewOpenedOrClosed", "Unknown"),
        ok.replace("is_open", "unknown"),
        ok.replace("\"on\"", "\"unknown\""),
        ok.replace("is_focused", "focused"),
        ok.replace("false", "true"),
        ok.replace(r#"{"is_open":false}"#, "[false]"),
        ok.replace(r#"{"on":true}"#, "[true]"),
        ok.replace(r#"{"workspaces":[]}"#, "[[]]"),
        ok.replace(r#"{"Ok":"Handled"}"#, r#"{"Ok":{"Handled":null}}"#),
        ok.replace(r#"{"windows":["#, r#"{"windows":[{"id":4294967350,"pid":1000,"is_focused":false},"#),
        ok.replace(r#"{"windows":["#, r#"{"windows":[{"id":99,"is_focused":false},"#),
        snapshot(""),
        snapshot(&format!("{WINDOW},{WINDOW}")),
        snapshot(&format!("{WINDOW},{}", WINDOW.replace("4294967350", "33"))),
        snapshot(&WINDOW.replace("1234", "1235")),
        snapshot(&WINDOW.replace("4294967350", "3")),
        snapshot(&WINDOW.replace("true", "false")),
        snapshot(&" ".repeat(1024 * 1024)),
    ] {
        assert!(!uninterrupted(&bad));
    }
}

#[test]
fn background_updates_only_interrupt_capture_if_the_other_window_takes_focus() {
    let background = r#"{"id":12,"pid":800,"is_focused":false,"title":"One"}"#;
    let state = snapshot(&format!("{background},{WINDOW}"));
    let updated = background.replace("One", "Two");
    let event = format!("{{\"WindowOpenedOrChanged\":{{\"window\":{updated}}}}}\n");
    let switched = event.replace("false", "true");
    assert!(uninterrupted(&format!("{state}{event}")));
    assert!(!uninterrupted(&format!("{state}{switched}{event}")));

    let window = focused(WINDOW).unwrap().unwrap();
    let done = "{\"ScreenshotCaptured\":{\"path\":\"/private/window.png\"}}\n";
    let wait = |events: &str| read_events(&mut events.as_bytes(), &window, Some("/private/window.png"));
    assert!(wait(&format!("{event}{done}")));
    assert!(!wait(&format!("{switched}{event}{done}")));
}

#[test]
fn niri_drops_even_transient_focus_changes_and_incomplete_or_disconnected_streams() {
    let initial_state = snapshot(WINDOW);
    let update = "{\"WindowOpenedOrChanged\":{\"window\":{\"id\":4294967350,\"pid\":1234,\"is_focused\":true,\"title\":\"Sky 60 FPS\"}}}\n";
    assert!(uninterrupted(&format!("{initial_state}{update}")));
    for event in [
        "{\"WindowFocusChanged\":{\"id\":4294967350}}\n",
        "{\"WindowFocusChanged\":{\"id\":null}}\n",
        "{\"WindowFocusChanged\":{\"id\":4}}\n",
        "{\"WindowFocusChanged\":{}}\n",
        "{\"WindowFocusTimestampChanged\":{\"id\":4294967350,\"focus_timestamp\":{\"secs\":2,\"nanos\":0}}}\n",
        "{\"WindowFocusChanged\":[4294967350]}\n",
        "{\"WindowFocusChanged\":{\"id\":4,\"id\":4294967350}}\n",
        "{\"WindowFocusChanged\":{\"id\":4294967350},\"WindowClosed\":{\"id\":4294967350}}\n",
        "{\"WindowFocusChanged\":{\"id\":4294967350,\"is_focused\":false}}\n",
        "{\"ConfigLoaded\":[false]}\n",
        "{\"CastsChanged\":[[]]}\n",
        "{\"TouchpadToggled\":[true]}\n",
        "{\"WindowClosed\":{\"id\":4294967350}}\n",
        "{\"WindowsChanged\":{\"windows\":[]}}\n",
        "{\"OverviewOpenedOrClosed\":{\"is_open\":true}}\n",
        "{\"WorkspaceActivated\":{\"id\":9,\"focused\":true}}\n",
        "{\"Unknown\":{}}\n",
        "{\"WindowOpenedOrChanged\":{\"window\":{}}}\n",
        &update.replace("1234", "1235"),
        &update.replace("true", "false"),
        &update.repeat(256),
        &update.replace("Sky", &"x".repeat(MAX_BURST as usize)),
        "bad json\n",
    ] {
        assert!(!uninterrupted(&format!("{initial_state}{event}{update}")));
    }
    assert!(!uninterrupted(&format!("{initial_state}{}", update.trim_end())));
    let mut closed = Cursor::new(initial_state);
    let window = initial_focus(&mut closed).unwrap().unwrap();
    assert!(!read_events(&mut closed, &window, None));
}

#[test]
fn niri_skips_the_pixel_read_if_focus_or_the_session_changed_during_setup() {
    let game = target(WINDOW).unwrap();
    let wrong_owner = snapshot(&WINDOW.replace("1234", "2345"));
    let interrupted = format!("{}{{\"WindowFocusChanged\":{{\"id\":null}}}}\n", snapshot(WINDOW));
    for (pending, permitted, current) in [
        (snapshot(WINDOW), false, Some(&game)),
        (wrong_owner, true, Some(&game)),
        (interrupted, true, Some(&game)),
        (snapshot(WINDOW), true, None),
    ] {
        let mut stream = BufReader::new(Subscription { pending: pending.as_bytes(), during_capture: &[] });
        let guard = initial_focus(&mut stream).unwrap().unwrap().guard(stream);
        assert!(guard.capture(|| current.cloned(), || permitted, |_, _| panic!("capture after a failed precondition")).is_none());
    }
}

#[test]
fn the_frame_requires_the_same_window_and_permission_on_both_sides_of_the_read() {
    use std::cell::Cell;

    let game = target(WINDOW).unwrap();
    let other = target(&WINDOW.replace("4294967350", "9")).unwrap();
    let replaced = focused(&WINDOW.replace("1234", "4567")).unwrap().unwrap().target(|_| true).unwrap();
    let snapshot = snapshot(WINDOW);
    let switched = "{\"WindowFocusChanged\":{\"id\":7}}\n{\"WindowFocusChanged\":{\"id\":4294967350}}\n";
    for (after, during_capture, permitted, keep) in [
        (Some(&game), "", true, true),
        (Some(&game), switched, true, false),
        (Some(&other), "", true, false),
        (Some(&replaced), "", true, false),
        (None, "", true, false),
        (Some(&game), "", false, false),
    ] {
        let read = Cell::new(false);
        let mut stream = BufReader::new(Subscription { pending: snapshot.as_bytes(), during_capture: during_capture.as_bytes() });
        let guard = initial_focus(&mut stream).unwrap().unwrap().guard(stream);
        let current = || if read.get() { after.cloned() } else { Some(game.clone()) };
        let frame = guard.capture(
            current,
            || !read.get() || permitted,
            |w, _| {
                assert_eq!(w.toplevel.as_deref(), Some("4294967350"));
                assert!(w.fullscreen_output.is_none());
                read.set(true);
                Some(vec![42])
            },
        );
        assert!(read.get());
        assert_eq!(frame, keep.then_some(vec![42]));
    }
}
