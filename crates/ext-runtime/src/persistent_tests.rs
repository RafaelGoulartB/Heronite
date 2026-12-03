use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use serde_json::json;

use super::*;
use crate::proto::{GuestToHost, HostToGuest};

fn package(files: &[(&str, &str)]) -> BTreeMap<String, String> {
    files.iter().map(|(p, s)| ((*p).to_owned(), (*s).to_owned())).collect()
}

fn engine(files: &[(&str, &str)], granted: &[&str]) -> PersistentEngine {
    let granted: Vec<String> = granted.iter().map(|g| (*g).to_owned()).collect();
    PersistentEngine::activate(&package(files), "main.js", 16 * 1024 * 1024, &granted).unwrap()
}

fn invoke(req_id: u64, handler: &str, args: serde_json::Value) -> HostToGuest {
    HostToGuest::Invoke { req_id, handler: handler.into(), args, turn_budget_ms: 500 }
}

/// The result of request `req_id` among `out`.
fn result_of(out: &[GuestToHost], req_id: u64) -> Option<Result<serde_json::Value, String>> {
    out.iter().find_map(|m| match m {
        GuestToHost::InvokeResult { req_id: r, result, heap_bytes, .. } if *r == req_id => {
            assert!(*heap_bytes > 0);
            Some(result.clone())
        }
        _ => None,
    })
}

