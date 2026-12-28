//! Read-only notifications from the compositor. A fast switch away and
//! back between two focus checks must also spoil a screen replay.

use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

use super::super::{desktop, Desktop};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Phase {
    Gameplay,
    RecorderReply,
}

pub(super) struct Events {
    stream: UnixStream,
    hyprland: bool,
    window: Option<u64>,
}

impl Events {
    pub fn open() -> Option<Self> {
        let (stream, hyprland) = match desktop()? {
            Desktop::Hyprland => {
                let path = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?)
                    .join("hypr")
                    .join(std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE")?)
                    .join(".socket2.sock");
                (UnixStream::connect(path).ok()?, true)
            }
            Desktop::Sway => {
                let mut stream = UnixStream::connect(std::env::var_os("SWAYSOCK")?).ok()?;
                subscribe(&mut stream).ok()?;
                (stream, false)
            }
            _ => return None,
        };
        stream.set_nonblocking(true).ok()?;
        Some(Self { stream, hyprland, window: None })
    }

    /// No interruption. Unknown, truncated and disconnected streams
    /// are treated as interruptions. Never retain titles or window contents.
    pub fn quiet(&mut self, current: Option<u64>, phase: Phase) -> bool {
        if self.hyprland {
            let Some(id) = current else { return false };
            if *self.window.get_or_insert(id) != id {
                return false;
            }
        }
        let mut burst = Vec::new();
        let mut bytes = [0; 8192];
        // A burst of title changes (e.g. a frame counter) may be followed
        // by a focus change. Require an empty queue, with bounded work.
        for _ in 0..8 {
            match self.stream.read(&mut bytes) {
                Ok(0) => return false,
                Ok(n) => burst.extend_from_slice(&bytes[..n]),
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    return match self.window {
                        Some(id) => hyprland_quiet(&burst, id, phase),
                        None => sway_titles(&burst),
                    };
                }
                Err(_) => return false,
            }
        }
        false
    }
}

pub(super) fn address(value: &str) -> Option<u64> {
    u64::from_str_radix(value.trim_start_matches("0x"), 16).ok().filter(|v| *v != 0)
}

fn hyprland_quiet(events: &[u8], window: u64, phase: Phase) -> bool {
    if events.is_empty() {
        return true;
    }
    if !events.ends_with(b"\n") {
        return false;
    }
    let mut need_address = false;
    for line in events.split(|&b| b == b'\n') {
        if let Some(value) = line.strip_prefix(b"activewindowv2>>") {
            if std::str::from_utf8(value).ok().and_then(address) != Some(window) {
                return false;
            }
            need_address = false;
        } else if line.starts_with(b"activewindow>>") && !need_address {
            // Hyprland also emits this pair on a title change. A class and
            // title alone cannot establish that the same window kept focus.
            need_address = true;
        } else if let Some(layer) = line.strip_prefix(b"openlayer>>").or_else(|| line.strip_prefix(b"closelayer>>")) {
            if layer.is_empty() || (phase == Phase::Gameplay && layer != b"overlay-notice") {
                return false;
            }
        } else if !line.is_empty()
            && !line.starts_with(b"windowtitle>>")
            && !line.starts_with(b"windowtitlev2>>")
            && !line.starts_with(b"activelayout>>")
            && !line.starts_with(b"submap>>")
        {
            return false;
        }
    }
    !need_address
}

fn sway_titles(mut bytes: &[u8]) -> bool {
    const WINDOW: u32 = 0x8000_0003;
    while !bytes.is_empty() {
        let Some((header, payload)) = bytes.split_at_checked(14) else { return false };
        if &header[..6] != b"i3-ipc" || header[10..] != WINDOW.to_ne_bytes() {
            return false;
        }
        let len = u32::from_ne_bytes(header[6..10].try_into().unwrap()) as usize;
        let Some((event, tail)) = payload.split_at_checked(len) else { return false };
        if !serde_json::from_slice::<serde_json::Value>(event).is_ok_and(|v| v["change"] == "title") {
            return false;
        }
        bytes = tail;
    }
    true
}

