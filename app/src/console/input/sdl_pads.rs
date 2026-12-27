use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use futures::channel::mpsc::{unbounded, UnboundedReceiver, UnboundedSender};
#[cfg(test)]
use heronite_platform::controllers::PadInfo;
use heronite_platform::controllers::{Axis, Button, Controllers, Event};

use super::{PadButton, PadMsg, RawEvent, StickAxis, Translator};

/// How often open controllers are read: Windows' timer ticks every ~15.6 ms, so this wakes on every tick (what the overlay's XInput polling does).
const POLL: Duration = Duration::from_millis(8);
/// How often open controllers are read when only [`super::start_buttons`] listens (a button held for a second needs no 8 ms reads).
const BUTTONS_POLL: Duration = Duration::from_millis(30);
/// How often SDL looks for new controllers while none is open.
const IDLE_POLL: Duration = Duration::from_millis(250);
/// Controllers SDL reports this soon after it starts count as found at start.
const SETTLE: Duration = Duration::from_secs(1);

struct Listener {
    id: u64,
    out: Out,
    /// Told about the controllers that were already open.
    greeted: bool,
}

/// Where a listener's events go.
enum Out {
    /// Through a [`Translator`], as console mode and the desktop read them.
    Msgs(UnboundedSender<PadMsg>, Translator),
    /// SDL's events as they are, with each controller's id (the overlay).
    Raw(UnboundedSender<Event>),
}

impl Out {
    fn buttons_only(&self) -> bool {
        matches!(self, Out::Msgs(_, tr) if tr.buttons_only())
    }

    fn wait(&self, now: Instant) -> Option<Duration> {
        match self {
            Out::Msgs(_, tr) => tr.wait(now),
            Out::Raw(_) => None,
        }
    }
}

#[derive(Default)]
struct Hub {
    listeners: Mutex<Vec<Listener>>,
    /// Wakes the thread when a listener comes or goes.
    changed: Condvar,
    next_id: AtomicU64,
}

