//! The input thread, on evdev.

mod grab;
mod queue;

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

use self::queue::{Queue, GUIDE_CODES, SYN_DROPPED};
use super::core::{Core, Grab, Output};
use super::{Button, Controller, ControllerId, Event, Options};

const RESCAN: Duration = Duration::from_secs(2);
/// While Guide is held, how often the thread asks the kernel whether it still
/// is (its release may never reach us: see [`resync_guide`]).
const GUIDE_CHECK: Duration = Duration::from_millis(500);

enum Cmd {
    Open,
    Close,
    Options(Options),
}

/// The running input thread. Dropping it stops the thread and releases every
/// grab (closing a node ends its grab).
pub struct Watcher {
    tx: Sender<Cmd>,
    wake: UnixStream,
}

impl Watcher {
    /// Starts reading controllers; `on_event` runs on the input thread.
    pub fn start(opts: Options, on_event: impl FnMut(Event) + Send + 'static) -> io::Result<Self> {
        let (wake, wake_rx) = UnixStream::pair()?;
        wake_rx.set_nonblocking(true)?;
        let (tx, rx) = channel();
        std::thread::Builder::new().name("overlay-input".into()).spawn(move || run(opts, rx, wake_rx, on_event))?;
        Ok(Self { tx, wake })
    }

    /// The overlay closed by itself: give the controllers back to the game.
    pub fn close(&self) {
        self.send(Cmd::Close);
    }

    /// The overlay opened without the Guide button (the keyboard shortcut,
    /// a debug hook): hold the controllers, as Guide would.
    pub fn open(&self) {
        self.send(Cmd::Open);
    }

    pub fn set_options(&self, opts: Options) {
        self.send(Cmd::Options(opts));
    }

    fn send(&self, cmd: Cmd) {
        if self.tx.send(cmd).is_ok() {
            let _ = (&self.wake).write(&[1]);
        }
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        // The thread sees the closed socket and ends.
        let _ = self.wake.shutdown(std::net::Shutdown::Both);
    }
}

struct Pad {
    dev: evdev::raw_stream::RawDevice,
    queue: Queue,
    /// The Guide key the other readers of the node saw go down before this
    /// thread grabbed it: its release is theirs too.
    owed: Option<u16>,
    /// [`Pad::pass_release`] took the grab off: the core may still want it.
    let_go: bool,
    info: Controller,
    x: (i32, i32),
    y: (i32, i32),
    rx: (i32, i32),
    sx: f32,
    sy: f32,
    kind: Kind,
    /// The driver reports `BTN_NORTH` as Y and `BTN_WEST` as X (positional), not
    /// `xpad`'s letter order.
    positional_xy: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Physical,
    SteamCopy,
    Valve,
}

const VALVE: u16 = 0x28de;
const STEAM_COPY: u16 = 0x11ff;

fn shadowed(pad: &Pad, pads: &HashMap<usize, Pad>) -> bool {
    pad.kind == Kind::SteamCopy && any_physical(pads)
}

fn any_physical(pads: &HashMap<usize, Pad>) -> bool {
    pads.values().any(|p| p.kind == Kind::Physical)
}

fn listed(pads: &HashMap<usize, Pad>) -> Vec<Controller> {
    let mut list: Vec<Controller> = pads.values().filter(|p| !shadowed(p, pads)).map(|p| p.info.clone()).collect();
    list.sort_by(|a, b| a.id.cmp(&b.id));
    list
}

