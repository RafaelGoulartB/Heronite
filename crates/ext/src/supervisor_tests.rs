use std::time::Duration;
#[cfg(unix)]
use std::time::Instant;

use serde_json::json;

use super::*;

fn spec(id: &str) -> LaunchSpec {
    LaunchSpec {
        id: id.into(),
        files: [("main.js".to_owned(), "export function run() { return 1; }".to_owned())].into_iter().collect(),
        entry: "main.js".into(),
        memory_limit: 16 << 20,
        granted_modules: vec!["library".into()],
    }
}

fn config(binary: impl Into<std::path::PathBuf>) -> SupervisorConfig {
    let mut c = SupervisorConfig::new(binary);
    c.sandboxed = false;
    c.grace = Duration::from_millis(300);
    c.backoff_base = Duration::from_millis(50);
    c.tick = Duration::from_millis(20);
    c
}

#[cfg(unix)]
fn wait_for(done: impl Fn() -> bool, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn only_granted_modules_are_called() {
    let s = spec("a");
    assert!(s.allows("library.get"));
    assert!(!s.allows("library"), "an operation names a module and a method");
    assert!(!s.allows("files.read"));
    assert!(!s.allows("libraryx.get"));
}

#[test]
fn a_host_that_cannot_start_backs_off_then_stops() {
    let mut c = config("/nonexistent/heronite-ext-host");
    c.max_failures = 3;
    let sup = ExtensionSupervisor::new(c, Arc::new(DenyAll));
    sup.register(spec("broken"));
    assert!(matches!(sup.invoke("broken", "run", json!(null), InvokeOptions::command()), Err(ExtError::Runtime(_))));
    assert!(matches!(sup.invoke("broken", "run", json!(null), InvokeOptions::command()), Err(ExtError::Backoff(_))));
    assert!(matches!(sup.stats("broken").unwrap().status, ExtStatus::Backoff { .. }));
    for _ in 0..2 {
        std::thread::sleep(Duration::from_millis(250));
        let _ = sup.invoke("broken", "run", json!(null), InvokeOptions::command());
    }
    let stats = sup.stats("broken").unwrap();
    assert_eq!(stats.failures_in_a_row, 3);
    assert!(matches!(stats.status, ExtStatus::Stopped { .. }), "{:?}", stats.status);
    assert!(matches!(sup.invoke("broken", "run", json!(null), InvokeOptions::command()), Err(ExtError::Stopped(_))));
    sup.reenable("broken");
    assert_eq!(sup.stats("broken").unwrap().status, ExtStatus::Idle);
    assert!(matches!(sup.invoke("nobody", "run", json!(null), InvokeOptions::command()), Err(ExtError::NotInstalled(_))));
    drop(sup);
}

#[cfg(unix)]
fn fake_host(dir: &std::path::Path, name: &str, after_ready: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join(name);
    let script = format!("#!/bin/sh\nread line\necho '{{\"type\":\"ready\",\"exports\":[\"run\"],\"heapBytes\":1}}'\n{after_ready}\n");
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

#[cfg(unix)]
#[test]
fn resolver_exceptions_never_reach_activity_or_the_caller() {
    let dir = tempfile::tempdir().unwrap();
    let reply = r#"read line
echo '{"type":"invokeResult","reqId":1,"result":{"Err":"https://store.test/secret-path?key=value"},"heapBytes":1}'
read line"#;
    let sup = ExtensionSupervisor::new(config(fake_host(dir.path(), "resolver", reply)), Arc::new(DenyAll));
    sup.register(spec("pc-test"));
    let error = sup.invoke("pc-test", crate::store_pc::RESOLVE_INSTALL, json!({}), InvokeOptions::job()).unwrap_err();
    assert!(matches!(error, ExtError::Script(ref text) if !text.contains("secret-path")));
    let stats = sup.stats("pc-test").unwrap();
    assert_eq!(stats.errors.len(), 1);
    assert!(!stats.errors[0].message.contains("secret-path"));
}

#[cfg(unix)]
#[test]
fn cancelling_a_resolver_stops_only_its_request_and_does_not_count_as_a_timeout() {
    let dir = tempfile::tempdir().unwrap();
    let reply = r#"read line
read line
case "$line" in *cancel*) ;; *) exit 1 ;; esac
read line
echo '{"type":"invokeResult","reqId":2,"result":{"Ok":42},"heapBytes":1}'
read line"#;
    let sup = ExtensionSupervisor::new(config(fake_host(dir.path(), "resolver", reply)), Arc::new(DenyAll));
    sup.register(spec("pc-test"));
    sup.activate("pc-test").unwrap();
    let cancel = Cancel::new();
    let ask = cancel.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(40));
        ask.request();
    });
    let started = Instant::now();
    let error = sup.invoke_cancellable("pc-test", crate::store_pc::RESOLVE_INSTALL, json!({}), InvokeOptions::job(), &cancel).unwrap_err();
    assert!(matches!(error, ExtError::Runtime(ref why) if why == "cancelled"));
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(sup.stats("pc-test").unwrap().failures_in_a_row, 0);
    assert_eq!(sup.invoke("pc-test", "run", json!({}), InvokeOptions::command()).unwrap(), json!(42));
}

