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

/// Waits up to 5 s for `done`.
#[cfg(unix)]
fn wait_for(done: impl Fn() -> bool, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn backoff_doubles_up_to_its_cap() {
    let c = SupervisorConfig::new("x");
    assert_eq!(c.backoff(0), Duration::ZERO);
    assert_eq!(c.backoff(1), Duration::from_secs(1));
    assert_eq!(c.backoff(2), Duration::from_secs(2));
    assert_eq!(c.backoff(4), Duration::from_secs(8));
    assert_eq!(c.backoff(40), Duration::from_secs(300));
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

/// A host that answers Ready, then stops reading and answering: what the
/// watchdog is for (a process stuck where nothing interrupts it).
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

#[cfg(unix)]
#[test]
fn activation_that_never_answers_is_stuck() {
    let dir = tempfile::tempdir().unwrap();
    use std::os::unix::fs::PermissionsExt;
    let path = dir.path().join("mute");
    std::fs::write(&path, "#!/bin/sh\nexec sleep 30\n").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    let sup = ExtensionSupervisor::new(config(path), Arc::new(DenyAll));
    sup.register(spec("mute"));
    let started = Instant::now();
    assert!(matches!(sup.activate("mute"), Err(ExtError::Stuck(_))));
    assert!(started.elapsed() < ACTIVATE_BUDGET + Duration::from_secs(3));
    assert_eq!(sup.stats("mute").unwrap().last_limit, Some(Limit::Stuck));
    assert_eq!(sup.live_threads(), 1);
    drop(sup);
}