fn run(opts: Options, rx: Receiver<Cmd>, mut wake: UnixStream, mut on_event: impl FnMut(Event)) {
    let mut core = Core::new(opts);
    let mut pads: HashMap<usize, Pad> = HashMap::new();
    // Nodes looked at: `Some(id)` = a controller, `None` = something else.
    let mut seen: HashMap<PathBuf, Option<usize>> = HashMap::new();
    let mut next_id = 0usize;
    let mut last_scan = Instant::now() - RESCAN;
    let mut last_guide_check = Instant::now();
    log::info!("overlay input: started");
    loop {
        if last_scan.elapsed() >= RESCAN {
            last_scan = Instant::now();
            let physical_before = any_physical(&pads);
            let (changed, removed) = scan(&mut pads, &mut seen, &mut next_id, &core);
            for id in removed {
                let out = core.removed(id, pads.len());
                apply(out, &mut pads, &mut core, &mut on_event);
            }
            // A physical controller came: Steam's pads are copies from now
            // on. Forget what they hold (a direction would repeat forever),
            // and their stick: its moves go unread until they count again.
            if !physical_before && any_physical(&pads) {
                let copies: Vec<usize> = pads.iter().filter(|(_, p)| p.kind == Kind::SteamCopy).map(|(id, _)| *id).collect();
                for id in copies {
                    if let Some(p) = pads.get_mut(&id) {
                        (p.sx, p.sy) = (0., 0.);
                    }
                    let out = core.removed(id, pads.len());
                    apply(out, &mut pads, &mut core, &mut on_event);
                }
            }
            if changed {
                on_event(Event::Controllers(listed(&pads)));
            }
        }
        let now = Instant::now();
        let mut timeout = core.wait(now).unwrap_or(RESCAN).min(RESCAN);
        if core.guide_device().is_some() {
            timeout = timeout.min(GUIDE_CHECK.saturating_sub(last_guide_check.elapsed()));
        }
        // Read ahead ([`Pad::hold`]) and not handled yet: `poll` does not wake for them.
        if pads.values().any(|p| !p.queue.unread.is_empty()) {
            timeout = Duration::ZERO;
        }
        let ids: Vec<usize> = pads.keys().copied().collect();
        let mut fds: Vec<libc::pollfd> = std::iter::once(wake.as_raw_fd())
            .chain(ids.iter().map(|id| pads[id].dev.as_raw_fd()))
            .map(|fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 })
            .collect();
        // SAFETY: `fds` is a valid array of `fds.len()` pollfd entries.
        let n = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout.as_millis() as libc::c_int) };
        if n < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            log::warn!("overlay input: poll failed: {}", io::Error::last_os_error());
            std::thread::sleep(Duration::from_millis(200));
        }
        if fds[0].revents != 0 {
            let mut buf = [0u8; 64];
            // 0 bytes: the handle was dropped.
            if let Ok(0) = wake.read(&mut buf) {
                break;
            }
            for cmd in rx.try_iter() {
                let out = match cmd {
                    Cmd::Open => core.open(),
                    Cmd::Close => core.close(),
                    Cmd::Options(o) => {
                        core.opts = o;
                        Output::default()
                    }
                };
                apply(out, &mut pads, &mut core, &mut on_event);
            }
        }
        for (slot, id) in fds[1..].iter().zip(ids) {
            if slot.revents == 0 && pads.get(&id).is_none_or(|p| p.queue.unread.is_empty()) {
                continue;
            }
            let gone = slot.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0;
            let out = if gone { None } else { read_pad(id, &mut pads, &mut core) };
            match out {
                Some(events) => events.into_iter().for_each(&mut on_event),
                None => {
                    if let Some(p) = pads.remove(&id) {
                        log::info!("overlay input: controller gone: {}", p.info.name);
                        seen.retain(|_, v| *v != Some(id));
                        let out = core.removed(id, pads.len());
                        apply(out, &mut pads, &mut core, &mut on_event);
                        on_event(Event::Controllers(listed(&pads)));
                    }
                }
            }
        }
        // A Guide whose release never came: another program grabbed the
        // controller after us, or our grab came after its release.
        match core.guide_device() {
            Some(id) if last_guide_check.elapsed() >= GUIDE_CHECK => {
                last_guide_check = Instant::now();
                // Read what is queued first: the release may be there.
                if let Some(events) = read_pad(id, &mut pads, &mut core) {
                    events.into_iter().for_each(&mut on_event);
                }
                resync_guide(id, &mut pads, &mut core);
            }
            Some(_) => {}
            None => last_guide_check = Instant::now(),
        }
        while let Some(ev) = core.tick(Instant::now()) {
            on_event(ev);
        }
    }
    log::info!("overlay input: stopped");
}

