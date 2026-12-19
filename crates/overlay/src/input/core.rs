//! What the Guide button does, without devices: pure, so it is tested
//! without a controller.

use std::time::{Duration, Instant};

pub use heronite_data::overlay_prefs::{PadCombo, PadKey, PadOpen};

/// A controller button, after mapping the kernel codes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Button {
    A,
    B,
    X,
    Y,
    LB,
    RB,
    LT,
    RT,
    Start,
    Select,
    Up,
    Down,
    Left,
    Right,
    Guide,
    RightStickLeft,
    RightStickRight,
}

impl From<heronite_data::overlay_prefs::ChordButton> for Button {
    fn from(b: heronite_data::overlay_prefs::ChordButton) -> Self {
        use heronite_data::overlay_prefs::ChordButton as C;
        match b {
            C::RB => Button::RB,
            C::LB => Button::LB,
            C::A => Button::A,
            C::B => Button::B,
            C::X => Button::X,
            C::Y => Button::Y,
            C::Left => Button::Left,
            C::Right => Button::Right,
            C::Start => Button::Start,
            C::Select => Button::Select,
        }
    }
}

impl Button {
    fn is_direction(self) -> bool {
        matches!(self, Button::Up | Button::Down | Button::Left | Button::Right)
    }
}

/// How long Guide is held for console mode ([`Options::console_hold`]).
pub const CONSOLE_HOLD: Duration = Duration::from_millis(1000);

/// With [`PadOpen::GuideTwice`], the second tap of Guide ends this soon
/// after the first one.
pub const DOUBLE_TAP: Duration = Duration::from_millis(500);

/// What the overlay hears.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Open,
    Close,
    Screenshot,
    Volume(i8),
    Moment,
    Replay,
    Press(Button),
    Controllers(Vec<super::Controller>),
    ConsoleHolding(Instant),
    ConsoleCancelled,
    ConsoleMode,
}

/// Grab changes the thread applies (device ids are the thread's).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grab {
    Hold(usize),
    HoldAll,
    ReleaseAll,
}

/// Which shortcuts work without opening the overlay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    /// What stands for Guide (the platform reader makes it [`Button::Guide`])
    /// and whether it is tapped twice.
    pub open: PadOpen,
    /// [`PadOpen::Custom`]'s buttons.
    pub combo: PadCombo,
    pub screenshot: bool,
    pub screenshot_button: Button,
    pub volume: bool,
    pub moment: bool,
    pub replay: bool,
    pub console_hold: bool,
}

const REPEAT_AFTER: Duration = Duration::from_millis(380);
const REPEAT_EVERY: Duration = Duration::from_millis(85);
const STICK_ON: f32 = 0.55;
const STICK_OFF: f32 = 0.35;

#[derive(Default)]
pub(super) struct Output {
    pub events: Vec<Event>,
    pub grabs: Vec<Grab>,
}

pub(super) struct Core {
    pub opts: Options,
    open: bool,
    guide: Option<(usize, bool)>,
    held: Option<(usize, Button, Instant)>,
    stick: Option<(usize, Button)>,
    right_stick: Option<(usize, Button)>,
    console: Option<Instant>,
    /// When the first tap of a double tap ended ([`PadOpen::GuideTwice`]).
    tapped: Option<Instant>,
}

impl Core {
    pub fn new(opts: Options) -> Self {
        Self { opts, open: false, guide: None, held: None, stick: None, right_stick: None, console: None, tapped: None }
    }

    fn cancel_console(&mut self, out: &mut Output) {
        if self.console.take().is_some() {
            out.events.push(Event::ConsoleCancelled);
        }
    }

    #[cfg(any(windows, test))]
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Whether `dev` must stay grabbed (its Guide is down or the overlay is open).
    #[cfg(any(target_os = "linux", test))]
    pub fn holds(&self, dev: usize) -> bool {
        self.open || self.guide.is_some_and(|(d, _)| d == dev)
    }

