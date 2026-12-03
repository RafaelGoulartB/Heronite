//! The engine of an extension process: one runtime for the life of the
//! extension, on the process's one thread. The package's modules are
//! loaded from memory ([`crate::loader`]); the host then sends messages
//! ([`HostToGuest`]) and each is a turn: a handler invoked, an event
//! delivered, a host call answered, or a due timer run. Each turn is begun
//! for one request (see [`State::current`]), with that request's budget
//! (an ownerless one, [`DEFAULT_TURN_BUDGET`]). A turn ends when the job
//! queue is empty, and never later than its budget: the interrupt handler
//! stops the script's code there, the request the turn was begun for fails,
//! and the jobs the turn left are run out with the interrupt raised, so the
//! next turn starts with an empty queue (the engine itself goes on).
//!
//! What runs in a turn is what its start set off, not one request's code
//! alone: when requests share a promise (a cached host call), the turn that
//! settles it also runs the others' steps that waited on it, on its own
//! budget, and their host calls carry its request. If such a step runs over,
//! the turn's request is the one that fails; the other's `async` function
//! was stopped and can never settle, and leaves when the host cancels it
//! ([`HostToGuest::Cancel`], on its timeout). Its timers and host calls
//! stay, ownerless: other requests may wait on them too (a cached call, a
//! queue of steps). Ownerless work (turns run while no request is pending)
//! has a share: [`OWNERLESS_CALLS`] host calls and [`OWNERLESS_TIME`] in
//! each [`OWNERLESS_WINDOW`], and no turn over its budget; past that it
//! poisons the engine (a cancelled request's loop, a stray timer that
//! spins). Jobs that will not run out after a turn over its
//! budget (a promise chain that feeds itself) poison the engine: every
//! pending request fails, the engine sends an [`GuestToHost::Error`] and
//! shuts down, and the host starts the extension again. Code the
//! interrupt cannot stop (the `Promise` executor catches it) is the
//! process's to end: [`TurnClock`] tells its watcher how late the running
//! turn is.
//!
//! Out of memory, a request fails rather than waits: a host call whose
//! answer does not fit fails with an "out of memory" error (the script can
//! catch it), and a timer that runs out of memory fails its request (the
//! wait it was to settle is lost). An engine without the memory even to
//! fail a host call shuts down ([`proto::EXIT_OUT_OF_MEMORY`]).
//!
//! The script never waits for the host: `ctx.call(op, args)` (and the
//! `heronite:<module>` modules) send [`GuestToHost::Call`] and return a
//! promise, settled by the turn that brings its [`HostToGuest::CallReply`].
//! A request ([`HostToGuest::Invoke`] or [`HostToGuest::Event`]) answers
//! with [`GuestToHost::InvokeResult`] in the turn its promise settles.
//!
//! `setTimeout` waits at least [`MIN_TIMER_DELAY`], at most [`MAX_TIMERS`]
//! at once; the process's loop asks [`PersistentEngine::next_timer`] when
//! to call [`PersistentEngine::run_timers`], which runs one due timer, as a
//! turn of its own for the request that set it.
//!
//! When no request or host call is pending, the documents of
//! `ctx.html`/`ctx.xml` are dropped and the collector runs.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rquickjs::function::Opt;
use rquickjs::promise::PromiseState;
use rquickjs::{Coerced, Context, Ctx, Exception, Function, Module, Object, Persistent, Promise, Runtime, Value};

use crate::loader::{self, Bridge, Modules, PackageLoader, PackageResolver};
use crate::proto::{self, GuestToHost, HostToGuest};
use crate::{arrays, convert, describe, html, type_error, xml, Intrinsics};

/// The time the package's modules have to load.
pub const ACTIVATE_BUDGET: Duration = Duration::from_secs(5);
/// The least a timer waits.
pub const MIN_TIMER_DELAY: Duration = Duration::from_millis(100);
/// Timers waiting at once.
pub const MAX_TIMERS: usize = 32;
/// The most a timer waits.
const MAX_TIMER_DELAY: Duration = Duration::from_secs(24 * 60 * 60);
/// The budget of a turn whose request is no longer pending (a timer set at
/// load, a host call answered after its request ended).
pub const DEFAULT_TURN_BUDGET: Duration = Duration::from_secs(1);
/// The most any request may ask for.
const MAX_TURN_BUDGET: Duration = Duration::from_secs(60);
/// Host calls waiting for their reply at once.
const MAX_PENDING_CALLS: usize = 256;
/// Requests pending at once.
const MAX_PENDING_REQUESTS: usize = 64;
/// The most time spent on the jobs a turn over its budget left.
const LEFTOVER_JOBS: Duration = Duration::from_millis(10);
/// The window ownerless work is measured over (see the module docs).
const OWNERLESS_WINDOW: Duration = Duration::from_secs(10);
/// Host calls ownerless turns may make in a window.
const OWNERLESS_CALLS: usize = 100;
/// Time ownerless turns may take in a window.
const OWNERLESS_TIME: Duration = Duration::from_secs(2);
/// Listeners `ctx.on` keeps.
const MAX_LISTENERS: usize = 64;
/// The export that hears every event (besides the `ctx.on` listeners).
pub const EVENT_HANDLER: &str = "onEvent";
/// Bytes of an operation's name, and of an event's.
const MAX_NAME: usize = 128;
/// The engine's stack; the process's main thread has more.
const STACK: usize = 1024 * 1024;
/// The least memory an engine is given, whatever the host asks.
const MIN_MEMORY: usize = 4 * 1024 * 1024;

type Handles = (Persistent<Function<'static>>, Persistent<Function<'static>>);

