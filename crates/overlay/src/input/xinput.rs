//! Pure XInput logic, built for tests on every OS: snapshot conversion, the
//! buttons that stand for Guide ([`trigger`]), read-error tolerance and the
//! poll interval.

use std::time::{Duration, Instant};

use super::core::Core;
use super::{Button, PadCombo, PadKey, PadOpen};

/// How often a connected controller is read.
pub(super) const POLL: Duration = Duration::from_millis(8);
/// The second half of a two-button trigger (Back + Start, L3 + R3) must go
/// down this soon after the first for Guide; otherwise both are plain
/// presses (a game's map held with Back, a sprint held with L3).
const CHORD_WINDOW: Duration = Duration::from_millis(300);
const READ_FAILURES: u32 = 3;

const START: u32 = 0x0010;
const BACK: u32 = 0x0020;
const L3: u32 = 0x0040;
const R3: u32 = 0x0080;
/// Only `XInputGetStateEx` reports it (`heronite_platform::gamepad::state`).
const GUIDE: u32 = 0x0400;
const LT: u32 = 1 << 16;
const RT: u32 = 1 << 17;
const TRIGGER_THRESHOLD: u8 = 30;
const STICK_DEADZONE: i32 = 7849;

const BUTTONS: [(u32, Button); 12] = [
    (0x1000, Button::A),
    (0x2000, Button::B),
    (0x4000, Button::X),
    (0x8000, Button::Y),
    (0x0100, Button::LB),
    (0x0200, Button::RB),
    (0x0001, Button::Up),
    (0x0002, Button::Down),
    (0x0004, Button::Left),
    (0x0008, Button::Right),
    (LT, Button::LT),
    (RT, Button::RT),
];

const MENU_BUTTONS: [(u32, Button); 2] = [(START, Button::Start), (BACK, Button::Select)];

/// Every button the core hears, with its bit.
fn mapped() -> impl Iterator<Item = (u32, Button)> {
    BUTTONS.into_iter().chain(MENU_BUTTONS)
}

/// The bit of `button` (`0`: none).
#[cfg(windows)]
pub(super) fn bit_of(button: Button) -> u32 {
    mapped().find(|(_, b)| *b == button).map_or(0, |(bit, _)| bit)
}

/// The buttons that stand for Guide: all of them down together. `combo` is
/// [`PadOpen::Custom`]'s.
pub(super) fn trigger(open: PadOpen, combo: PadCombo) -> u32 {
    match open {
        PadOpen::Guide | PadOpen::GuideTwice => GUIDE,
        PadOpen::BackStart => START | BACK,
        PadOpen::Sticks => L3 | R3,
        PadOpen::Custom => combo.keys().fold(0, |mask, key| mask | key_bit(key)),
    }
}

