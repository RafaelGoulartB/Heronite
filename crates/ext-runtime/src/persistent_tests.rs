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
fn a_turn_over_budget_fails_only_its_own_request() {
    let mut engine = engine(
        &[("main.js", "export async function job(_, ctx) { await ctx.call('x.y'); return 'done'; }\nexport async function slow(_, ctx) { await ctx.call('x.z'); for (;;) {} }")],
        &[],
    );
    let out = engine.handle(HostToGuest::Invoke { req_id: 1, handler: "job".into(), args: json!(null), turn_budget_ms: 2000 });
    let [GuestToHost::Call { call_id: job_call, .. }] = out.as_slice() else { panic!("{out:?}") };
    let job_call = *job_call;
    let out = engine.handle(HostToGuest::Invoke { req_id: 2, handler: "slow".into(), args: json!(null), turn_budget_ms: 50 });
    let [GuestToHost::Call { call_id: slow_call, .. }] = out.as_slice() else { panic!("{out:?}") };
    let out = engine.handle(HostToGuest::CallReply { call_id: *slow_call, result: Ok(json!(null)) });
    assert!(matches!(result_of(&out, 2), Some(Err(m)) if m.contains("turn budget (50 ms)")), "{out:?}");
    assert_eq!(result_of(&out, 1), None, "the job is still pending: {out:?}");
    let out = engine.handle(HostToGuest::CallReply { call_id: job_call, result: Ok(json!(null)) });
    assert_eq!(result_of(&out, 1), Some(Ok(json!("done"))));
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

fn call_req(out: &[GuestToHost]) -> Vec<(u64, String)> {
    out.iter()
        .filter_map(|m| match m {
            GuestToHost::Call { req_id, op, .. } => Some((*req_id, op.clone())),
            _ => None,
        })
        .collect()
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
    let mut open = PersistentEngine::activate(&files, "main.js", 16 << 20, &granted).unwrap();
    assert_eq!(call_req(&open.handle(invoke(5, "bad", json!(null)))), [(5, "library.explode".to_owned())]);
}

const SLEEP: &str = "const sleep = (ms) => new Promise((r) => setTimeout(r, ms));\n";

fn wait_for_timers(engine: &PersistentEngine) {
    let last = engine.state.timers.borrow().iter().map(|t| t.due).max().unwrap();
    std::thread::sleep(last.saturating_duration_since(Instant::now()) + Duration::from_millis(10));
}

fn run_due_timers(engine: &mut PersistentEngine) -> Vec<GuestToHost> {
    let mut out = Vec::new();
    while engine.next_timer().is_some_and(|t| t <= Instant::now()) {
        out.extend(engine.run_timers());
    }
    out
}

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
    engine.handle(HostToGuest::Invoke { req_id: 1, handler: "culprit".into(), args: json!(null), turn_budget_ms: 50 });
    engine.handle(HostToGuest::Invoke { req_id: 2, handler: "innocent".into(), args: json!(null), turn_budget_ms: 500 });
    wait_for_timers(&engine);
    let out = run_due_timers(&mut engine);
    assert!(matches!(result_of(&out, 1), Some(Err(m)) if m.contains("turn budget (50 ms)")), "{out:?}");
    assert_eq!(over_budget_of(&out, 1), Some(true));
    assert_eq!(result_of(&out, 2), Some(Ok(json!("ok"))), "{out:?}");
    assert!(engine.requests.is_empty(), "nothing is left pending");
}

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

fn small_engine(main: &str) -> PersistentEngine {
    PersistentEngine::activate(&package(&[("main.js", main)]), "main.js", 8 << 20, &[]).unwrap()
}

#[test]
fn a_module_out_of_memory_after_await_reports_the_failure() {
    let files = package(&[("main.js", "await null; new ArrayBuffer(32 << 20);")]);
    let error = PersistentEngine::activate(&files, "main.js", 8 << 20, &[]).err().unwrap();
    assert!(out_of_memory(&error), "{error}");
}

const GROW: &str = "const a = []; for (;;) a.push('x'.repeat(10000) + a.length);";

#[test]
fn a_handler_out_of_memory_fails_its_request() {
    let mut engine = small_engine(&format!("export function grow() {{ {GROW} }}\nexport async function later() {{ await null; {GROW} }}\nexport function ok() {{ return 'ok'; }}"));
    for (id, handler) in [(1, "grow"), (2, "later")] {
        let out = engine.handle(invoke(id, handler, json!(null)));
        assert!(matches!(result_of(&out, id), Some(Err(m)) if out_of_memory(&m)), "{handler}: {out:?}");
        assert_eq!(over_budget_of(&out, id), Some(false));
    }
    assert_eq!(result_of(&engine.handle(invoke(3, "ok", json!(null))), 3), Some(Ok(json!("ok"))), "the engine goes on");
}

