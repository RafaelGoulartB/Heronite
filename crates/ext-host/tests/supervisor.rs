//! `heronite-ext`'s supervisor running the real `heronite-ext-host`.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use heronite_ext::supervisor::{ExtensionSupervisor, HostBroker, InvokeOptions, LaunchSpec, SupervisorConfig};
use heronite_ext::{ExtError, ExtStatus};
use heronite_ext_runtime::Limit;
use serde_json::{json, Value};

const MAIN: &str = r#"
export async function hello(args, ctx) {
  const game = await ctx.call('library.get', { id: args.id });
  return { title: game.title, id: args.id };
}
export async function both(_, ctx) {
  const [a, b] = await Promise.all([ctx.call('library.slow', { n: 1 }), ctx.call('library.slow', { n: 2 })]);
  return a + b;
}
export async function sneaky(_, ctx) {
  try { await ctx.call('files.read', { path: '/etc/passwd' }); return 'read it'; }
  catch (e) { return 'refused: ' + e.message; }
}
export function spin() { while (true) {} }
export function ok() { return 'ok'; }
"#;

/// Answers `library.get` and `library.slow`, and counts what it was asked.
#[derive(Default)]
struct Library {
    calls: AtomicUsize,
}

impl HostBroker for Library {
    fn handle_call(&self, ext_id: &str, op: &str, args: Value) -> Result<Value, String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        match op {
            "library.get" => Ok(json!({ "title": "Portal", "asker": ext_id, "args": args })),
            "library.slow" => {
                std::thread::sleep(Duration::from_millis(100));
                Ok(args["n"].clone())
            }
            _ => Err(format!("{op}: unknown")),
        }
    }
}

fn spec(id: &str, main: &str) -> LaunchSpec {
    LaunchSpec {
        id: id.into(),
        files: BTreeMap::from([("main.js".to_owned(), main.to_owned())]),
        entry: "main.js".into(),
        memory_limit: 16 << 20,
        granted_modules: vec!["library".into()],
    }
}

fn config() -> SupervisorConfig {
    let mut c = SupervisorConfig::new(env!("CARGO_BIN_EXE_heronite-ext-host"));
    c.sandboxed = false;
    c.grace = Duration::from_millis(500);
    c.backoff_base = Duration::from_millis(50);
    c.tick = Duration::from_millis(20);
    c
}

