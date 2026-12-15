use std::net::TcpListener;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::support::{endpoints, Http, Resp, Server};
use heronite_metadata_ext::engine::{session, CallError, HostEnv, Limit, Script};
use heronite_metadata_ext::net::{HostRule, RateLimiter};
use heronite_metadata_ext::Limits;
use serde_json::{json, Value};

const HOSTS: [&str; 1] = ["api.example.org"];

fn limits() -> Limits {
    Limits { time: Duration::from_millis(2500), ..Limits::default() }
}

fn env(http: Http) -> HostEnv {
    HostEnv {
        id: "hostile".into(),
        http,
        hosts: Arc::new(HOSTS.iter().map(|h| HostRule::parse(h).unwrap()).collect()),
        rate: Arc::new(RateLimiter::new(Duration::ZERO)),
        limits: limits(),
        settings: Arc::new(serde_json::Map::new()),
        language: "en".into(),
    }
}

fn run(env: &HostEnv, body: &str) -> Result<Value, CallError> {
    let source = format!("export async function find(game, ctx) {{\n{body}\n}}\nexport function fetch() {{ return null; }}\n");
    let script = Script::compile(&source, env).unwrap_or_else(|e| panic!("{e}"));
    session(&script, env, |c| c.call("find", Some(json!({})))).and_then(|r| r)
}

fn served() -> (Server, HostEnv) {
    let server = Server::start(|req| match req.path() {
        "/api.example.org/json" => Resp::json(json!({"ok": true})),
        _ => Resp::status(404),
    });
    let env = env(Http::new(endpoints(&server, &HOSTS)));
    (server, env)
}

#[test]
fn keys_count_against_the_text_a_script_may_return() {
    let started = Instant::now();
    let e = run(&env(Http::default()), r#"const k = "x".repeat(8 << 20); const o = {}; o[k] = 1; return new Array(40000).fill(o);"#)
        .unwrap_err();
    assert!(matches!(&e, CallError::Limit(Limit::Size, m) if m.contains("bytes of text")), "{e:?}");
    assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
    assert_eq!(run(&env(Http::default()), "return { a: 1, b: { c: 'd' } };").unwrap(), json!({"a": 1, "b": {"c": "d"}}));
}

#[test]
fn headers_query_and_form_are_bounded_before_they_are_copied() {
    let (server, env) = served();
    for (what, options) in [("headers", "{ headers: h }"), ("query", "{ query: h }"), ("form fields", "{ form: h }")] {
        let body = format!(
            r#"const b = "x".repeat(16e6); const h = {{}}; for (let i = 0; i < 2000; i++) h["a" + i] = b;
               await ctx.http.post("https://api.example.org/json", {options});"#
        );
        let started = Instant::now();
        let e = run(&env, &body).unwrap_err();
        assert!(matches!(&e, CallError::Script(m) if m.contains(&format!("the {what} of a request are larger"))), "{what}: {e:?}");
        assert!(started.elapsed() < Duration::from_secs(5), "{what}: {:?}", started.elapsed());
    }
    let e = run(&env, r#"await ctx.http.get("https://api.example.org/" + "x".repeat(1e6));"#).unwrap_err();
    assert!(matches!(&e, CallError::Script(m) if m.contains("too long")), "{e:?}");
    assert_eq!(server.count(|_| true), 0, "nothing was sent");
}

#[test]
fn a_name_of_this_computer_is_never_reached() {
    let mut env = env(Http::default());
    env.hosts = Arc::new(vec![HostRule { host: "localhost".into(), subdomains: false, http: true }]);
    let e = run(&env, "try { await ctx.http.get('http://localhost/admin'); } catch (e) {} return 'went on';").unwrap_err();
    assert!(matches!(&e, CallError::Denied(m) if m.contains("local network")), "{e:?}");
    assert!(e.is_failure());
}

fn silent() -> (TcpListener, Http) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    let http = Http::new(heronite_metadata::Endpoints { origins: vec![("https://api.example.org".into(), base)], ..Default::default() });
    (l, http)
}

#[test]
fn a_service_too_slow_to_answer_is_unreachable_not_a_failure() {
    let (listener, http) = silent();
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for s in listener.incoming().flatten() {
            held.push(s);
        }
    });
    let e = run(&env(http), "return (await ctx.http.get('https://api.example.org/json?key=secret')).json();").unwrap_err();
    assert!(matches!(e, CallError::Unreachable(_)), "{e:?}");
    assert!(!e.is_failure());
    assert!(!e.to_string().contains("secret"), "no query in the message: {e}");
}
