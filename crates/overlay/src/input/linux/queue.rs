//! A controller's events between its node and the core, and what they tell
//! of its Guide key.

use std::collections::VecDeque;

use evdev::{EventType, InputEvent};

/// `BTN_MODE`, and `KEY_HOMEPAGE` (what some controllers report for Guide).
pub(super) const GUIDE_CODES: [u16; 2] = [0x13c, 172];
pub(super) const SYN_DROPPED: u16 = 0x03;

/// Key `code` going down or up, as it is written to a node: nothing reads a
/// key before the report that ends it.
pub(super) fn key_report(code: u16, down: bool) -> [InputEvent; 2] {
    [InputEvent::new(EventType::KEY.0, code, down as i32), InputEvent::new(EventType::SYNCHRONIZATION.0, 0, 0)]
}

/// The Guide key and whether it went down, when `ev` is one going down or up
/// (not the autorepeat of a held key).
pub(super) fn guide_change(ev: &InputEvent) -> Option<(u16, bool)> {
    let is_guide = ev.event_type() == EventType::KEY && GUIDE_CODES.contains(&ev.code());
    (is_guide && matches!(ev.value(), 0 | 1)).then(|| (ev.code(), ev.value() == 1))
}

#[derive(Default)]
pub(super) struct Queue {
    /// Read from the node and not handled yet, oldest first.
    pub unread: VecDeque<InputEvent>,
    /// The Guide key that is down, as the events handled so far tell.
    guide: Option<u16>,
}

impl Queue {
    /// The next event to handle.
    pub fn next(&mut self) -> Option<InputEvent> {
        let ev = self.unread.pop_front()?;
        if let Some((code, down)) = guide_change(&ev) {
            self.guide = down.then_some(code);
        } else if ev.event_type() == EventType::SYNCHRONIZATION && ev.code() == SYN_DROPPED {
            // Its release may be among what the kernel dropped.
            self.guide = None;
        }
        Some(ev)
    }

    /// The Guide key that is down once everything read is handled: what
    /// every program that reads the node has seen.
    pub fn guide_down(&self) -> Option<u16> {
        self.unread.iter().rev().find_map(guide_change).map_or(self.guide, |(code, down)| down.then_some(code))
    }

    /// What the kernel says of the Guide key, after a read of its state
    /// (which empties the node's queue of key events).
    pub fn set_guide(&mut self, down: Option<u16>) {
        self.guide = down;
    }

    /// Takes out the first event of key `code` going down or up among those
    /// read after the first `skip`: one this thread wrote itself.
    pub fn take_written(&mut self, skip: usize, code: u16, down: bool) {
        let at = self.unread.iter().skip(skip).position(|ev| guide_change(ev) == Some((code, down)));
        if let Some(at) = at {
            self.unread.remove(skip + at);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MODE: u16 = 0x13c;

    fn key(code: u16, value: i32) -> InputEvent {
        InputEvent::new(EventType::KEY.0, code, value)
    }

    #[test]
    fn guide_is_down_until_its_release_is_read() {
        let mut q = Queue::default();
        q.unread.extend([key(0x130, 1), key(MODE, 1), key(MODE, 2)]);
        assert_eq!(q.guide_down(), Some(MODE), "known before the events are handled");
        while q.next().is_some() {}
        assert_eq!(q.guide_down(), Some(MODE), "a button and the autorepeat change nothing");
        q.unread.push_back(key(MODE, 0));
        assert_eq!(q.guide_down(), None, "the release is read: the others saw it too");
        q.unread.push_back(key(172, 1));
        assert_eq!(q.guide_down(), Some(172));
        q.unread.push_back(InputEvent::new(EventType::SYNCHRONIZATION.0, SYN_DROPPED, 0));
        while q.next().is_some() {}
        assert_eq!(q.guide_down(), None, "its release may have been dropped");
    }

    #[test]
    fn written_events_are_taken_out_and_the_player_s_stay() {
        let mut q = Queue::default();
        q.unread.extend([key(MODE, 1), key(0x130, 1)]);
        let read = q.unread.len();
        q.unread.extend([key(MODE, 0), key(0x130, 0), key(MODE, 1)]);
        q.take_written(read, MODE, false);
        q.take_written(read, MODE, true);
        q.take_written(read, MODE, true);
        let left: Vec<(u16, i32)> = q.unread.iter().map(|ev| (ev.code(), ev.value())).collect();
        assert_eq!(left, [(MODE, 1), (0x130, 1), (0x130, 0)]);
        assert_eq!(q.guide_down(), Some(MODE));
    }
}
