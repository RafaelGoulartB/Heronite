use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rquickjs::{Ctx, Object};
use serde_json::json;

use super::*;
use crate::{html, xml, Limits};

/// A host with nothing but `ctx.html` and `ctx.xml`, mapping errors the way
/// a metadata source does.
struct TestHost {
    watch: Arc<Watch>,
    limits: Limits,
    deadline: Cell<Instant>,
    html: Rc<RefCell<html::Docs>>,
    xml: Rc<RefCell<xml::XmlDocs>>,
}

impl SessionHost for TestHost {
    fn begin(&self) {
        self.deadline.set(Instant::now() + self.limits.time);
        self.watch.set_deadline(self.deadline.get());
        self.html.replace(html::Docs::default());
        self.xml.replace(xml::XmlDocs::default());
    }

    fn should_stop(&self) -> bool {
        Instant::now() >= self.deadline.get()
    }

    fn aborted(&self) -> Option<CallError> {
        None
    }

    fn error(&self, ctx: &Ctx<'_>, e: rquickjs::Error) -> CallError {
        let text = crate::describe(ctx, e);
        if text.contains("interrupted") {
            return CallError::Limit(Limit::Time, text);
        }
        if text.contains("out of memory") || text == "null" {
            return CallError::Limit(Limit::Memory, text);
        }
        if text.contains("stack overflow") || text.contains("call stack size exceeded") {
            return CallError::Limit(Limit::Stack, text);
        }
        CallError::Script(text)
    }

    fn time_limit(&self) -> Duration {
        self.limits.time
    }

    fn unreachable(&self) -> Option<String> {
        None
    }

    fn api<'js>(host: &Rc<Self>, ctx: &Ctx<'js>) -> rquickjs::Result<Object<'js>> {
        let api = Object::new(ctx.clone())?;
        api.set("html", html::api(ctx, &host.html)?)?;
        api.set("xml", xml::api(ctx, &host.xml)?)?;
        Ok(api)
    }
}

fn limits() -> Limits {
    Limits { time: Duration::from_millis(600), memory: 16 * 1024 * 1024, stack: 256 * 1024, ..Limits::default() }
}

/// Calls export `name` of `source` once, with `arg`.
fn call(id: &str, source: &str, name: &str, arg: Option<serde_json::Value>) -> Result<serde_json::Value, CallError> {
    let script = Script::compile("source.js", source).map_err(CallError::Script)?;
    let limits = limits();
    let host_limits = limits.clone();
    let name = name.to_owned();
    session(
        &script,
        id,
        &limits,
        move |watch| TestHost { watch, limits: host_limits, deadline: Cell::new(Instant::now()), html: Rc::default(), xml: Rc::default() },
        move |calls| calls.call(&name, arg),
    )?
}

#[test]
fn a_call_returns_its_promise_as_json() {
    let out = call(
        "ok",
        "export async function run(arg, ctx) { return { twice: arg.n * 2, list: [1, 'a', null] }; }",
        "run",
        Some(json!({ "n": 21 })),
    );
    // QuickJS multiplies as doubles: what comes back is 42.0.
    assert_eq!(out.unwrap(), json!({ "twice": 42.0, "list": [1, "a", null] }));
}

#[test]
fn exports_are_listed_and_kept() {
    let script = Script::compile("source.js", "export function a() {}\nexport function b() {}\nexport const c = 1;").unwrap();
    let exports = session(
        &script,
        "exports",
        &limits(),
        |watch| TestHost { watch, limits: limits(), deadline: Cell::new(Instant::now()), html: Rc::default(), xml: Rc::default() },
        |calls| calls.exports(),
    )
    .unwrap();
    assert_eq!(exports, ["a", "b"]);
    let script = script.with_exports(exports);
    assert!(script.exports("a") && !script.exports("c"));
    assert_eq!(script.export_names(), ["a", "b"]);
}

#[test]
fn the_sandbox_has_no_eval_function_or_weak_refs() {
    for code in ["eval('1 + 1')", "new Function('return 1')()", "(async function () {}).constructor('return 1')()"] {
        let source = format!("export function run() {{ try {{ {code}; return 'ran'; }} catch (e) {{ return String(e); }} }}");
        let out = call("no-eval", &source, "run", None).unwrap();
        assert!(out.as_str().unwrap().contains("not supported"), "{code}: {out}");
    }
    let out = call("no-eval", "export function run() { return [typeof WeakRef, typeof performance]; }", "run", None);
    assert_eq!(out.unwrap(), json!(["undefined", "undefined"]));
    let e = Script::compile("source.js", "import * as os from 'os';\nexport function run() {}").err().unwrap();
    assert!(e.contains("os"), "{e}");
}

#[test]
fn limits_end_a_call() {
    let out = call("loop", "export function run() { for (;;) {} }", "run", None);
    assert!(matches!(out, Err(CallError::Limit(Limit::Time, _))), "{out:?}");
    let out = call("memory", "export function run() { const a = []; for (;;) a.push('x'.repeat(1 << 16) + a.length); }", "run", None);
    assert!(matches!(out, Err(CallError::Limit(Limit::Memory, _))), "{out:?}");
    let out = call("stack", "function f(n) { return f(n + 1) + 1; }\nexport function run() { return f(0); }", "run", None);
    assert!(matches!(out, Err(CallError::Limit(Limit::Stack, _))), "{out:?}");
    let out = call("pending", "export function run() { return new Promise(() => {}); }", "run", None);
    assert!(matches!(out, Err(CallError::Limit(Limit::NeverSettled, _))), "{out:?}");
    let out = call("guard", "export function run() { return Array.prototype.join.call({ length: 2 ** 53 - 1 }); }", "run", None);
    assert!(matches!(&out, Err(CallError::Script(m)) if m.contains("RangeError")), "{out:?}");
    assert_eq!(stuck("guard"), 0);
}

#[test]
fn xml_parse_reads_a_feed() {
    let script = r#"
export function run(feed, ctx) {
  const doc = ctx.xml.parse(feed);
  return {
    root: doc.children()[0].name(),
    title: doc.text("channel/title"),
    items: doc.all("item").map((i) => ({ title: i.text("title"), url: i.attr("enclosure", "url"), image: i.attr("media:content", "url") })),
    none: doc.text("nothing"),
    version: doc.attr("rss", "version"),
  };
}
export function bad(text, ctx) { return ctx.xml.parse(text); }
export function badPath(feed, ctx) { return ctx.xml.parse(feed).all("a b"); }
"#;
    let feed = r#"<rss version="2.0" xmlns:media="m"><channel><title> Game news </title>
<item><title>One &amp; two</title><enclosure url="https://e.org/1.mp3"/><media:content url="https://e.org/1.jpg"/></item>
<item><title><![CDATA[Three]]></title></item></channel></rss>"#;
    let out = call("xml", script, "run", Some(json!(feed))).unwrap();
    assert_eq!(
        out,
        json!({
            "root": "rss",
            "title": "Game news",
            "items": [
                { "title": "One & two", "url": "https://e.org/1.mp3", "image": "https://e.org/1.jpg" },
                { "title": "Three", "url": null, "image": null },
            ],
            "none": null,
            "version": "2.0",
        })
    );
    let out = call("xml", script, "bad", Some(json!("<a><b></a>")));
    assert!(matches!(&out, Err(CallError::Script(m)) if m.starts_with("TypeError: not well-formed XML")), "{out:?}");
    let out = call("xml", script, "badPath", Some(json!(feed)));
    assert!(matches!(&out, Err(CallError::Script(m)) if m.contains("invalid path")), "{out:?}");
}
