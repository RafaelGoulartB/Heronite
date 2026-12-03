//! `heronite-ext-host`: the process one general extension runs in.
//!
//! The app (the host, `heronite-ext`'s supervisor) starts it with nothing:
//! no network, no files, an empty environment, under bubblewrap, a Flatpak
//! subsandbox or a Windows job object. Everything the extension may do it
//! asks the host for over the pipes, one JSON message per line each way
//! ([`heronite_ext_runtime::proto`]).
//!
//! The protocol, as this loop keeps it:
//!
//! 1. The first line must be [`HostToGuest::Activate`]; the answer is
//!    [`GuestToHost::Ready`] (or [`GuestToHost::Error`], and the process
//!    ends with code 1).
//! 2. Every later line is one turn of the engine: what the turn sends
//!    (host calls, results, errors), then one [`GuestToHost::Heartbeat`].
//!    The host's watchdog counts the lines it sent and the heartbeats that
//!    came back: a turn whose heartbeat does not come in time is a process
//!    stuck where nothing could interrupt it, and is killed.
//! 3. Timers run when they are due, one a turn, between lines: a due
//!    timer and a waiting line take turns, so neither starves the other.
//!    What a timer sends is written as it comes (no heartbeat: no line
//!    asked for it).
//! 4. [`HostToGuest::Shutdown`], or the end of stdin, ends the process
//!    with code 0.
//! 5. An engine poisoned by jobs that do not run out sends its
//!    [`GuestToHost::Error`] and the process ends with
//!    [`PersistentEngine::exit_code`]. A turn still running [`HARD_STOP`]
//!    past its deadline (code the interrupt cannot stop) ends it with
//!    [`proto::EXIT_OVERRUN`], from a watcher thread: this holds while the
//!    host waits for nothing, which its watchdog cannot see. The host
//!    reads the code, counts the incident once, and starts the extension
//!    again.
//!
//! stdin is read on a thread of its own, so the engine's thread can wake
//! for the next timer while no line comes. The engine is not `Send` and
//! never leaves the main thread.

use std::io::{self, BufRead, Read, Write};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use heronite_ext_runtime::proto::{self, GuestToHost, HostToGuest, MAX_LINE};
use heronite_ext_runtime::{PersistentEngine, TurnClock};

/// How long a turn may run past its deadline before the process ends.
const HARD_STOP: Duration = Duration::from_secs(2);
/// How often the watcher looks at the running turn.
const WATCH_EVERY: Duration = Duration::from_millis(100);

/// What the reader thread passes on.
enum Incoming {
    Message(HostToGuest),
    /// A line that is no message: answered with an error, the loop goes on.
    Unreadable(String),
    /// A line over [`MAX_LINE`]: the process ends.
    TooLong,
    /// stdin closed (or cannot be read).
    End,
}

fn main() {
    let (tx, rx) = mpsc::channel();
    // Ends with the process: it blocks on stdin, which the host owns.
    std::thread::Builder::new().name("ext-host-stdin".into()).spawn(move || read_lines(io::stdin().lock(), &tx)).expect("stdin thread");
    let code = run(&rx, &mut io::stdout().lock());
    std::process::exit(code);
}

/// Reads `input` line by line into `tx` until it ends.
fn read_lines(mut input: impl BufRead, tx: &Sender<Incoming>) {
    loop {
        let mut line = Vec::new();
        let read = (&mut input).take(MAX_LINE as u64 + 1).read_until(b'\n', &mut line);
        let incoming = match read {
            Ok(0) | Err(_) => Incoming::End,
            Ok(_) if line.len() > MAX_LINE => Incoming::TooLong,
            Ok(_) => match std::str::from_utf8(&line) {
                Ok(text) if text.trim().is_empty() => continue,
                Ok(text) => match proto::decode::<HostToGuest>(text) {
                    Ok(message) => Incoming::Message(message),
                    Err(e) => Incoming::Unreadable(e),
                },
                Err(_) => Incoming::Unreadable("a line that is not UTF-8".into()),
            },
        };
        let last = matches!(incoming, Incoming::End | Incoming::TooLong);
        if tx.send(incoming).is_err() || last {
            return;
        }
    }
}