/// Sway IPC SUBSCRIBE (2), native-endian length and message type.
fn subscribe(stream: &mut UnixStream) -> io::Result<()> {
    const EVENTS: &[u8] = br#"["window","workspace","shutdown"]"#;
    let timeout = Some(Duration::from_millis(500));
    stream.set_write_timeout(timeout)?;
    stream.set_read_timeout(timeout)?;
    stream.write_all(b"i3-ipc")?;
    stream.write_all(&(EVENTS.len() as u32).to_ne_bytes())?;
    stream.write_all(&2u32.to_ne_bytes())?;
    stream.write_all(EVENTS)?;
    let mut header = [0; 14];
    stream.read_exact(&mut header)?;
    let len = u32::from_ne_bytes(header[6..10].try_into().unwrap()) as usize;
    if &header[..6] != b"i3-ipc" || header[10..] != 2u32.to_ne_bytes() || len > 1024 {
        return Err(ErrorKind::InvalidData.into());
    }
    let mut body = vec![0; len];
    stream.read_exact(&mut body)?;
    if serde_json::from_slice::<serde_json::Value>(&body)?["success"] != true {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::Phase::{Gameplay, RecorderReply};
    use super::*;

    #[test]
    fn desktop_notices_during_a_save_cannot_hide_a_focus_change() {
        let notice = b"openlayer>>notifications\ncloselayer>>notifications\n";
        assert!(!hyprland_quiet(notice, 0x100, Gameplay));
        assert!(hyprland_quiet(notice, 0x100, RecorderReply));
        for change in [
            "activewindowv2>>200\nactivewindowv2>>100\n",
            "workspacev2>>2,2\nworkspacev2>>1,1\n",
            "fullscreen>>0\nfullscreen>>1\n",
            "openlayer>>\n",
            "closelayer>>notifications",
        ] {
            assert!(!hyprland_quiet(&[notice.as_slice(), change.as_bytes()].concat(), 0x100, RecorderReply));
        }
    }

    #[test]
    fn a_switch_between_samples_invalidates_the_whole_interval() {
        let (mut server, stream) = UnixStream::pair().unwrap();
        stream.set_nonblocking(true).unwrap();
        let mut events = Events { stream, hyprland: true, window: None };
        assert!(events.quiet(Some(0x100), Gameplay));
        server.write_all(b"windowtitle>>100\n").unwrap();
        assert!(events.quiet(Some(0x100), Gameplay));
        server.write_all(&b"windowtitle>>10\n".repeat(512)).unwrap();
        server.write_all(b"activewindowv2>>42\nactivewindowv2>>100\n").unwrap();
        assert!(!events.quiet(Some(0x100), Gameplay));
        drop(server);
        assert!(!events.quiet(Some(0x100), Gameplay));
    }

    #[test]
    fn title_changes_and_our_notices_leave_the_same_game_in_front() {
        let burst = b"windowtitle>>100\nwindowtitlev2>>100,Sky 60 fps\nactivewindow>>Sky,Sky 60 fps\nactivewindowv2>>100\n\
                      openlayer>>overlay-notice\ncloselayer>>overlay-notice\n";
        assert!(hyprland_quiet(burst, 0x100, Gameplay));
        assert!(!hyprland_quiet(burst, 0x200, Gameplay));
        assert!(!hyprland_quiet(b"openlayer>>other\n", 0x100, Gameplay));
        assert!(!hyprland_quiet(b"activewindow>>Sky,Sky\n", 0x100, Gameplay));
        assert!(!hyprland_quiet(b"activewindowv2>>\nactivewindowv2>>100\n", 0x100, Gameplay));
        assert!(!hyprland_quiet(b"activewindowv2>>100", 0x100, Gameplay));
        let (_server, stream) = UnixStream::pair().unwrap();
        stream.set_nonblocking(true).unwrap();
        let mut events = Events { stream, hyprland: true, window: None };
        assert!(!events.quiet(None, Gameplay));
        assert!(events.quiet(Some(0x100), Gameplay));
        assert!(!events.quiet(Some(0x200), Gameplay));
    }

    #[test]
    fn only_complete_sway_title_updates_are_harmless() {
        let event = |change: &str| {
            let body = serde_json::json!({"change":change}).to_string();
            let len = (body.len() as u32).to_ne_bytes();
            [b"i3-ipc".as_slice(), &len, &0x8000_0003u32.to_ne_bytes(), body.as_bytes()].concat()
        };
        let mut burst = event("title");
        assert!(sway_titles(&burst));
        assert!(!sway_titles(&burst[..burst.len() - 1]));
        burst.extend(event("focus"));
        assert!(!sway_titles(&burst));
    }

    #[test]
    fn sway_must_confirm_before_the_interval_begins() {
        let (mut server, mut stream) = UnixStream::pair().unwrap();
        let worker = std::thread::spawn(move || {
            let mut header = [0; 14];
            server.read_exact(&mut header).unwrap();
            assert_eq!(&header[..6], b"i3-ipc");
            let len = u32::from_ne_bytes(header[6..10].try_into().unwrap());
            let mut body = vec![0; len as usize];
            server.read_exact(&mut body).unwrap();
            let answer = br#"{"success":true}"#;
            header[6..10].copy_from_slice(&(answer.len() as u32).to_ne_bytes());
            server.write_all(&header).unwrap();
            server.write_all(answer).unwrap();
        });
        subscribe(&mut stream).unwrap();
        worker.join().unwrap();
    }
}
