//! The real `heronite-ext-host` binary, spoken to over its pipes.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use heronite_ext_runtime::proto::{self, GuestToHost, HostToGuest};
use serde_json::json;

const MAIN: &str = r#"
export async function hello(args, ctx) {
  const game = await ctx.call('library.get', { id: args.id });
  return { title: game.title, id: args.id };
}
export function later() {
  return new Promise((resolve) => setTimeout(() => resolve('timer fired'), 150));
}
export function spin() { while (true) {} }
"#;

struct Host {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: mpsc::Receiver<GuestToHost>,
}

impl Host {
    fn start() -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_heronite-ext-host"))
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { return };
                if tx.send(proto::decode::<GuestToHost>(&line).unwrap()).is_err() {
                    return;
                }
            }
        });
        Self { stdin: child.stdin.take(), child, lines }
    }

    fn send(&mut self, message: &HostToGuest) {
        let stdin = self.stdin.as_mut().unwrap();
        writeln!(stdin, "{}", proto::encode(message)).unwrap();
        stdin.flush().unwrap();
    }

    fn next(&self) -> GuestToHost {
        self.lines.recv_timeout(Duration::from_secs(10)).expect("an answer")
    }

    fn exit_code(&mut self) -> Option<i32> {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status.code();
            }
            assert!(Instant::now() < deadline, "the host did not exit");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

fn activate(main: &str) -> HostToGuest {
    HostToGuest::Activate {
        files: BTreeMap::from([("main.js".to_owned(), main.to_owned())]),
        entry: "main.js".into(),
        memory_limit: 16 << 20,
        granted_modules: vec!["library".into()],
        ops: Vec::new(),
    }
}

fn invoke(req_id: u64, handler: &str, args: serde_json::Value, turn_budget_ms: u64) -> HostToGuest {
    HostToGuest::Invoke { req_id, handler: handler.into(), args, turn_budget_ms }
}

#[test]
fn activate_invoke_call_reply_and_shutdown() {
    let mut host = Host::start();
    host.send(&activate(MAIN));
    let GuestToHost::Ready { mut exports, .. } = host.next() else { panic!("not ready") };
    exports.sort();
    assert_eq!(exports, ["hello", "later", "spin"]);

    host.send(&invoke(1, "hello", json!({ "id": "g1" }), 500));
    let GuestToHost::Call { call_id, op, args, req_id } = host.next() else { panic!("no call") };
    assert_eq!((op.as_str(), args), ("library.get", json!({ "id": "g1" })));
    assert_eq!(req_id, 1, "a host call belongs to the request that made it");
    assert!(matches!(host.next(), GuestToHost::Heartbeat { heap_bytes } if heap_bytes > 0));

    host.send(&HostToGuest::CallReply { call_id, result: Ok(json!({ "title": "Portal" })) });
    match host.next() {
        GuestToHost::InvokeResult { req_id: 1, result: Ok(v), .. } => assert_eq!(v, json!({ "title": "Portal", "id": "g1" })),
        other => panic!("{other:?}"),
    }
    assert!(matches!(host.next(), GuestToHost::Heartbeat { .. }));

    // A timer settles a request between lines: its result comes by itself.
    host.send(&invoke(2, "later", json!(null), 500));
    assert!(matches!(host.next(), GuestToHost::Heartbeat { .. }));
    let started = Instant::now();
    match host.next() {
        GuestToHost::InvokeResult { req_id: 2, result: Ok(v), .. } => assert_eq!(v, "timer fired"),
        other => panic!("{other:?}"),
    }
    assert!(started.elapsed() >= Duration::from_millis(50));

    // An endless loop is stopped by the engine at its turn budget.
    let started = Instant::now();
    host.send(&invoke(3, "spin", json!(null), 100));
    match host.next() {
        GuestToHost::InvokeResult { req_id: 3, result: Err(e), over_budget, .. } => {
            assert!(e.contains("turn budget"), "{e}");
            assert!(over_budget, "an over-budget turn is flagged, not guessed from its text");
        }
        other => panic!("{other:?}"),
    }
    assert!(started.elapsed() < Duration::from_secs(2));
    assert!(matches!(host.next(), GuestToHost::Heartbeat { .. }));

    // A line that is no message: an error, and the loop goes on.
    host.stdin.as_mut().unwrap().write_all(b"{\"type\":\"teleport\"}\n").unwrap();
    host.stdin.as_mut().unwrap().flush().unwrap();
    assert!(matches!(host.next(), GuestToHost::Error { .. }));
    assert!(matches!(host.next(), GuestToHost::Heartbeat { .. }));

    host.send(&HostToGuest::Shutdown);
    assert!(matches!(host.next(), GuestToHost::Heartbeat { .. }));
    assert_eq!(host.exit_code(), Some(0));
}