fn wait_for(done: impl Fn() -> bool, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn activate_invoke_and_answer_host_calls() {
    let broker = Arc::new(Library::default());
    let sup = ExtensionSupervisor::new(config(), broker.clone());
    sup.register(spec("lib-reader", MAIN));
    assert!(!sup.is_running("lib-reader"), "started only when needed");
    let r = sup.invoke("lib-reader", "hello", json!({ "id": "g1" }), InvokeOptions::command()).unwrap();
    assert_eq!(r, json!({ "title": "Portal", "id": "g1" }));
    assert!(sup.is_running("lib-reader"));
    // Two host calls answered on separate workers, at once.
    let started = Instant::now();
    assert_eq!(sup.invoke("lib-reader", "both", json!(null), InvokeOptions::command()).unwrap(), json!(3));
    assert!(started.elapsed() < Duration::from_millis(190), "calls answered in parallel: {:?}", started.elapsed());
    // Requests from several threads share one process.
    std::thread::scope(|s| {
        for i in 0..4 {
            let sup = &sup;
            s.spawn(move || {
                let r = sup.invoke("lib-reader", "hello", json!({ "id": i }), InvokeOptions::command()).unwrap();
                assert_eq!(r["id"], json!(i));
            });
        }
    });
    let stats = sup.stats("lib-reader").unwrap();
    assert_eq!(stats.status, ExtStatus::Running);
    assert_eq!(stats.spawns, 1);
    assert_eq!(stats.invocations, 6);
    assert_eq!(stats.calls_by_op.get("library.get"), Some(&5));
    assert_eq!(stats.calls_by_op.get("library.slow"), Some(&2));
    assert!(stats.last_run.is_some() && stats.heap_bytes > 0);
    let mut exports = stats.exports.clone();
    exports.sort();
    assert_eq!(exports, ["both", "hello", "ok", "sneaky", "spin"]);
    assert_eq!(broker.calls.load(Ordering::SeqCst), 7);
    sup.record_request("lib-reader", "API.example.org");
    assert_eq!(sup.stats("lib-reader").unwrap().requests_by_host.get("api.example.org"), Some(&1));

    sup.stop("lib-reader");
    assert!(!sup.is_running("lib-reader"));
    assert_eq!(sup.live_threads(), 1);
    drop(sup);
}

#[test]
fn a_module_the_manifest_does_not_grant_is_refused() {
    let broker = Arc::new(Library::default());
    let sup = ExtensionSupervisor::new(config(), broker.clone());
    sup.register(spec("sneaky", MAIN));
    let r = sup.invoke("sneaky", "sneaky", json!(null), InvokeOptions::command()).unwrap();
    assert!(r.as_str().unwrap().contains("not granted"), "{r}");
    assert_eq!(broker.calls.load(Ordering::SeqCst), 0, "the broker never saw it");
}

#[test]
fn an_endless_loop_is_stopped_at_its_turn_budget() {
    let sup = ExtensionSupervisor::new(config(), Arc::new(Library::default()));
    sup.register(spec("spinner", MAIN));
    let started = Instant::now();
    let r = sup.invoke("spinner", "spin", json!(null), InvokeOptions::new(Duration::from_millis(100), Duration::from_secs(10)));
    assert!(matches!(&r, Err(ExtError::Script(m)) if m.contains("turn budget")), "{r:?}");
    assert!(started.elapsed() < Duration::from_secs(2));
    let stats = sup.stats("spinner").unwrap();
    assert_eq!((stats.failures_in_a_row, stats.last_limit, stats.kills), (1, Some(Limit::Time), 0));
    // The engine went on: the same process answers the next request.
    assert!(sup.is_running("spinner"));
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(sup.invoke("spinner", "ok", json!(null), InvokeOptions::command()).unwrap(), "ok");
    let stats = sup.stats("spinner").unwrap();
    assert_eq!((stats.spawns, stats.failures_in_a_row), (1, 0));
}

/// A process frozen inside `while (true) {}` (stopped by the system, so
/// its engine cannot interrupt itself): the watchdog's case.
#[cfg(unix)]
#[test]
fn the_watchdog_kills_a_frozen_endless_loop() {
    let sup = ExtensionSupervisor::new(config(), Arc::new(Library::default()));
    sup.register(spec("frozen", MAIN));
    sup.activate("frozen").unwrap();
    let pid = sup.pid("frozen").unwrap();
    let budget = Duration::from_millis(1500);
    let started = Instant::now();
    let r = std::thread::scope(|s| {
        let call = s.spawn(|| sup.invoke("frozen", "spin", json!(null), InvokeOptions::new(budget, Duration::from_secs(30))));
        std::thread::sleep(Duration::from_millis(200));
        let stopped = std::process::Command::new("kill").args(["-STOP", &pid.to_string()]).status().unwrap();
        assert!(stopped.success());
        call.join().unwrap()
    });
    let took = started.elapsed();
    assert!(matches!(r, Err(ExtError::Stuck(_))), "{r:?}");
    assert!(took >= budget + Duration::from_millis(500), "not before the budget and the grace: {took:?}");
    assert!(took < budget + Duration::from_secs(3), "{took:?}");
    let stats = sup.stats("frozen").unwrap();
    assert_eq!((stats.kills, stats.last_limit, stats.failures_in_a_row), (1, Some(Limit::Stuck), 1));
    assert!(stats.errors.back().unwrap().message.contains("stuck"));
    assert!(!sup.is_running("frozen"));
    wait_for(|| sup.live_threads() == 1, "no thread of the killed process is left");
    // It is gone for good: SIGKILL works on a stopped process.
    wait_for(|| !std::path::Path::new(&format!("/proc/{pid}")).exists() || is_zombie(pid), "the process is gone");

    // After its backoff, the next request starts a new process.
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(sup.invoke("frozen", "ok", json!(null), InvokeOptions::command()).unwrap(), "ok");
    assert_ne!(sup.pid("frozen"), Some(pid));
    assert_eq!(sup.stats("frozen").unwrap().spawns, 2);
    drop(sup);
}

#[cfg(unix)]
fn is_zombie(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat")).map_or(true, |s| s.split_whitespace().nth(2) == Some("Z"))
}

#[test]
fn an_idle_process_is_stopped_and_started_again() {
    let mut c = config();
    c.idle_timeout = Duration::from_millis(300);
    let sup = ExtensionSupervisor::new(c, Arc::new(Library::default()));
    sup.register(spec("sleepy", MAIN));
    assert_eq!(sup.invoke("sleepy", "ok", json!(null), InvokeOptions::command()).unwrap(), "ok");
    wait_for(|| !sup.is_running("sleepy"), "stopped when idle");
    let stats = sup.stats("sleepy").unwrap();
    assert_eq!((stats.status, stats.failures_in_a_row), (ExtStatus::Idle, 0));
    wait_for(|| sup.live_threads() == 1, "its threads joined");
    assert_eq!(sup.invoke("sleepy", "ok", json!(null), InvokeOptions::command()).unwrap(), "ok");
    assert_eq!(sup.stats("sleepy").unwrap().spawns, 2);
}

#[test]
fn a_package_that_does_not_load_trips_the_breaker() {
    let mut c = config();
    c.max_failures = 2;
    let sup = ExtensionSupervisor::new(c, Arc::new(Library::default()));
    sup.register(spec("broken", "export function broken( {"));
    assert!(matches!(sup.invoke("broken", "ok", json!(null), InvokeOptions::command()), Err(ExtError::Script(_))));
    std::thread::sleep(Duration::from_millis(100));
    assert!(matches!(sup.invoke("broken", "ok", json!(null), InvokeOptions::command()), Err(ExtError::Stopped(_))));
    assert!(matches!(sup.stats("broken").unwrap().status, ExtStatus::Stopped { .. }));
    // A fixed version, enabled again.
    sup.register(spec("broken", MAIN));
    sup.reenable("broken");
    assert_eq!(sup.invoke("broken", "ok", json!(null), InvokeOptions::command()).unwrap(), "ok");
}

#[cfg(target_os = "linux")]
#[test]
fn a_process_over_its_memory_is_killed() {
    let mut c = config();
    c.rss_headroom = 0;
    let sup = ExtensionSupervisor::new(c, Arc::new(Library::default()));
    // An engine of 1 MB (the engine takes 4 MB at least) and no headroom:
    // the process's resident memory is over it at once.
    let mut s = spec("hungry", MAIN);
    s.memory_limit = 1 << 20;
    sup.register(s);
    sup.activate("hungry").unwrap();
    wait_for(|| sup.stats("hungry").unwrap().kills == 1, "killed for its memory");
    assert_eq!(sup.stats("hungry").unwrap().last_limit, Some(Limit::Memory));
    wait_for(|| sup.live_threads() == 1, "its threads joined");
}

#[test]
fn several_extensions_start_side_by_side() {
    let sup = ExtensionSupervisor::new(config(), Arc::new(Library::default()));
    let ids: Vec<String> = (0..4).map(|i| format!("ext-{i}")).collect();
    for id in &ids {
        sup.register(spec(id, MAIN));
    }
    std::thread::scope(|s| {
        for id in &ids {
            let sup = &sup;
            s.spawn(move || assert_eq!(sup.invoke(id, "hello", json!({ "id": id }), InvokeOptions::command()).unwrap()["id"], json!(id)));
        }
    });
    assert!(ids.iter().all(|id| sup.is_running(id)));
    let pids: std::collections::HashSet<_> = ids.iter().filter_map(|id| sup.pid(id)).collect();
    assert_eq!(pids.len(), 4, "a process each");
    sup.shutdown_all();
    assert!(ids.iter().all(|id| !sup.is_running(id)));
    assert_eq!(sup.live_threads(), 1);
}

/// A package read from disk, launched as the app does, under the OS
/// sandbox (bubblewrap when it works here, else a plain process).
#[test]
fn a_package_runs_under_the_sandbox() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("extension.toml"),
        "api = 1\nid = \"sandboxed\"\nname = \"Sandboxed\"\nversion = \"1.0.0\"\nauthor = \"Tests\"\nmain = \"main.js\"\n\n[permissions.library]\nread = [\"games\"]\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("main.js"), MAIN).unwrap();
    let pkg = heronite_ext::package::read(dir.path()).unwrap();
    let launch = LaunchSpec::from_package(&pkg);
    assert!(launch.granted_modules.contains(&"library".to_owned()));
    let mut c = config();
    c.sandboxed = true;
    let sup = ExtensionSupervisor::new(c, Arc::new(Library::default()));
    sup.register(launch);
    let r = sup.invoke("sandboxed", "hello", json!({ "id": 7 }), InvokeOptions::command()).unwrap();
    assert_eq!(r, json!({ "title": "Portal", "id": 7 }));
}

