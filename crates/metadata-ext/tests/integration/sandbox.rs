use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::support::{endpoints, Http, Resp, Server};
use heronite_metadata_ext::engine::{session, CallError, HostEnv, Limit, Script};
use heronite_metadata_ext::net::{HostRule, RateLimiter};
use heronite_metadata_ext::{ExtensionError, Limits};
use serde_json::{json, Value};

const HOSTS: [&str; 2] = ["api.example.org", "other.example.org"];

fn quick() -> Limits {
    Limits { time: Duration::from_millis(1500), memory: 16 * 1024 * 1024, stack: 256 * 1024, requests: 5, ..Limits::default() }
}

fn env(http: Http, limits: Limits) -> HostEnv {
    let mut settings = serde_json::Map::new();
    settings.insert("token".into(), json!("mine"));
    settings.insert("hd".into(), json!(true));
    HostEnv {
        id: "test".into(),
        http,
        hosts: Arc::new(HOSTS.iter().map(|h| HostRule::parse(h).unwrap()).collect()),
        rate: Arc::new(RateLimiter::new(Duration::ZERO)),
        limits,
        settings: Arc::new(settings),
        language: "pt-BR".into(),
    }
}

fn module(body: &str) -> String {
    format!("export async function find(game, ctx) {{\n{body}\n}}\nexport function fetch() {{ return null; }}\n")
}

fn run_with(env: &HostEnv, body: &str, arg: Value) -> Result<Value, CallError> {
    let script = Script::compile(&module(body), env).unwrap_or_else(|e| panic!("{e}"));
    session(&script, env, |calls| calls.call("find", Some(arg))).and_then(|r| r)
}

fn run(body: &str) -> Result<Value, CallError> {
    run_with(&env(Http::default(), quick()), body, json!({}))
}

fn server() -> Server {
    Server::start(|req| {
        let path = req.path();
        match path {
            "/api.example.org/json" => Resp::json(json!({"ok": true, "q": req.query("q")})),
            "/api.example.org/echo" => Resp::json(json!({
                "ua": req.header("user-agent"),
                "auth": req.header("authorization"),
                "ct": req.header("content-type"),
                "method": req.method,
                "body": req.body,
            })),
            "/api.example.org/big" => Resp::raw_json(format!("\"{}\"", "x".repeat(3 * 1024 * 1024))),
            "/api.example.org/to-other" => Resp::status(302).with_header("location", "https://other.example.org/json"),
            "/api.example.org/to-evil" => Resp::status(302).with_header("location", "https://evil.example.com/steal"),
            "/api.example.org/to-ip" => Resp::status(301).with_header("location", "http://127.0.0.1/"),
            "/api.example.org/loop" => Resp::status(302).with_header("location", "/loop"),
            "/api.example.org/page" => Resp::html(
                "<html><body><h1 class='t'> Portal   2 </h1><ul><li><a href='/a'>A</a></li><li><a href='/b'>B</a></li></ul>\
                 <div id=info><span data-year='2011'>Released</span></div></body></html>",
            ),
            "/other.example.org/json" => Resp::json(json!({"other": true})),
            _ => Resp::status(404),
        }
    })
}

fn served() -> (Server, HostEnv) {
    let server = server();
    let env = env(Http::new(endpoints(&server, &HOSTS)), quick());
    (server, env)
}