struct Timer {
    id: u32,
    due: Instant,
    callback: Persistent<Function<'static>>,
    /// The request that was running when it was set (see [`State::current`]).
    owner: u64,
}

/// When the running turn must end, for another thread to read: the
/// process's watcher ends a process whose turn the interrupt did not stop
/// (see the module docs).
#[derive(Debug)]
pub struct TurnClock {
    origin: Instant,
    /// Nanoseconds from `origin` to the deadline, plus one; `0` between
    /// turns.
    deadline: AtomicU64,
}

impl Default for TurnClock {
    fn default() -> Self {
        Self { origin: Instant::now(), deadline: AtomicU64::new(0) }
    }
}

impl TurnClock {
    fn set(&self, deadline: Option<Instant>) {
        let nanos = deadline.map_or(0, |d| u64::try_from(d.saturating_duration_since(self.origin).as_nanos()).unwrap_or(u64::MAX - 1) + 1);
        self.deadline.store(nanos, Ordering::Release);
    }

    /// When the running turn must end; `None` between turns.
    pub fn deadline(&self) -> Option<Instant> {
        match self.deadline.load(Ordering::Acquire) {
            0 => None,
            n => Some(self.origin + Duration::from_nanos(n - 1)),
        }
    }

    /// Whether, at `now`, a turn has run past its deadline by more than
    /// `cap`.
    pub fn overrun(&self, now: Instant, cap: Duration) -> bool {
        self.deadline().is_some_and(|d| now.saturating_duration_since(d) > cap)
    }
}

/// The state the script's functions share with the engine.
#[derive(Default)]
struct State {
    /// When the running turn must end; `None` between turns.
    deadline: Cell<Option<Instant>>,
    /// The same, for the process's watcher.
    clock: Arc<TurnClock>,
    /// The turn went over its deadline.
    over: Cell<bool>,
    next_call: Cell<u64>,
    /// The request the running turn was begun for: the one whose handler
    /// runs, or whose host call's answer woke it, or whose timer fired; `0`
    /// when none. Host calls carry it, so the host can keep a gesture and a
    /// budget per request across `await`s. Another request's step that
    /// waited on a promise this turn settles runs under it too.
    current: Cell<u64>,
    /// Requests that failed this turn because it went over its budget.
    over_ids: RefCell<Vec<u64>>,
    /// Resolve and reject of each host call waiting, by call id, and the
    /// request each belongs to.
    calls: RefCell<HashMap<u64, (Handles, u64)>>,
    /// The operations each `heronite:<module>` has (`module` → methods,
    /// `store` → `game.get`...); empty: any method is let through.
    methods: RefCell<BTreeMap<String, Vec<String>>>,
    /// What the turn sends the host, in order.
    outbox: RefCell<Vec<GuestToHost>>,
    timers: RefCell<Vec<Timer>>,
    next_timer: Cell<u32>,
    listeners: RefCell<Vec<(String, Persistent<Function<'static>>)>>,
    html: Rc<RefCell<html::Docs>>,
    xml: Rc<RefCell<xml::XmlDocs>>,
}

impl State {
    fn begin_turn(&self, budget: Duration) {
        let deadline = Instant::now() + budget;
        self.deadline.set(Some(deadline));
        self.clock.set(Some(deadline));
        self.over.set(false);
    }

    fn end_turn(&self) {
        self.deadline.set(None);
        self.clock.set(None);
        self.over.set(false);
        self.current.set(0);
    }

    /// The interrupt handler: whether the running turn is over its budget.
    fn should_stop(&self) -> bool {
        let over = self.deadline.get().is_some_and(|d| Instant::now() >= d);
        if over {
            self.over.set(true);
        }
        over || self.over.get()
    }

    /// Drops every handle into the engine: done before the engine goes, as
    /// a handle must not outlive its runtime.
    fn clear(&self) {
        self.calls.borrow_mut().clear();
        self.timers.borrow_mut().clear();
        self.listeners.borrow_mut().clear();
    }
}

/// A name of an operation or an event: `[A-Za-z0-9._:-]`, at most
/// [`MAX_NAME`] bytes.
fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= MAX_NAME && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
}

/// `value` as JSON for the host: [`convert::to_json`], with every whole
/// number the engine keeps as a double (`3.0`, after arithmetic or an
/// `await`) written as an integer, as JavaScript shows it.
fn host_json(value: &Value<'_>) -> Result<serde_json::Value, String> {
    fn whole(v: serde_json::Value) -> serde_json::Value {
        use serde_json::Value as J;
        // 2^53: past it a double holds no exact integer to write.
        const EXACT: f64 = 9_007_199_254_740_992.0;
        match v {
            J::Number(n) => match n.as_f64() {
                Some(f) if n.is_f64() && f.fract() == 0.0 && f.abs() <= EXACT => J::from(f as i64),
                _ => J::Number(n),
            },
            J::Array(items) => J::Array(items.into_iter().map(whole).collect()),
            J::Object(map) => J::Object(map.into_iter().map(|(k, v)| (k, whole(v))).collect()),
            other => other,
        }
    }
    convert::to_json(value).map(whole)
}

/// Sends host call `op` with `args` and returns the promise of its answer.
fn start_call<'js>(ctx: &Ctx<'js>, state: &State, op: &str, args: Option<Value<'js>>) -> rquickjs::Result<Promise<'js>> {
    if !valid_name(op) {
        return Err(type_error(ctx, &format!("\"{}\" is not an operation name", op.chars().take(80).collect::<String>())));
    }
    if state.calls.borrow().len() >= MAX_PENDING_CALLS {
        return Err(type_error(ctx, &format!("more than {MAX_PENDING_CALLS} host calls waiting at once")));
    }
    let args = match args {
        Some(v) => host_json(&v).map_err(|m| type_error(ctx, &m))?,
        None => serde_json::Value::Null,
    };
    let (promise, resolve, reject) = ctx.promise()?;
    let call_id = state.next_call.get() + 1;
    state.next_call.set(call_id);
    let req_id = state.current.get();
    state.calls.borrow_mut().insert(call_id, ((Persistent::save(ctx, resolve), Persistent::save(ctx, reject)), req_id));
    state.outbox.borrow_mut().push(GuestToHost::Call { call_id, op: op.to_owned(), args, req_id });
    Ok(promise)
}

