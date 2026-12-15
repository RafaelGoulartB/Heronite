//! `heronite-ext-host`: the process one general extension runs in.
//!
//! Started sandboxed with nothing (no network, files or environment); it talks
//! to the host one JSON line per message ([`heronite_ext_runtime::proto`]):
//! the first line must be `Activate`; every later line is one engine turn
//! followed by exactly one `Heartbeat`, which the host's watchdog counts to kill
//! a turn nothing can interrupt. Due timers and waiting lines take turns.
//! A turn still running [`HARD_STOP`] past its deadline exits with
//! [`proto::EXIT_OVERRUN`] from a watcher thread.

use std::io::{self, BufRead, Read, Write};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use heronite_ext_runtime::proto::{self, GuestToHost, HostToGuest, MAX_LINE};
use heronite_ext_runtime::{PersistentEngine, TurnClock};

const HARD_STOP: Duration = Duration::from_secs(2);
const WATCH_EVERY: Duration = Duration::from_millis(100);

enum Incoming {
    Message(HostToGuest),
    Unreadable(String),
    TooLong,
    End,
}

fn main() {
    let (tx, rx) = mpsc::channel();
    // Ends with the process: it blocks on stdin, which the host owns.
    std::thread::Builder::new().name("ext-host-stdin".into()).spawn(move || read_lines(io::stdin().lock(), &tx)).expect("stdin thread");
    let code = run(&rx, &mut io::stdout().lock());
    std::process::exit(code);
}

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

fn write_all(out: &mut impl Write, messages: &[GuestToHost]) -> bool {
    for message in messages {
        if writeln!(out, "{}", proto::encode(message)).is_err() {
            return false;
        }
    }
    out.flush().is_ok()
}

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
}
