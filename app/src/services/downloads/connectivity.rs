use std::time::{Duration, Instant};

/// How often the queue is looked at while it runs or waits for the network.
pub const TICK: Duration = Duration::from_secs(5);
/// How long the download must stand still before the connection is checked.
const STALL: Duration = Duration::from_secs(20);
/// After a pause, the queue resumes once a network has been up this long even when the probes keep failing (they may be blocked).
const RETRY: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Check {
    Nothing,
    Pause,
    /// Probe the internet; pause when it does not answer.
    PauseIfOffline,
    Resume,
    ResumeIfOnline,
}

#[derive(Debug, Default)]
pub struct OfflineWatch {
    /// The queue was paused here (not by the user).
    paused: bool,
    /// Last time the running download moved (or was first seen).
    moved_at: Option<Instant>,
    /// While paused: a network has been up since.
    up_since: Option<Instant>,
    probing: bool,
}

impl OfflineWatch {
    pub fn is_paused(&self) -> bool {
        self.paused
    }

    pub fn moved(&mut self, now: Instant) {
        self.moved_at = Some(now);
    }

    /// Nothing runs: the stall clock starts over with the next download.
    pub fn idle(&mut self) {
        self.moved_at = None;
    }

    /// The user paused, resumed or emptied the queue: it is theirs again.
    pub fn release(&mut self) {
        *self = Self { probing: self.probing, ..Self::default() };
    }

    pub fn did_pause(&mut self) {
        *self = Self { paused: true, probing: self.probing, ..Self::default() };
    }

    pub fn probe_started(&mut self) {
        self.probing = true;
    }

    pub fn probe_ended(&mut self) {
        self.probing = false;
    }

    /// Whether the running download has stood still long enough to suspect the connection.
    pub fn stalled(&self, now: Instant) -> bool {
        self.moved_at.is_some_and(|at| now.duration_since(at) >= STALL)
    }

    /// `running`: the queue is downloading. `network`: a default route exists.
    pub fn check(&mut self, running: bool, network: bool, now: Instant) -> Check {
        if self.paused {
            if !network {
                self.up_since = None;
                return Check::Nothing;
            }
            let up = *self.up_since.get_or_insert(now);
            if now.duration_since(up) >= RETRY {
                return Check::Resume;
            }
            return if self.probing { Check::Nothing } else { Check::ResumeIfOnline };
        }
        if !running {
            self.idle();
            return Check::Nothing;
        }
        self.moved_at.get_or_insert(now);
        if !self.stalled(now) {
            return Check::Nothing;
        }
        match (network, self.probing) {
            (false, _) => Check::Pause,
            (true, false) => Check::PauseIfOffline,
            (true, true) => Check::Nothing,
        }
    }
}

/// Whether any network is up: a default route through an interface that is up, IPv4 or IPv6.
pub fn has_network() -> bool {
    let v4 = std::fs::read_to_string("/proc/net/route");
    let v6 = std::fs::read_to_string("/proc/net/ipv6_route");
    if v4.is_err() && v6.is_err() {
        return true;
    }
    v4.is_ok_and(|t| ipv4_default(&t)) || v6.is_ok_and(|t| ipv6_default(&t))
}

const RTF_UP: u32 = 0x1;
const RTF_REJECT: u32 = 0x200;

fn usable(iface: &str, flags: &str) -> bool {
    let flags = u32::from_str_radix(flags, 16).unwrap_or(0);
    iface != "lo" && flags & RTF_UP != 0 && flags & RTF_REJECT == 0
}

/// `/proc/net/route`: `Iface Destination Gateway Flags .. Mask ..` (hex).
fn ipv4_default(table: &str) -> bool {
    table.lines().skip(1).any(|line| {
        let f: Vec<&str> = line.split_whitespace().collect();
        f.len() >= 8 && f[1] == "00000000" && f[7] == "00000000" && usable(f[0], f[3])
    })
}

/// `/proc/net/ipv6_route`: `dest dest_len src src_len next_hop metric refcnt use flags iface` (hex, no header).
fn ipv6_default(table: &str) -> bool {
    table.lines().any(|line| {
        let f: Vec<&str> = line.split_whitespace().collect();
        f.len() >= 10 && f[0].bytes().all(|b| b == b'0') && f[1] == "00" && usable(f[9], f[8])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(base: Instant, s: u64) -> Instant {
        base + Duration::from_secs(s)
    }

    #[test]
    fn a_stalled_download_pauses() {
        let t = Instant::now();
        let mut w = OfflineWatch::default();
        w.check(true, true, t);
        assert_eq!(w.check(true, false, at(t, 20)), Check::Pause, "no network at all");
        assert_eq!(w.check(true, true, at(t, 20)), Check::PauseIfOffline, "network up: ask the internet");
        w.probe_started();
        assert_eq!(w.check(true, true, at(t, 25)), Check::Nothing, "one probe at a time");
        w.probe_ended();
        assert_eq!(w.check(false, false, at(t, 30)), Check::Nothing);
        assert_eq!(w.check(true, false, at(t, 31)), Check::Nothing);
    }

    #[test]
    fn resumes_when_the_network_is_back() {
        let t = Instant::now();
        let mut w = OfflineWatch::default();
        w.did_pause();
        assert!(w.is_paused());
        assert_eq!(w.check(false, false, at(t, 5)), Check::Nothing);
        assert_eq!(w.check(false, true, at(t, 10)), Check::ResumeIfOnline);
        assert_eq!(w.check(false, true, at(t, 129)), Check::ResumeIfOnline);
        assert_eq!(w.check(false, true, at(t, 130)), Check::Resume);
        assert_eq!(w.check(false, false, at(t, 131)), Check::Nothing);
        assert_eq!(w.check(false, true, at(t, 132)), Check::ResumeIfOnline);
        w.release();
        assert!(!w.is_paused());
    }
}