impl Bridge for Rc<State> {
    fn methods(&self, module: &str) -> Option<Vec<String>> {
        self.methods.borrow().get(module).cloned()
    }

    fn call_function<'js>(&self, ctx: &Ctx<'js>, module: &str) -> rquickjs::Result<Function<'js>> {
        let (state, module) = (self.clone(), module.to_owned());
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, method: Coerced<String>, args: Opt<Value<'js>>| {
            start_call(&ctx, &state, &format!("{module}.{}", method.0), args.0)
        })
    }
}

/// `ctx`: the second argument of every handler and listener.
fn api<'js>(ctx: &Ctx<'js>, state: &Rc<State>) -> rquickjs::Result<Object<'js>> {
    let api = Object::new(ctx.clone())?;
    let s = state.clone();
    api.set(
        "call",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, op: Coerced<String>, args: Opt<Value<'js>>| start_call(&ctx, &s, &op.0, args.0))?,
    )?;
    let s = state.clone();
    api.set(
        "on",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, name: Coerced<String>, listener: Value<'js>| -> rquickjs::Result<()> {
            let Some(listener) = listener.into_function() else { return Err(type_error(&ctx, "a listener is a function")) };
            if !valid_name(&name.0) {
                return Err(type_error(&ctx, "not an event name"));
            }
            let mut listeners = s.listeners.borrow_mut();
            if listeners.len() >= MAX_LISTENERS {
                return Err(type_error(&ctx, &format!("more than {MAX_LISTENERS} listeners")));
            }
            listeners.push((name.0, Persistent::save(&ctx, listener)));
            Ok(())
        })?,
    )?;
    api.set("html", html::api(ctx, &state.html)?)?;
    api.set("xml", xml::api(ctx, &state.xml)?)?;
    Ok(api)
}

/// `setTimeout(callback, ms)` and `clearTimeout(id)`, on the global object.
fn install_timers<'js>(ctx: &Ctx<'js>, state: &Rc<State>) -> rquickjs::Result<()> {
    let s = state.clone();
    let set = Function::new(ctx.clone(), move |ctx: Ctx<'js>, callback: Value<'js>, ms: Opt<Coerced<f64>>| -> rquickjs::Result<u32> {
        let Some(callback) = callback.into_function() else { return Err(type_error(&ctx, "setTimeout needs a function")) };
        let mut timers = s.timers.borrow_mut();
        if timers.len() >= MAX_TIMERS {
            return Err(Exception::throw_range(&ctx, &format!("more than {MAX_TIMERS} timers at once")));
        }
        let ms = ms.0.map_or(0.0, |m| m.0);
        let wait = if ms.is_finite() && ms > 0.0 {
            Duration::from_secs_f64((ms / 1000.0).min(MAX_TIMER_DELAY.as_secs_f64()))
        } else {
            Duration::ZERO
        };
        let id = match s.next_timer.get().wrapping_add(1) {
            0 => 1,
            n => n,
        };
        s.next_timer.set(id);
        timers.push(Timer {
            id,
            due: Instant::now() + wait.max(MIN_TIMER_DELAY),
            callback: Persistent::save(&ctx, callback),
            owner: s.current.get(),
        });
        Ok(id)
    })?;
    let s = state.clone();
    let clear = Function::new(ctx.clone(), move |id: Opt<Coerced<f64>>| {
        if let Some(id) = id.0 {
            s.timers.borrow_mut().retain(|t| f64::from(t.id) != id.0);
        }
    })?;
    let global = ctx.globals();
    global.set("setTimeout", set)?;
    global.set("clearTimeout", clear)?;
    Ok(())
}

/// Why an engine cannot go on.
enum Poison {
    /// A turn over its budget left jobs that would not run out.
    JobsLeft,
    /// Out of memory even to fail a host call.
    NoMemory,
    /// Work no request waits for ran over its budget, or past its share.
    Ownerless(String),
}

impl Poison {
    /// How the requests still pending fail.
    fn request_error(&self) -> &str {
        match self {
            Self::JobsLeft => "the extension left work that does not end; it is started again",
            Self::NoMemory => "the extension ran out of memory and cannot go on; it is started again",
            Self::Ownerless(_) => "the extension ran work no request waits for past its share; it is started again",
        }
    }

    /// What the engine tells the host as it stops.
    fn message(&self) -> String {
        match self {
            Self::JobsLeft => {
                "a turn over its budget left jobs that do not run out (a promise chain that feeds itself): the engine stopped".into()
            }
            Self::NoMemory => "the engine ran out of memory where it could not fail a request: the engine stopped".into(),
            Self::Ownerless(why) => format!("{why}: the engine stopped"),
        }
    }
}

/// Ownerless work since `since` (see the module docs).
#[derive(Default)]
struct Ownerless {
    since: Option<Instant>,
    calls: usize,
    time: Duration,
}