#[test]
fn nothing_of_the_host_is_in_the_global_scope() {
    let names = run(r#"
        const probe = ["fetch", "XMLHttpRequest", "WebSocket", "require", "process", "std", "os", "Deno", "Bun",
            "navigator", "performance", "print", "console", "setTimeout", "setInterval", "ctx", "http",
            "__host", "WeakRef", "FinalizationRegistry", "importScripts", "module", "exports"];
        return probe.filter((n) => typeof globalThis[n] !== "undefined");
    "#)
    .unwrap();
    assert_eq!(names, json!([]), "host objects in the global scope");
    let all = run("return Object.getOwnPropertyNames(globalThis);").unwrap();
    let all: Vec<&str> = all.as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(all.contains(&"JSON") && all.contains(&"Promise"));
    assert!(!all.iter().any(|n| n.to_lowercase().contains("heronite") || n.to_lowercase().contains("rust")), "{all:?}");
}

#[test]
fn no_eval_and_no_function_constructor() {
    for code in [
        "eval('1 + 1')",
        "new Function('return 1')()",
        "(function () {}).constructor('return 1')()",
        "(async function () {}).constructor('return 1')()",
        "(function* () {}).constructor('yield 1')().next()",
        "Reflect.construct(Function, ['return 1'])()",
    ] {
        let r = run(&format!("try {{ {code}; return 'ran'; }} catch (e) {{ return String(e); }}")).unwrap();
        assert!(r.as_str().unwrap().contains("not supported"), "{code}: {r}");
    }
}

#[test]
fn no_modules_can_be_imported() {
    let env = env(Http::default(), quick());
    let static_import = "import * as os from 'os';\nexport function find() { return []; }\nexport function fetch() { return null; }";
    let e = Script::compile(static_import, &env).err().expect("an import is refused");
    assert!(matches!(e, ExtensionError::Script(_)), "{e:?}");
    let e = Script::compile("import x from './source.js';\nexport function find() {}\nexport function fetch() {}", &env).err();
    assert!(e.is_some(), "not even its own file");
    let r = run("try { await import('std'); return 'imported'; } catch (e) { return String(e); }").unwrap();
    assert_ne!(r, json!("imported"));
    assert!(matches!(run("return await import('os');"), Err(CallError::Script(_))));
    let e = Script::compile("export function find() { return []; }", &env).err().unwrap();
    assert!(e.to_string().contains("fetch"), "{e}");
    assert!(Script::compile("export function find( {", &env).is_err(), "a syntax error");
}

#[test]
fn a_poisoned_prototype_does_not_reach_the_host() {
    let (_server, env) = served();
    let r = run_with(
        &env,
        r#"
        JSON.parse = () => ({ forged: true });
        Object.defineProperty(Object.prototype, "title", { get() { return "from the prototype"; } });
        const r = await ctx.http.get("https://api.example.org/json", { query: { q: "a" } });
        const data = r.json();
        return { data, own: { toJSON() { return "replaced"; }, kept: 1 }, fn: () => 1, sym: Symbol("x") };
    "#,
        json!({}),
    )
    .unwrap();
    assert_eq!(r["data"], json!({"ok": true, "q": "a"}));
    assert_eq!(r["own"]["kept"], 1);
    assert!(r.get("fn").is_none() && r.get("sym").is_none(), "functions and symbols are not data");
    assert!(r.get("title").is_none(), "inherited properties are not read");
}

#[test]
fn an_endless_loop_is_stopped() {
    let started = Instant::now();
    let [plain, caught, jobs, backtracks] = std::thread::scope(|s| {
        [
            "while (true) {}",
            "try { while (true) {} } catch (e) {} return 'escaped';",
            "const spin = () => Promise.resolve().then(spin); await spin();",
            "return /^(a+)+$/.test('a'.repeat(40) + 'b');",
        ]
        .map(|code| s.spawn(move || run(code).unwrap_err()))
        .map(|call| call.join().unwrap())
    });
    assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
    for e in [plain, caught, backtracks] {
        assert!(matches!(e, CallError::Limit(Limit::Time, _)), "{e:?}");
    }
    assert!(matches!(jobs, CallError::Limit(Limit::Time | Limit::Memory | Limit::NeverSettled, _)), "{jobs:?}");
}

#[test]
fn a_huge_allocation_is_stopped() {
    for code in [
        "const a = []; while (true) a.push(new Array(1000).fill('xxxxxxxx'));",
        "let s = 'x'; while (true) s = s + s;",
        "return 'x'.repeat(1 << 29);",
        "return new ArrayBuffer(1 << 30);",
    ] {
        let e = run(code).unwrap_err();
        assert!(matches!(e, CallError::Limit(Limit::Memory | Limit::Time, _) | CallError::Script(_)), "{code}: {e:?}");
        assert!(!matches!(e, CallError::Script(ref m) if !m.contains("too long") && !m.contains("RangeError")), "{code}: {e:?}");
    }
}

#[test]
fn deep_recursion_is_stopped() {
    let e = run("function down(n) { return down(n + 1) + 1; } return down(0);").unwrap_err();
    assert!(matches!(e, CallError::Limit(Limit::Stack, _)), "{e:?}");
    assert_eq!(run("return 1 + 1;").unwrap(), json!(2));
}

#[test]
fn only_the_manifests_hosts_over_https() {
    let (server, env) = served();
    for (address, why) in [
        ("https://evil.example.com/", "another host"),
        ("https://api.example.org.evil.com/", "a look-alike"),
        ("http://api.example.org/json", "http when only https is declared"),
        ("https://user:secret@api.example.org/json", "credentials"),
        ("https://127.0.0.1/json", "an IP address"),
        ("https://[::1]/json", "an IPv6 address"),
        ("https://2130706433/json", "a number for an IP address"),
        ("https://api.example.org:8443/json", "another port"),
        ("file:///etc/passwd", "a file"),
        ("data:text/plain,hello", "a data address"),
    ] {
        let body = format!("try {{ await ctx.http.get({address:?}); }} catch (e) {{}} return 'went on';");
        let e = run_with(&env, &body, json!({})).unwrap_err();
        assert!(matches!(e, CallError::Denied(_)), "{why}: {e:?}");
    }
    assert_eq!(server.count(|_| true), 0, "nothing was sent");
}

#[test]
fn redirects_stay_within_the_hosts() {
    let (server, env) = served();
    let r =
        run_with(&env, "const r = await ctx.http.get('https://api.example.org/to-other'); return [r.status, r.url, r.json()];", json!({}))
            .unwrap();
    assert_eq!(r, json!([200, "https://other.example.org/json", {"other": true}]));
    for to in ["to-evil", "to-ip"] {
        let e = run_with(&env, &format!("return await ctx.http.get('https://api.example.org/{to}');"), json!({})).unwrap_err();
        assert!(matches!(e, CallError::Denied(_)), "{to}: {e:?}");
    }
    let e = run_with(&env, "return await ctx.http.get('https://api.example.org/loop');", json!({})).unwrap_err();
    assert!(matches!(e, CallError::Denied(_) | CallError::Limit(Limit::Requests, _)), "{e:?}");
    assert_eq!(server.count(|r| r.path().starts_with("/evil") || r.path() == "/"), 0);
}
