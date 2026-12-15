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

    host.send(&invoke(2, "later", json!(null), 500));
    assert!(matches!(host.next(), GuestToHost::Heartbeat { .. }));
    let started = Instant::now();
    match host.next() {
        GuestToHost::InvokeResult { req_id: 2, result: Ok(v), .. } => assert_eq!(v, "timer fired"),
        other => panic!("{other:?}"),
    }
    assert!(started.elapsed() >= Duration::from_millis(50));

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

    host.stdin.as_mut().unwrap().write_all(b"{\"type\":\"teleport\"}\n").unwrap();
    host.stdin.as_mut().unwrap().flush().unwrap();
    assert!(matches!(host.next(), GuestToHost::Error { .. }));
    assert!(matches!(host.next(), GuestToHost::Heartbeat { .. }));

    host.send(&HostToGuest::Shutdown);
    assert!(matches!(host.next(), GuestToHost::Heartbeat { .. }));
    assert_eq!(host.exit_code(), Some(0));
}

#[test]
fn a_turn_the_interrupt_cannot_stop_ends_the_process() {
    let mut host = Host::start();
    host.send(&activate("export function arm() { setTimeout(() => { for (;;) { new Promise(() => { for (;;) {} }); } }, 0); }"));
    assert!(matches!(host.next(), GuestToHost::Ready { .. }));
    host.send(&invoke(1, "arm", json!(null), 100));
    assert!(matches!(host.next(), GuestToHost::InvokeResult { req_id: 1, result: Ok(_), .. }));
    assert!(matches!(host.next(), GuestToHost::Heartbeat { .. }));
    let started = Instant::now();
    assert_eq!(host.exit_code(), Some(proto::EXIT_OVERRUN));
    assert!(started.elapsed() >= Duration::from_secs(2), "{:?}", started.elapsed());
}