impl Ownerless {
    /// Adds a turn of `time` that made `calls` host calls, at `now`; why it
    /// is past its share, if it is.
    fn add(&mut self, now: Instant, calls: usize, time: Duration) -> Option<String> {
        if self.since.is_none_or(|s| now.saturating_duration_since(s) > OWNERLESS_WINDOW) {
            *self = Self { since: Some(now), calls: 0, time: Duration::ZERO };
        }
        self.calls += calls;
        self.time += time;
        if self.calls > OWNERLESS_CALLS {
            return Some(format!("work no request waits for made more than {OWNERLESS_CALLS} host calls in {OWNERLESS_WINDOW:?}"));
        }
        (self.time > OWNERLESS_TIME)
            .then(|| format!("work no request waits for ran longer than {OWNERLESS_TIME:?} in {OWNERLESS_WINDOW:?}"))
    }
}

/// A request waiting for its promises.
struct Request {
    req_id: u64,
    /// What the handler or each listener returned.
    values: Vec<Persistent<Value<'static>>>,
    /// An event answers `null`; an invoke what its one value settles to.
    event: bool,
    /// Its own turn budget: every turn that goes on with it (a host call's
    /// answer, a timer of its) gets this one, not the last request's.
    budget: Duration,
}

/// One of a request's values: `None` while it is a pending promise.
fn settled<'js>(ctx: &Ctx<'js>, value: Value<'js>) -> Option<Result<Value<'js>, String>> {
    let Some(promise) = value.as_promise() else { return Some(Ok(value)) };
    match promise.state() {
        PromiseState::Pending => None,
        PromiseState::Resolved | PromiseState::Rejected => Some(match promise.result::<Value>() {
            Some(Ok(v)) => Ok(v),
            Some(Err(e)) => Err(describe(ctx, e)),
            None => Err("the promise did not settle".into()),
        }),
    }
}

impl Request {
    /// What the request answers, once it can.
    fn outcome(&self, ctx: &Ctx<'_>) -> Option<Result<serde_json::Value, String>> {
        let mut last = None;
        for value in &self.values {
            match settled(ctx, value.clone().restore(ctx).ok()?)? {
                Ok(v) => last = Some(v),
                Err(e) => return Some(Err(e)),
            }
        }
        if self.event {
            return Some(Ok(serde_json::Value::Null));
        }
        Some(last.map_or(Ok(serde_json::Value::Null), |v| host_json(&v)))
    }
}

/// The engine of one extension (see the module docs). Not `Send`: it lives
/// on the thread that made it.
pub struct PersistentEngine {
    // Dropped in this order: every handle into the engine before the
    // context and the runtime, the bytecode after them.
    state: Rc<State>,
    api: Persistent<Object<'static>>,
    namespace: Persistent<Object<'static>>,
    requests: Vec<Request>,
    exports: Vec<String>,
    turn_budget: Duration,
    shut_down: bool,
    /// Why the engine cannot go on: it shuts down when the turn ends.
    poison: Option<Poison>,
    /// When the running turn began, if no pending request owns it.
    ownerless_turn: Option<Instant>,
    /// Ownerless work in the current window.
    ownerless: Ownerless,
    /// What the process ends with once poisoned (`0` while it is not).
    exit_code: i32,
    context: Context,
    rt: Runtime,
    /// The modules' bytecode, which the runtime keeps pointing into.
    _modules: Arc<Modules>,
}

impl Drop for PersistentEngine {
    fn drop(&mut self) {
        self.requests.clear();
        self.state.clear();
    }
}

impl PersistentEngine {
    /// Starts from an [`HostToGuest::Activate`]: the engine and its
    /// [`GuestToHost::Ready`], or the [`GuestToHost::Error`] that tells why
    /// it did not start (also for any other first message).
    pub fn start(message: HostToGuest) -> (Option<Self>, GuestToHost) {
        let HostToGuest::Activate { files, entry, memory_limit, granted_modules, ops } = message else {
            return (None, GuestToHost::Error { message: "the first message must activate the extension".into() });
        };
        match Self::activate_with_ops(&files, &entry, memory_limit, &granted_modules, &ops) {
            Ok(engine) => {
                let ready = engine.ready();
                (Some(engine), ready)
            }
            Err(message) => (None, GuestToHost::Error { message }),
        }
    }

    /// Compiles the modules of `files` (path → text), loads `entry` and
    /// what it imports within [`ACTIVATE_BUDGET`], in an engine of
    /// `memory_limit` bytes that may import `heronite:<m>` for each `m` of
    /// `granted`. A host call cannot be awaited while the modules load.
    pub fn activate(files: &BTreeMap<String, String>, entry: &str, memory_limit: usize, granted: &[String]) -> Result<Self, String> {
        Self::activate_with_ops(files, entry, memory_limit, granted, &[])
    }

