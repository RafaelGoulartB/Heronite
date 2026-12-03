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