#[test]
fn start_answers_ready_with_the_exports() {
    let activate = HostToGuest::Activate {
        files: package(&[("main.js", "export function a() {}\nexport const b = 2;\nexport async function c() {}")]),
        entry: "main.js".into(),
        memory_limit: 8 * 1024 * 1024,
        granted_modules: Vec::new(),
        ops: Vec::new(),
    };
    let (engine, ready) = PersistentEngine::start(activate);
    match ready {
        GuestToHost::Ready { exports, heap_bytes } => {
            assert_eq!(exports, ["a", "c"]);
            assert!(heap_bytes > 0);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(engine.unwrap().exports(), ["a", "c"]);
    let (none, error) = PersistentEngine::start(HostToGuest::Shutdown);
    assert!(none.is_none() && matches!(error, GuestToHost::Error { .. }));
}

#[test]
fn modules_import_one_another_from_memory() {
    let mut engine = engine(
        &[
            ("main.js", "import { twice } from './lib/math.mjs';\nimport label from './lib/label.js';\nexport function run(n) { return label(twice(n)); }"),
            ("lib/math.mjs", "export const twice = (n) => n * 2;"),
            ("lib/label.js", "import { twice } from '../lib/math.mjs';\nexport default (n) => `n=${n} (${twice(1)})`;"),
        ],
        &[],
    );
    let out = engine.handle(invoke(1, "run", json!(21)));
    assert_eq!(result_of(&out, 1), Some(Ok(json!("n=42 (2)"))));
}

#[test]
fn imports_outside_the_package_are_refused() {
    for (import, why) in [
        ("import x from 'lodash';", "only files"),
        ("import x from '../outside.js';", "leaves the package"),
        ("import x from 'https://evil.example/x.js';", "only files"),
        ("import x from './data.json';", "only .js"),
        ("import x from 'heronite:fs';", "not granted"),
    ] {
        let files = package(&[("main.js", &format!("{import}\nexport function run() {{}}")), ("data.json", "{}")]);
        let e = PersistentEngine::activate(&files, "main.js", 16 << 20, &["library".to_owned()]).err().unwrap();
        assert!(e.contains(why), "{import}: {e}");
    }
    let files = package(&[("main.js", "export function run() {}")]);
    assert!(PersistentEngine::activate(&files, "../main.js", 16 << 20, &[]).is_err());
    assert!(PersistentEngine::activate(&files, "other.js", 16 << 20, &[]).is_err());
}

#[test]
fn a_host_call_round_trips_without_blocking() {
    let mut engine = engine(
        &[(
            "main.js",
            "export async function hello(args, ctx) {\n  const game = await ctx.call('library.get', { id: args.id });\n  return { title: game.title, id: args.id };\n}\nexport async function fails(_, ctx) {\n  try { await ctx.call('net.fetch', {}); } catch (e) { return 'caught: ' + e.message; }\n}",
        )],
        &[],
    );
    let out = engine.handle(invoke(7, "hello", json!({ "id": "g1" })));
    let [GuestToHost::Call { call_id, op, args, .. }] = out.as_slice() else { panic!("{out:?}") };
    assert_eq!((op.as_str(), args), ("library.get", &json!({ "id": "g1" })));
    let call_id = *call_id;
    // Another request runs while the first waits for the host.
    let out = engine.handle(invoke(8, "fails", json!(null)));
    let [GuestToHost::Call { call_id: failing, .. }] = out.as_slice() else { panic!("{out:?}") };
    let failing = *failing;
    let out = engine.handle(HostToGuest::CallReply { call_id: failing, result: Err("not allowed".into()) });
    assert_eq!(result_of(&out, 8), Some(Ok(json!("caught: not allowed"))));
    let out = engine.handle(HostToGuest::CallReply { call_id, result: Ok(json!({ "title": "Portal" })) });
    assert_eq!(result_of(&out, 7), Some(Ok(json!({ "title": "Portal", "id": "g1" }))));
    let out = engine.handle(HostToGuest::CallReply { call_id, result: Ok(json!(null)) });
    assert!(matches!(out.as_slice(), [GuestToHost::Error { .. }]), "a reply nobody waits for: {out:?}");
}

#[test]
fn a_granted_module_asks_the_host() {
    let mut engine = engine(
        &[("main.js", "import library, { call } from 'heronite:library';\nexport async function run() { return [await library.get({ id: 1 }), await call('count')]; }")],
        &["library"],
    );
    let out = engine.handle(invoke(1, "run", json!(null)));
    let [GuestToHost::Call { call_id, op, args, .. }] = out.as_slice() else { panic!("{out:?}") };
    assert_eq!((op.as_str(), args), ("library.get", &json!({ "id": 1 })));
    let out = engine.handle(HostToGuest::CallReply { call_id: *call_id, result: Ok(json!("game")) });
    let [GuestToHost::Call { call_id, op, .. }] = out.as_slice() else { panic!("{out:?}") };
    assert_eq!(op, "library.count");
    let out = engine.handle(HostToGuest::CallReply { call_id: *call_id, result: Ok(json!(3)) });
    assert_eq!(result_of(&out, 1), Some(Ok(json!(["game", 3]))));
}

#[test]
fn a_turn_over_its_budget_is_interrupted_and_the_engine_goes_on() {
    let mut engine = engine(&[("main.js", "export function spin() { for (;;) {} }\nexport function ok() { return 'fine'; }")], &[]);
    let started = Instant::now();
    let out = engine.handle(HostToGuest::Invoke { req_id: 1, handler: "spin".into(), args: json!(null), turn_budget_ms: 100 });
    assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
    let result = result_of(&out, 1).unwrap();
    assert!(matches!(&result, Err(m) if m.contains("turn budget (100 ms)")), "{result:?}");
    let out = engine.handle(invoke(2, "ok", json!(null)));
    assert_eq!(result_of(&out, 2), Some(Ok(json!("fine"))));
    let out = engine.handle(invoke(3, "missing", json!(null)));
    assert!(matches!(result_of(&out, 3), Some(Err(m)) if m.contains("does not export")));
}

#[test]
fn an_async_loop_is_interrupted_too() {
    let mut engine = engine(&[("main.js", "export async function spin(_, ctx) { await ctx.call('x.y'); for (;;) {} }")], &[]);
    let out = engine.handle(HostToGuest::Invoke { req_id: 1, handler: "spin".into(), args: json!(null), turn_budget_ms: 80 });
    let [GuestToHost::Call { call_id, .. }] = out.as_slice() else { panic!("{out:?}") };
    let out = engine.handle(HostToGuest::CallReply { call_id: *call_id, result: Ok(json!(null)) });
    assert!(matches!(result_of(&out, 1), Some(Err(m)) if m.contains("turn budget")), "{out:?}");
}

#[test]
fn a_turn_over_budget_fails_only_its_own_request() {
    let mut engine = engine(
        &[("main.js", "export async function job(_, ctx) { await ctx.call('x.y'); return 'done'; }\nexport async function slow(_, ctx) { await ctx.call('x.z'); for (;;) {} }")],
        &[],
    );
    // A job waits on the host with a long budget...
    let out = engine.handle(HostToGuest::Invoke { req_id: 1, handler: "job".into(), args: json!(null), turn_budget_ms: 2000 });
    let [GuestToHost::Call { call_id: job_call, .. }] = out.as_slice() else { panic!("{out:?}") };
    let job_call = *job_call;
    // ...while a surface's step with a short one runs over.
    let out = engine.handle(HostToGuest::Invoke { req_id: 2, handler: "slow".into(), args: json!(null), turn_budget_ms: 50 });
    let [GuestToHost::Call { call_id: slow_call, .. }] = out.as_slice() else { panic!("{out:?}") };
    let out = engine.handle(HostToGuest::CallReply { call_id: *slow_call, result: Ok(json!(null)) });
    assert!(matches!(result_of(&out, 2), Some(Err(m)) if m.contains("turn budget (50 ms)")), "{out:?}");
    assert_eq!(result_of(&out, 1), None, "the job is still pending: {out:?}");
    // The job goes on, with its own budget.
    let out = engine.handle(HostToGuest::CallReply { call_id: job_call, result: Ok(json!(null)) });
    assert_eq!(result_of(&out, 1), Some(Ok(json!("done"))));
}

#[test]
fn a_host_answer_runs_with_its_requests_budget() {
    // 120 ms of work after the answer: within the job's 2 s, past the
    // 50 ms of the request invoked last.
    let mut engine = engine(
        &[(
            "main.js",
            "export async function job(_, ctx) { await ctx.call('x.y'); const t = Date.now(); while (Date.now() - t < 120) {} return 'done'; }\nexport function quick() { return 1; }",
        )],
        &[],
    );
    let out = engine.handle(HostToGuest::Invoke { req_id: 1, handler: "job".into(), args: json!(null), turn_budget_ms: 2000 });
    let [GuestToHost::Call { call_id, .. }] = out.as_slice() else { panic!("{out:?}") };
    let call_id = *call_id;
    let out = engine.handle(HostToGuest::Invoke { req_id: 2, handler: "quick".into(), args: json!(null), turn_budget_ms: 50 });
    assert_eq!(result_of(&out, 2), Some(Ok(json!(1))));
    let out = engine.handle(HostToGuest::CallReply { call_id, result: Ok(json!(null)) });
    assert_eq!(result_of(&out, 1), Some(Ok(json!("done"))), "{out:?}");
}

#[test]
fn events_reach_their_listeners() {
    let mut engine = engine(
        &[(
            "main.js",
            "let seen = [];\nexport function setup(_, ctx) { ctx.on('game.added', (g) => { seen.push(g.id); }); ctx.on('game.added', async (g) => { seen.push('async ' + g.id); }); }\nexport function log() { return seen; }",
        )],
        &[],
    );
    assert_eq!(result_of(&engine.handle(invoke(1, "setup", json!(null))), 1), Some(Ok(json!(null))));
    let out =
        engine.handle(HostToGuest::Event { req_id: 2, name: "game.added".into(), payload: json!({ "id": "g1" }), turn_budget_ms: 200 });
    assert_eq!(result_of(&out, 2), Some(Ok(json!(null))));
    let out = engine.handle(HostToGuest::Event { req_id: 3, name: "nobody.listens".into(), payload: json!(null), turn_budget_ms: 200 });
    assert_eq!(result_of(&out, 3), Some(Ok(json!(null))));
    assert_eq!(result_of(&engine.handle(invoke(4, "log", json!(null))), 4), Some(Ok(json!(["g1", "async g1"]))));
}

#[test]
fn an_exported_on_event_hears_every_event_without_registering() {
    // A process started by the event itself: no handler ran before it.
    let mut engine = engine(
        &[(
            "main.js",
            "let seen = [];\nexport async function onEvent({ name, payload }, ctx) { seen.push(name + ':' + (payload?.key ?? '')); }\nexport function log() { return seen; }",
        )],
        &[],
    );
    let out = engine.handle(HostToGuest::Event {
        req_id: 1,
        name: "game.started".into(),
        payload: json!({ "key": "steam_1" }),
        turn_budget_ms: 200,
    });
    assert_eq!(result_of(&out, 1), Some(Ok(json!(null))));
    let out = engine.handle(HostToGuest::Event { req_id: 2, name: "startup".into(), payload: json!(null), turn_budget_ms: 200 });
    assert_eq!(result_of(&out, 2), Some(Ok(json!(null))));
    assert_eq!(result_of(&engine.handle(invoke(3, "log", json!(null))), 3), Some(Ok(json!(["game.started:steam_1", "startup:"]))));
}

#[test]
fn timers_wait_at_least_their_floor_and_are_capped() {
    let mut engine = engine(
        &[(
            "main.js",
            "export let fired = [];\nexport function arm() { setTimeout(() => fired.push('a'), 0); const b = setTimeout(() => fired.push('b'), 0); clearTimeout(b); }\nexport function many() { for (let i = 0; i < 40; i++) setTimeout(() => {}, 1000); }\nexport function read() { return fired; }",
        )],
        &[],
    );
    let armed = Instant::now();
    engine.handle(invoke(1, "arm", json!(null)));
    let due = engine.next_timer().unwrap();
    assert!(due >= armed + MIN_TIMER_DELAY, "the floor holds");
    assert!(engine.run_timers().is_empty());
    assert_eq!(result_of(&engine.handle(invoke(2, "read", json!(null))), 2), Some(Ok(json!([]))), "not due yet");
    std::thread::sleep(due.saturating_duration_since(Instant::now()) + Duration::from_millis(10));
    engine.run_timers();
    assert!(engine.next_timer().is_none());
    assert_eq!(result_of(&engine.handle(invoke(3, "read", json!(null))), 3), Some(Ok(json!(["a"]))));
    let out = engine.handle(invoke(4, "many", json!(null)));
    assert!(matches!(result_of(&out, 4), Some(Err(m)) if m.contains("RangeError") && m.contains(&MAX_TIMERS.to_string())), "{out:?}");
}

#[test]
fn the_engine_reads_documents_and_keeps_none_when_idle() {
    let mut engine = engine(
        &[(
            "main.js",
            "let kept;\nexport function parse(feed, ctx) { kept = ctx.xml.parse(feed); return kept.all('item').map((i) => i.text('title')); }\nexport function stale() { return kept.text('title'); }\nexport function page(text, ctx) { return ctx.html.parse(text).text('h1'); }",
        )],
        &[],
    );
    let feed = "<rss><channel><item><title>A</title></item><item><title>B</title></item></channel></rss>";
    assert_eq!(result_of(&engine.handle(invoke(1, "parse", json!(feed))), 1), Some(Ok(json!(["A", "B"]))));
    assert_eq!(result_of(&engine.handle(invoke(2, "stale", json!(null))), 2), Some(Ok(json!(null))), "dropped when idle");
    assert_eq!(result_of(&engine.handle(invoke(3, "page", json!("<h1> Hi </h1>"))), 3), Some(Ok(json!("Hi"))));
}

#[test]
fn activation_fails_cleanly() {
    let e = PersistentEngine::activate(&package(&[("main.js", "for (;;) {}")]), "main.js", 16 << 20, &[]).err().unwrap();
    assert!(e.contains("longer than"), "{e}");
    let e = PersistentEngine::activate(&package(&[("main.js", "throw new Error('nope');")]), "main.js", 16 << 20, &[]).err().unwrap();
    assert!(e.contains("nope"), "{e}");
    let e = PersistentEngine::activate(
        &package(&[("main.js", "import { call } from 'heronite:library';\nawait call('get');")]),
        "main.js",
        16 << 20,
        &["library".into()],
    )
    .err()
    .unwrap();
    assert!(e.contains("cannot be awaited"), "{e}");
}

#[test]
fn shutdown_fails_what_is_pending() {
    let mut engine = engine(&[("main.js", "export function wait(_, ctx) { return ctx.call('slow.op'); }")], &[]);
    engine.handle(invoke(1, "wait", json!(null)));
    let out = engine.handle(HostToGuest::Shutdown);
    assert!(matches!(result_of(&out, 1), Some(Err(m)) if m.contains("shutting down")));
    assert!(engine.is_shut_down());
    assert!(engine.handle(invoke(2, "wait", json!(null))).is_empty());
    assert!(matches!(engine.heartbeat(), GuestToHost::Heartbeat { heap_bytes } if heap_bytes > 0));
}

#[test]
fn the_persistent_sandbox_has_no_eval_and_imports_only_its_package() {
    let mut engine = engine(
        &[
            (
                "main.js",
                "export function probe() { const out = []; for (const code of [() => eval('1'), () => new Function('return 1')()]) { try { code(); out.push('ran'); } catch (e) { out.push(String(e)); } } return out; }\nexport async function lazy() { return (await import('./later.js')).value; }\nexport async function outside() { try { await import('../x.js'); return 'ran'; } catch (e) { return String(e); } }",
            ),
            ("later.js", "export const value = 'loaded later';"),
        ],
        &[],
    );
    let out = result_of(&engine.handle(invoke(1, "probe", json!(null))), 1).unwrap().unwrap();
    assert!(out.as_array().unwrap().iter().all(|r| r.as_str().unwrap().contains("not supported")), "{out}");
    assert_eq!(result_of(&engine.handle(invoke(2, "lazy", json!(null))), 2), Some(Ok(json!("loaded later"))));
    let out = result_of(&engine.handle(invoke(3, "outside", json!(null))), 3).unwrap().unwrap();
    assert!(out.as_str().unwrap().contains("leaves the package"), "{out}");
}

/// The request a call of `out` belongs to.
fn call_req(out: &[GuestToHost]) -> Vec<(u64, String)> {
    out.iter()
        .filter_map(|m| match m {
            GuestToHost::Call { req_id, op, .. } => Some((*req_id, op.clone())),
            _ => None,
        })
        .collect()
}

#[test]
fn a_host_call_names_the_request_it_belongs_to_even_after_an_await() {
    let mut engine = engine(
        &[(
            "main.js",
            "export async function flow(_, ctx) {\n  await ctx.call('a.first');\n  await new Promise((r) => setTimeout(r, 100));\n  await ctx.call('a.second');\n  return 'done';\n}\nexport async function other(_, ctx) { await ctx.call('b.only'); }\nexport function ping(_, ctx) { ctx.call('c.sync'); }",
        )],
        &[],
    );
    let out = engine.handle(invoke(11, "flow", json!(null)));
    assert_eq!(call_req(&out), [(11, "a.first".to_owned())]);
    let first = match &out[0] {
        GuestToHost::Call { call_id, .. } => *call_id,
        other => panic!("{other:?}"),
    };
    // Another request calls in between: its own number.
    let out = engine.handle(invoke(12, "other", json!(null)));
    assert_eq!(call_req(&out), [(12, "b.only".to_owned())]);
    // The answer wakes request 11; its next call (after a timer) is still 11's.
    assert!(call_req(&engine.handle(HostToGuest::CallReply { call_id: first, result: Ok(json!(1)) })).is_empty());
    std::thread::sleep(Duration::from_millis(150));
    let out = engine.run_timers();
    assert_eq!(call_req(&out), [(11, "a.second".to_owned())]);
    // A call made in a synchronous handler.
    assert_eq!(call_req(&engine.handle(invoke(13, "ping", json!(null)))), [(13, "c.sync".to_owned())]);
}

#[test]
fn a_module_refuses_a_method_the_host_did_not_list() {
    let files = package(&[(
        "main.js",
        "import library from 'heronite:library';\nimport store from 'heronite:store';\nexport async function good() { return await library.get({ id: 1 }); }\nexport async function nested() { return await store.game.get({ key: 'k' }); }\nexport async function bad() { return await library.explode({}); }\nexport async function worse() { return await store.game.explode({}); }",
    )]);
    let granted = vec!["library".to_owned(), "store".to_owned()];
    let ops = vec!["library.get".to_owned(), "library.query".to_owned(), "store.game.get".to_owned(), "store.sync".to_owned()];
    let mut engine = PersistentEngine::activate_with_ops(&files, "main.js", 16 << 20, &granted, &ops).unwrap();
    let out = engine.handle(invoke(1, "good", json!(null)));
    assert_eq!(call_req(&out), [(1, "library.get".to_owned())]);
    let out = engine.handle(invoke(2, "nested", json!(null)));
    assert_eq!(call_req(&out), [(2, "store.game.get".to_owned())]);
    let out = engine.handle(invoke(3, "bad", json!(null)));
    let Some(Err(e)) = result_of(&out, 3) else { panic!("{out:?}") };
    assert!(e.contains("heronite:library has no method \"explode\"") && e.contains("get, query"), "{e}");
    assert!(call_req(&out).is_empty(), "nothing was sent to the host");
    let out = engine.handle(invoke(4, "worse", json!(null)));
    let Some(Err(e)) = result_of(&out, 4) else { panic!("{out:?}") };
    assert!(e.contains("has no method \"game.explode\""), "{e}");
    // Without a list (an older host) any method goes through, as before.
    let mut open = PersistentEngine::activate(&files, "main.js", 16 << 20, &granted).unwrap();
    assert_eq!(call_req(&open.handle(invoke(5, "bad", json!(null)))), [(5, "library.explode".to_owned())]);
}

#[test]
fn a_turn_over_budget_is_flagged_for_the_host() {
    let mut engine = engine(
        &[(
            "main.js",
            "export function spin() { for (;;) {} }\nexport function oops() { throw new Error('ran longer than its turn budget'); }",
        )],
        &[],
    );
    let flag = |out: &[GuestToHost], id: u64| {
        out.iter().find_map(|m| match m {
            GuestToHost::InvokeResult { req_id, over_budget, .. } if *req_id == id => Some(*over_budget),
            _ => None,
        })
    };
    assert_eq!(
        flag(&engine.handle(HostToGuest::Invoke { req_id: 1, handler: "spin".into(), args: json!(null), turn_budget_ms: 60 }), 1),
        Some(true)
    );
    assert_eq!(flag(&engine.handle(invoke(2, "oops", json!(null))), 2), Some(false), "what a script says is not the engine's word");
}

/// `sleep(ms)` for the scripts below: a promise a timer settles.
const SLEEP: &str = "const sleep = (ms) => new Promise((r) => setTimeout(r, ms));\n";

/// Waits until every timer set so far is due.
fn wait_for_timers(engine: &PersistentEngine) {
    let last = engine.state.timers.borrow().iter().map(|t| t.due).max().unwrap();
    std::thread::sleep(last.saturating_duration_since(Instant::now()) + Duration::from_millis(10));
}

/// Runs timers while one is due, as the process's loop does.
fn run_due_timers(engine: &mut PersistentEngine) -> Vec<GuestToHost> {
    let mut out = Vec::new();
    while engine.next_timer().is_some_and(|t| t <= Instant::now()) {
        out.extend(engine.run_timers());
    }
    out
}

/// Whether the answer of `req_id` among `out` says it ran over its budget.
fn over_budget_of(out: &[GuestToHost], id: u64) -> Option<bool> {
    out.iter().find_map(|m| match m {
        GuestToHost::InvokeResult { req_id, over_budget, .. } if *req_id == id => Some(*over_budget),
        _ => None,
    })
}

#[test]
fn a_timer_that_runs_over_fails_its_own_request_only() {
    let mut engine = engine(
        &[(
            "main.js",
            &format!("{SLEEP}export async function culprit() {{ await sleep(100); for (;;) {{}} }}\nexport async function innocent() {{ await sleep(100); return 'ok'; }}"),
        )],
        &[],
    );
    // The culprit's timer is due first, the innocent's right after.
    engine.handle(HostToGuest::Invoke { req_id: 1, handler: "culprit".into(), args: json!(null), turn_budget_ms: 50 });
    engine.handle(HostToGuest::Invoke { req_id: 2, handler: "innocent".into(), args: json!(null), turn_budget_ms: 500 });
    wait_for_timers(&engine);
    let out = run_due_timers(&mut engine);
    assert!(matches!(result_of(&out, 1), Some(Err(m)) if m.contains("turn budget (50 ms)")), "{out:?}");
    assert_eq!(over_budget_of(&out, 1), Some(true));
    assert_eq!(result_of(&out, 2), Some(Ok(json!("ok"))), "{out:?}");
    assert!(engine.requests.is_empty(), "nothing is left pending");
}

#[test]
fn each_timer_runs_with_its_requests_budget() {
    // 120 ms of work after the timer: within the job's 2 s, past the 50 ms
    // of the request whose timer is due first.
    let mut engine = engine(
        &[(
            "main.js",
            &format!("{SLEEP}export async function quick() {{ await sleep(100); return 'quick'; }}\nexport async function job() {{ await sleep(100); const t = Date.now(); while (Date.now() - t < 120) {{}} return 'done'; }}"),
        )],
        &[],
    );
    engine.handle(HostToGuest::Invoke { req_id: 1, handler: "quick".into(), args: json!(null), turn_budget_ms: 50 });
    engine.handle(HostToGuest::Invoke { req_id: 2, handler: "job".into(), args: json!(null), turn_budget_ms: 2000 });
    wait_for_timers(&engine);
    let out = run_due_timers(&mut engine);
    assert_eq!(result_of(&out, 1), Some(Ok(json!("quick"))), "{out:?}");
    assert_eq!(result_of(&out, 2), Some(Ok(json!("done"))), "{out:?}");
}

#[test]
fn a_due_timer_waits_for_the_next_run_when_one_before_it_ran_over() {
    let mut engine = engine(
        &[(
            "main.js",
            "let fired = false;\nexport function arm() { setTimeout(() => { for (;;) {} }, 0); setTimeout(() => { fired = true; }, 0); return new Promise(() => {}); }\nexport function read() { return fired; }",
        )],
        &[],
    );
    engine.handle(HostToGuest::Invoke { req_id: 1, handler: "arm".into(), args: json!(null), turn_budget_ms: 50 });
    wait_for_timers(&engine);
    let out = engine.run_timers();
    assert!(matches!(result_of(&out, 1), Some(Err(m)) if m.contains("turn budget (50 ms)")), "{out:?}");
    assert!(engine.next_timer().is_some_and(|t| t <= Instant::now()), "the second timer is still due");
    engine.run_timers();
    assert!(engine.next_timer().is_none());
    assert_eq!(result_of(&engine.handle(invoke(2, "read", json!(null))), 2), Some(Ok(json!(true))));
}

#[test]
fn a_run_of_timers_runs_one() {
    // A host line waiting is read between two timers, not after them all.
    let mut engine = engine(
        &[("main.js", "let fired = 0;\nexport function arm() { for (let i = 0; i < 3; i++) setTimeout(() => { fired++; }, 0); }\nexport function read() { return fired; }")],
        &[],
    );
    engine.handle(invoke(1, "arm", json!(null)));
    wait_for_timers(&engine);
    engine.run_timers();
    assert_eq!(result_of(&engine.handle(invoke(2, "read", json!(null))), 2), Some(Ok(json!(1))));
    run_due_timers(&mut engine);
    assert_eq!(result_of(&engine.handle(invoke(3, "read", json!(null))), 3), Some(Ok(json!(3))));
}

#[test]
fn a_timer_whose_request_is_gone_has_the_default_budget() {
    // 120 ms of work: past the 50 ms of the request that set the timer
    // (gone by then), within the default.
    let mut engine = engine(
        &[("main.js", "let done = false;\nexport function arm() { setTimeout(() => { const t = Date.now(); while (Date.now() - t < 120) {} done = true; }, 0); }\nexport function read() { return done; }")],
        &[],
    );
    engine.handle(HostToGuest::Invoke { req_id: 1, handler: "arm".into(), args: json!(null), turn_budget_ms: 50 });
    wait_for_timers(&engine);
    engine.run_timers();
    assert_eq!(result_of(&engine.handle(invoke(2, "read", json!(null))), 2), Some(Ok(json!(true))));
}

/// The ids of the host calls among `out`.
fn call_ids(out: &[GuestToHost]) -> Vec<u64> {
    out.iter()
        .filter_map(|m| match m {
            GuestToHost::Call { call_id, .. } => Some(*call_id),
            _ => None,
        })
        .collect()
}

#[test]
fn a_cancelled_requests_host_call_still_answers_the_others_waiting_on_it() {
    let mut engine = engine(
        &[(
            "main.js",
            "let cache;\nconst lib = (ctx) => (cache ??= ctx.call('library.get'));\nexport async function a(_, ctx) { return (await lib(ctx)).n; }\nexport async function b(_, ctx) { return (await lib(ctx)).n + 1; }",
        )],
        &[],
    );
    let ids = call_ids(&engine.handle(invoke(1, "a", json!(null))));
    assert_eq!(ids.len(), 1);
    assert!(call_ids(&engine.handle(invoke(2, "b", json!(null)))).is_empty(), "it shares the cached call");
    assert!(engine.handle(HostToGuest::Cancel { req_id: 1 }).is_empty());
    assert_eq!(engine.requests.iter().map(|r| r.req_id).collect::<Vec<_>>(), [2], "request 1 is gone");
    assert_eq!(engine.state.calls.borrow().values().map(|(_, owner)| *owner).collect::<Vec<_>>(), [0], "its call is ownerless");
    let out = engine.handle(HostToGuest::CallReply { call_id: ids[0], result: Ok(json!({ "n": 41 })) });
    assert_eq!(result_of(&out, 2), Some(Ok(json!(42))), "{out:?}");
    assert_eq!(result_of(&out, 1), None, "nothing is sent for a cancelled request");
    assert_eq!(result_of(&engine.handle(invoke(3, "b", json!(null))), 3), Some(Ok(json!(42))));
}

#[test]
fn a_cancelled_requests_timer_still_runs_for_the_others_behind_it() {
    // A queue of steps, each after a wait: request 2's step comes after the
    // timer request 1 set.
    let mut engine = engine(
        &[("main.js", &format!("{SLEEP}let chain = Promise.resolve();\nconst limited = (f) => (chain = chain.then(() => sleep(100)).then(f));\nexport function go(n) {{ return limited(() => n); }}"))],
        &[],
    );
    engine.handle(invoke(1, "go", json!(1)));
    engine.handle(invoke(2, "go", json!(2)));
    engine.handle(HostToGuest::Cancel { req_id: 1 });
    assert!(engine.state.timers.borrow().iter().all(|t| t.owner == 0), "its timer is ownerless");
    let mut out = Vec::new();
    while engine.next_timer().is_some() {
        wait_for_timers(&engine);
        out.extend(run_due_timers(&mut engine));
    }
    assert_eq!(result_of(&out, 2), Some(Ok(json!(2))), "{out:?}");
    assert_eq!(result_of(&out, 1), None);
    assert!(engine.requests.is_empty());
}

#[test]
fn reading_a_result_that_queues_jobs_does_not_poison_the_engine() {
    let mut engine = engine(
        &[(
            "main.js",
            "let open;\nconst gate = new Promise((r) => { open = r; });\nexport function wait(_, ctx) { return ctx.call('x.y'); }\nexport async function opened() { await gate; return 'opened'; }\nexport function view() { return { get items() { Promise.resolve().then(() => {}); open(); return [1, 2]; } }; }\nexport async function bad() { const e = new Error('x'); Object.defineProperty(e, 'message', { get() { Promise.resolve().then(() => {}); return 'm'; } }); throw e; }",
        )],
        &[],
    );
    engine.handle(invoke(1, "wait", json!(null)));
    engine.handle(invoke(2, "opened", json!(null)));
    let out = engine.handle(invoke(3, "view", json!(null)));
    assert_eq!(result_of(&out, 3), Some(Ok(json!({ "items": [1, 2] }))));
    assert_eq!(result_of(&out, 2), Some(Ok(json!("opened"))), "what the getter set off ran in the same turn: {out:?}");
    let out = engine.handle(invoke(4, "bad", json!(null)));
    assert!(matches!(result_of(&out, 4), Some(Err(m)) if m.contains('m')), "{out:?}");
    assert!(!engine.is_poisoned());
    assert_eq!(engine.requests.iter().map(|r| r.req_id).collect::<Vec<_>>(), [1], "the request waiting on the host is untouched");
}

#[test]
fn work_left_running_after_loading_fails_activation() {
    let e = PersistentEngine::activate(
        &package(&[("main.js", "const f = () => { Promise.resolve().then(f); };\nf();\nexport function quick() { return 'ok'; }")]),
        "main.js",
        16 << 20,
        &[],
    )
    .err()
    .unwrap();
    assert!(e.contains("after they loaded"), "{e}");
    // A load that sets off a few steps is fine; they ran before any request.
    let mut engine = engine(
        &[("main.js", "let ready = false;\nPromise.resolve().then(() => { ready = true; });\nexport function read() { return ready; }")],
        &[],
    );
    assert_eq!(result_of(&engine.handle(invoke(1, "read", json!(null))), 1), Some(Ok(json!(true))));
}

#[test]
fn jobs_that_do_not_run_out_poison_the_engine() {
    let mut engine = engine(
        &[(
            "main.js",
            "// One chain more every 256 steps: more than the interrupt stops.\nlet n = 0;\nconst f = () => { n++; Promise.resolve().then(f); if ((n & 255) === 0) Promise.resolve().then(f); };\nexport function storm() { f(); for (;;) {} }\nexport function wait(_, ctx) { return ctx.call('x.y'); }\nexport function quick() { return 'ok'; }",
        )],
        &[],
    );
    engine.handle(invoke(1, "wait", json!(null)));
    let out = engine.handle(HostToGuest::Invoke { req_id: 2, handler: "storm".into(), args: json!(null), turn_budget_ms: 50 });
    assert!(matches!(result_of(&out, 2), Some(Err(m)) if m.contains("turn budget (50 ms)")), "{out:?}");
    assert_eq!(over_budget_of(&out, 2), Some(true));
    assert!(matches!(result_of(&out, 1), Some(Err(m)) if m.contains("started again")), "{out:?}");
    assert_eq!(over_budget_of(&out, 1), Some(false), "it did not run over");
    assert!(matches!(out.last(), Some(GuestToHost::Error { message }) if message.contains("do not run out")), "{out:?}");
    assert!(engine.is_poisoned() && engine.is_shut_down());
    assert_eq!(engine.exit_code(), proto::EXIT_POISONED_COUNTED, "request 2 failed over its budget");
    assert!(engine.handle(invoke(3, "quick", json!(null))).is_empty(), "no next request fails on its time");
}

#[test]
fn the_turn_clock_tells_how_late_a_turn_is() {
    let clock = TurnClock::default();
    assert!(!clock.overrun(Instant::now() + Duration::from_secs(60), Duration::from_secs(2)), "no turn");
    let deadline = Instant::now() + Duration::from_millis(50);
    clock.set(Some(deadline));
    assert!(clock.deadline().is_some_and(|d| d.saturating_duration_since(deadline) < Duration::from_micros(1)));
    assert!(!clock.overrun(deadline, Duration::from_secs(2)));
    assert!(!clock.overrun(deadline + Duration::from_secs(1), Duration::from_secs(2)));
    assert!(clock.overrun(deadline + Duration::from_secs(3), Duration::from_secs(2)));
    clock.set(None);
    assert!(!clock.overrun(deadline + Duration::from_secs(3), Duration::from_secs(2)));
    // The engine's clock runs only during a turn.
    let mut engine = engine(&[("main.js", "export function ok() { return 1; }")], &[]);
    engine.handle(invoke(1, "ok", json!(null)));
    assert_eq!(engine.turn_clock().deadline(), None);
}

#[test]
fn host_calls_after_timers_name_their_own_requests() {
    let mut engine = engine(
        &[(
            "main.js",
            &format!("{SLEEP}export async function one(_, ctx) {{ await sleep(100); await ctx.call('a.one'); }}\nexport async function two(_, ctx) {{ await sleep(100); await ctx.call('b.two'); }}"),
        )],
        &[],
    );
    engine.handle(invoke(1, "one", json!(null)));
    engine.handle(invoke(2, "two", json!(null)));
    wait_for_timers(&engine);
    let out = run_due_timers(&mut engine);
    assert_eq!(call_req(&out), [(1, "a.one".to_owned()), (2, "b.two".to_owned())]);
}

#[test]
fn a_request_stopped_in_another_turn_ends_when_the_host_cancels_it() {
    // Both wait on one promise; the turn that opens it runs the first one's
    // loop, the second one's short step, and goes over.
    let mut engine = engine(
        &[(
            "main.js",
            "let open;\nconst gate = new Promise((r) => { open = r; });\nexport async function spin() { await gate; for (;;) {} }\nexport async function wait() { await gate; return 'ok'; }\nexport function opens() { open(); }",
        )],
        &[],
    );
    engine.handle(invoke(1, "spin", json!(null)));
    engine.handle(invoke(2, "wait", json!(null)));
    let out = engine.handle(HostToGuest::Invoke { req_id: 3, handler: "opens".into(), args: json!(null), turn_budget_ms: 50 });
    assert!(matches!(result_of(&out, 3), Some(Err(m)) if m.contains("turn budget (50 ms)")), "the turn's request: {out:?}");
    assert_eq!(result_of(&out, 2), Some(Ok(json!("ok"))), "the step left in the queue still ran: {out:?}");
    // The loop was stopped: request 1 can no longer settle.
    assert_eq!(result_of(&out, 1), None);
    assert_eq!(engine.requests.iter().map(|r| r.req_id).collect::<Vec<_>>(), [1]);
    assert!(engine.handle(HostToGuest::Cancel { req_id: 1 }).is_empty());
    assert!(engine.requests.is_empty());
    assert!(engine.handle(HostToGuest::Cancel { req_id: 9 }).is_empty(), "a request it does not know");
}

#[test]
fn a_lone_surrogate_leaves_the_engine_as_a_replacement_character() {
    let mut engine = engine(
        &[(
            "main.js",
            "const half = '😀'.slice(0, 1);\nexport function text() { return { text: half + 'x😀', ['k' + '😀'.slice(1)]: 1 }; }\nexport function send(_, ctx) { ctx.call('x.y', [half]); }",
        )],
        &[],
    );
    let out = engine.handle(invoke(1, "text", json!(null)));
    assert_eq!(result_of(&out, 1), Some(Ok(json!({ "text": "\u{FFFD}x😀", "k\u{FFFD}": 1 }))), "{out:?}");
    let out = engine.handle(invoke(2, "send", json!(null)));
    let [GuestToHost::Call { args, .. }, ..] = out.as_slice() else { panic!("{out:?}") };
    assert_eq!(args, &json!(["\u{FFFD}"]));
}

/// A small engine (8 MB) for running out of memory.
fn small_engine(main: &str) -> PersistentEngine {
    PersistentEngine::activate(&package(&[("main.js", main)]), "main.js", 8 << 20, &[]).unwrap()
}

/// A script line that allocates until the engine has no memory left.
const GROW: &str = "const a = []; for (;;) a.push('x'.repeat(10000) + a.length);";

#[test]
fn a_host_answer_that_does_not_fit_fails_the_call() {
    // Pages kept until the next one no longer fits: the call that brings
    // it fails, and the script can still answer.
    let mut engine = small_engine(
        "export async function run(_, ctx) { const all = []; try { for (;;) all.push(await ctx.call('q.page')); } catch (e) { all.length = 0; return 'caught ' + e; } }",
    );
    let page: Vec<_> = (0..500).map(|i| json!({ "t": format!("title {i} ").repeat(200), "k": i })).collect();
    let started = Instant::now();
    let mut out = engine.handle(invoke(1, "run", json!(null)));
    for _ in 0..100 {
        if let Some(result) = result_of(&out, 1) {
            assert!(matches!(&result, Ok(v) if v.as_str().unwrap().contains("out of memory")), "{result:?}");
            assert!(started.elapsed() < Duration::from_secs(10));
            assert!(!engine.is_poisoned());
            return;
        }
        let [GuestToHost::Call { call_id, .. }] = out.as_slice() else { panic!("no call and no answer: {out:?}") };
        out = engine.handle(HostToGuest::CallReply { call_id: *call_id, result: Ok(json!(page)) });
    }
    panic!("request 1 never answered");
}

#[test]
fn a_handler_out_of_memory_fails_its_request() {
    let mut engine = small_engine(&format!("export function grow() {{ {GROW} }}\nexport async function later() {{ await null; {GROW} }}\nexport function ok() {{ return 'ok'; }}"));
    for (id, handler) in [(1, "grow"), (2, "later")] {
        let out = engine.handle(invoke(id, handler, json!(null)));
        assert!(matches!(result_of(&out, id), Some(Err(m)) if out_of_memory(&m)), "{handler}: {out:?}");
    }
    assert_eq!(result_of(&engine.handle(invoke(3, "ok", json!(null))), 3), Some(Ok(json!("ok"))), "the engine goes on");
}

#[test]
fn a_timer_out_of_memory_fails_its_request() {
    // The timer was to settle the wait; it ran out of memory first.
    let mut engine = small_engine(&format!(
        "export function wait() {{ return new Promise((resolve) => setTimeout(() => {{ {GROW} resolve(); }}, 0)); }}\nexport function ok() {{ return 'ok'; }}"
    ));
    assert!(engine.handle(invoke(1, "wait", json!(null))).is_empty());
    wait_for_timers(&engine);
    let started = Instant::now();
    let out = run_due_timers(&mut engine);
    assert!(matches!(result_of(&out, 1), Some(Err(m)) if m.contains("out of memory")), "{out:?}");
    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(engine.requests.is_empty());
    assert_eq!(result_of(&engine.handle(invoke(2, "ok", json!(null))), 2), Some(Ok(json!("ok"))));
}

#[test]
fn a_cancelled_requests_own_loop_is_stopped_past_its_share() {
    let mut engine = engine(&[("main.js", "export async function loop(_, ctx) { for (;;) await ctx.call('x.y'); }")], &[]);
    let mut ids = call_ids(&engine.handle(invoke(1, "loop", json!(null))));
    engine.handle(HostToGuest::Cancel { req_id: 1 });
    let mut replies = 0;
    while let [call_id] = ids.as_slice() {
        let out = engine.handle(HostToGuest::CallReply { call_id: *call_id, result: Ok(json!(1)) });
        replies += 1;
        assert!(replies <= OWNERLESS_CALLS + 1, "the loop went on");
        assert!(call_req(&out).iter().all(|(req, _)| *req == 0), "as no request's: {out:?}");
        ids = call_ids(&out);
        if ids.is_empty() {
            assert!(matches!(out.last(), Some(GuestToHost::Error { message }) if message.contains("host calls")), "{out:?}");
        }
    }
    assert!(engine.is_poisoned());
    assert_eq!(engine.exit_code(), proto::EXIT_POISONED);
}

#[test]
fn an_ownerless_turn_over_its_budget_poisons_the_engine() {
    // A timer whose request is gone spins: nothing would ever count it.
    let mut engine = engine(
        &[(
            "main.js",
            "function t() { setTimeout(t, 0); for (;;) {} }\nexport function start() { setTimeout(t, 0); return new Promise(() => {}); }",
        )],
        &[],
    );
    engine.handle(invoke(1, "start", json!(null)));
    engine.handle(HostToGuest::Cancel { req_id: 1 });
    wait_for_timers(&engine);
    let out = engine.run_timers();
    assert!(matches!(out.last(), Some(GuestToHost::Error { message }) if message.contains("no request waits for")), "{out:?}");
    assert_eq!(engine.exit_code(), proto::EXIT_POISONED);
    assert!(engine.next_timer().is_none(), "its timers went with it");
}

#[test]
fn ownerless_work_within_its_share_goes_on() {
    // Timers that outlive their request and ask the host now and then.
    let mut engine = engine(
        &[(
            "main.js",
            "let n = 0;\nexport function start(_, ctx) { const t = () => { n++; ctx.call('x.tick'); if (n < 5) setTimeout(t, 0); }; setTimeout(t, 0); }\nexport function count() { return n; }",
        )],
        &[],
    );
    assert_eq!(result_of(&engine.handle(invoke(1, "start", json!(null))), 1), Some(Ok(json!(null))));
    let mut calls = Vec::new();
    while engine.next_timer().is_some() {
        wait_for_timers(&engine);
        calls.extend(call_req(&run_due_timers(&mut engine)));
    }
    assert_eq!(calls.len(), 5);
    assert!(!engine.is_poisoned());
    assert_eq!(result_of(&engine.handle(invoke(2, "count", json!(null))), 2), Some(Ok(json!(5))));
}

#[test]
fn results_whose_getters_settle_the_next_all_answer_in_one_turn() {
    // Each result's getter settles the next request's wait: four rounds.
    let mut engine = engine(
        &[(
            "main.js",
            "const gate = () => { let open; const p = new Promise((r) => { open = r; }); return [p, open]; };\nconst [pB, oB] = gate(), [pC, oC] = gate(), [pD, oD] = gate();\nconst after = (open, v) => ({ get v() { Promise.resolve().then(() => open && open()); return v; } });\nexport function a() { return after(oB, 'a'); }\nexport function b() { return pB.then(() => after(oC, 'b')); }\nexport function c() { return pC.then(() => after(oD, 'c')); }\nexport function d() { return pD.then(() => after(null, 'd')); }",
        )],
        &[],
    );
    for (id, handler) in [(2, "b"), (3, "c"), (4, "d")] {
        assert!(engine.handle(invoke(id, handler, json!(null))).is_empty());
    }
    let out = engine.handle(invoke(1, "a", json!(null)));
    for (id, v) in [(1, "a"), (2, "b"), (3, "c"), (4, "d")] {
        assert_eq!(result_of(&out, id), Some(Ok(json!({ "v": v }))), "{out:?}");
    }
    assert!(!engine.rt.is_job_pending(), "nothing is left for the next request");
}