    /// [`Self::activate`], with the operations (`library.get`) the granted
    /// modules answer: `heronite:<module>` refuses any other method.
    pub fn activate_with_ops(
        files: &BTreeMap<String, String>,
        entry: &str,
        memory_limit: usize,
        granted: &[String],
        ops: &[String],
    ) -> Result<Self, String> {
        loader::check_path(entry)?;
        if !loader::is_module_path(entry) || !files.contains_key(entry) {
            return Err(format!("the entry {entry} is not a module of the package"));
        }
        let modules = Arc::new(loader::compile_package(files, granted)?);
        let engine = |e: rquickjs::Error| format!("engine: {e}");
        let rt = Runtime::new().map_err(engine)?;
        rt.set_memory_limit(memory_limit.max(MIN_MEMORY));
        rt.set_max_stack_size(STACK);
        let state = Rc::new(State::default());
        for op in ops {
            if let Some((module, method)) = op.split_once('.') {
                state.methods.borrow_mut().entry(module.to_owned()).or_default().push(method.to_owned());
            }
        }
        let stop = state.clone();
        rt.set_interrupt_handler(Some(Box::new(move || stop.should_stop())));
        rt.set_loader(PackageResolver::new(&modules, granted), PackageLoader::new(modules.clone(), state.clone()));
        let context = Context::custom::<Intrinsics>(&rt).map_err(engine)?;
        state.begin_turn(ACTIVATE_BUDGET);
        let loaded = context.with(|ctx| -> Result<_, String> {
            let fail = |e: rquickjs::Error| load_error(&ctx, &state, e);
            let guarded = arrays::guard(&ctx).map_err(fail)?;
            wait_loaded(&ctx, &state, guarded.into_value())?;
            install_timers(&ctx, &state).map_err(fail)?;
            let api = api(&ctx, &state).map_err(fail)?;
            let bytes = modules.get(entry).ok_or("the entry did not compile")?;
            // SAFETY: the bytes are what `compile_package` compiled in
            // memory with this build's engine, never read from disk; they
            // live in `modules`, which outlives the runtime.
            let module = unsafe { Module::load(ctx.clone(), bytes) }.map_err(fail)?;
            let (module, done) = module.eval().map_err(fail)?;
            wait_loaded(&ctx, &state, done.into_value())?;
            // What loading set off runs out here, not in the first request.
            let drained = loop {
                if state.should_stop() {
                    break false;
                }
                if !ctx.execute_pending_job() {
                    break true;
                }
            };
            if !drained || state.over.get() {
                return Err(format!("its modules left work running for longer than {ACTIVATE_BUDGET:?} after they loaded"));
            }
            let namespace = module.namespace().map_err(fail)?;
            let mut exports = Vec::new();
            for key in namespace.keys::<String>().flatten() {
                if namespace.get::<_, Value>(&key).is_ok_and(|v| v.is_function()) {
                    exports.push(key);
                }
            }
            Ok((Persistent::save(&ctx, api), Persistent::save(&ctx, namespace), exports))
        });
        state.end_turn();
        match loaded {
            Ok((api, namespace, exports)) => Ok(Self {
                state,
                api,
                namespace,
                requests: Vec::new(),
                exports,
                turn_budget: DEFAULT_TURN_BUDGET,
                shut_down: false,
                poison: None,
                ownerless_turn: None,
                ownerless: Ownerless::default(),
                exit_code: 0,
                context,
                rt,
                _modules: modules,
            }),
            Err(e) => {
                state.clear();
                Err(e)
            }
        }
    }

    /// The functions the entry module exports.
    pub fn exports(&self) -> &[String] {
        &self.exports
    }

    /// The engine's memory in use, in bytes.
    pub fn heap_bytes(&self) -> usize {
        usize::try_from(self.rt.memory_usage().malloc_size).unwrap_or(0)
    }

    pub fn ready(&self) -> GuestToHost {
        GuestToHost::Ready { exports: self.exports.clone(), heap_bytes: self.heap_bytes() }
    }

    pub fn heartbeat(&self) -> GuestToHost {
        GuestToHost::Heartbeat { heap_bytes: self.heap_bytes() }
    }

    /// After [`HostToGuest::Shutdown`], or once poisoned: the process ends.
    pub fn is_shut_down(&self) -> bool {
        self.shut_down
    }

    /// Shut down because a turn left jobs that would not run out (see the
    /// module docs), or the engine had no memory left to go on: the process
    /// ends as failed.
    pub fn is_poisoned(&self) -> bool {
        self.exit_code != 0
    }

    /// What the process ends with: `0`, or once poisoned
    /// [`proto::EXIT_POISONED_COUNTED`] when the turn's request failed over
    /// its budget (the host counted that), else [`proto::EXIT_POISONED`];
    /// [`proto::EXIT_OUT_OF_MEMORY`] when it had no memory left to go on.
    pub fn exit_code(&self) -> i32 {
        self.exit_code
    }

    /// The running turn's deadline, for a watcher on another thread.
    pub fn turn_clock(&self) -> Arc<TurnClock> {
        self.state.clock.clone()
    }

    /// When the next timer is due, if one waits.
    pub fn next_timer(&self) -> Option<Instant> {
        self.state.timers.borrow().iter().map(|t| t.due).min()
    }

    /// Handles one message of the host; returns what to send it, in order.
    pub fn handle(&mut self, message: HostToGuest) -> Vec<GuestToHost> {
        if self.shut_down {
            return Vec::new();
        }
        match message {
            HostToGuest::Activate { .. } => vec![GuestToHost::Error { message: "the extension is already active".into() }],
            HostToGuest::Invoke { req_id, handler, args, turn_budget_ms } => self.invoke(req_id, &handler, &args, turn_budget_ms),
            HostToGuest::Event { req_id, name, payload, turn_budget_ms } => self.event(req_id, &name, &payload, turn_budget_ms),
            HostToGuest::CallReply { call_id, result } => self.reply(call_id, result),
            HostToGuest::Cancel { req_id } => self.cancel(req_id),
            HostToGuest::Shutdown => {
                self.shut_down = true;
                let results = self.requests.drain(..).map(|r| (r.req_id, Err("the extension is shutting down".to_owned()))).collect();
                self.state.clear();
                self.finish(results)
            }
        }
    }

    /// Runs the first timer that is due (the earliest set first), as a turn
    /// of its own with the budget of the request that set it; returns what
    /// to send the host. One timer a call: the process's loop calls again
    /// while one is due, and lets a message the host sent go first.
    pub fn run_timers(&mut self) -> Vec<GuestToHost> {
        if self.shut_down {
            return Vec::new();
        }
        match self.take_due(Instant::now()) {
            Some(timer) => self.run_timer(timer),
            None => Vec::new(),
        }
    }

    /// The first timer due by `now` (the earliest set first), taken out.
    fn take_due(&self, now: Instant) -> Option<Timer> {
        let mut timers = self.state.timers.borrow_mut();
        let i = timers.iter().enumerate().filter(|(_, t)| t.due <= now).min_by_key(|(_, t)| (t.due, t.id)).map(|(i, _)| i)?;
        Some(timers.remove(i))
    }

