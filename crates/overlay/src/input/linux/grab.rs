//! A controller's grab, and the Guide release the other programs that read
//! it are owed.

use std::io;

use super::queue::{guide_change, key_report};
use super::Pad;

impl Pad {
    /// Reads what the node has queued.
    pub(super) fn fill(&mut self) -> io::Result<()> {
        loop {
            let read = self.queue.unread.len();
            match self.dev.fetch_events() {
                Ok(events) => self.queue.unread.extend(events),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(()),
                Err(e) => return Err(e),
            }
            if self.queue.unread.len() == read {
                return Ok(());
            }
        }
    }

    /// Grabs the controller: its events come to this thread alone from then
    /// on, the release of a Guide that is down included
    /// ([`Pad::pass_release`]).
    pub(super) fn hold(&mut self) -> io::Result<()> {
        if self.dev.is_grabbed() {
            return Ok(());
        }
        // A release queued and not read yet is one the others got too.
        let _ = self.fill();
        let down = self.queue.guide_down();
        let res = self.dev.grab();
        if res.is_ok() {
            self.owed = down;
        }
        res
    }

    /// The next event to handle.
    pub(super) fn next(&mut self) -> Option<evdev::InputEvent> {
        let ev = self.queue.next()?;
        if self.owed.is_some_and(|code| guide_change(&ev) == Some((code, false))) {
            self.pass_release();
        }
        Some(ev)
    }

    /// Guide came up while only this thread listened, and the other programs
    /// that read the controller (the game, a recorder's shortcuts) saw it go
    /// down: they would take it for held from then on, and their Guide chords
    /// would start on one button. A key that is up cannot be released again,
    /// so a press is written to the node, which only this thread gets, and
    /// with the grab off a release, which every reader gets. [`super::read_pad`]
    /// takes the grab again where the core still wants it.
    ///
    /// A press of Guide while this runs (milliseconds) is lost whole, for
    /// every reader: nothing stays held.
    fn pass_release(&mut self) {
        let Some(code) = self.owed else { return };
        let _ = self.fill();
        // Down again already: at that one's release.
        if self.queue.guide_down().is_some() {
            return;
        }
        self.owed = None;
        let read = self.queue.unread.len();
        // A node open for reading only takes no writes.
        if !self.dev.is_grabbed() || self.dev.send_events(&key_report(code, true)).is_err() {
            return;
        }
        let _ = self.dev.ungrab();
        self.let_go = true;
        let _ = self.dev.send_events(&key_report(code, false));
        let _ = self.fill();
        self.queue.take_written(read, code, true);
        self.queue.take_written(read, code, false);
    }

    /// Lets the other programs have the controller again. A Guide still down
    /// sends them its release itself.
    pub(super) fn release(&mut self) -> io::Result<()> {
        self.pass_release();
        (self.owed, self.let_go) = (None, false);
        self.dev.ungrab()
    }
}