#[test]
fn two_failed_jobs_of_one_request_leave_the_other_request_running() {
    let mut engine = small_engine(
        "async function part() { await null; return new ArrayBuffer(32 << 20); }
         export function run() { return Promise.all([part(), part()]); }
         export function wait(_, ctx) { return ctx.call('x.y'); }
         export function ok() { return 'ok'; }",
    );
    let ids = call_ids(&engine.handle(invoke(1, "wait", json!(null))));
    let out = engine.handle(invoke(2, "run", json!(null)));
    assert!(matches!(result_of(&out, 2), Some(Err(m)) if out_of_memory(&m)), "{out:?}");
    assert_eq!(out.len(), 1, "{out:?}");
    let out = engine.handle(HostToGuest::CallReply { call_id: ids[0], result: Ok(json!(42)) });
    assert_eq!(result_of(&out, 1), Some(Ok(json!(42))));
    assert_eq!(result_of(&engine.handle(invoke(3, "ok", json!(null))), 3), Some(Ok(json!("ok"))));
}

#[test]
fn a_second_failed_reply_after_the_request_ended_does_not_stop_the_engine() {
    let mut engine = small_engine(
        "async function part(ctx) { await ctx.call('x.y'); return new ArrayBuffer(32 << 20); }
         export function run(_, ctx) { return Promise.all([part(ctx), part(ctx)]); }
         export function wait(_, ctx) { return ctx.call('z.w'); }
         export function ok() { return 'ok'; }",
    );
    let ids = call_ids(&engine.handle(invoke(1, "run", json!(null))));
    assert_eq!(ids.len(), 2);
    let other = call_ids(&engine.handle(invoke(2, "wait", json!(null))));
    let reply = |call_id| HostToGuest::CallReply { call_id, result: Ok(json!(42)) };
    let out = engine.handle(reply(ids[0]));
    assert!(matches!(result_of(&out, 1), Some(Err(m)) if out_of_memory(&m)), "{out:?}");
    assert!(engine.handle(reply(ids[1])).is_empty(), "the request has already failed");
    assert_eq!(result_of(&engine.handle(reply(other[0])), 2), Some(Ok(json!(42))));
    assert_eq!(result_of(&engine.handle(invoke(3, "ok", json!(null))), 3), Some(Ok(json!("ok"))));
}

#[test]
fn a_shared_reply_keeps_the_result_of_the_job_that_succeeded() {
    for (first, second, good, bad) in [("ok", "grow", 1, 2), ("grow", "ok", 2, 1)] {
        let mut engine = small_engine(
            "let cached;
             const shared = ctx => cached ??= ctx.call('x.y');
             export async function ok(_, ctx) { return await shared(ctx); }
             export async function grow(_, ctx) { await shared(ctx); return new ArrayBuffer(32 << 20); }
             export function wait(_, ctx) { return ctx.call('z.w'); }",
        );
        let ids = call_ids(&engine.handle(invoke(1, first, json!(null))));
        assert!(engine.handle(invoke(2, second, json!(null))).is_empty());
        let other = call_ids(&engine.handle(invoke(3, "wait", json!(null))));
        let out = engine.handle(HostToGuest::CallReply { call_id: ids[0], result: Ok(json!(42)) });
        assert_eq!(result_of(&out, good), Some(Ok(json!(42))), "{out:?}");
        assert!(matches!(result_of(&out, bad), Some(Err(m)) if out_of_memory(&m)), "{out:?}");
        assert_eq!(over_budget_of(&out, bad), Some(false));
        assert_eq!(result_of(&out, 3), None, "{out:?}");
        let out = engine.handle(HostToGuest::CallReply { call_id: other[0], result: Ok(json!(43)) });
        assert_eq!(result_of(&out, 3), Some(Ok(json!(43))));
    }
}

#[test]
fn an_ownerless_job_out_of_memory_stops_the_engine() {
    let mut engine = small_engine("export async function run(_, ctx) { await ctx.call('x.y'); return new ArrayBuffer(32 << 20); }");
    let ids = call_ids(&engine.handle(invoke(1, "run", json!(null))));
    assert_eq!(ids.len(), 1);
    assert!(engine.handle(HostToGuest::Cancel { req_id: 1 }).is_empty());
    let out = engine.handle(HostToGuest::CallReply { call_id: ids[0], result: Ok(json!(null)) });
    assert_eq!(result_of(&out, 1), None);
    assert!(matches!(out.last(), Some(GuestToHost::Error { message }) if out_of_memory(message)), "{out:?}");
    assert_eq!(engine.exit_code(), proto::EXIT_OUT_OF_MEMORY);
}

#[test]
fn an_ownerless_turn_over_its_budget_poisons_the_engine() {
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