    /// The turn of one timer, for its request; what it sends.
    fn run_timer(&mut self, timer: Timer) -> Vec<GuestToHost> {
        self.use_budget_of(timer.owner);
        self.state.begin_turn(self.turn_budget);
        self.state.current.set(timer.owner);
        let context = self.context.clone();
        let mut results = Vec::new();
        context.with(|ctx| {
            if let Ok(callback) = timer.callback.restore(&ctx) {
                if let Err(e) = callback.call::<_, ()>(()) {
                    let text = describe(&ctx, e);
                    log::debug!("extension timer threw: {text}");
                    // What the timer was to do (settle a wait) is lost: its
                    // request would wait for ever.
                    if out_of_memory(&text) {
                        self.fail_request(timer.owner, OUT_OF_MEMORY, &mut results);
                    }
                }
            }
            self.after(&ctx, &mut results);
        });
        self.finish(results)
    }

    /// The host gave up on request `req_id`: it is forgotten. Its timers
    /// and host calls stay, ownerless (other requests may wait on them,
    /// see the module docs): they run with [`DEFAULT_TURN_BUDGET`], at most
    /// [`MAX_TIMERS`] and [`MAX_PENDING_CALLS`] of them.
    fn cancel(&mut self, req_id: u64) -> Vec<GuestToHost> {
        self.requests.retain(|r| r.req_id != req_id);
        for timer in self.state.timers.borrow_mut().iter_mut().filter(|t| t.owner == req_id) {
            timer.owner = 0;
        }
        for (_, owner) in self.state.calls.borrow_mut().values_mut().filter(|(_, owner)| *owner == req_id) {
            *owner = 0;
        }
        self.finish(Vec::new())
    }

    /// Makes the budget of request `owner` the running one, for a turn
    /// about to begin ([`DEFAULT_TURN_BUDGET`] for a request no longer
    /// pending). The turn is ownerless, and counted as such, only when no
    /// request at all is pending: a live request may be waiting on work an
    /// ended one started (a shared queue, a cached call).
    fn use_budget_of(&mut self, owner: u64) {
        let budget = self.requests.iter().find(|r| r.req_id == owner).map(|r| r.budget);
        self.turn_budget = budget.unwrap_or(DEFAULT_TURN_BUDGET);
        self.ownerless_turn = self.requests.is_empty().then(Instant::now);
    }

    fn begin(&mut self, turn_budget_ms: u64) {
        self.turn_budget = Duration::from_millis(turn_budget_ms).clamp(Duration::from_millis(1), MAX_TURN_BUDGET);
        self.state.begin_turn(self.turn_budget);
    }

    fn invoke(&mut self, req_id: u64, handler: &str, args: &serde_json::Value, turn_budget_ms: u64) -> Vec<GuestToHost> {
        if self.requests.len() >= MAX_PENDING_REQUESTS {
            return self.finish(vec![(req_id, Err(format!("more than {MAX_PENDING_REQUESTS} requests pending")))]);
        }
        self.begin(turn_budget_ms);
        self.state.current.set(req_id);
        let context = self.context.clone();
        let mut results = Vec::new();
        context.with(|ctx| {
            match self.call_export(&ctx, handler, args) {
                Ok(value) => self.requests.push(Request {
                    req_id,
                    values: vec![Persistent::save(&ctx, value)],
                    event: false,
                    budget: self.turn_budget,
                }),
                Err(e) => {
                    if self.state.over.get() {
                        self.state.over_ids.borrow_mut().push(req_id);
                    }
                    results.push((req_id, Err(e)));
                }
            }
            self.after(&ctx, &mut results);
        });
        self.finish(results)
    }

    /// Whether the entry module exports a function `handler`.
    fn has_export(&self, ctx: &Ctx<'_>, handler: &str) -> bool {
        self.namespace.clone().restore(ctx).ok().and_then(|ns| ns.get::<_, Option<Function>>(handler).ok().flatten()).is_some()
    }