/// The AppImage runs from a FUSE mount under /tmp (/tmp/.mount_*): the
/// sandbox's own empty /tmp must not hide the host binary there.
#[cfg(target_os = "linux")]
#[test]
fn a_host_binary_under_tmp_runs_under_the_sandbox() {
    let mount = tempfile::Builder::new().prefix(".mount_Heronite").tempdir_in("/tmp").unwrap();
    let bin = mount.path().join("usr/bin");
    std::fs::create_dir_all(&bin).unwrap();
    let host = bin.join("heronite-ext-host");
    std::fs::copy(env!("CARGO_BIN_EXE_heronite-ext-host"), &host).unwrap();
    let mut c = config();
    c.host_binary = host;
    c.sandboxed = true;
    let sup = ExtensionSupervisor::new(c, Arc::new(Library::default()));
    sup.register(spec("from-tmp", MAIN));
    let r = sup.invoke("from-tmp", "hello", json!({ "id": 3 }), InvokeOptions::command()).unwrap();
    assert_eq!(r, json!({ "title": "Portal", "id": 3 }));
}

#[test]
fn a_request_that_times_out_is_cancelled_in_the_process() {
    // `a` starts a slow host call that `b` shares; `a` times out first.
    let main = "let cache;\nconst lib = (ctx) => (cache ??= ctx.call('library.slow', { n: 41 }));\nexport async function a(_, ctx) { return await lib(ctx); }\nexport async function b(_, ctx) { return (await lib(ctx)) + 1; }\nexport function park() { return new Promise(() => {}); }\nexport function ok() { return 'ok'; }";
    let mut c = config();
    c.max_failures = 100;
    let sup = ExtensionSupervisor::new(c, Arc::new(Library::default()));
    sup.register(spec("sharer", main));
    let short = InvokeOptions::new(Duration::from_millis(50), Duration::from_millis(30));
    let r = sup.invoke("sharer", "a", json!(null), short);
    assert!(matches!(&r, Err(ExtError::Runtime(m)) if m.contains("did not finish")), "{r:?}");
    // The shared call's answer, after `a` was cancelled, still settles `b`.
    assert_eq!(sup.invoke("sharer", "b", json!(null), InvokeOptions::command()).unwrap(), 42);
    // Cancelled requests free their place: more than the engine keeps
    // pending at once (64) time out, and the process still takes the next.
    for _ in 0..70 {
        let r = sup.invoke("sharer", "park", json!(null), short);
        assert!(matches!(&r, Err(ExtError::Runtime(m)) if m.contains("did not finish")), "{r:?}");
    }
    assert_eq!(sup.invoke("sharer", "ok", json!(null), InvokeOptions::command()).unwrap(), "ok");
    assert_eq!(sup.stats("sharer").unwrap().spawns, 1, "the same process went on");
}