impl Hub {
    fn lock(&self) -> MutexGuard<'_, Vec<Listener>> {
        self.listeners.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// A listener; dropping it unsubscribes (its receiver then ends).
pub(super) struct Source {
    hub: Arc<Hub>,
    id: u64,
}

impl Drop for Source {
    fn drop(&mut self) {
        self.hub.lock().retain(|l| l.id != self.id);
        self.hub.changed.notify_all();
    }
}

/// The hub, with its thread started on first use (`None` if it could not be; the next call tries again).
fn hub() -> Option<Arc<Hub>> {
    static HUB: Mutex<Option<Arc<Hub>>> = Mutex::new(None);
    let mut slot = HUB.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(hub) = &*slot {
        return Some(hub.clone());
    }
    let hub = Arc::new(Hub::default());
    let worker = hub.clone();
    std::thread::Builder::new().name("gamepad".into()).spawn(move || run(&worker)).map_err(|e| log::warn!("gamepad thread: {e}")).ok()?;
    *slot = Some(hub.clone());
    Some(hub)
}

pub(super) fn start(tr: Translator) -> Option<(Source, UnboundedReceiver<PadMsg>)> {
    let (tx, rx) = unbounded();
    Some((listen(Out::Msgs(tx, tr))?, rx))
}

/// SDL's events as they are, the controllers already open first
/// ([`Event::Added`]).
pub(super) fn start_raw() -> Option<(Source, UnboundedReceiver<Event>)> {
    let (tx, rx) = unbounded();
    Some((listen(Out::Raw(tx))?, rx))
}

fn listen(out: Out) -> Option<Source> {
    let hub = hub()?;
    let id = hub.next_id.fetch_add(1, Ordering::Relaxed);
    hub.lock().push(Listener { id, out, greeted: false });
    hub.changed.notify_all();
    Some(Source { hub, id })
}

fn run(hub: &Hub) {
    // With when it was opened.
    let mut sdl: Option<(Controllers, Instant)> = None;
    loop {
        // Nobody listens: let go of the controllers and sleep until someone does.
        {
            let mut listeners = hub.lock();
            if listeners.is_empty() {
                if let Some(old) = sdl.take() {
                    // Closing SDL takes a moment (the devices close, its thread stops): not while `start` would wait for the lock.
                    drop(listeners);
                    drop(old);
                    listeners = hub.lock();
                }
                while listeners.is_empty() {
                    listeners = hub.changed.wait(listeners).unwrap_or_else(|e| e.into_inner());
                }
            }
        }
        if sdl.is_none() {
            match Controllers::open() {
                Ok(pads) => sdl = Some((pads, Instant::now())),
                Err(e) => {
                    log::warn!("controllers unavailable: {e}");
                    // Their receivers end, as when gilrs cannot start; a later listener tries again.
                    hub.lock().clear();
                    continue;
                }
            }
        }
        let Some((pads, opened)) = sdl.as_mut() else { continue };
        // Controllers SDL finds just after it starts were already there.
        let settling = opened.elapsed() < SETTLE;
        // The controllers found so far go to new listeners before this round's events, which only greeted listeners get.
        {
            let mut listeners = hub.lock();
            for l in listeners.iter_mut().filter(|l| !l.greeted) {
                l.greeted = true;
                match &l.out {
                    Out::Msgs(tx, _) => {
                        for name in pads.names() {
                            tx.unbounded_send(PadMsg::Connected(name.to_string(), false)).ok();
                        }
                    }
                    Out::Raw(tx) => {
                        for info in pads.pads() {
                            tx.unbounded_send(Event::Added(info.clone())).ok();
                        }
                    }
                }
            }
        }
        let mut events = Vec::new();
        while let Some(ev) = pads.poll() {
            events.push(ev);
        }
        let raw: Vec<Option<RawEvent>> = events.iter().map(|ev| raw_event(ev.clone(), settling)).collect();
        let mut listeners = hub.lock();
        let now = Instant::now();
        let swap = super::swap_ab();
        listeners.retain_mut(|l| {
            if !l.greeted {
                return true;
            }
            let mut alive = true;
            match &mut l.out {
                Out::Msgs(tx, tr) => {
                    for raw in raw.iter().filter_map(|e| e.clone()) {
                        if let Some(m) = tr.event(raw, now, swap) {
                            alive &= tx.unbounded_send(m).is_ok();
                        }
                    }
                    if let Some(m) = tr.tick(now) {
                        alive &= tx.unbounded_send(m).is_ok();
                    }
                }
                Out::Raw(tx) => {
                    for ev in &events {
                        alive &= tx.unbounded_send(ev.clone()).is_ok();
                    }
                }
            }
            alive
        });
        let every = match pads.any_open() {
            false => IDLE_POLL,
            true if listeners.iter().all(|l| l.out.buttons_only()) => BUTTONS_POLL,
            true => POLL,
        };
        let wait = listeners.iter().filter_map(|l| l.out.wait(now)).fold(every, Duration::min);
        // Woken early when a listener comes or goes.
        drop(hub.changed.wait_timeout(listeners, wait));
    }
}

/// `settling`: SDL started a moment ago, so an added controller was already connected (no "connected" notice for it).
fn raw_event(ev: Event, settling: bool) -> Option<RawEvent> {
    Some(match ev {
        Event::Added(info) => RawEvent::Connected { name: info.name, plugged: !settling },
        Event::Removed { remaining, .. } => RawEvent::Disconnected { remaining },
        Event::Button { button: b, down, .. } => RawEvent::Button(button(b)?, down),
        Event::Axis { axis: Axis::LeftTrigger, value, .. } => RawEvent::Trigger { right: false, value },
        Event::Axis { axis: Axis::RightTrigger, value, .. } => RawEvent::Trigger { right: true, value },
        Event::Axis { axis, value, .. } => RawEvent::Axis(stick(axis)?, value),
    })
}

/// Console mode has no use for the sticks pressed in.
fn button(b: Button) -> Option<PadButton> {
    Some(match b {
        Button::South => PadButton::South,
        Button::East => PadButton::East,
        Button::West => PadButton::West,
        Button::North => PadButton::North,
        Button::Back => PadButton::Select,
        Button::Guide => PadButton::Guide,
        Button::Start => PadButton::Start,
        Button::LeftShoulder => PadButton::LB,
        Button::RightShoulder => PadButton::RB,
        Button::DPadUp => PadButton::Up,
        Button::DPadDown => PadButton::Down,
        Button::DPadLeft => PadButton::Left,
        Button::DPadRight => PadButton::Right,
        Button::LeftStick | Button::RightStick => return None,
    })
}

fn stick(a: Axis) -> Option<StickAxis> {
    Some(match a {
        Axis::LeftX => StickAxis::LeftX,
        Axis::LeftY => StickAxis::LeftY,
        Axis::RightX => StickAxis::RightX,
        Axis::RightY => StickAxis::RightY,
        Axis::LeftTrigger | Axis::RightTrigger => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::StreamExt;

    #[test]
    fn a_listener_that_leaves_has_its_channel_closed() {
        let (a, rx_a) = start(Translator::default()).expect("the controller thread starts");
        let (b, rx_b) = start(Translator::buttons()).expect("a second listener shares it");
        let ids = [a.id, b.id];
        drop(a);
        let got = futures::executor::block_on(rx_a.collect::<Vec<_>>());
        assert!(got.iter().all(|m| matches!(m, PadMsg::Connected(..))), "{got:?}");
        drop(b);
        let got = futures::executor::block_on(rx_b.collect::<Vec<_>>());
        assert!(got.iter().all(|m| matches!(m, PadMsg::Connected(..))), "{got:?}");
        // Other tests can listen on the same hub at the same time.
        assert!(hub().expect("hub").lock().iter().all(|l| !ids.contains(&l.id)));
    }

    #[test]
    fn a_raw_listener_shares_the_thread_and_leaves_cleanly() {
        let (a, rx_a) = start_raw().expect("the controller thread starts");
        let (b, _rx_b) = start(Translator::buttons()).expect("a translated listener shares it");
        drop(a);
        let got = futures::executor::block_on(rx_a.collect::<Vec<_>>());
        assert!(got.iter().all(|e| matches!(e, Event::Added(..))), "{got:?}");
        drop(b);
    }

    #[test]
    fn sdl_events_become_raw_events() {
        let press = |button, down| Event::Button { pad: 3, button, down };
        let axis = |axis, value| Event::Axis { pad: 3, axis, value };
        assert_eq!(raw_event(press(Button::Back, true), false), Some(RawEvent::Button(PadButton::Select, true)));
        assert_eq!(raw_event(press(Button::Guide, false), false), Some(RawEvent::Button(PadButton::Guide, false)));
        assert_eq!(raw_event(press(Button::LeftStick, true), false), None, "console mode does not use L3");
        assert_eq!(raw_event(axis(Axis::RightTrigger, 0.9), false), Some(RawEvent::Trigger { right: true, value: 0.9 }));
        assert_eq!(raw_event(axis(Axis::LeftY, 1.0), false), Some(RawEvent::Axis(StickAxis::LeftY, 1.0)));
        let ps5 = PadInfo { pad: 3, name: "PS5 Controller".into(), vendor: 0x054c, product: 0x0ce6, xbox: false };
        assert_eq!(raw_event(Event::Added(ps5.clone()), false), Some(RawEvent::Connected { name: "PS5 Controller".into(), plugged: true }));
        assert_eq!(raw_event(Event::Added(ps5), true), Some(RawEvent::Connected { name: "PS5 Controller".into(), plugged: false }));
        assert_eq!(raw_event(Event::Removed { pad: 3, remaining: None }, true), Some(RawEvent::Disconnected { remaining: None }));
    }
}