    fn call_export<'js>(&self, ctx: &Ctx<'js>, handler: &str, args: &serde_json::Value) -> Result<Value<'js>, String> {
        let fail = |e: rquickjs::Error| self.turn_error(ctx, e);
        let namespace = self.namespace.clone().restore(ctx).map_err(fail)?;
        let func = namespace
            .get::<_, Option<Function>>(handler)
            .ok()
            .flatten()
            .ok_or_else(|| format!("the extension does not export a function {handler}"))?;
        let api = self.api.clone().restore(ctx).map_err(fail)?;
        let args = convert::from_json(ctx, args).map_err(fail)?;
        func.call::<_, Value>((args, api)).map_err(fail)
    }

    fn event(&mut self, req_id: u64, name: &str, payload: &serde_json::Value, turn_budget_ms: u64) -> Vec<GuestToHost> {
        if self.requests.len() >= MAX_PENDING_REQUESTS {
            return self.finish(vec![(req_id, Err(format!("more than {MAX_PENDING_REQUESTS} requests pending")))]);
        }
        self.begin(turn_budget_ms);
        self.state.current.set(req_id);
        let context = self.context.clone();
        let mut results = Vec::new();
        context.with(|ctx| {
            let listeners: Vec<_> = self.state.listeners.borrow().iter().filter(|(n, _)| n == name).map(|(_, l)| l.clone()).collect();
            let mut values = Vec::new();
            let mut failed = None;
            for listener in listeners {
                let called = (|| {
                    let listener = listener.restore(&ctx)?;
                    let api = self.api.clone().restore(&ctx)?;
                    let payload = convert::from_json(&ctx, payload)?;
                    listener.call::<_, Value>((payload, api))
                })();
                match called {
                    Ok(v) => values.push(Persistent::save(&ctx, v)),
                    Err(e) => {
                        failed = Some(self.turn_error(&ctx, e));
                        break;
                    }
                }
            }
            // An exported `onEvent({ name, payload }, ctx)` hears every event
            // too: a process started by the event itself has had no turn
            // yet to register listeners with `ctx.on`.
            if failed.is_none() && self.has_export(&ctx, EVENT_HANDLER) {
                match self.call_export(&ctx, EVENT_HANDLER, &serde_json::json!({ "name": name, "payload": payload })) {
                    Ok(v) => values.push(Persistent::save(&ctx, v)),
                    Err(e) => failed = Some(e),
                }
            }
            match failed {
                Some(e) => {
                    if self.state.over.get() {
                        self.state.over_ids.borrow_mut().push(req_id);
                    }
                    results.push((req_id, Err(e)));
                }
                None => self.requests.push(Request { req_id, values, event: true, budget: self.turn_budget }),
            }
            self.after(&ctx, &mut results);
        });
        self.finish(results)
    }

    fn reply(&mut self, call_id: u64, result: Result<serde_json::Value, String>) -> Vec<GuestToHost> {
        let Some(((resolve, reject), owner)) = self.state.calls.borrow_mut().remove(&call_id) else {
            return vec![GuestToHost::Error { message: format!("no host call {call_id} is waiting") }];
        };
        self.use_budget_of(owner);
        self.state.begin_turn(self.turn_budget);
        self.state.current.set(owner);
        let context = self.context.clone();
        let mut results = Vec::new();
        context.with(|ctx| {
            let answer = match result {
                Ok(value) => convert::from_json(&ctx, &value).map_err(|e| {
                    // The answer did not fit (out of memory): the call fails
                    // instead, so what waits on it goes on.
                    let text = describe(&ctx, e);
                    if out_of_memory(&text) {
                        format!("{OUT_OF_MEMORY}: the host's answer did not fit")
                    } else {
                        text
                    }
                }),
                Err(message) => Err(message),
            };
            let settled = match answer {
                Ok(value) => resolve.restore(&ctx).and_then(|f| f.call::<_, ()>((value,))),
                Err(message) => reject_call(&ctx, reject, &message),
            };
            if let Err(e) = settled {
                // Its promise cannot settle: nothing that waits on it can
                // go on, and the engine has not even the memory to fail.
                log::debug!("extension host call {call_id}: {}", describe(&ctx, e));
                self.fail_request(owner, OUT_OF_MEMORY, &mut results);
                self.poison.get_or_insert(Poison::NoMemory);
            }
            self.after(&ctx, &mut results);
        });
        self.finish(results)
    }

    /// Fails request `req_id` with `why` if it is still pending.
    fn fail_request(&mut self, req_id: u64, why: &str, results: &mut Vec<(u64, Result<serde_json::Value, String>)>) {
        if let Some(i) = self.requests.iter().position(|r| r.req_id == req_id) {
            self.requests.remove(i);
            results.push((req_id, Err(why.to_owned())));
        }
    }

    /// What `e` means in a turn: over its budget, or the script's error.
    fn turn_error(&self, ctx: &Ctx<'_>, e: rquickjs::Error) -> String {
        let text = describe(ctx, e);
        if self.state.over.get() || text.contains("interrupted") {
            return self.over_budget();
        }
        text
    }

    fn over_budget(&self) -> String {
        format!("ran longer than its turn budget ({} ms)", self.turn_budget.as_millis())
    }

    /// The end of a turn's work: runs the job queue within the budget and
    /// collects the requests that settled. Reading what they settled to
    /// runs the script's getters, which may queue jobs: those run too, until
    /// a round runs none (each round past the first needs a request that
    /// settled in the one before, so there are at most as many as pending
    /// requests). A turn that went over fails the request it was begun for,
    /// not the others pending (a slow page of a widget does not take a
    /// background job down with it), and runs out the jobs it left (see
    /// [`Self::drop_leftover_jobs`]); the others that settled are answered.
    /// A turn over its budget that blames no request poisons the engine.
    fn after(&mut self, ctx: &Ctx<'_>, results: &mut Vec<(u64, Result<serde_json::Value, String>)>) {
        let mut first = true;
        loop {
            let (ran, over) = self.run_jobs(ctx);
            if over {
                let owner = self.state.current.get();
                if let Some(i) = self.requests.iter().position(|r| r.req_id == owner) {
                    self.requests.remove(i);
                    self.state.over_ids.borrow_mut().push(owner);
                    results.push((owner, Err(self.over_budget())));
                }
                if Self::drop_leftover_jobs(ctx) {
                    self.poison.get_or_insert(Poison::JobsLeft);
                }
                if self.state.over_ids.borrow().is_empty() && self.ownerless_turn.is_some() {
                    // Run with no request pending: nothing to blame, and
                    // nothing would ever count it.
                    self.poison.get_or_insert(Poison::Ownerless("a turn no request waits for ran over its budget".into()));
                }
            }
            if !first && !ran && !over {
                // Nothing ran since the last reading.
                break;
            }
            first = false;
            self.collect(ctx, results);
            if over {
                break;
            }
        }
    }

    /// Runs the job queue until it is empty or the turn is over its
    /// budget; whether a job ran, and whether the turn went over.
    fn run_jobs(&self, ctx: &Ctx<'_>) -> (bool, bool) {
        let mut ran = false;
        loop {
            if self.state.should_stop() {
                return (ran, true);
            }
            if !ctx.execute_pending_job() {
                // The queue is empty; the turn's own call may have run over.
                return (ran, self.state.over.get());
            }
            ran = true;
        }
    }

    /// Moves the requests that settled from the pending ones to `results`.
    fn collect(&mut self, ctx: &Ctx<'_>, results: &mut Vec<(u64, Result<serde_json::Value, String>)>) {
        let mut i = 0;
        while i < self.requests.len() {
            match self.requests[i].outcome(ctx) {
                Some(result) => {
                    let request = self.requests.remove(i);
                    results.push((request.req_id, result));
                }
                None => i += 1,
            }
        }
    }

    /// Runs the jobs a turn over its budget left, its interrupt still
    /// raised: a short one ends, a long one is stopped at the engine's next
    /// check (for at most [`LEFTOVER_JOBS`] in all). So the next turn starts
    /// with an empty queue: no job of this turn runs on its time or is
    /// blamed on its request. An `async` function stopped here never
    /// settles, and its request only ends when the host cancels it. Returns
    /// whether jobs are still left: then the engine is poisoned.
    fn drop_leftover_jobs(ctx: &Ctx<'_>) -> bool {
        let until = Instant::now() + LEFTOVER_JOBS;
        while Instant::now() < until {
            if !ctx.execute_pending_job() {
                return false;
            }
        }
        ctx.execute_pending_job()
    }

    /// Ends the turn: what it sends, then the answers of `results`. When
    /// nothing is pending the documents go and the collector runs. A turn
    /// over its budget whose jobs would not run out poisons the engine:
    /// every request still pending fails, an error follows, and the engine
    /// shuts down.
    fn finish(&mut self, mut results: Vec<(u64, Result<serde_json::Value, String>)>) -> Vec<GuestToHost> {
        if let Some(started) = self.ownerless_turn.take() {
            let calls = self.state.outbox.borrow().iter().filter(|m| matches!(m, GuestToHost::Call { .. })).count();
            if let Some(why) = self.ownerless.add(Instant::now(), calls, started.elapsed()) {
                self.poison.get_or_insert(Poison::Ownerless(why));
            }
        }
        let poison = self.poison.take().filter(|_| !self.shut_down);
        if let Some(poison) = &poison {
            self.shut_down = true;
            let counted = !self.state.over_ids.borrow().is_empty();
            self.exit_code = match poison {
                Poison::NoMemory => proto::EXIT_OUT_OF_MEMORY,
                Poison::JobsLeft if counted => proto::EXIT_POISONED_COUNTED,
                Poison::JobsLeft | Poison::Ownerless(_) => proto::EXIT_POISONED,
            };
            results.extend(self.requests.drain(..).map(|r| (r.req_id, Err(poison.request_error().to_owned()))));
        }
        self.state.end_turn();
        let mut out = std::mem::take(&mut *self.state.outbox.borrow_mut());
        let heap_bytes = self.heap_bytes();
        let over_ids = std::mem::take(&mut *self.state.over_ids.borrow_mut());
        out.extend(results.into_iter().map(|(req_id, result)| {
            let over_budget = result.is_err() && over_ids.contains(&req_id);
            GuestToHost::InvokeResult { req_id, result, heap_bytes, over_budget }
        }));
        if let Some(poison) = poison {
            self.state.clear();
            // What the turn would have sent on is of no use now.
            out.retain(|m| !matches!(m, GuestToHost::Call { .. }));
            out.push(GuestToHost::Error { message: poison.message() });
        }
        if self.requests.is_empty() && self.state.calls.borrow().is_empty() {
            self.state.html.borrow_mut().reset();
            self.state.xml.borrow_mut().reset();
            self.rt.run_gc();
        }
        out
    }
}