    /// A button of controller `dev` went down (`true`) or up.
    pub fn button(&mut self, dev: usize, b: Button, down: bool, now: Instant) -> Output {
        let mut out = Output::default();
        if b == Button::Guide {
            self.guide_button(dev, down, now, &mut out);
            return out;
        }
        if down && self.guide.is_some() {
            // A chord, not console mode.
            self.cancel_console(&mut out);
        }
        if let Some((gdev, used)) = &mut self.guide {
            // A chord: Guide is held (on any controller).
            if down {
                *used = true;
                match b {
                    b if self.opts.screenshot && b == self.opts.screenshot_button => out.events.push(Event::Screenshot),
                    Button::Up if self.opts.volume => out.events.push(Event::Volume(1)),
                    Button::Down if self.opts.volume => out.events.push(Event::Volume(-1)),
                    Button::Y if self.opts.moment => out.events.push(Event::Moment),
                    Button::X if self.opts.replay => out.events.push(Event::Replay),
                    _ => {}
                }
                // A chord on another controller grabs it too, so the game
                // does not get the rest of it.
                if *gdev != dev && !self.open {
                    out.grabs.push(Grab::Hold(dev));
                }
            }
            return out;
        }
        if !self.open {
            return out;
        }
        if down {
            if b.is_direction() {
                self.held = Some((dev, b, now + REPEAT_AFTER));
            }
            out.events.push(Event::Press(b));
        } else if self.held.is_some_and(|(d, h, _)| d == dev && h == b) {
            self.held = None;
        }
        out
    }

    fn guide_button(&mut self, dev: usize, down: bool, now: Instant, out: &mut Output) {
        if down {
            if self.guide.is_none() {
                self.guide = Some((dev, false));
                self.held = None;
                // Even while open (where it is normally held already): a grab
                // that fails tells that another program owns the controller.
                out.grabs.push(Grab::Hold(dev));
                if self.opts.console_hold && !self.open {
                    self.console = Some(now);
                    out.events.push(Event::ConsoleHolding(now));
                }
            }
            return;
        }
        let Some((gdev, used)) = self.guide else { return };
        if gdev != dev {
            return;
        }
        self.guide = None;
        self.cancel_console(out);
        let tapped = self.tapped.take();
        if used {
            if !self.open {
                out.grabs.push(Grab::ReleaseAll);
            }
            return;
        }
        let second = tapped.is_some_and(|at| now.saturating_duration_since(at) <= DOUBLE_TAP);
        if self.open {
            // One tap closes it, even when two open it.
            self.set_closed(out);
        } else if self.opts.open == PadOpen::GuideTwice && !second {
            // The first tap: the game gets the controller back until the second.
            self.tapped = Some(now);
            out.grabs.push(Grab::ReleaseAll);
        } else {
            self.open = true;
            self.held = None;
            self.stick = None;
            self.right_stick = None;
            out.events.push(Event::Open);
            out.grabs.push(Grab::HoldAll);
        }
    }

    fn set_closed(&mut self, out: &mut Output) {
        self.open = false;
        self.held = None;
        self.stick = None;
        self.right_stick = None;
        out.events.push(Event::Close);
        if self.guide.is_none() {
            out.grabs.push(Grab::ReleaseAll);
        }
    }

    /// The overlay closed itself (B, an action): let the game have the
    /// controllers again. No [`Event::Close`]: the UI knows.
    pub fn close(&mut self) -> Output {
        let mut out = Output::default();
        if self.open {
            self.set_closed(&mut out);
            out.events.clear();
        }
        out
    }

    /// The UI opened the overlay by itself (the keyboard shortcut, a debug
    /// hook): hold the controllers.
    pub fn open(&mut self) -> Output {
        let mut out = Output::default();
        if !self.open {
            self.open = true;
            out.grabs.push(Grab::HoldAll);
        }
        out
    }

    /// The controller whose Guide is held, as far as the core knows.
    #[cfg(any(target_os = "linux", test))]
    pub fn guide_device(&self) -> Option<usize> {
        self.guide.map(|(d, _)| d)
    }

    #[cfg(any(target_os = "linux", test))]
    pub fn guide_held_on(&self, dev: usize) -> bool {
        self.guide_device() == Some(dev)
    }