fn read_pad(id: usize, pads: &mut HashMap<usize, Pad>, core: &mut Core) -> Option<Vec<Event>> {
    let out = handle_events(id, pads, core)?;
    if std::mem::take(&mut pads.get_mut(&id)?.let_go) && core.holds(id) {
        let _ = grab(pads.get_mut(&id), true);
    }
    Some(out)
}

fn handle_events(id: usize, pads: &mut HashMap<usize, Pad>, core: &mut Core) -> Option<Vec<Event>> {
    let mut out = Vec::new();
    pads.get_mut(&id)?.fill().ok()?;
    // Read (so that `poll` does not wake for them again) and left out.
    if shadowed(&pads[&id], pads) {
        let pad = pads.get_mut(&id)?;
        while pad.next().is_some() {}
        return Some(out);
    }
    let positional_xy = pads[&id].positional_xy;
    let now = Instant::now();
    let mut stick_moved = false;
    let mut dropped = false;
    while let Some(ev) = pads.get_mut(&id)?.next() {
        let (ty, code, value) = (ev.event_type(), ev.code(), ev.value());
        let step = if ty == evdev::EventType::KEY {
            // 2 = autorepeat of a held key: the core repeats on its own.
            match (map_key(code, positional_xy), value) {
                (Some(b), 0 | 1) => core.button(id, b, value == 1, now),
                _ => continue,
            }
        } else if ty == evdev::EventType::ABSOLUTE {
            match code {
                ABS_X | ABS_Y => {
                    let pad = pads.get_mut(&id)?;
                    if code == ABS_X {
                        pad.sx = normalize(value, pad.x);
                    } else {
                        pad.sy = -normalize(value, pad.y);
                    }
                    stick_moved = true;
                    continue;
                }
                ABS_RX => {
                    let range = pads.get(&id)?.rx;
                    core.right_stick(id, normalize(value, range))
                }
                ABS_HAT0X => hat(core, id, value, Button::Left, Button::Right, now),
                ABS_HAT0Y => hat(core, id, value, Button::Up, Button::Down, now),
                _ => continue,
            }
        } else if ty == evdev::EventType::SYNCHRONIZATION && code == SYN_DROPPED {
            // Releases may be among what the kernel dropped; what follows is
            // fresh, so this comes first.
            core.dropped(id);
            dropped = true;
            continue;
        } else {
            continue;
        };
        apply_grabs(step.grabs, pads, core);
        out.extend(step.events);
    }
    if stick_moved {
        let pad = pads.get(&id)?;
        let step = core.stick(id, pad.sx, pad.sy, now);
        apply_grabs(step.grabs, pads, core);
        out.extend(step.events);
    }
    // The kernel's queue overflowed: the Guide release may be among what it
    // dropped.
    if dropped {
        resync_guide(id, pads, core);
    }
    Some(out)
}

/// Forgets the Guide of `id` when the device says it is up although its
/// release never reached us.
fn resync_guide(id: usize, pads: &mut HashMap<usize, Pad>, core: &mut Core) {
    if !core.guide_held_on(id) {
        return;
    }
    let Some(pad) = pads.get_mut(&id) else { return };
    let Ok(keys) = pad.dev.get_key_state() else { return };
    let down = GUIDE_CODES.into_iter().find(|&c| keys.contains(evdev::KeyCode::new(c)));
    pad.queue.set_guide(down);
    if down.is_none() {
        log::info!("overlay input: {}: Guide is up but its release never came: forgetting it", pad.info.name);
        let out = core.lost_guide(id);
        apply_grabs(out.grabs, pads, core);
    }
}

fn hat(core: &mut Core, id: usize, value: i32, neg: Button, pos: Button, now: Instant) -> Output {
    let mut out = core.button(id, neg, value < 0, now);
    let more = core.button(id, pos, value > 0, now);
    out.events.extend(more.events);
    out.grabs.extend(more.grabs);
    out
}

fn apply(out: Output, pads: &mut HashMap<usize, Pad>, core: &mut Core, on_event: &mut impl FnMut(Event)) {
    apply_grabs(out.grabs, pads, core);
    for ev in out.events {
        on_event(ev);
    }
}

