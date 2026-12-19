//! XInput polling never consumes input: games may also receive the controls.
//! The controllers XInput does not list (PlayStation, Switch, D-input) come
//! from SDL, through the app ([`SdlFeed`]), and are read the same way.

use std::collections::BTreeMap;
use std::io;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use heronite_platform::controllers::{Axis as SdlAxis, Button as SdlButton, Event as SdlEvent, PadInfo};
use heronite_platform::{gamepad, pad_battery};

use super::core::Core;
use super::xinput::{self, poll_wait, trigger, Adapter, Change, Failures, Snapshot};
use super::{Button, Controller, ControllerId, Event, Options};
#[cfg(test)]
use super::{PadCombo, PadOpen};

const RESCAN: Duration = Duration::from_secs(1);
const SLOTS: usize = gamepad::CONTROLLER_COUNT as usize;

enum Cmd {
    Open,
    Close,
    Options(Options),
    Sdl(SdlEvent),
}

/// Hands SDL's controller events to the overlay ([`Watcher::sdl_feed`]).
#[derive(Clone)]
pub struct SdlFeed {
    tx: Sender<Cmd>,
}

impl SdlFeed {
    /// `false` once the overlay stopped reading.
    pub fn send(&self, ev: SdlEvent) -> bool {
        self.tx.send(Cmd::Sdl(ev)).is_ok()
    }
}

/// Dropping the handle stops polling. XInput offers no exclusive controller grab.
pub struct Watcher {
    tx: Sender<Cmd>,
}

impl Watcher {
    /// `on_event` runs on the input thread.
    pub fn start(opts: Options, on_event: impl FnMut(Event) + Send + 'static) -> io::Result<Self> {
        let (tx, rx) = channel();
        std::thread::Builder::new().name("overlay-input".into()).spawn(move || run(options(opts), rx, on_event))?;
        Ok(Self { tx })
    }

    pub fn close(&self) {
        self.send(Cmd::Close);
    }

    pub fn open(&self) {
        self.send(Cmd::Open);
    }

    pub fn set_options(&self, opts: Options) {
        self.send(Cmd::Options(options(opts)));
    }

    /// Where the app sends SDL's events: the overlay reads the controllers
    /// XInput does not list from them (Xbox ones it skips: XInput has them).
    pub fn sdl_feed(&self) -> SdlFeed {
        SdlFeed { tx: self.tx.clone() }
    }

    fn send(&self, cmd: Cmd) {
        if self.tx.send(cmd).is_err() {
            log::warn!("overlay input: XInput worker has stopped");
        }
    }
}

/// The screenshot button cannot be one of the buttons that open the overlay:
/// the first free one of Settings' list instead.
fn options(mut opts: Options) -> Options {
    let mask = trigger(opts.open, opts.combo);
    if xinput::bit_of(opts.screenshot_button) & mask != 0 {
        let free = [
            Button::RB,
            Button::LB,
            Button::A,
            Button::B,
            Button::X,
            Button::Y,
            Button::Left,
            Button::Right,
            Button::Start,
            Button::Select,
        ]
        .into_iter()
        .find(|b| xinput::bit_of(*b) & mask == 0)
        .unwrap_or(Button::RB);
        log::info!("overlay input: {:?} opens the overlay; using {free:?} for screenshots", opts.screenshot_button);
        opts.screenshot_button = free;
    }
    opts
}

/// A controller XInput does not list, read through SDL: its state is kept
/// as XInput reports one, so the same [`Adapter`] reads it.
struct SdlPad {
    info: PadInfo,
    state: Snapshot,
    adapter: Adapter,
}

impl SdlPad {
    fn new(info: PadInfo, combo_mask: u32) -> Self {
        Self { info, state: Snapshot::default(), adapter: Adapter::new(Snapshot::default(), combo_mask) }
    }

    /// The core's number for it: after the XInput slots.
    fn dev(pad: u32) -> usize {
        SLOTS + pad as usize
    }