/// How a request fails when the engine ran out of memory for it.
const OUT_OF_MEMORY: &str = "out of memory: the extension used all the memory it may";

/// Whether `text` (a thrown value, described) is the engine out of memory:
/// its error, or `null` when it had no memory even for that.
fn out_of_memory(text: &str) -> bool {
    text.contains("out of memory") || text == "null" || text.contains("Allocation failed")
}

/// Rejects a host call's promise with an error of `message`, or with
/// `null` when there is no memory for the error.
fn reject_call<'js>(ctx: &Ctx<'js>, reject: Persistent<Function<'static>>, message: &str) -> rquickjs::Result<()> {
    let reject = reject.restore(ctx)?;
    match Exception::from_message(ctx.clone(), message) {
        Ok(error) => reject.call::<_, ()>((error,)),
        Err(_) => reject.call::<_, ()>((Value::new_null(ctx.clone()),)),
    }
}

/// Why loading the modules failed, given the engine's error `e`.
fn load_error(ctx: &Ctx<'_>, state: &State, e: rquickjs::Error) -> String {
    let text = describe(ctx, e);
    if state.over.get() || text.contains("interrupted") {
        return format!("its modules took longer than {ACTIVATE_BUDGET:?} to load");
    }
    text
}

/// Runs the job queue until `value`, a module's promise, settles.
fn wait_loaded<'js>(ctx: &Ctx<'js>, state: &State, value: Value<'js>) -> Result<(), String> {
    loop {
        match settled(ctx, value.clone()) {
            Some(Ok(_)) => return Ok(()),
            Some(Err(e)) => {
                return Err(if state.over.get() { format!("its modules took longer than {ACTIVATE_BUDGET:?} to load") } else { e })
            }
            None if state.should_stop() => return Err(format!("its modules took longer than {ACTIVATE_BUDGET:?} to load")),
            None if !ctx.execute_pending_job() => {
                return Err("its modules wait for something while they load (a host call cannot be awaited there)".into())
            }
            None => {}
        }
    }
}

#[cfg(test)]
#[path = "persistent_tests.rs"]
mod tests;
