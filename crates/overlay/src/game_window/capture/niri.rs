//! Keep one niri event subscription open across both focus queries and
//! the entire screenshot, including the native completion event.

mod native;
mod satellite;

use std::collections::HashSet;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::num::NonZeroU64;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rustix::event::{poll, PollFd, PollFlags, Timespec};
use rustix::net::{connect, socket_with, AddressFamily, SocketAddrUnix, SocketFlags, SocketType};
use rustix::process::{geteuid, Pid};
use serde::de::{DeserializeOwned, IgnoredAny};
use serde::Deserialize;

use super::Foreground;

const TIMEOUT: Duration = Duration::from_millis(500);
const MAX_SNAPSHOT: u64 = 1024 * 1024;
const MAX_BURST: u64 = 64 * 1024;
const EVENT_STREAM: &[u8] = b"\"EventStream\"\n";

struct Socket {
    stream: File,
    compositor: Pid,
    deadline: Option<Instant>,
}

impl Read for Socket {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        // One deadline for the whole reply, including a slow trickle of bytes.
        if let Some(until) = self.deadline {
            let remaining = until.checked_duration_since(Instant::now()).ok_or(io::ErrorKind::TimedOut)?;
            let timeout = Timespec::try_from(remaining).map_err(|_| io::ErrorKind::InvalidInput)?;
            if poll(&mut [PollFd::new(&self.stream, PollFlags::IN)], Some(&timeout))? == 0 {
                return Err(io::ErrorKind::TimedOut.into());
            }
        }
        self.stream.read(buf)
    }
}

fn same_display(socket: &Path, display: &Path) -> bool {
    // Window IDs are local to the compositor. A nested session may inherit
    // the outer niri.<wayland display>.<pid>.sock while grim talks to the inner one.
    if !socket.is_absolute() || socket.parent() != display.parent() {
        return false;
    }
    let Some(display) = display.file_name() else { return false };
    let bound = socket.file_name().and_then(|name| name.to_str()?.strip_prefix("niri.")?.strip_suffix(".sock")?.rsplit_once('.'));
    bound.is_none_or(|(name, _)| display == name)
}

enum Connection {
    Ipc(UnixStream),
    #[cfg(test)]
    Mock,
}

impl Connection {
    fn compositor(&self) -> Option<Pid> {
        match self {
            Self::Ipc(stream) => {
                let peer = rustix::net::sockopt::socket_peercred(stream).ok()?;
                (peer.uid == geteuid()).then_some(peer.pid)
            }
            #[cfg(test)]
            Self::Mock => tests::ipc::compositor(),
        }
    }

    fn send(self, bytes: &[u8]) -> Option<File> {
        let mut stream = match self {
            Self::Ipc(stream) => stream,
            #[cfg(test)]
            Self::Mock => return tests::ipc::respond(bytes),
        };
        stream.write_all(bytes).ok()?;
        // niri accepts multiple requests per connection. For single replies
        // require EOF after one line, even when extra bytes arrive separately.
        if bytes != EVENT_STREAM {
            stream.shutdown(Shutdown::Write).ok()?;
        }
        Some(File::from(OwnedFd::from(stream)))
    }
}

fn connection() -> Option<Connection> {
    super::super::focus::observable_desktop()?;
    let path = PathBuf::from(std::env::var_os("NIRI_SOCKET")?);
    let display = std::env::var_os("WAYLAND_DISPLAY").filter(|s| !s.is_empty())?;
    let display = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?).join(display);
    if std::env::var_os("WAYLAND_SOCKET").is_some() || !same_display(&path, &display) {
        return None;
    }
    #[cfg(test)]
    if tests::ipc::active() {
        return Some(Connection::Mock);
    }
    // On Linux a blocking AF_UNIX connect can wait indefinitely on a full queue.
    let fd = socket_with(AddressFamily::UNIX, SocketType::STREAM, SocketFlags::NONBLOCK | SocketFlags::CLOEXEC, None).ok()?;
    connect(&fd, &SocketAddrUnix::new(&path).ok()?).ok()?;
    Some(Connection::Ipc(UnixStream::from(fd)))
}

fn request(bytes: &[u8], same_as: Option<&Socket>) -> Option<BufReader<Socket>> {
    let deadline = Instant::now() + TIMEOUT;
    let connection = connection()?;
    let compositor = connection.compositor()?;
    // A socket pathname can be rebound. Check the peer on the connected
    // descriptor before trusting a version reply or sending a write action.
    if same_as.is_some_and(|events| events.compositor != compositor) {
        return None;
    }
    Some(BufReader::new(Socket { stream: connection.send(bytes)?, compositor, deadline: Some(deadline) }))
}

fn message<T: DeserializeOwned>(line: &[u8]) -> Option<T> {
    // Validate UTF-8 even in fields that Serde skips.
    let json = std::str::from_utf8(line.strip_suffix(b"\n")?).ok()?;
    serde_json::from_str(json).ok()
}

#[derive(Deserialize)]
enum Response {
    FocusedWindow(Option<Window>),
    Version(String),
}