fn apply_grabs(grabs: Vec<Grab>, pads: &mut HashMap<usize, Pad>, core: &mut Core) {
    for g in grabs {
        match g {
            Grab::Hold(id) => {
                let busy = grab(pads.get_mut(&id), true).is_err_and(|e| e.raw_os_error() == Some(libc::EBUSY));
                // The game may read the controller through Steam's copy: a
                // chord must not reach it there either.
                if pads.get(&id).is_some_and(|p| p.kind == Kind::Physical) {
                    let copies: Vec<usize> = pads.iter().filter(|(_, p)| shadowed(p, pads)).map(|(id, _)| *id).collect();
                    for copy in copies {
                        let _ = grab(pads.get_mut(&copy), true);
                    }
                }
                // Another program holds the controller (another launcher, a
                // second Heronite, an input remapper): it gets the Guide
                // release, not us. Left held, the Guide would turn every later
                // press into a chord.
                if busy && core.guide_held_on(id) {
                    log::info!("overlay input: another program holds the controller: its Guide press is not ours");
                    apply_grabs(core.lost_guide(id).grabs, pads, core);
                }
            }
            // Steam's copies too: the game may read the controller there.
            Grab::HoldAll => pads.values_mut().for_each(|p| {
                let _ = grab(Some(p), true);
            }),
            Grab::ReleaseAll => pads.values_mut().for_each(|p| {
                let _ = grab(Some(p), false);
            }),
        }
    }
}

fn grab(pad: Option<&mut Pad>, on: bool) -> io::Result<()> {
    let Some(pad) = pad else { return Ok(()) };
    let res = if on { pad.hold() } else { pad.release() };
    if let Err(e) = &res {
        log::warn!("overlay input: {} {}: {e}", if on { "grabbing" } else { "releasing" }, pad.info.name);
    }
    res
}

fn scan(
    pads: &mut HashMap<usize, Pad>,
    seen: &mut HashMap<PathBuf, Option<usize>>,
    next_id: &mut usize,
    core: &Core,
) -> (bool, Vec<usize>) {
    let Ok(dir) = std::fs::read_dir("/dev/input") else { return (false, Vec::new()) };
    let mut changed = false;
    let mut removed = Vec::new();
    let mut present = Vec::new();
    for entry in dir.flatten() {
        let path = entry.path();
        if !path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("event")) {
            continue;
        }
        present.push(path.clone());
        if seen.contains_key(&path) {
            continue;
        }
        match open_pad(&path) {
            // Not readable (yet: the seat's access rule may come a moment
            // after the node): try again on the next scan.
            Err(_) => {}
            Ok(None) => {
                seen.insert(path, None);
            }
            Ok(Some(mut pad)) => {
                let id = *next_id;
                *next_id += 1;
                log::info!(
                    "overlay input: controller {} ({}{})",
                    pad.info.name,
                    path.display(),
                    if pad.positional_xy { ", positional X/Y" } else { "" }
                );
                // Opened while the overlay is open: hold it like the others.
                if core.holds(id) {
                    let _ = grab(Some(&mut pad), true);
                }
                seen.insert(path, Some(id));
                pads.insert(id, pad);
                changed = true;
            }
        }
    }
    // Nodes that disappeared without an error on their fd.
    seen.retain(|path, id| {
        let keep = present.contains(path);
        if !keep {
            if let Some(id) = id {
                if pads.remove(id).is_some() {
                    changed = true;
                    removed.push(*id);
                }
            }
        }
        keep
    });
    (changed, removed)
}

/// The controllers this app can read now (Settings shows them). Blocking.
pub fn list_controllers() -> Vec<Controller> {
    let Ok(dir) = std::fs::read_dir("/dev/input") else { return Vec::new() };
    let pads: HashMap<usize, Pad> = dir
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("event")))
        .filter_map(|p| open_pad(&p).ok().flatten())
        .enumerate()
        .collect();
    listed(&pads)
}