#[test]
fn the_end_of_input_ends_the_process() {
    let mut host = Host::start();
    host.send(&activate(MAIN));
    assert!(matches!(host.next(), GuestToHost::Ready { .. }));
    host.stdin.take();
    assert_eq!(host.exit_code(), Some(0));
}

#[test]
fn a_package_that_does_not_load_ends_with_an_error() {
    let mut host = Host::start();
    host.send(&activate("export function broken( {"));
    assert!(matches!(host.next(), GuestToHost::Error { .. }));
    assert_eq!(host.exit_code(), Some(1));

    let mut host = Host::start();
    host.send(&invoke(1, "hello", json!(null), 100));
    assert!(matches!(host.next(), GuestToHost::Error { message } if message.contains("first message")));
    assert_eq!(host.exit_code(), Some(1));
}

#[test]
fn a_promise_chain_that_feeds_itself_ends_the_process() {
    let mut host = Host::start();
    host.send(&activate(
        "// One chain more every 256 steps: more than the interrupt stops.\nlet n = 0;\nconst f = () => { n++; Promise.resolve().then(f); if ((n & 255) === 0) Promise.resolve().then(f); };\nexport function storm() { f(); for (;;) {} }\nexport function wait(_, ctx) { return ctx.call('library.get'); }",
    ));
    assert!(matches!(host.next(), GuestToHost::Ready { .. }));
    host.send(&invoke(1, "wait", json!(null), 500));
    assert!(matches!(host.next(), GuestToHost::Call { .. }));
    assert!(matches!(host.next(), GuestToHost::Heartbeat { .. }));
    host.send(&invoke(2, "storm", json!(null), 50));
    let mut answered = Vec::new();
    loop {
        match host.next() {
            GuestToHost::InvokeResult { req_id, result: Err(_), over_budget, .. } => answered.push((req_id, over_budget)),
            GuestToHost::Error { message } => assert!(message.contains("do not run out"), "{message}"),
            GuestToHost::Heartbeat { .. } => break,
            other => panic!("{other:?}"),
        }
    }
    answered.sort_unstable();
    assert_eq!(answered, [(1, false), (2, true)], "the turn's request ran over; the other fails with the engine");
    assert_eq!(host.exit_code(), Some(proto::EXIT_POISONED_COUNTED));
}

#[test]
fn a_turn_the_interrupt_cannot_stop_ends_the_process() {
    // The `Promise` executor catches the interrupt, so the loop goes on; it
    // runs in a timer's turn, while the host waits for nothing.
    let mut host = Host::start();
    host.send(&activate("export function arm() { setTimeout(() => { for (;;) { new Promise(() => { for (;;) {} }); } }, 0); }"));
    assert!(matches!(host.next(), GuestToHost::Ready { .. }));
    host.send(&invoke(1, "arm", json!(null), 100));
    assert!(matches!(host.next(), GuestToHost::InvokeResult { req_id: 1, result: Ok(_), .. }));
    assert!(matches!(host.next(), GuestToHost::Heartbeat { .. }));
    let started = Instant::now();
    assert_eq!(host.exit_code(), Some(proto::EXIT_OVERRUN));
    // The timer's turn has 1 s, then 2 s more.
    assert!(started.elapsed() >= Duration::from_secs(2), "{:?}", started.elapsed());
}

#[test]
fn running_out_of_memory_fails_the_request_within_bounds() {
    let mut host = Host::start();
    let grow = "const a = []; for (;;) a.push('x'.repeat(10000) + a.length);";
    let mut activate = activate(&format!(
        "export function grow() {{ {grow} }}\nexport function wait() {{ return new Promise((resolve) => setTimeout(() => {{ {grow} resolve(); }}, 0)); }}"
    ));
    if let HostToGuest::Activate { memory_limit, .. } = &mut activate {
        *memory_limit = 8 << 20;
    }
    host.send(&activate);
    assert!(matches!(host.next(), GuestToHost::Ready { .. }));
    let started = Instant::now();
    host.send(&invoke(1, "grow", json!(null), 2000));
    assert!(matches!(host.next(), GuestToHost::InvokeResult { req_id: 1, result: Err(e), .. } if e.contains("out of memory")));
    assert!(matches!(host.next(), GuestToHost::Heartbeat { .. }));
    // In a timer's turn, with nothing else waiting.
    host.send(&invoke(2, "wait", json!(null), 2000));
    assert!(matches!(host.next(), GuestToHost::Heartbeat { .. }));
    match host.next() {
        GuestToHost::InvokeResult { req_id: 2, result: Err(e), .. } => assert!(e.contains("out of memory"), "{e}"),
        other => panic!("{other:?}"),
    }
    assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());
    host.send(&HostToGuest::Shutdown);
    assert!(matches!(host.next(), GuestToHost::Heartbeat { .. }));
    assert_eq!(host.exit_code(), Some(0));
}