// A class can rule out a satellite match, never establish ownership.
#[derive(Deserialize, PartialEq)]
struct Window {
    id: NonZeroU64,
    is_focused: bool,
    // Flatten also requires a JSON object, ruling out positional arrays.
    #[serde(flatten)]
    focus: Focus,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub(super) struct Focus {
    // A background window may report null, but the field must be present.
    #[serde(deserialize_with = "Option::deserialize")]
    pid: Option<i32>,
    app_id: Option<String>,
    #[serde(skip)]
    client: Option<satellite::Client>,
    // A changed timestamp rules out continuity, but niri debounces it.
    // Equal timestamps alone cannot rule out a brief switch.
    focus_timestamp: Option<Duration>,
    // Window IDs are scoped to the peer reported by the connected socket.
    #[serde(skip)]
    compositor: Option<Pid>,
}

impl Window {
    fn owner(&self) -> Option<u32> {
        let pid = self.focus.pid?;
        (self.is_focused && pid > 1).then_some(pid as u32)
    }

    fn target(mut self, mut game: impl FnMut(u32) -> bool) -> Option<Foreground> {
        let pid = self.owner()?;
        if is_satellite(pid) {
            let client = satellite::resolve(pid, self.focus.app_id.as_deref()?)?;
            if !game(client.pid) {
                return None;
            }
            self.focus.client = Some(client);
        } else if !game(pid) {
            return None;
        }
        // niri 26.12 uses the same MappedId for IPC and ext-foreign-toplevel-list.
        Some(Foreground { toplevel: Some(self.id.to_string()), fullscreen_output: None, address: None, niri: Some(self.focus) })
    }

    fn guard<R: BufRead>(self, stream: R) -> Guard<R> {
        Guard { expected: self, stream }
    }
}

fn is_satellite(pid: u32) -> bool {
    std::fs::read_link(format!("/proc/{pid}/exe")).is_ok_and(|exe| exe.file_name().is_some_and(|name| name == "xwayland-satellite"))
}

fn ambiguous(a: &Window, b: &Window) -> bool {
    a.id != b.id && a.focus.pid == b.focus.pid && a.focus.app_id == b.focus.app_id && a.owner().is_some_and(is_satellite)
}

fn query(same_as: Option<&Socket>) -> Option<Option<Window>> {
    let reader = request(b"\"FocusedWindow\"\n", same_as)?;
    let compositor = reader.get_ref().compositor;
    let mut window = read_focus(reader)?;
    if let Some(w) = &mut window {
        w.focus.compositor = Some(compositor);
    }
    Some(window)
}

fn read_reply<T: DeserializeOwned>(mut reader: impl BufRead) -> Option<T> {
    let mut line = Vec::new();
    (&mut reader).take(MAX_BURST).read_until(b'\n', &mut line).ok()?;
    let reply = message::<Result<T, IgnoredAny>>(&line)?.ok()?;
    if !reader.fill_buf().ok()?.is_empty() {
        return None;
    }
    Some(reply)
}

/// A valid null reply identifies the desktop even when no window has focus.
fn read_focus(reader: impl BufRead) -> Option<Option<Window>> {
    let Response::FocusedWindow(window) = read_reply(reader)? else { return None };
    if let Some(w) = &window {
        w.owner()?;
    }
    Some(window)
}

pub(super) fn supported() -> bool {
    // Older niri versions answer FocusedWindow but lack the full event
    // snapshot required by both methods. Probe without capturing any pixels.
    let Some(mut events) = request(EVENT_STREAM, None) else { return false };
    initial_focus(&mut events).is_some() && query(Some(events.get_ref())).is_some()
}

pub(super) fn foreground(game: impl FnMut(u32) -> bool) -> Option<Foreground> {
    query(None)??.target(game)
}

// Require both tags, including the inner object with one named field.
#[derive(Deserialize)]
enum Event {
    WorkspacesChanged(Field),
    WindowsChanged(Field),
    KeyboardLayoutsChanged(Field),
    OverviewOpenedOrClosed(Field),
    ConfigLoaded(Field),
    CastsChanged(Field),
    TouchpadToggled(Field),
    WindowOpenedOrChanged(Field),
    ScreenshotCaptured(Field),
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Field {
    Workspaces(Vec<IgnoredAny>),
    Windows(Vec<Window>),
    KeyboardLayouts(serde_json::Map<String, serde_json::Value>),
    IsOpen(bool),
    Failed(bool),
    Casts(Vec<IgnoredAny>),
    On(bool),
    Window(Window),
    Path(Option<String>),
}

/// The acknowledgement and the initial state can arrive in the same read
/// as a focus change. Preserve the reader (and any unread bytes) throughout.
/// A complete snapshot with no focused window is valid for the settings probe.
fn initial_focus(reader: &mut impl BufRead) -> Option<Option<Window>> {
    let mut reader = reader.take(MAX_SNAPSHOT);
    let mut line = Vec::new();
    reader.read_until(b'\n', &mut line).ok()?;
    let ack = message::<Result<String, IgnoredAny>>(&line)?.ok()?;
    if ack != "Handled" {
        return None;
    }
    let mut next = || {
        line.clear();
        reader.read_until(b'\n', &mut line).ok()?;
        message::<Event>(&line)
    };
    let Event::WorkspacesChanged(Field::Workspaces(_workspaces)) = next()? else { return None };
    let Event::WindowsChanged(Field::Windows(windows)) = next()? else { return None };
    let mut ids = HashSet::new();
    if !windows.iter().all(|w| ids.insert(w.id)) {
        return None;
    }
    if let Some(w) = windows.iter().find(|w| w.is_focused) {
        if windows.iter().any(|other| ambiguous(w, other)) {
            return None;
        }
    }
    let mut active = windows.into_iter().filter(|w| w.is_focused);
    let window = active.next();
    if let Some(w) = &window {
        w.owner()?;
    }
    if active.next().is_some() {
        return None;
    }
    let overview = match next()? {
        Event::KeyboardLayoutsChanged(Field::KeyboardLayouts(_layouts)) => next()?,
        other => other,
    };
    let Event::OverviewOpenedOrClosed(Field::IsOpen(false)) = overview else { return None };
    // niri 26.12 ends its initial state here. A temporarily empty queue
    // before this point is not evidence of a live subscription.
    let Event::ConfigLoaded(Field::Failed(false)) = next()? else { return None };
    let Event::CastsChanged(Field::Casts(_casts)) = next()? else { return None };
    let Event::TouchpadToggled(Field::On(_on)) = next()? else { return None };
    Some(window)
}

// During a native capture keep watching the same subscription until niri
// confirms our exact path. At either focus check drain it without blocking.
fn read_events(reader: &mut impl BufRead, expected: &Window, pending: Option<&str>) -> bool {
    let mut reader = reader.take(MAX_BURST);
    let mut line = Vec::new();
    for _ in 0..256 {
        line.clear();
        match reader.read_until(b'\n', &mut line) {
            Err(e) => return pending.is_none() && e.kind() == io::ErrorKind::WouldBlock && line.is_empty(),
            Ok(0) => return false,
            Ok(_) => {}
        }
        // Allow e.g. a new FPS counter in the title. A focus event, even
        // one naming this window again, means focus moved.
        match message(&line) {
            Some(Event::WindowOpenedOrChanged(Field::Window(mut w))) => {
                // A title change in another window (e.g. a music player)
                // doesn't interrupt the game unless that window takes focus.
                if w.id != expected.id && !w.is_focused && !ambiguous(expected, &w) {
                    continue;
                }
                // Updates arrive on the original subscription.
                w.focus.compositor = expected.focus.compositor;
                if w != *expected {
                    return false;
                }
            }
            Some(Event::ScreenshotCaptured(Field::Path(path))) if pending.is_some() => {
                if path.as_deref() == pending {
                    return true;
                }
            }
            _ => return false,
        }
    }
    false
}

struct Guard<R> {
    expected: Window,
    stream: R,
}

impl<R: BufRead> Guard<R> {
    fn uninterrupted(&mut self, window: &Foreground) -> bool {
        // The event stream holds only compositor state. guarded_screenshot
        // compares the full foreground, including XID and XRes PID, across reads.
        let Some(mut focus) = window.niri.clone() else { return false };
        focus.client = None;
        window.toplevel.as_ref() == Some(&self.expected.id.to_string())
            && window.fullscreen_output.is_none()
            && focus == self.expected.focus
            && read_events(&mut self.stream, &self.expected, None)
    }