#[cfg(unix)]
#[test]
fn the_watchdog_kills_a_host_that_stops_answering() {
    let dir = tempfile::tempdir().unwrap();
    let sup = ExtensionSupervisor::new(config(fake_host(dir.path(), "stuck", "exec sleep 30")), Arc::new(DenyAll));
    sup.register(spec("stuck"));
    assert_eq!(sup.activate("stuck").unwrap(), ["run"]);
    let started = Instant::now();
    let r = sup.invoke("stuck", "run", json!(null), InvokeOptions::new(Duration::from_millis(100), Duration::from_secs(20)));
    assert!(matches!(r, Err(ExtError::Stuck(_))), "{r:?}");
    let took = started.elapsed();
    assert!(took >= Duration::from_millis(400) && took < Duration::from_secs(5), "{took:?}");
    let stats = sup.stats("stuck").unwrap();
    assert_eq!((stats.kills, stats.last_limit, stats.failures_in_a_row), (1, Some(Limit::Stuck), 1));
    assert!(!sup.is_running("stuck"));
    wait_for(|| sup.live_threads() == 1, "only the watchdog's own thread is left");
    drop(sup);
}

#[cfg(unix)]
#[test]
fn a_host_that_exits_fails_its_requests() {
    let dir = tempfile::tempdir().unwrap();
    let sup = ExtensionSupervisor::new(config(fake_host(dir.path(), "crash", "read line\nexit 3")), Arc::new(DenyAll));
    sup.register(spec("crash"));
    let r = sup.invoke("crash", "run", json!(null), InvokeOptions::command());
    assert!(matches!(r, Err(ExtError::Runtime(_))), "{r:?}");
    assert!(!sup.is_running("crash"));
    assert_eq!(sup.live_threads(), 1, "its threads are joined");
    assert_eq!(sup.stats("crash").unwrap().failures_in_a_row, 1, "a crash counts");
    drop(sup);
}

/// A broker whose every call waits for the user, who never answers: until its waits are dismissed.
#[cfg(unix)]
#[derive(Default)]
struct UserNeverAnswers {
    dismissed: Mutex<Vec<String>>,
    changed: Condvar,
    asked: std::sync::atomic::AtomicBool,
}

#[cfg(unix)]
impl HostBroker for UserNeverAnswers {
    fn handle_call(&self, ext_id: &str, _: &str, _: Value) -> Result<Value, String> {
        self.asked.store(true, Ordering::SeqCst);
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut dismissed = self.dismissed.lock();
        while !dismissed.iter().any(|d| d == ext_id) {
            if self.changed.wait_until(&mut dismissed, deadline).timed_out() {
                return Err("nobody answered".into());
            }
        }
        Ok(Value::Null)
    }

    fn dismiss_user_waits(&self, ext_id: &str) {
        self.dismissed.lock().push(ext_id.to_owned());
        self.changed.notify_all();
    }
}

#[cfg(unix)]
#[test]
fn an_extension_that_goes_away_while_it_waits_for_the_user_stops_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let call = r#"echo '{"type":"call","callId":1,"op":"library.ask","args":{}}'"#;
    let broker = Arc::new(UserNeverAnswers::default());

    // Turned off (or removed): its call returns, and its threads are joined, at once.
    let sup = ExtensionSupervisor::new(config(fake_host(dir.path(), "asks", &format!("{call}\nexec sleep 30"))), broker.clone());
    sup.register(spec("off"));
    sup.activate("off").unwrap();
    wait_for(|| broker.asked.load(Ordering::SeqCst), "the call waits for the user");
    let started = Instant::now();
    sup.unregister("off");
    assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
    assert_eq!(*broker.dismissed.lock(), ["off"]);
    assert_eq!(sup.live_threads(), 1);
    drop(sup);

    // Its process ends meanwhile: the watchdog does the same, and goes on watching.
    broker.asked.store(false, Ordering::SeqCst);
    let sup = ExtensionSupervisor::new(config(fake_host(dir.path(), "ends", &format!("{call}\nsleep 0.3\nexit 3"))), broker.clone());
    sup.register(spec("ends"));
    sup.activate("ends").unwrap();
    wait_for(|| broker.asked.load(Ordering::SeqCst), "the call waits for the user");
    wait_for(|| !sup.is_running("ends") && sup.live_threads() == 1, "the watchdog let it go");
    assert_eq!(*broker.dismissed.lock(), ["off", "ends"]);
    drop(sup);
}

#[test]
fn time_spent_waiting_for_the_user_does_not_count_against_the_limit() {
    let invocation = next_invocation();
    let (tx, rx) = mpsc::channel::<u8>();
    let wait = waiting_for_user(invocation);
    let answer = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        drop(wait);
        std::thread::sleep(Duration::from_millis(10));
        tx.send(7).unwrap();
    });
    assert_eq!(recv_within(&rx, Duration::from_millis(150), invocation, None), Ok(7), "the 300 ms the user took are not counted");
    answer.join().unwrap();

    let (_tx, rx) = mpsc::channel::<u8>();
    let other = next_invocation();
    assert_eq!(
        recv_within(&rx, Duration::from_millis(50), other, None),
        Err(mpsc::RecvTimeoutError::Timeout),
        "without a wait the limit holds"
    );
    forget_user_wait(invocation);
    assert_eq!(user_waited(invocation), (Duration::ZERO, false));
}