    fn update(&mut self, ev: &SdlEvent, now: Instant) -> Vec<Change> {
        if !sdl_state(&mut self.state, ev) {
            return Vec::new();
        }
        self.adapter.update(self.state, now)
    }
}

/// XInput's bit for an SDL button (by position: south is A).
fn sdl_bit(b: SdlButton) -> u16 {
    match b {
        SdlButton::DPadUp => 0x0001,
        SdlButton::DPadDown => 0x0002,
        SdlButton::DPadLeft => 0x0004,
        SdlButton::DPadRight => 0x0008,
        SdlButton::Start => 0x0010,
        SdlButton::Back => 0x0020,
        SdlButton::LeftStick => 0x0040,
        SdlButton::RightStick => 0x0080,
        SdlButton::LeftShoulder => 0x0100,
        SdlButton::RightShoulder => 0x0200,
        SdlButton::Guide => gamepad::GUIDE,
        SdlButton::South => 0x1000,
        SdlButton::East => 0x2000,
        SdlButton::West => 0x4000,
        SdlButton::North => 0x8000,
    }
}

/// Applies a button or axis event to `state`; `false` when it changes nothing
/// the overlay reads.
fn sdl_state(state: &mut Snapshot, ev: &SdlEvent) -> bool {
    let stick = |v: f32| (v.clamp(-1., 1.) * 32767.).round() as i16;
    let trigger = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
    match *ev {
        SdlEvent::Button { button, down, .. } => {
            let bit = sdl_bit(button);
            if down {
                state.buttons |= bit;
            } else {
                state.buttons &= !bit;
            }
        }
        SdlEvent::Axis { axis, value, .. } => match axis {
            SdlAxis::LeftX => state.left_x = stick(value),
            SdlAxis::LeftY => state.left_y = stick(value),
            SdlAxis::RightX => state.right_x = stick(value),
            SdlAxis::LeftTrigger => state.left_trigger = trigger(value),
            SdlAxis::RightTrigger => state.right_trigger = trigger(value),
            SdlAxis::RightY => return false,
        },
        SdlEvent::Added(_) | SdlEvent::Removed { .. } => return false,
    }
    true
}

/// A change of controller `dev`, as the core hears it.
fn feed(core: &mut Core, dev: usize, change: Change, now: Instant) -> Vec<Event> {
    // Grab requests belong to evdev only; XInput cannot apply them.
    match change {
        Change::Button(button, down) => core.button(dev, button, down, now),
        Change::Stick(x, y) => core.stick(dev, x, y, now),
        Change::RightStick(x) => core.right_stick(dev, x),
    }
    .events
}