const BTN_SOUTH: u16 = 0x130;
const BUS_BLUETOOTH: u16 = 0x05;
const ABS_X: u16 = 0x00;
const ABS_Y: u16 = 0x01;
const ABS_RX: u16 = 0x03;
const ABS_HAT0X: u16 = 0x10;
const ABS_HAT0Y: u16 = 0x11;
/// Kernel drivers that follow Linux's gamepad spec for the top and left face
/// buttons: `BTN_NORTH` (0x133) is the top button (Triangle / Nintendo X,
/// [`Button::Y`]) and `BTN_WEST` (0x134) is the left button (Square /
/// Nintendo Y, [`Button::X`]).
const POSITIONAL_DRIVERS: [&str; 3] = ["playstation", "sony", "nintendo"];

fn open_pad(path: &Path) -> io::Result<Option<Pad>> {
    let dev = evdev::raw_stream::RawDevice::open(path)?;
    let is_pad = dev.supported_keys().is_some_and(|k| k.contains(evdev::KeyCode::new(BTN_SOUTH)));
    if !is_pad {
        return Ok(None);
    }
    set_nonblocking(&dev)?;
    let mut x = (-32768, 32767);
    let mut y = (-32768, 32767);
    let mut rx = (-32768, 32767);
    if let Ok(axes) = dev.get_absinfo() {
        for (axis, info) in axes {
            match axis.0 {
                ABS_X => x = (info.minimum(), info.maximum()),
                ABS_Y => y = (info.minimum(), info.maximum()),
                ABS_RX => rx = (info.minimum(), info.maximum()),
                _ => {}
            }
        }
    }
    let id = dev.input_id();
    let kind = match (id.vendor(), id.product()) {
        (VALVE, STEAM_COPY) => Kind::SteamCopy,
        (VALVE, _) => Kind::Valve,
        _ => Kind::Physical,
    };
    let positional_xy = is_positional_driver(driver_of(Path::new("/sys/class/input"), path).as_deref());
    let bluetooth = (id.bus_type().0 == BUS_BLUETOOTH).then(|| dev.unique_name().unwrap_or_default().to_uppercase()).filter(|m| is_mac(m));
    let info = Controller { name: dev.name().unwrap_or("Controller").to_string(), id: ControllerId::Evdev(path.to_path_buf()), bluetooth };
    Ok(Some(Pad { dev, queue: Queue::default(), owed: None, let_go: false, info, x, y, rx, sx: 0., sy: 0., kind, positional_xy }))
}

fn driver_of(sysfs_input: &Path, node: &Path) -> Option<String> {
    let name = node.file_name()?;
    let driver = std::fs::read_link(sysfs_input.join(name).join("device/device/driver")).ok()?;
    Some(driver.file_name()?.to_string_lossy().into_owned())
}

fn is_positional_driver(driver: Option<&str>) -> bool {
    driver.is_some_and(|d| POSITIONAL_DRIVERS.contains(&d))
}

