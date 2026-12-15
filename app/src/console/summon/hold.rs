use std::collections::HashSet;
use std::time::{Duration, Instant};

use heronite_data::console_theme::ConsoleButton;

use crate::console::input::PadButton;

/// How long the combination is held: as long as the overlay's Guide for console mode, so both feel the same.
pub const HOLD_FOR: Duration = heronite_overlay::input::CONSOLE_HOLD;

/// The buttons of a setting (none for `Off`).
pub fn combo(b: ConsoleButton) -> &'static [PadButton] {
    match b.resolved() {
        ConsoleButton::Guide => &[PadButton::Guide],
        ConsoleButton::BackStart => &[PadButton::Select, PadButton::Start],
        ConsoleButton::Bumpers => &[PadButton::LB, PadButton::RB],
        ConsoleButton::Off | ConsoleButton::Auto => &[],
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Every button of the combination is down, since then.
    Started(Instant),
    /// One came up before [`HOLD_FOR`].
    Cancelled,
    /// Held for [`HOLD_FOR`].
    Done,
}

#[derive(Default)]
pub struct Hold {
    combo: Vec<PadButton>,
    down: HashSet<PadButton>,
    since: Option<Instant>,
    /// Done already: nothing more until the combination is let go.
    fired: bool,
}

impl Hold {
    /// The combination to watch; a new one starts over.
    pub fn set_combo(&mut self, combo: &[PadButton]) {
        if self.combo != combo {
            self.combo = combo.to_vec();
            self.since = None;
            self.fired = false;
        }
    }

    pub fn button(&mut self, b: PadButton, down: bool, now: Instant) -> Option<Step> {
        if down {
            self.down.insert(b);
        } else {
            self.down.remove(&b);
        }
        let held = !self.combo.is_empty() && self.combo.iter().all(|c| self.down.contains(c));
        match (held, self.since) {
            (true, None) if !self.fired => {
                self.since = Some(now);
                Some(Step::Started(now))
            }
            (false, Some(_)) => {
                self.since = None;
                Some(Step::Cancelled)
            }
            (false, None) => {
                self.fired = false;
                None
            }
            _ => None,
        }
    }

    /// [`Step::Done`] once the combination has been held for [`HOLD_FOR`].
    pub fn tick(&mut self, now: Instant) -> Option<Step> {
        let since = self.since?;
        if now.saturating_duration_since(since) < HOLD_FOR {
            return None;
        }
        self.since = None;
        self.fired = true;
        Some(Step::Done)
    }

    /// When the combination went down, while it is held.
    pub fn since(&self) -> Option<Instant> {
        self.since
    }

    /// Forgets every button (a controller went away: its releases never come).
    pub fn clear(&mut self) {
        self.down.clear();
        self.since = None;
        self.fired = false;
    }
}