#[test]
fn a_poisoned_engine_is_counted_once_and_started_again() {
    let main = "let n = 0;\nconst f = () => { n++; Promise.resolve().then(f); if ((n & 255) === 0) Promise.resolve().then(f); };\nexport function storm() { f(); for (;;) {} }\nexport function ok() { return 'ok'; }";
    let sup = ExtensionSupervisor::new(config(), Arc::new(Library::default()));
    sup.register(spec("storm", main));
    let r = sup.invoke("storm", "storm", json!(null), InvokeOptions::new(Duration::from_millis(50), Duration::from_secs(10)));
    assert!(matches!(&r, Err(ExtError::Script(m)) if m.contains("turn budget")), "{r:?}");
    wait_for(|| sup.pid("storm").is_none(), "the poisoned process is retired");
    let stats = sup.stats("storm").unwrap();
    assert_eq!((stats.failures_in_a_row, stats.last_limit), (1, Some(Limit::Time)), "{:?}", stats.errors);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(sup.invoke("storm", "ok", json!(null), InvokeOptions::command()).unwrap(), "ok");
    assert_eq!(sup.stats("storm").unwrap().spawns, 2);
}

#[test]
fn a_cancelled_requests_own_loop_ends_and_is_counted() {
    let main =
        "export async function poll(_, ctx) { for (;;) await ctx.call('library.get', { id: 1 }); }\nexport function ok() { return 'ok'; }";
    let broker = Arc::new(Library::default());
    let sup = ExtensionSupervisor::new(config(), broker.clone());
    sup.register(spec("poller", main));
    let r = sup.invoke("poller", "poll", json!(null), InvokeOptions::new(Duration::from_millis(50), Duration::from_millis(200)));
    assert!(matches!(&r, Err(ExtError::Runtime(m)) if m.contains("did not finish")), "{r:?}");
    // Past its share of ownerless calls the engine stops, and the process
    // is retired and counted.
    wait_for(|| sup.pid("poller").is_none(), "the process is retired");
    let calls = broker.calls.load(Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(broker.calls.load(Ordering::SeqCst), calls, "the loop ended");
    let stats = sup.stats("poller").unwrap();
    assert_eq!((stats.failures_in_a_row, stats.last_limit), (2, Some(Limit::Time)), "the timeout and the loop: {:?}", stats.errors);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(sup.invoke("poller", "ok", json!(null), InvokeOptions::command()).unwrap(), "ok");
}

#[test]
fn work_no_request_waits_for_does_not_keep_a_process_running() {
    // A slow loop of a cancelled request, well within its share: the
    // process goes idle all the same.
    let main = "const sleep = (ms) => new Promise((r) => setTimeout(r, ms));\nexport async function poll(_, ctx) { for (;;) { await ctx.call('library.get', { id: 1 }); await sleep(200); } }";
    let broker = Arc::new(Library::default());
    let mut c = config();
    c.idle_timeout = Duration::from_millis(500);
    let sup = ExtensionSupervisor::new(c, broker.clone());
    sup.register(spec("slow-poller", main));
    let r = sup.invoke("slow-poller", "poll", json!(null), InvokeOptions::new(Duration::from_millis(50), Duration::from_millis(100)));
    assert!(matches!(&r, Err(ExtError::Runtime(_))), "{r:?}");
    wait_for(|| !sup.is_running("slow-poller"), "stopped when idle");
    assert_eq!(sup.stats("slow-poller").unwrap().status, ExtStatus::Idle);
}