    /// The kernel dropped events of `dev`: a held direction may have been
    /// released unseen, so it stops repeating.
    #[cfg(any(target_os = "linux", test))]
    pub fn dropped(&mut self, dev: usize) {
        if self.held.is_some_and(|(d, _, _)| d == dev) {
            self.held = None;
        }
        if self.stick.is_some_and(|(d, _)| d == dev) {
            self.stick = None;
        }
        if self.right_stick.is_some_and(|(d, _)| d == dev) {
            self.right_stick = None;
        }
    }

    /// The Guide release of `dev` will never come: another program grabbed
    /// the controller first (it gets the release, not us), or the kernel
    /// dropped events.
    #[cfg(any(target_os = "linux", test))]
    pub fn lost_guide(&mut self, dev: usize) -> Output {
        let mut out = Output::default();
        if self.guide_held_on(dev) {
            self.guide = None;
            self.cancel_console(&mut out);
            if !self.open {
                out.grabs.push(Grab::ReleaseAll);
            }
        }
        out
    }

    /// A controller went away.
    pub fn removed(&mut self, dev: usize, remaining: usize) -> Output {
        let mut out = Output::default();
        if self.guide.is_some_and(|(d, _)| d == dev) {
            self.guide = None;
            self.cancel_console(&mut out);
            // A chord may have grabbed other controllers: the game gets them back.
            if !self.open {
                out.grabs.push(Grab::ReleaseAll);
            }
        }
        if self.held.is_some_and(|(d, _, _)| d == dev) {
            self.held = None;
        }
        if self.stick.is_some_and(|(d, _)| d == dev) {
            self.stick = None;
        }
        if self.right_stick.is_some_and(|(d, _)| d == dev) {
            self.right_stick = None;
        }
        if self.open && remaining == 0 {
            self.set_closed(&mut out);
        }
        out
    }

    /// Cancel navigation when the UI changes modes.
    #[cfg(any(windows, test))]
    pub fn reset_input(&mut self) {
        if let Some((_, used)) = &mut self.guide {
            *used = true;
        }
        // The app moved on: it drops a console hold on its own.
        self.console = None;
        self.held = None;
        self.stick = None;
        self.right_stick = None;
    }

    /// The left stick of `dev` moved (`x`, `y` in -1..=1, `y` up).
    pub fn stick(&mut self, dev: usize, x: f32, y: f32, now: Instant) -> Output {
        let threshold = |wanted: Button| if self.stick == Some((dev, wanted)) { STICK_OFF } else { STICK_ON };
        let dir = if x.abs() > y.abs() {
            if x >= threshold(Button::Right) {
                Some(Button::Right)
            } else if x <= -threshold(Button::Left) {
                Some(Button::Left)
            } else {
                None
            }
        } else if y >= threshold(Button::Up) {
            Some(Button::Up)
        } else if y <= -threshold(Button::Down) {
            Some(Button::Down)
        } else {
            None
        };
        let own_stick = self.stick.filter(|(d, _)| *d == dev).map(|(_, b)| b);
        if dir == own_stick {
            return Output::default();
        }
        let old = std::mem::replace(&mut self.stick, dir.map(|b| (dev, b)));
        let mut out = Output::default();
        if let Some((old_dev, o)) = old {
            out = self.button(old_dev, o, false, now);
        }
        if let Some(d) = dir {
            let more = self.button(dev, d, true, now);
            out.events.extend(more.events);
            out.grabs.extend(more.grabs);
        }
        out
    }

    /// The right stick of `dev` moved (`x` in -1..=1): pushed ← or →, it is
    /// one press of [`Button::RightStickLeft`] / [`Button::RightStickRight`]
    /// while open (it does not repeat while held).
    pub fn right_stick(&mut self, dev: usize, x: f32) -> Output {
        let threshold = |wanted: Button| if self.right_stick == Some((dev, wanted)) { STICK_OFF } else { STICK_ON };
        let dir = if x >= threshold(Button::RightStickRight) {
            Some(Button::RightStickRight)
        } else if x <= -threshold(Button::RightStickLeft) {
            Some(Button::RightStickLeft)
        } else {
            None
        };
        if dir == self.right_stick.filter(|(d, _)| *d == dev).map(|(_, b)| b) {
            return Output::default();
        }
        self.right_stick = dir.map(|b| (dev, b));
        let mut out = Output::default();
        if let Some(b) = dir.filter(|_| self.open && self.guide.is_none()) {
            out.events.push(Event::Press(b));
        }
        out
    }