fn key_bit(key: PadKey) -> u32 {
    match key {
        PadKey::LB => 0x0100,
        PadKey::RB => 0x0200,
        PadKey::LT => LT,
        PadKey::RT => RT,
        PadKey::Back => BACK,
        PadKey::Start => START,
        PadKey::L3 => L3,
        PadKey::R3 => R3,
        PadKey::Guide => GUIDE,
        PadKey::Left => 0x0004,
        PadKey::Right => 0x0008,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Snapshot {
    pub buttons: u16,
    pub left_trigger: u8,
    pub right_trigger: u8,
    pub left_x: i16,
    pub left_y: i16,
    pub right_x: i16,
}

#[cfg(windows)]
impl From<heronite_platform::gamepad::State> for Snapshot {
    fn from(state: heronite_platform::gamepad::State) -> Self {
        Self {
            buttons: state.buttons,
            left_trigger: state.left_trigger,
            right_trigger: state.right_trigger,
            left_x: state.left_x,
            left_y: state.left_y,
            right_x: state.right_x,
        }
    }
}

#[derive(Debug, PartialEq)]
pub(super) enum Change {
    Button(Button, bool),
    Stick(f32, f32),
    RightStick(f32),
}

#[derive(Clone, Copy, Default)]
enum Combo {
    #[default]
    Idle,
    Pending(u32, Instant),
    Plain(u32),
    Guide,
    /// The remaining half must be released before another gesture starts.
    Releasing,
}

pub(super) struct Adapter {
    state: Snapshot,
    /// [`trigger`].
    combo_mask: u32,
    down: u32,
    ignored: u32,
    combo: Combo,
    stick_ready: bool,
}

impl Adapter {
    /// Already-held controls must be released after connecting or resetting.
    pub fn new(state: Snapshot, combo_mask: u32) -> Self {
        let held = buttons(state);
        Self {
            state,
            combo_mask,
            down: 0,
            ignored: held,
            combo: if held & combo_mask == 0 { Combo::Idle } else { Combo::Releasing },
            stick_ready: neutral(state),
        }
    }

    /// An in-progress Guide chord survives, so its release still reaches the core.
    pub fn reset(&mut self) {
        let guide = matches!(self.combo, Combo::Guide);
        *self = Self::new(self.state, self.combo_mask);
        if guide {
            self.combo = Combo::Guide;
            self.ignored &= !self.combo_mask;
        }
    }

    /// Another trigger: what is held now must be released first.
    pub fn set_trigger(&mut self, combo_mask: u32) {
        if combo_mask != self.combo_mask {
            *self = Self::new(self.state, combo_mask);
        }
    }

    pub fn update(&mut self, state: Snapshot, now: Instant) -> Vec<Change> {
        let physical = buttons(state);
        self.ignored &= physical;
        let down = physical & !self.ignored;
        let mut out = Vec::new();
        let mask = self.combo_mask;
        let combo = down & mask;
        let mut release_guide = false;
        let in_time = |since: Instant| now.saturating_duration_since(since) <= CHORD_WINDOW;
        match self.combo {
            Combo::Idle if combo == mask => {
                self.combo = Combo::Guide;
                out.push(Change::Button(Button::Guide, true));
            }
            Combo::Pending(_, since) if combo == mask && in_time(since) => {
                self.combo = Combo::Guide;
                out.push(Change::Button(Button::Guide, true));
            }
            Combo::Idle | Combo::Pending(..) | Combo::Plain(_) => {
                let held = match self.combo {
                    Combo::Pending(held, _) | Combo::Plain(held) => held,
                    _ => 0,
                };
                // A part let go before the rest came: a plain press after all.
                for (bit, button) in mapped() {
                    if held & !combo & bit != 0 {
                        out.push(Change::Button(button, true));
                        out.push(Change::Button(button, false));
                    }
                }
                self.combo = match self.combo {
                    _ if combo == 0 => Combo::Idle,
                    // The same half is still held: its window started when it went down.
                    Combo::Pending(held, since) if combo == held => Combo::Pending(held, since),
                    Combo::Idle | Combo::Pending(..) if combo != mask => Combo::Pending(combo, now),
                    _ => Combo::Plain(combo),
                };
            }
            Combo::Guide if combo != mask => {
                release_guide = true;
                self.combo = Combo::Releasing;
            }
            Combo::Guide | Combo::Releasing => {}
        }
        // Use the physical buttons here: reconnecting with either held must not
        // turn the other half into a fresh Start/Back tap.
        if matches!(self.combo, Combo::Releasing) && physical & mask == 0 {
            self.combo = Combo::Idle;
        }
        // The trigger's own buttons reach the core only as the taps above.
        for (bit, button) in mapped().filter(|(bit, _)| bit & mask == 0) {
            if (self.down ^ down) & bit != 0 {
                out.push(Change::Button(button, down & bit != 0));
            }
        }
        if !self.stick_ready {
            self.stick_ready = neutral(state);
        } else if (state.left_x, state.left_y) != (self.state.left_x, self.state.left_y) {
            out.push(Change::Stick(normalize(state.left_x), normalize(state.left_y)));
        }
        if state.right_x != self.state.right_x {
            out.push(Change::RightStick(normalize(state.right_x)));
        }
        // Other controls in this snapshot still belong to the chord.
        if release_guide {
            out.push(Change::Button(Button::Guide, false));
        }
        self.state = state;
        self.down = down;
        out
    }
}

fn buttons(state: Snapshot) -> u32 {
    u32::from(state.buttons)
        | if state.left_trigger > TRIGGER_THRESHOLD { LT } else { 0 }
        | if state.right_trigger > TRIGGER_THRESHOLD { RT } else { 0 }
}

fn neutral(state: Snapshot) -> bool {
    i32::from(state.left_x).abs() <= STICK_DEADZONE && i32::from(state.left_y).abs() <= STICK_DEADZONE
}

fn normalize(value: i16) -> f32 {
    f32::from(value) / if value < 0 { 32768. } else { 32767. }
}

pub(super) fn ui_toggled<'a>(core: &mut Core, open: bool, pads: impl IntoIterator<Item = &'a mut Adapter>) {
    if core.is_open() == open {
        return;
    }
    if open {
        core.open();
    } else {
        core.close();
    }
    core.reset_input();
    for pad in pads {
        pad.reset();
    }
}

#[derive(Default)]
pub(super) struct Failures {
    count: u32,
    last: Option<String>,
}

impl Failures {
    /// Records an error; `true` when it is new and should be logged.
    pub fn record(&mut self, message: String) -> bool {
        self.count = self.count.saturating_add(1);
        if self.last.as_ref() == Some(&message) {
            return false;
        }
        self.last = Some(message);
        true
    }

    /// Whether a connected controller now counts as gone.
    pub fn disconnects(&self) -> bool {
        self.count >= READ_FAILURES
    }

    /// A successful read; `true` if the slot was failing.
    pub fn clear(&mut self) -> bool {
        let failing = self.count > 0;
        *self = Self::default();
        failing
    }
}

pub(super) fn poll_wait(connected: bool, repeat: Option<Duration>, next_scan: &[Instant], now: Instant) -> Duration {
    if connected || repeat.is_some() {
        repeat.unwrap_or(POLL).min(POLL)
    } else {
        next_scan.iter().map(|at| at.saturating_duration_since(now)).min().expect("XInput has controller slots")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{Event, Options};

    const ALL: Options = Options {
        open: PadOpen::BackStart,
        combo: PadCombo::EMPTY,
        screenshot: true,
        screenshot_button: Button::RB,
        volume: true,
        moment: true,
        replay: true,
        console_hold: false,
    };
    const BACK_START: u32 = START | BACK;

    fn snapshot(buttons: u32) -> Snapshot {
        Snapshot { buttons: buttons as u16, ..Snapshot::default() }
    }

    fn feed(adapter: &mut Adapter, core: &mut Core, state: Snapshot, now: Instant) -> Vec<Event> {
        adapter
            .update(state, now)
            .into_iter()
            .flat_map(|change| match change {
                Change::Button(button, down) => core.button(0, button, down, now).events,
                Change::Stick(x, y) => core.stick(0, x, y, now).events,
                Change::RightStick(x) => core.right_stick(0, x).events,
            })
            .collect()
    }

    #[test]
    fn combo_opens_and_closes_once_without_start_or_back_navigation() {
        for first in [START, BACK] {
            let now = Instant::now();
            let mut adapter = Adapter::new(Snapshot::default(), BACK_START);
            let mut core = Core::new(ALL);
            for expected in [Event::Open, Event::Close] {
                assert!(feed(&mut adapter, &mut core, snapshot(first), now).is_empty());
                assert!(feed(&mut adapter, &mut core, snapshot(BACK_START), now).is_empty());
                assert!(feed(&mut adapter, &mut core, snapshot(BACK_START), now).is_empty());
                assert_eq!(feed(&mut adapter, &mut core, snapshot(first), now), vec![expected]);
                assert!(
                    feed(&mut adapter, &mut core, snapshot(BACK_START), now).is_empty(),
                    "re-pressing while the other half is held is not a new gesture"
                );
                assert!(feed(&mut adapter, &mut core, snapshot(0), now).is_empty());
            }
        }
    }

    #[test]
    fn simultaneous_combo_release_has_no_phantom_navigation() {
        let now = Instant::now();
        let mut adapter = Adapter::new(Snapshot::default(), BACK_START);
        let mut core = Core::new(ALL);
        for expected in [Event::Open, Event::Close] {
            assert!(feed(&mut adapter, &mut core, snapshot(BACK_START), now).is_empty());
            assert_eq!(feed(&mut adapter, &mut core, snapshot(0), now), vec![expected]);
            assert!(feed(&mut adapter, &mut core, snapshot(0), now).is_empty());
        }
    }

    #[test]
    fn chords_are_not_navigation_and_do_not_toggle() {
        let now = Instant::now();
        for (button, expected) in [
            (0x0200, Event::Screenshot),
            (0x0001, Event::Volume(1)),
            (0x0002, Event::Volume(-1)),
            (0x8000, Event::Moment),
            (0x4000, Event::Replay),
        ] {
            let mut adapter = Adapter::new(Snapshot::default(), BACK_START);
            let mut core = Core::new(ALL);
            assert_eq!(feed(&mut adapter, &mut core, snapshot(BACK_START | button), now), vec![expected]);
            assert!(feed(&mut adapter, &mut core, snapshot(0), now).is_empty());
            assert!(!core.is_open());
        }
    }

    #[test]
    fn navigation_repeats_until_release() {
        let now = Instant::now();
        let mut adapter = Adapter::new(Snapshot::default(), BACK_START);
        let mut core = Core::new(ALL);
        core.open();
        assert_eq!(feed(&mut adapter, &mut core, snapshot(0x0002), now), vec![Event::Press(Button::Down)]);
        assert_eq!(core.tick(now + Duration::from_secs(1)), Some(Event::Press(Button::Down)));
        assert!(feed(&mut adapter, &mut core, snapshot(0), now).is_empty());
        assert_eq!(core.tick(now + Duration::from_secs(2)), None);
        assert_eq!(
            feed(&mut adapter, &mut core, Snapshot { left_x: i16::MAX, ..Snapshot::default() }, now),
            vec![Event::Press(Button::Right)]
        );
        assert_eq!(core.tick(now + Duration::from_secs(3)), Some(Event::Press(Button::Right)));
        feed(&mut adapter, &mut core, Snapshot::default(), now);
        assert_eq!(core.tick(now + Duration::from_secs(4)), None);
    }

    #[test]
    fn disconnect_and_reconnect_do_not_complete_old_gestures() {
        let now = Instant::now();
        let mut adapter = Adapter::new(Snapshot::default(), BACK_START);
        let mut core = Core::new(ALL);
        feed(&mut adapter, &mut core, snapshot(BACK_START), now);
        assert!(core.removed(0, 0).events.is_empty());
        let held = Snapshot { buttons: BACK_START as u16, left_x: i16::MAX, left_trigger: 255, ..Snapshot::default() };
        let mut adapter = Adapter::new(held, BACK_START);
        assert!(feed(&mut adapter, &mut core, held, now).is_empty());
        assert!(feed(&mut adapter, &mut core, Snapshot::default(), now).is_empty());
        feed(&mut adapter, &mut core, snapshot(BACK_START), now);
        assert_eq!(feed(&mut adapter, &mut core, snapshot(0), now), vec![Event::Open]);
        assert_eq!(core.removed(0, 0).events, vec![Event::Close]);
        assert_eq!(core.tick(now + Duration::from_secs(5)), None);
    }

    #[test]
    fn sticks_stand_for_guide_and_back_start_are_plain_buttons() {
        let now = Instant::now();
        let mut adapter = Adapter::new(Snapshot::default(), trigger(PadOpen::Sticks, PadCombo::default()));
        let mut core = Core::new(Options { open: PadOpen::Sticks, ..ALL });
        assert!(feed(&mut adapter, &mut core, snapshot(BACK_START), now).is_empty(), "Back + Start open nothing");
        feed(&mut adapter, &mut core, snapshot(0), now);
        assert!(!core.is_open());
        for (first, expected) in [(L3, Event::Open), (R3, Event::Close)] {
            assert!(feed(&mut adapter, &mut core, snapshot(first), now).is_empty());
            assert!(feed(&mut adapter, &mut core, snapshot(L3 | R3), now).is_empty());
            assert_eq!(feed(&mut adapter, &mut core, snapshot(0), now), vec![expected]);
        }
        assert!(!core.is_open(), "opened, then closed");
        assert_eq!(feed(&mut adapter, &mut core, snapshot(L3 | R3 | 0x8000), now), vec![Event::Moment], "held with Y");
        feed(&mut adapter, &mut core, snapshot(0), now);
        assert!(!core.is_open(), "a chord does not open it");
        core.open();
        assert_eq!(feed(&mut adapter, &mut core, snapshot(START), now), vec![Event::Press(Button::Start)], "at once, not on release");
        assert_eq!(feed(&mut adapter, &mut core, snapshot(START | BACK), now), vec![Event::Press(Button::Select)]);
    }

    #[test]
    fn a_stick_held_for_long_is_no_trigger() {
        let t0 = Instant::now();
        let mut adapter = Adapter::new(Snapshot::default(), trigger(PadOpen::Sticks, PadCombo::default()));
        let mut core = Core::new(Options { open: PadOpen::Sticks, ..ALL });
        feed(&mut adapter, &mut core, snapshot(L3), t0);
        let late = t0 + CHORD_WINDOW * 2;
        assert!(feed(&mut adapter, &mut core, snapshot(L3), late).is_empty());
        feed(&mut adapter, &mut core, snapshot(L3 | R3), late);
        assert!(feed(&mut adapter, &mut core, snapshot(0), late).is_empty(), "sprinting, then R3: not the overlay");
        assert!(!core.is_open());
    }

    #[test]
    fn the_guide_button_stands_for_itself_and_twice_needs_two_taps() {
        let now = Instant::now();
        for (open, taps) in [(PadOpen::Guide, 1), (PadOpen::GuideTwice, 2)] {
            let mut adapter = Adapter::new(Snapshot::default(), trigger(open, PadCombo::default()));
            let mut core = Core::new(Options { open, ..ALL });
            let mut events = Vec::new();
            for _ in 0..taps {
                events.extend(feed(&mut adapter, &mut core, snapshot(GUIDE), now));
                events.extend(feed(&mut adapter, &mut core, snapshot(0), now));
            }
            assert_eq!(events, vec![Event::Open], "{open:?}");
            assert_eq!(
                feed(&mut adapter, &mut core, snapshot(BACK_START), now),
                vec![Event::Press(Button::Start), Event::Press(Button::Select)],
                "Back + Start reach the panel as themselves"
            );
            assert!(feed(&mut adapter, &mut core, snapshot(0), now).is_empty(), "and close nothing");
            assert!(core.is_open());
        }
    }

    #[test]
    fn a_new_trigger_waits_for_held_buttons() {
        let now = Instant::now();
        let mut adapter = Adapter::new(Snapshot::default(), BACK_START);
        let mut core = Core::new(Options { open: PadOpen::Sticks, ..ALL });
        feed(&mut adapter, &mut core, snapshot(L3 | R3), now);
        adapter.set_trigger(trigger(PadOpen::Sticks, PadCombo::default()));
        assert!(feed(&mut adapter, &mut core, snapshot(L3 | R3), now).is_empty(), "held before the change");
        assert!(feed(&mut adapter, &mut core, snapshot(0), now).is_empty());
        feed(&mut adapter, &mut core, snapshot(L3 | R3), now);
        assert_eq!(feed(&mut adapter, &mut core, snapshot(0), now), vec![Event::Open]);
    }

    #[test]
    fn a_custom_combination_opens_and_its_buttons_are_taps_when_it_does_not() {
        const LB: u32 = 0x0100;
        let now = Instant::now();
        let combo = PadCombo::EMPTY.with(PadKey::LB).with(PadKey::Back).with(PadKey::RT);
        let mask = trigger(PadOpen::Custom, combo);
        assert_eq!(mask, LB | BACK | RT);
        let mut adapter = Adapter::new(Snapshot::default(), mask);
        let mut core = Core::new(Options { open: PadOpen::Custom, combo, ..ALL });
        let rt = |buttons: u32| Snapshot { buttons: buttons as u16, right_trigger: 255, ..Snapshot::default() };
        assert!(feed(&mut adapter, &mut core, snapshot(LB), now).is_empty());
        assert!(feed(&mut adapter, &mut core, snapshot(LB | BACK), now).is_empty(), "two of three: not yet");
        assert!(feed(&mut adapter, &mut core, rt(LB | BACK), now).is_empty());
        assert_eq!(feed(&mut adapter, &mut core, snapshot(0), now), vec![Event::Open]);
        // Open: LB alone switches the tab once let go, as the start of the
        // combination it might have been.
        assert!(feed(&mut adapter, &mut core, snapshot(LB), now).is_empty());
        assert_eq!(feed(&mut adapter, &mut core, snapshot(0), now), vec![Event::Press(Button::LB)]);
        assert_eq!(feed(&mut adapter, &mut core, snapshot(0x0200), now), vec![Event::Press(Button::RB)], "RB is not part of it");
    }

    const SLOTS: usize = 4;
    const RESCAN: Duration = Duration::from_secs(1);

    #[test]
    fn ui_toggle_without_a_state_change_keeps_input() {
        let now = Instant::now();
        let mut adapter = Adapter::new(Snapshot::default(), BACK_START);
        let mut core = Core::new(ALL);
        core.open();
        assert_eq!(feed(&mut adapter, &mut core, snapshot(0x0002), now), vec![Event::Press(Button::Down)]);
        ui_toggled(&mut core, true, [&mut adapter]);
        assert_eq!(core.tick(now + Duration::from_secs(1)), Some(Event::Press(Button::Down)));
        ui_toggled(&mut core, false, [&mut adapter]);
        assert!(!core.is_open());
        assert_eq!(core.tick(now + Duration::from_secs(2)), None);
        ui_toggled(&mut core, false, [&mut adapter]);
        ui_toggled(&mut core, true, [&mut adapter]);
        assert!(core.is_open());
        assert!(feed(&mut adapter, &mut core, snapshot(0x0002), now).is_empty(), "held before the UI opened");
    }

    #[test]
    fn transient_read_errors_do_not_disconnect() {
        let mut failures = Failures::default();
        assert!(!failures.clear());
        assert!(failures.record("busy".into()));
        assert!(!failures.record("busy".into()), "the same error is logged once");
        assert!(!failures.disconnects());
        assert!(failures.clear(), "recovered");
        for attempt in 1..=READ_FAILURES {
            assert!(!failures.disconnects());
            assert_eq!(failures.record("timeout".into()), attempt == 1);
        }
        assert!(failures.disconnects());
        failures.clear();
        assert!(!failures.disconnects());
    }

    #[test]
    fn poll_wait_sleeps_until_the_earliest_scan_unless_input_is_live() {
        let now = Instant::now();
        let mut next_scan = [now + RESCAN; SLOTS];
        assert_eq!(poll_wait(false, None, &next_scan, now), RESCAN);
        assert_eq!(poll_wait(true, None, &next_scan, now), POLL);
        for connected in [false, true] {
            for repeat in [Duration::ZERO, Duration::from_millis(2), Duration::from_millis(100)] {
                assert_eq!(poll_wait(connected, Some(repeat), &next_scan, now), repeat.min(POLL));
            }
        }
        next_scan[1] = now + Duration::from_millis(400);
        assert_eq!(poll_wait(false, None, &next_scan, now), Duration::from_millis(400));
        next_scan[2] = now;
        assert_eq!(poll_wait(false, None, &next_scan, now), Duration::ZERO);
    }
}