    fn capture(
        self,
        foreground: impl Fn() -> Option<Foreground>,
        authorized: impl Fn() -> bool,
        read: impl FnOnce(&Foreground, &mut Self) -> Option<Vec<u8>>,
    ) -> Option<Vec<u8>> {
        super::guarded_screenshot(foreground, self, |w, guard| authorized() && guard.uninterrupted(w), read)
    }
}

fn subscribe(authorized: &impl Fn() -> bool) -> Option<Guard<BufReader<Socket>>> {
    if !authorized() {
        return None;
    }
    let mut reader = request(EVENT_STREAM, None)?;
    let mut window = initial_focus(&mut reader)??;
    window.focus.compositor = Some(reader.get_ref().compositor);
    reader.get_mut().deadline = None;
    Some(window.guard(reader))
}

pub(super) fn grim(
    foreground: impl Fn() -> Option<Foreground>,
    authorized: impl Fn() -> bool,
    read: impl FnOnce(&Foreground) -> Option<Vec<u8>>,
) -> Option<Vec<u8>> {
    subscribe(&authorized)?.capture(foreground, authorized, |window, _| read(window))
}

pub fn native_niri_screenshot(foreground: impl Fn() -> Option<Foreground>, authorized: impl Fn() -> bool) -> Option<Vec<u8>> {
    if !super::niri_session() {
        return None;
    }
    let guard = subscribe(&authorized)?;
    let destination = native::prepare(guard.stream.get_ref())?;
    guard.capture(foreground, authorized, |_, guard| destination.capture(&guard.expected, &mut guard.stream))
}

#[cfg(test)]
mod tests;