    /// How long the thread may sleep before [`Core::tick`] has a repeat.
    pub fn wait(&self, now: Instant) -> Option<Duration> {
        let repeat = self.held.map(|(_, _, at)| at.saturating_duration_since(now));
        let console = self.console.map(|since| (since + CONSOLE_HOLD).saturating_duration_since(now));
        match (repeat, console) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// The repeat due at `now`, or console mode once Guide was held long
    /// enough.
    pub fn tick(&mut self, now: Instant) -> Option<Event> {
        if let Some(since) = self.console {
            if now.saturating_duration_since(since) >= CONSOLE_HOLD {
                self.console = None;
                // Its release opens nothing.
                if let Some((_, used)) = &mut self.guide {
                    *used = true;
                }
                return Some(Event::ConsoleMode);
            }
        }
        let (dev, b, at) = self.held?;
        if now < at || !self.open {
            return None;
        }
        self.held = Some((dev, b, now + REPEAT_EVERY));
        Some(Event::Press(b))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Options = Options {
        open: PadOpen::Guide,
        combo: PadCombo::EMPTY,
        screenshot: true,
        screenshot_button: Button::RB,
        volume: true,
        moment: true,
        replay: true,
        console_hold: false,
    };

    fn press(core: &mut Core, dev: usize, b: Button) -> Output {
        let now = Instant::now();
        let mut out = core.button(dev, b, true, now);
        let up = core.button(dev, b, false, now);
        out.events.extend(up.events);
        out.grabs.extend(up.grabs);
        out
    }

    #[test]
    fn guide_tap_opens_and_closes() {
        let mut c = Core::new(ALL);
        let now = Instant::now();
        let down = c.button(0, Button::Guide, true, now);
        assert_eq!(down.grabs, vec![Grab::Hold(0)], "grabbed as soon as Guide is down");
        assert!(down.events.is_empty());
        let up = c.button(0, Button::Guide, false, now);
        assert_eq!(up.events, vec![Event::Open]);
        assert_eq!(up.grabs, vec![Grab::HoldAll]);
        assert!(c.is_open() && c.holds(3));

        let again = press(&mut c, 0, Button::Guide);
        assert_eq!(again.events, vec![Event::Close]);
        assert_eq!(again.grabs, vec![Grab::Hold(0), Grab::ReleaseAll], "Guide down asks for the grab even while open");
        assert!(!c.is_open() && !c.holds(0));
    }

    #[test]
    fn chords_do_not_open_the_overlay() {
        let mut c = Core::new(ALL);
        let now = Instant::now();
        c.button(0, Button::Guide, true, now);
        assert_eq!(c.button(0, Button::RB, true, now).events, vec![Event::Screenshot]);
        assert_eq!(c.button(0, Button::Up, true, now).events, vec![Event::Volume(1)]);
        assert_eq!(c.button(0, Button::Down, true, now).events, vec![Event::Volume(-1)]);
        let up = c.button(0, Button::Guide, false, now);
        assert!(up.events.is_empty(), "a chord never opens the overlay");
        assert_eq!(up.grabs, vec![Grab::ReleaseAll]);
        assert!(!c.is_open());
    }

    #[test]
    fn guide_y_marks_a_moment_unless_y_takes_the_screenshot() {
        let mut c = Core::new(ALL);
        let now = Instant::now();
        c.button(0, Button::Guide, true, now);
        assert_eq!(c.button(0, Button::Y, true, now).events, vec![Event::Moment]);
        assert!(c.button(0, Button::Guide, false, now).events.is_empty());

        let mut c = Core::new(Options { screenshot_button: Button::Y, ..ALL });
        c.button(0, Button::Guide, true, now);
        assert_eq!(c.button(0, Button::Y, true, now).events, vec![Event::Screenshot]);
    }

    #[test]
    fn held_directions_repeat() {
        let mut c = Core::new(ALL);
        let t0 = Instant::now();
        c.open();
        assert_eq!(c.button(0, Button::Down, true, t0).events, vec![Event::Press(Button::Down)]);
        assert_eq!(c.tick(t0 + Duration::from_millis(100)), None);
        assert_eq!(c.tick(t0 + REPEAT_AFTER), Some(Event::Press(Button::Down)));
        c.button(0, Button::Down, false, t0);
        assert_eq!(c.tick(t0 + Duration::from_secs(5)), None);
    }

    #[test]
    fn stick_moves_with_hysteresis() {
        let mut c = Core::new(ALL);
        let now = Instant::now();
        c.open();
        assert_eq!(c.stick(0, 0., 0.6, now).events, vec![Event::Press(Button::Up)]);
        assert!(c.stick(0, 0., 0.4, now).events.is_empty(), "still past the release threshold");
        assert!(c.stick(0, 0., 0.1, now).events.is_empty());
        assert_eq!(c.stick(0, -0.9, 0., now).events, vec![Event::Press(Button::Left)]);
    }

    #[test]
    fn a_lost_guide_release_does_not_leave_chords_behind() {
        let mut c = Core::new(ALL);
        let now = Instant::now();
        c.button(0, Button::Guide, true, now);
        assert!(c.guide_held_on(0) && !c.guide_held_on(1));
        assert!(c.lost_guide(1).grabs.is_empty(), "another controller's Guide is not this one");
        let out = c.lost_guide(0);
        assert!(out.events.is_empty(), "never opens the overlay");
        assert_eq!(out.grabs, vec![Grab::ReleaseAll]);
        assert!(!c.holds(0));
        assert!(press(&mut c, 0, Button::RB).events.is_empty(), "RB alone is the game's again");
        assert!(press(&mut c, 0, Button::X).events.is_empty(), "X alone is the game's again");
        assert!(c.button(0, Button::Guide, false, now).events.is_empty(), "the late release does nothing");
        assert!(!c.is_open());
    }

    #[test]
    fn disconnected_controller_does_not_leave_repeats_on_other_pads() {
        let mut c = Core::new(ALL);
        let now = Instant::now();
        c.open();
        c.stick(0, 0., 1., now);
        assert!(c.removed(0, 1).events.is_empty());
        assert!(c.is_open());
        assert_eq!(c.tick(now + REPEAT_AFTER), None);
        assert_eq!(c.stick(1, 0., 1., now).events, vec![Event::Press(Button::Up)]);
        assert!(c.stick(0, 0., 0., now).events.is_empty());
        assert_eq!(c.tick(now + REPEAT_AFTER), Some(Event::Press(Button::Up)));
    }

    const CONSOLE: Options = Options { console_hold: true, ..ALL };

    #[test]
    fn guide_held_alone_is_console_mode_and_opens_nothing() {
        let mut c = Core::new(CONSOLE);
        let t0 = Instant::now();
        let down = c.button(0, Button::Guide, true, t0);
        assert_eq!(down.events, vec![Event::ConsoleHolding(t0)]);
        assert_eq!(down.grabs, vec![Grab::Hold(0)], "grabbed as always");
        assert_eq!(c.wait(t0), Some(CONSOLE_HOLD));
        assert_eq!(c.tick(t0 + CONSOLE_HOLD / 2), None);
        assert_eq!(c.tick(t0 + CONSOLE_HOLD), Some(Event::ConsoleMode));
        assert_eq!(c.tick(t0 + CONSOLE_HOLD * 3), None, "once");
        let up = c.button(0, Button::Guide, false, t0 + CONSOLE_HOLD * 3);
        assert!(up.events.is_empty(), "no overlay after it: {:?}", up.events);
        assert_eq!(up.grabs, vec![Grab::ReleaseAll]);
    }

    #[test]
    fn a_lost_guide_cancels_console_mode() {
        let mut c = Core::new(CONSOLE);
        let t0 = Instant::now();
        c.button(3, Button::Guide, true, t0);
        assert_eq!(c.lost_guide(3).events, vec![Event::ConsoleCancelled]);
        assert_eq!(c.tick(t0 + CONSOLE_HOLD * 2), None);
        c.button(3, Button::Guide, true, t0);
        assert_eq!(c.removed(3, 0).events, vec![Event::ConsoleCancelled]);
        assert_eq!(c.tick(t0 + CONSOLE_HOLD * 2), None);
    }

    const TWICE: Options = Options { open: PadOpen::GuideTwice, ..ALL };

    fn tap(core: &mut Core, at: Instant) -> Output {
        let mut out = core.button(0, Button::Guide, true, at);
        let up = core.button(0, Button::Guide, false, at + Duration::from_millis(60));
        out.events.extend(up.events);
        out.grabs.extend(up.grabs);
        out
    }

    #[test]
    fn guide_twice_opens_on_the_second_tap_and_one_tap_closes() {
        let mut c = Core::new(TWICE);
        let t0 = Instant::now();
        let first = tap(&mut c, t0);
        assert!(first.events.is_empty(), "one tap opens nothing");
        assert_eq!(first.grabs, vec![Grab::Hold(0), Grab::ReleaseAll], "the game gets the controller back between the taps");
        assert!(!c.is_open() && !c.holds(0));
        let second = tap(&mut c, t0 + Duration::from_millis(250));
        assert_eq!(second.events, vec![Event::Open]);
        assert_eq!(second.grabs, vec![Grab::Hold(0), Grab::HoldAll]);
        let close = tap(&mut c, t0 + Duration::from_secs(5));
        assert_eq!(close.events, vec![Event::Close], "a single tap closes it");
        let after = tap(&mut c, t0 + Duration::from_secs(5) + Duration::from_millis(250));
        assert!(after.events.is_empty(), "the closing tap does not start a double tap");
    }

    #[test]
    fn guide_twice_needs_both_taps_soon_and_unused() {
        let mut c = Core::new(TWICE);
        let t0 = Instant::now();
        tap(&mut c, t0);
        assert!(tap(&mut c, t0 + DOUBLE_TAP * 2).events.is_empty(), "too late: a new first tap");
        assert_eq!(tap(&mut c, t0 + DOUBLE_TAP * 2 + Duration::from_millis(200)).events, vec![Event::Open]);
        c.close();

        let t1 = t0 + Duration::from_secs(10);
        tap(&mut c, t1);
        c.button(0, Button::Guide, true, t1 + Duration::from_millis(150));
        assert_eq!(c.button(0, Button::RB, true, t1 + Duration::from_millis(160)).events, vec![Event::Screenshot]);
        assert!(c.button(0, Button::Guide, false, t1 + Duration::from_millis(200)).events.is_empty(), "a chord is no second tap");
        assert!(tap(&mut c, t1 + Duration::from_millis(300)).events.is_empty(), "nor does it count as a first tap");
        assert!(!c.is_open());
    }

    #[test]
    fn guide_twice_keeps_console_mode_on_a_hold() {
        let mut c = Core::new(Options { console_hold: true, ..TWICE });
        let t0 = Instant::now();
        c.button(0, Button::Guide, true, t0);
        assert_eq!(c.tick(t0 + CONSOLE_HOLD), Some(Event::ConsoleMode));
        assert!(c.button(0, Button::Guide, false, t0 + CONSOLE_HOLD).events.is_empty());
    }

    #[test]
    fn dropped_events_stop_a_repeat() {
        let mut c = Core::new(ALL);
        let now = Instant::now();
        c.open();
        c.button(0, Button::Down, true, now);
        c.dropped(1);
        assert_eq!(c.tick(now + REPEAT_AFTER), Some(Event::Press(Button::Down)), "another controller's drop");
        c.dropped(0);
        assert_eq!(c.tick(now + Duration::from_secs(5)), None);
    }
}