fn run(opts: Options, rx: Receiver<Cmd>, mut on_event: impl FnMut(Event)) {
    let started = Instant::now();
    let mut core = Core::new(opts);
    let mut pads: [Option<Adapter>; SLOTS] = std::array::from_fn(|_| None);
    // By SDL's id.
    let mut sdl: BTreeMap<u32, SdlPad> = BTreeMap::new();
    let mut next_scan = [Instant::now(); SLOTS];
    let mut failures: [Failures; SLOTS] = std::array::from_fn(|_| Failures::default());
    // The controllers XInput does not list (`other_controllers`), looked for
    // on a thread of their own: listing them opens every HID collection.
    let mut others: Vec<Controller> = Vec::new();
    // Each look is numbered: one that ends after a later one is stale.
    let (found_tx, found) = channel::<(u64, Vec<Controller>)>();
    let (mut looks, mut seen) = (0u64, 0u64);
    let mut look = || {
        looks += 1;
        let (tx, n) = (found_tx.clone(), looks);
        let spawned = std::thread::Builder::new().name("overlay-controllers".into()).spawn(move || {
            let _ = tx.send((n, other_controllers(true)));
        });
        if let Err(error) = spawned {
            log::warn!("overlay input: cannot look for HID controllers: {error}");
        }
    };
    log::info!("overlay input: started XInput polling ({:?}, non-exclusive)", core.opts.open);
    loop {
        let now = Instant::now();
        let mut changed = false;
        for index in 0..SLOTS {
            if pads[index].is_none() && now < next_scan[index] {
                continue;
            }
            next_scan[index] = now + RESCAN;
            // `Ok(None)` is ERROR_DEVICE_NOT_CONNECTED: gone at once.
            let state = match gamepad::state(index as u32) {
                Ok(state) => {
                    if failures[index].clear() {
                        log::info!("overlay input: XInput slot {} recovered", index + 1);
                    }
                    state
                }
                Err(error) => {
                    let failure = &mut failures[index];
                    if failure.record(error.to_string()) {
                        log::warn!("overlay input: XInputGetState slot {}: {error}", index + 1);
                    }
                    if pads[index].is_some() && !failure.disconnects() {
                        // Possibly transient: keep the controller and its held state.
                        continue;
                    }
                    None
                }
            };
            match state {
                Some(state) => {
                    if let Some(pad) = &mut pads[index] {
                        for change in pad.update(state.into(), now) {
                            for event in feed(&mut core, index, change, now) {
                                on_event(event);
                            }
                        }
                    } else {
                        log::info!("overlay input: XInput controller {} connected", index + 1);
                        pads[index] = Some(Adapter::new(state.into(), trigger(core.opts.open, core.opts.combo)));
                        changed = true;
                    }
                }
                None => {
                    if pads[index].take().is_some() {
                        if failures[index].disconnects() {
                            log::warn!("overlay input: XInput controller {} dropped after repeated read errors", index + 1);
                        } else {
                            log::info!("overlay input: XInput controller {} disconnected", index + 1);
                        }
                        for event in core.removed(index, pads.iter().flatten().count() + sdl.len()).events {
                            on_event(event);
                        }
                        changed = true;
                    }
                }
            }
        }
        if changed {
            on_event(Event::Controllers(listed(&pads, &sdl, &others)));
            look();
        }
        // The latest look's result, when it changes the list.
        if let Some((n, now)) = found.try_iter().max_by_key(|(n, _)| *n).filter(|(n, _)| *n > seen) {
            seen = n;
            if now != others {
                others = now;
                on_event(Event::Controllers(listed(&pads, &sdl, &others)));
            }
        }
        if let Some(event) = core.tick(Instant::now()) {
            on_event(event);
        }
        let now = Instant::now();
        let wait = poll_wait(pads.iter().any(Option::is_some), core.wait(now), &next_scan, now);
        match rx.recv_timeout(wait) {
            Ok(Cmd::Open) => {
                let adapters = pads.iter_mut().flatten().chain(sdl.values_mut().map(|p| &mut p.adapter));
                xinput::ui_toggled(&mut core, true, adapters);
                // Nothing tells when they connect: looked for as the panel opens.
                look();
            }
            Ok(Cmd::Close) => {
                let adapters = pads.iter_mut().flatten().chain(sdl.values_mut().map(|p| &mut p.adapter));
                xinput::ui_toggled(&mut core, false, adapters);
            }
            Ok(Cmd::Options(opts)) => {
                if (opts.open, opts.combo) != (core.opts.open, core.opts.combo) {
                    log::info!("overlay input: the overlay opens with {:?} now", opts.open);
                    for pad in pads.iter_mut().flatten().chain(sdl.values_mut().map(|p| &mut p.adapter)) {
                        pad.set_trigger(trigger(opts.open, opts.combo));
                    }
                }
                core.opts = opts;
            }
            Ok(Cmd::Sdl(ev)) => {
                let now = Instant::now();
                match ev {
                    // XInput reads the Xbox ones.
                    SdlEvent::Added(info) if !info.xbox && !sdl.contains_key(&info.pad) => {
                        log::info!("overlay input: {} read through SDL", info.name);
                        sdl.insert(info.pad, SdlPad::new(info, trigger(core.opts.open, core.opts.combo)));
                        on_event(Event::Controllers(listed(&pads, &sdl, &others)));
                    }
                    SdlEvent::Removed { pad, .. } => {
                        if let Some(gone) = sdl.remove(&pad) {
                            log::info!("overlay input: {} (SDL) disconnected", gone.info.name);
                            let remaining = pads.iter().flatten().count() + sdl.len();
                            for event in core.removed(SdlPad::dev(pad), remaining).events {
                                on_event(event);
                            }
                            on_event(Event::Controllers(listed(&pads, &sdl, &others)));
                        }
                    }
                    SdlEvent::Button { pad, .. } | SdlEvent::Axis { pad, .. } => {
                        if let SdlEvent::Button { button, down, .. } = ev {
                            let ms = now.saturating_duration_since(started).as_millis();
                            log::debug!("overlay input: SDL controller {pad}: {button:?} {} at {ms} ms", if down { "down" } else { "up" });
                        }
                        if let Some(p) = sdl.get_mut(&pad) {
                            for change in p.update(&ev, now) {
                                for event in feed(&mut core, SdlPad::dev(pad), change, now) {
                                    on_event(event);
                                }
                            }
                        }
                    }
                    SdlEvent::Added(_) => {}
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
    log::info!("overlay input: stopped XInput polling");
}

fn controller(index: u32) -> Controller {
    let model = gamepad::product(index).ok().flatten().and_then(|(vendor, product)| pad_battery::model(vendor, product));
    let name = model.map_or_else(|| format!("XInput controller {}", index + 1), str::to_string);
    Controller { name, id: ControllerId::XInput(index), bluetooth: None }
}

static LINKED: Mutex<BTreeMap<(u16, u16), bool>> = Mutex::new(BTreeMap::new());

static LOOKED: Mutex<Option<Instant>> = Mutex::new(None);
const RELOOK: Duration = Duration::from_secs(30);

fn other_controllers(look: bool) -> Vec<Controller> {
    let pads: Vec<_> = match pad_battery::pads() {
        Ok(pads) => pads.into_iter().filter(|p| !p.xinput).collect(),
        Err(error) => {
            log::warn!("overlay input: listing HID controllers: {error}");
            return Vec::new();
        }
    };
    let read: Vec<((u16, u16), bool)> = if look {
        *LOOKED.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
        pads.iter()
            .filter(|p| p.receiver)
            .map(|p| ((p.vendor, p.product), matches!(pad_battery::read(p.vendor, p.product), Ok(Some(_)))))
            .collect()
    } else {
        Vec::new()
    };
    let mut linked = LINKED.lock().unwrap_or_else(PoisonError::into_inner);
    linked.retain(|&(vendor, product), _| pads.iter().any(|p| p.vendor == vendor && p.product == product));
    for (ids, read) in read {
        remember(&mut linked, ids, read);
    }
    pads.into_iter()
        .filter(|p| !p.receiver || linked.contains_key(&(p.vendor, p.product)))
        .map(|p| Controller { name: p.model.to_string(), id: ControllerId::Hid { vendor: p.vendor, product: p.product }, bluetooth: None })
        .collect()
}

fn remember(linked: &mut BTreeMap<(u16, u16), bool>, ids: (u16, u16), read: bool) {
    match (read, linked.get(&ids)) {
        (true, _) => {
            linked.insert(ids, false);
        }
        (false, Some(false)) => {
            linked.insert(ids, true);
        }
        (false, _) => {
            linked.remove(&ids);
        }
    }
}

/// The XInput controllers, the ones SDL reads, then the others a battery
/// driver knows (once each: by USB ids).
fn listed(pads: &[Option<Adapter>], sdl: &BTreeMap<u32, SdlPad>, others: &[Controller]) -> Vec<Controller> {
    let xinput = pads.iter().enumerate().filter(|(_, pad)| pad.is_some()).map(|(index, _)| controller(index as u32));
    let through_sdl: Vec<Controller> = sdl
        .values()
        .map(|p| Controller {
            name: p.info.name.clone(),
            id: ControllerId::Hid { vendor: p.info.vendor, product: p.info.product },
            bluetooth: None,
        })
        .collect();
    let rest = others.iter().filter(|o| !through_sdl.iter().any(|s| s.id == o.id)).cloned();
    xinput.chain(through_sdl.clone()).chain(rest).collect()
}

/// Blocking snapshot of the four documented XInput slots and of the other
/// controllers a battery driver knows.
pub fn list_controllers() -> Vec<Controller> {
    let xinput = (0..gamepad::CONTROLLER_COUNT).filter_map(|index| match gamepad::state(index) {
        Ok(Some(_)) => Some(controller(index)),
        Ok(None) => None,
        Err(error) => {
            log::warn!("overlay input: XInputGetState slot {}: {error}", index + 1);
            None
        }
    });
    let look = LOOKED.lock().unwrap_or_else(PoisonError::into_inner).is_none_or(|at| at.elapsed() >= RELOOK);
    xinput.chain(other_controllers(look)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_receiver_is_dropped_after_two_looks_read_nothing() {
        let (mut linked, ids) = (BTreeMap::new(), (0x28DE, 0x1142));
        remember(&mut linked, ids, false);
        assert!(!linked.contains_key(&ids), "never linked");
        remember(&mut linked, ids, true);
        remember(&mut linked, ids, false);
        assert!(linked.contains_key(&ids), "one miss keeps it");
        remember(&mut linked, ids, true);
        remember(&mut linked, ids, false);
        assert!(linked.contains_key(&ids), "a reading in between starts over");
        remember(&mut linked, ids, false);
        assert!(!linked.contains_key(&ids), "two misses in a row drop it");
    }

    fn ps4() -> PadInfo {
        PadInfo { pad: 7, name: "PS4 Controller".into(), vendor: 0x054c, product: 0x09cc, xbox: false }
    }

    fn sdl_feed(pad: &mut SdlPad, core: &mut Core, evs: &[SdlEvent], now: Instant) -> Vec<Event> {
        let mut out = Vec::new();
        for ev in evs {
            for change in pad.update(ev, now) {
                out.extend(feed(core, SdlPad::dev(7), change, now));
            }
        }
        out
    }

    fn press(button: SdlButton, down: bool) -> SdlEvent {
        SdlEvent::Button { pad: 7, button, down }
    }

    #[test]
    fn a_playstation_controller_opens_the_overlay_like_an_xbox_one() {
        let now = Instant::now();
        for (open, keys) in [
            (PadOpen::Sticks, vec![SdlButton::LeftStick, SdlButton::RightStick]),
            (PadOpen::BackStart, vec![SdlButton::Back, SdlButton::Start]),
            (PadOpen::Guide, vec![SdlButton::Guide]),
        ] {
            let opts = Options {
                open,
                combo: PadCombo::EMPTY,
                screenshot: true,
                screenshot_button: Button::RB,
                volume: true,
                moment: true,
                replay: false,
                console_hold: false,
            };
            let mut core = Core::new(opts);
            let mut pad = SdlPad::new(ps4(), trigger(open, PadCombo::EMPTY));
            let down: Vec<_> = keys.iter().map(|k| press(*k, true)).collect();
            let up: Vec<_> = keys.iter().map(|k| press(*k, false)).collect();
            assert!(sdl_feed(&mut pad, &mut core, &down, now).is_empty());
            assert_eq!(sdl_feed(&mut pad, &mut core, &up, now), vec![Event::Open], "{open:?}");
            // Held with R1: the screenshot, and no toggle.
            sdl_feed(&mut pad, &mut core, &down, now);
            assert_eq!(sdl_feed(&mut pad, &mut core, &[press(SdlButton::RightShoulder, true)], now), vec![Event::Screenshot]);
            sdl_feed(&mut pad, &mut core, &[press(SdlButton::RightShoulder, false)], now);
            assert!(sdl_feed(&mut pad, &mut core, &up, now).is_empty(), "{open:?}");
            assert!(core.is_open());
        }
    }

    #[test]
    fn the_ps_button_pressed_twice_quickly_opens_the_overlay() {
        let opts = Options {
            open: PadOpen::GuideTwice,
            combo: PadCombo::EMPTY,
            screenshot: true,
            screenshot_button: Button::RB,
            volume: true,
            moment: true,
            replay: false,
            console_hold: false,
        };
        let mut core = Core::new(opts);
        let mut pad = SdlPad::new(ps4(), trigger(PadOpen::GuideTwice, PadCombo::EMPTY));
        let t0 = Instant::now();
        let mut events = Vec::new();
        for (ms, down) in [(0, true), (70, false), (140, true), (210, false)] {
            events.extend(sdl_feed(&mut pad, &mut core, &[press(SdlButton::Guide, down)], t0 + Duration::from_millis(ms)));
        }
        assert_eq!(events, vec![Event::Open]);
    }

    #[test]
    fn a_playstation_controller_moves_in_the_open_panel() {
        let now = Instant::now();
        let opts = Options {
            open: PadOpen::Sticks,
            combo: PadCombo::EMPTY,
            screenshot: true,
            screenshot_button: Button::RB,
            volume: true,
            moment: true,
            replay: false,
            console_hold: false,
        };
        let mut core = Core::new(opts);
        let mut pad = SdlPad::new(ps4(), trigger(PadOpen::Sticks, PadCombo::EMPTY));
        core.open();
        assert_eq!(sdl_feed(&mut pad, &mut core, &[press(SdlButton::DPadDown, true)], now), vec![Event::Press(Button::Down)]);
        sdl_feed(&mut pad, &mut core, &[press(SdlButton::DPadDown, false)], now);
        assert_eq!(sdl_feed(&mut pad, &mut core, &[press(SdlButton::South, true)], now), vec![Event::Press(Button::A)], "cross is A");
        let up = SdlEvent::Axis { pad: 7, axis: SdlAxis::LeftY, value: 1.0 };
        assert_eq!(sdl_feed(&mut pad, &mut core, &[up], now), vec![Event::Press(Button::Up)], "positive Y is up");
        let r2 = SdlEvent::Axis { pad: 7, axis: SdlAxis::RightTrigger, value: 1.0 };
        assert_eq!(sdl_feed(&mut pad, &mut core, &[r2], now), vec![Event::Press(Button::RT)]);
    }

    #[test]
    fn controllers_sdl_reads_are_listed_once() {
        let mut sdl = BTreeMap::new();
        sdl.insert(7, SdlPad::new(ps4(), trigger(PadOpen::Sticks, PadCombo::EMPTY)));
        let battery = Controller { name: "DualShock 4".into(), id: ControllerId::Hid { vendor: 0x054c, product: 0x09cc }, bluetooth: None };
        let other = Controller { name: "Switch Pro".into(), id: ControllerId::Hid { vendor: 0x057e, product: 0x2009 }, bluetooth: None };
        let pads: [Option<Adapter>; SLOTS] = std::array::from_fn(|_| None);
        let names: Vec<_> = listed(&pads, &sdl, &[battery, other]).into_iter().map(|c| c.name).collect();
        assert_eq!(names, ["PS4 Controller", "Switch Pro"]);
    }

    #[test]
    fn reserved_screenshot_buttons_use_rb() {
        let opts = Options {
            open: PadOpen::BackStart,
            combo: PadCombo::EMPTY,
            screenshot: true,
            screenshot_button: Button::Start,
            volume: true,
            moment: true,
            replay: false,
            console_hold: false,
        };
        for button in [Button::Start, Button::Select] {
            assert_eq!(options(Options { screenshot_button: button, ..opts }).screenshot_button, Button::RB);
            let sticks = Options { open: PadOpen::Sticks, screenshot_button: button, ..opts };
            assert_eq!(options(sticks).screenshot_button, button, "free when L3 + R3 open the overlay");
        }
        assert_eq!(options(Options { screenshot_button: Button::A, ..opts }).screenshot_button, Button::A);
        let custom = Options {
            open: PadOpen::Custom,
            combo: PadCombo::EMPTY.with(super::super::PadKey::LB).with(super::super::PadKey::RB),
            screenshot_button: Button::RB,
            ..opts
        };
        assert_eq!(options(custom).screenshot_button, Button::A, "LB and RB open it: the first free one");
    }
}