fn set_nonblocking(dev: &evdev::raw_stream::RawDevice) -> io::Result<()> {
    let fd = dev.as_raw_fd();
    // SAFETY: plain fcntl calls on a descriptor the device owns.
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        if flags < 0 || libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

fn is_mac(s: &str) -> bool {
    s.len() == 17 && s.split(':').all(|p| p.len() == 2 && p.chars().all(|c| c.is_ascii_hexdigit()))
}

fn map_key(code: u16, positional_xy: bool) -> Option<Button> {
    Some(match code {
        0x130 => Button::A,
        0x131 => Button::B,
        0x133 => {
            if positional_xy {
                Button::Y
            } else {
                Button::X
            }
        }
        0x134 => {
            if positional_xy {
                Button::X
            } else {
                Button::Y
            }
        }
        0x136 => Button::LB,
        0x137 => Button::RB,
        0x138 => Button::LT,
        0x139 => Button::RT,
        0x13a => Button::Select,
        0x13b => Button::Start,
        c if GUIDE_CODES.contains(&c) => Button::Guide,
        0x220 => Button::Up,
        0x221 => Button::Down,
        0x222 => Button::Left,
        0x223 => Button::Right,
        _ => return None,
    })
}

fn normalize(value: i32, (min, max): (i32, i32)) -> f32 {
    if max <= min {
        return 0.;
    }
    let t = (value - min) as f32 / (max - min) as f32;
    (t * 2. - 1.).clamp(-1., 1.)
}

#[cfg(test)]
mod tests {
    use super::queue::key_report;
    use super::*;

    #[test]
    fn axes_and_keys() {
        assert_eq!(normalize(-32768, (-32768, 32767)), -1.);
        assert!(normalize(0, (-32768, 32767)).abs() < 0.001);
        assert_eq!(normalize(255, (0, 255)), 1.);
        assert_eq!(normalize(5, (3, 3)), 0.);
        assert_eq!(map_key(0x130, false), Some(Button::A));
        assert_eq!(map_key(0x131, false), Some(Button::B));
        assert_eq!(map_key(0x133, false), Some(Button::X));
        assert_eq!(map_key(0x134, false), Some(Button::Y));
        assert_eq!(map_key(0x130, true), Some(Button::A));
        assert_eq!(map_key(0x131, true), Some(Button::B));
        assert_eq!(map_key(0x133, true), Some(Button::Y));
        assert_eq!(map_key(0x134, true), Some(Button::X));
        assert_eq!(map_key(0x13c, false), Some(Button::Guide));
        assert_eq!(map_key(172, true), Some(Button::Guide));
        assert_eq!(map_key(0x137, true), Some(Button::RB));
        assert_eq!(map_key(0x2c0, false), None);
        assert!(is_mac("aa:bb:cc:dd:ee:ff"));
        assert!(!is_mac("usb-0000:00:14.0-1/input0"));
    }

    const TEST_OPTS: Options = Options {
        open: super::super::PadOpen::Guide,
        combo: super::super::PadCombo::EMPTY,
        screenshot: true,
        screenshot_button: Button::RB,
        volume: true,
        moment: true,
        replay: true,
        console_hold: true,
    };

    /// A virtual controller with a Guide, A and RB, once this user may read it.
    fn virtual_pad() -> (evdev::uinput::VirtualDevice, PathBuf) {
        let keys: evdev::AttributeSet<evdev::KeyCode> = [BTN_SOUTH, 0x137, GUIDE_CODES[0]].map(evdev::KeyCode::new).iter().collect();
        let mut hw = evdev::uinput::VirtualDevice::builder().unwrap().name("Heronite test pad").with_keys(&keys).unwrap().build().unwrap();
        let node = hw.enumerate_dev_nodes_blocking().unwrap().next().unwrap().unwrap();
        // The seat's access rule comes a moment after the node.
        let readable = (0..100).any(|_| {
            std::thread::sleep(Duration::from_millis(50));
            open_pad(&node).is_ok_and(|pad| pad.is_some())
        });
        assert!(readable, "the virtual controller is readable");
        (hw, node)
    }

    /// A program that reads the node beside this thread, as a recorder does for its shortcuts.
    fn other_reader(node: &Path) -> evdev::raw_stream::RawDevice {
        let reader = evdev::raw_stream::RawDevice::open(node).unwrap();
        set_nonblocking(&reader).unwrap();
        reader
    }

    /// The Guide values `reader` got since the last call.
    fn guide_seen(reader: &mut evdev::raw_stream::RawDevice) -> Vec<i32> {
        let mut seen = Vec::new();
        while let Ok(events) = reader.fetch_events() {
            seen.extend(events.filter(|ev| ev.event_type() == evdev::EventType::KEY && ev.code() == GUIDE_CODES[0]).map(|ev| ev.value()));
        }
        seen
    }

    #[test]
    #[ignore = "makes a virtual controller: needs /dev/uinput"]
    fn guide_is_not_left_held_for_the_other_readers() {
        let (mut hw, node) = virtual_pad();
        let mut other = other_reader(&node);
        let mut pads = HashMap::from([(0, open_pad(&node).unwrap().unwrap())]);
        let mut core = Core::new(Options { console_hold: false, ..TEST_OPTS });
        let mut key = |code: u16, down: bool| hw.emit(&[key_report(code, down)[0]]).unwrap();
        let guide = GUIDE_CODES[0];
        let is_down = |pads: &HashMap<usize, Pad>| pads[&0].dev.get_key_state().unwrap().contains(evdev::KeyCode::new(guide));

        key(guide, true);
        assert!(read_pad(0, &mut pads, &mut core).unwrap().is_empty());
        assert!(pads[&0].dev.is_grabbed() && core.guide_held_on(0));
        key(guide, false);
        assert_eq!(guide_seen(&mut other), [1], "held, as far as the others know");
        assert_eq!(read_pad(0, &mut pads, &mut core).unwrap(), [Event::Open]);
        assert_eq!(guide_seen(&mut other), [0], "the release this thread alone got is passed on");
        assert!(pads[&0].dev.is_grabbed() && !is_down(&pads), "the overlay holds it again, and the kernel knows Guide up");

        key(guide, true);
        key(guide, false);
        assert_eq!(read_pad(0, &mut pads, &mut core).unwrap(), [Event::Close]);
        assert!(!pads[&0].dev.is_grabbed());
        assert!(guide_seen(&mut other).is_empty(), "the tap that closes is this thread's alone");

        // A tap read whole: the others got its release, nothing is written.
        key(guide, true);
        key(guide, false);
        assert_eq!(read_pad(0, &mut pads, &mut core).unwrap(), [Event::Open]);
        assert_eq!(guide_seen(&mut other), [1, 0]);
        assert!(!is_down(&pads) && !core.guide_held_on(0));

        // What a grab reads ahead is handled after it.
        let mut events = Vec::new();
        apply(core.close(), &mut pads, &mut core, &mut |ev| events.push(ev));
        key(BTN_SOUTH, true);
        apply(core.open(), &mut pads, &mut core, &mut |ev| events.push(ev));
        assert_eq!(pads[&0].queue.unread.len(), 2, "the press and its report");
        assert_eq!(read_pad(0, &mut pads, &mut core).unwrap(), [Event::Press(Button::A)]);
    }

    #[test]
    #[ignore = "makes a virtual controller: needs /dev/uinput"]
    fn the_thread_opens_closes_and_chords_with_no_guide_left_behind() {
        let (mut hw, node) = virtual_pad();
        let mut other = other_reader(&node);
        let (tx, rx) = channel();
        let watcher = Watcher::start(TEST_OPTS, move |ev| {
            if !matches!(ev, Event::Controllers(_) | Event::ConsoleHolding(_) | Event::ConsoleCancelled) {
                let _ = tx.send(ev);
            }
        })
        .unwrap();
        let mut key = |code: u16, down: bool| {
            hw.emit(&[key_report(code, down)[0]]).unwrap();
            std::thread::sleep(Duration::from_millis(40));
        };
        let guide = GUIDE_CODES[0];
        let next = || rx.recv_timeout(Duration::from_secs(3)).ok();
        // The thread's first scan.
        std::thread::sleep(Duration::from_millis(300));

        key(guide, true);
        key(guide, false);
        assert_eq!(next(), Some(Event::Open));
        key(guide, true);
        key(guide, false);
        assert_eq!(next(), Some(Event::Close));
        assert_eq!(guide_seen(&mut other), [1, 0], "the tap that opens, and nothing of the one that closes");

        key(guide, true);
        key(0x137, true);
        key(0x137, false);
        key(guide, false);
        assert_eq!(next(), Some(Event::Screenshot));
        assert_eq!(guide_seen(&mut other), [1, 0]);

        // Held past the thread's check of the kernel's state, short of console mode.
        key(guide, true);
        std::thread::sleep(GUIDE_CHECK + Duration::from_millis(150));
        key(guide, false);
        assert_eq!(next(), Some(Event::Open), "a Guide still down is not taken for lost");
        watcher.close();
        // The thread lets go of the controller.
        std::thread::sleep(Duration::from_millis(200));

        key(guide, true);
        assert_eq!(next(), Some(Event::ConsoleMode));
        key(guide, false);
        assert_eq!(guide_seen(&mut other), [1, 0, 1, 0]);
        assert_eq!(rx.recv_timeout(Duration::from_millis(300)).ok(), None, "console mode's release opens nothing");
    }
}