/// Writes `messages`, one per line, and flushes; `false` once the host is
/// gone (the pipe closed).
fn write_all(out: &mut impl Write, messages: &[GuestToHost]) -> bool {
    for message in messages {
        if writeln!(out, "{}", proto::encode(message)).is_err() {
            return false;
        }
    }
    out.flush().is_ok()
}

/// The loop (see the module docs); returns the process's exit code.
fn run(rx: &Receiver<Incoming>, out: &mut impl Write) -> i32 {
    let first = match rx.recv() {
        Ok(Incoming::Message(message)) => message,
        Ok(Incoming::Unreadable(e)) => {
            write_all(out, &[GuestToHost::Error { message: e }]);
            return 1;
        }
        Ok(Incoming::TooLong) => {
            write_all(out, &[too_long()]);
            return 2;
        }
        Ok(Incoming::End) | Err(_) => return 0,
    };
    let (engine, answer) = PersistentEngine::start(first);
    if !write_all(out, &[answer]) {
        return 0;
    }
    let Some(mut engine) = engine else { return 1 };
    watch(engine.turn_clock());
    // A line was handled last: a due timer goes before the next one.
    let mut timer_owed = false;
    loop {
        let due = engine.next_timer();
        let timer = |engine: &mut PersistentEngine, out: &mut _| {
            let sent = engine.run_timers();
            (sent.is_empty() || write_all(out, &sent)) && !engine.is_shut_down()
        };
        if timer_owed && due.is_some_and(|d| d <= Instant::now()) {
            timer_owed = false;
            if !timer(&mut engine, out) {
                return engine.exit_code();
            }
            continue;
        }
        let incoming = match due {
            Some(due) => match rx.recv_timeout(due.saturating_duration_since(Instant::now())) {
                Ok(incoming) => incoming,
                Err(RecvTimeoutError::Timeout) => {
                    if !timer(&mut engine, out) {
                        return engine.exit_code();
                    }
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => Incoming::End,
            },
            None => rx.recv().unwrap_or(Incoming::End),
        };
        timer_owed = true;
        let mut sent = match incoming {
            Incoming::Message(message) => engine.handle(message),
            Incoming::Unreadable(e) => vec![GuestToHost::Error { message: e }],
            Incoming::TooLong => {
                write_all(out, &[too_long()]);
                return 2;
            }
            Incoming::End => return 0,
        };
        sent.push(engine.heartbeat());
        if !write_all(out, &sent) || engine.is_shut_down() {
            return engine.exit_code();
        }
    }
}

/// Ends the process when a turn runs [`HARD_STOP`] past its deadline (see
/// the module docs). The watcher goes when the engine does.
fn watch(clock: Arc<TurnClock>) {
    let spawned = std::thread::Builder::new().name("ext-host-watch".into()).spawn(move || {
        while Arc::strong_count(&clock) > 1 {
            std::thread::sleep(WATCH_EVERY);
            if clock.overrun(Instant::now(), HARD_STOP) {
                eprintln!("a turn ran {HARD_STOP:?} past its deadline: the extension is ended");
                std::process::exit(proto::EXIT_OVERRUN);
            }
        }
    });
    // Without a watcher the host's watchdog still ends a turn it waits for.
    drop(spawned);
}

fn too_long() -> GuestToHost {
    GuestToHost::Error { message: format!("a message longer than {MAX_LINE} bytes") }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(out: &[u8]) -> Vec<GuestToHost> {
        String::from_utf8_lossy(out).lines().map(|l| proto::decode(l).unwrap()).collect()
    }

    #[test]
    fn reader_skips_blank_lines_and_flags_bad_ones() {
        let (tx, rx) = mpsc::channel();
        let input = "\n{\"type\":\"shutdown\"}\nnot json\n";
        read_lines(io::Cursor::new(input), &tx);
        let got: Vec<Incoming> = rx.try_iter().collect();
        assert!(matches!(got.as_slice(), [Incoming::Message(HostToGuest::Shutdown), Incoming::Unreadable(_), Incoming::End]));
    }

    #[test]
    fn a_first_message_that_is_not_activate_ends_with_an_error() {
        let (tx, rx) = mpsc::channel();
        tx.send(Incoming::Message(HostToGuest::Shutdown)).unwrap();
        let mut out = Vec::new();
        assert_eq!(run(&rx, &mut out), 1);
        assert!(matches!(lines(&out).as_slice(), [GuestToHost::Error { .. }]));
    }

    #[test]
    fn a_due_timer_and_waiting_lines_take_turns() {
        let (tx, rx) = mpsc::channel();
        let main = "let fired = false;\nexport function arm() { setTimeout(() => { fired = true; }, 0); }\nexport function slow() { const t = Date.now(); while (Date.now() - t < 200) {} }\nexport function read() { return fired; }";
        let files = [("main.js".to_owned(), main.to_owned())].into_iter().collect();
        tx.send(Incoming::Message(HostToGuest::Activate {
            files,
            entry: "main.js".into(),
            memory_limit: 8 << 20,
            granted_modules: vec![],
            ops: vec![],
        }))
        .unwrap();
        let invoke = |req_id, handler: &str| {
            Incoming::Message(HostToGuest::Invoke { req_id, handler: handler.into(), args: serde_json::Value::Null, turn_budget_ms: 500 })
        };
        // The timer is due while `slow` runs, and two lines wait behind it.
        for (id, handler) in [(1, "arm"), (2, "slow"), (3, "read"), (4, "read")] {
            tx.send(invoke(id, handler)).unwrap();
        }
        tx.send(Incoming::Message(HostToGuest::Shutdown)).unwrap();
        let mut out = Vec::new();
        assert_eq!(run(&rx, &mut out), 0);
        let read = |id| {
            lines(&out).into_iter().find_map(|m| match m {
                GuestToHost::InvokeResult { req_id, result, .. } if req_id == id => Some(result),
                _ => None,
            })
        };
        assert_eq!(read(3), Some(Ok(serde_json::Value::Bool(true))), "the timer went before the next line");
    }

    #[test]
    fn every_line_ends_with_a_heartbeat() {
        let (tx, rx) = mpsc::channel();
        let files = [("main.js".to_owned(), "export function hi(a) { return 'hi ' + a; }".to_owned())].into_iter().collect();
        tx.send(Incoming::Message(HostToGuest::Activate {
            files,
            entry: "main.js".into(),
            memory_limit: 8 << 20,
            granted_modules: vec![],
            ops: vec![],
        }))
        .unwrap();
        tx.send(Incoming::Message(HostToGuest::Invoke { req_id: 1, handler: "hi".into(), args: "you".into(), turn_budget_ms: 500 }))
            .unwrap();
        tx.send(Incoming::Unreadable("nope".into())).unwrap();
        tx.send(Incoming::Message(HostToGuest::Shutdown)).unwrap();
        let mut out = Vec::new();
        assert_eq!(run(&rx, &mut out), 0);
        let got = lines(&out);
        assert!(matches!(&got[0], GuestToHost::Ready { exports, .. } if exports == &["hi"]));
        assert!(matches!(&got[1], GuestToHost::InvokeResult { req_id: 1, result: Ok(v), .. } if v == "hi you"));
        assert!(matches!(got[2], GuestToHost::Heartbeat { .. }));
        assert!(matches!(&got[3], GuestToHost::Error { message } if message == "nope"));
        assert!(matches!(got[4], GuestToHost::Heartbeat { .. }));
        assert!(matches!(got[5], GuestToHost::Heartbeat { .. }), "shutdown: its turn's heartbeat, then the end");
        assert_eq!(got.len(), 6);
    }
}
