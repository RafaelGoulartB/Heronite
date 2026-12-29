//! The engine of an extension process: one runtime for the life of the
//! extension, on the process's one thread.
//!
//! Each host message is one turn, begun for one request and bounded by that
//! request's budget: past it the interrupt stops the script, that request fails
//! and the leftover jobs are drained so the next turn starts empty. A turn that
//! settles a shared promise also runs other requests' steps on its own budget.
//! Ownerless work has a capped share ([`OWNERLESS_CALLS`], [`OWNERLESS_TIME`]);
//! exceeding it, or jobs that never run out, poisons the engine and the host
//! restarts the extension. Code the interrupt cannot stop is the process's to
//! end ([`TurnClock`]). Out of memory, the request fails instead of waiting.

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
use crate::{arrays, convert, describe, exception_text, html, run_one_job, type_error, xml, Intrinsics};

/// The time the package's modules have to load.
pub const ACTIVATE_BUDGET: Duration = Duration::from_secs(5);
/// The least a timer waits.
pub const MIN_TIMER_DELAY: Duration = Duration::from_millis(100);
/// Timers waiting at once.
pub const MAX_TIMERS: usize = 32;
const MAX_TIMER_DELAY: Duration = Duration::from_secs(24 * 60 * 60);
/// The budget of a turn whose request is no longer pending (a timer set at
/// load, a host call answered after its request ended).
pub const DEFAULT_TURN_BUDGET: Duration = Duration::from_secs(1);
const MAX_TURN_BUDGET: Duration = Duration::from_secs(60);
const MAX_PENDING_CALLS: usize = 256;
const MAX_PENDING_REQUESTS: usize = 64;
const LEFTOVER_JOBS: Duration = Duration::from_millis(10);
const OWNERLESS_WINDOW: Duration = Duration::from_secs(10);
const OWNERLESS_CALLS: usize = 100;
const OWNERLESS_TIME: Duration = Duration::from_secs(2);
const MAX_LISTENERS: usize = 64;
/// The export that hears every event (besides the `ctx.on` listeners).
pub const EVENT_HANDLER: &str = "onEvent";
const MAX_NAME: usize = 128;
const STACK: usize = 1024 * 1024;
const MIN_MEMORY: usize = 4 * 1024 * 1024;

type Handles = (Persistent<Function<'static>>, Persistent<Function<'static>>);

struct Timer {
    id: u32,
    due: Instant,
    callback: Persistent<Function<'static>>,
    owner: u64,
}

/// When the running turn must end, for another thread to read: the
/// process's watcher ends a process whose turn the interrupt did not stop
/// (see the module docs).
#[derive(Debug)]
pub struct TurnClock {
    origin: Instant,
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

#[derive(Default)]
struct State {
    /// When the running turn must end; `None` between turns.
    deadline: Cell<Option<Instant>>,
    clock: Arc<TurnClock>,
    over: Cell<bool>,
    next_call: Cell<u64>,
    current: Cell<u64>,
    /// Requests that failed this turn because it went over its budget.
    over_ids: RefCell<Vec<u64>>,
    calls: RefCell<HashMap<u64, (Handles, u64)>>,
    methods: RefCell<BTreeMap<String, Vec<String>>>,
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

    fn should_stop(&self) -> bool {
        let over = self.deadline.get().is_some_and(|d| Instant::now() >= d);
        if over {
            self.over.set(true);
        }
        over || self.over.get()
    }

    fn has_pending_work(&self, req_id: u64) -> bool {
        self.calls.borrow().values().any(|(_, owner)| *owner == req_id) || self.timers.borrow().iter().any(|t| t.owner == req_id)
    }

    /// Drops every handle into the engine: done before the engine goes, as
    /// a handle must not outlive its runtime.
    fn clear(&self) {
        self.calls.borrow_mut().clear();
        self.timers.borrow_mut().clear();
        self.listeners.borrow_mut().clear();
    }
}

fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= MAX_NAME && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
}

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

enum Poison {
    JobsLeft,
    NoMemory,
    Ownerless(String),
}

impl Poison {
    fn request_error(&self) -> &str {
        match self {
            Self::JobsLeft => "the extension left work that does not end; it is started again",
            Self::NoMemory => "the extension ran out of memory and cannot go on; it is started again",
            Self::Ownerless(_) => "the extension ran work no request waits for past its share; it is started again",
        }
    }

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

#[derive(Default)]
struct Ownerless {
    since: Option<Instant>,
    calls: usize,
    time: Duration,
}

impl Ownerless {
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

struct Request {
    req_id: u64,
    values: Vec<Persistent<Value<'static>>>,
    event: bool,
    budget: Duration,
}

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

/// The engine of one extension (see the module docs).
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
    poison: Option<Poison>,
    ownerless_turn: Option<Instant>,
    ownerless: Ownerless,
    exit_code: i32,
    context: Context,
    rt: Runtime,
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
            while !state.should_stop() && run_one_job(&ctx).map_err(|e| fail(ctx.throw(e)))? {}
            if state.over.get() {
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
    /// to send the host.
    pub fn run_timers(&mut self) -> Vec<GuestToHost> {
        if self.shut_down {
            return Vec::new();
        }
        match self.take_due(Instant::now()) {
            Some(timer) => self.run_timer(timer),
            None => Vec::new(),
        }
    }

    fn take_due(&self, now: Instant) -> Option<Timer> {
        let mut timers = self.state.timers.borrow_mut();
        let i = timers.iter().enumerate().filter(|(_, t)| t.due <= now).min_by_key(|(_, t)| (t.due, t.id)).map(|(i, _)| i)?;
        Some(timers.remove(i))
    }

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
    /// pending).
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

    fn fail_request(&mut self, req_id: u64, why: &str, results: &mut Vec<(u64, Result<serde_json::Value, String>)>) -> bool {
        let Some(i) = self.requests.iter().position(|r| r.req_id == req_id) else { return false };
        self.requests.remove(i);
        results.push((req_id, Err(why.to_owned())));
        true
    }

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

    fn after(&mut self, ctx: &Ctx<'_>, results: &mut Vec<(u64, Result<serde_json::Value, String>)>) {
        let mut first = true;
        loop {
            let (ran, failure) = self.run_jobs(ctx);
            let over = self.state.over.get();
            if over {
                let owner = self.state.current.get();
                if self.fail_request(owner, &self.over_budget(), results) {
                    self.state.over_ids.borrow_mut().push(owner);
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
            if let Some(message) = failure {
                self.fail_job(&message, results);
            }
            if self.poison.is_some() {
                break;
            }
        }
    }

    fn run_jobs(&self, ctx: &Ctx<'_>) -> (bool, Option<String>) {
        let mut ran = false;
        let mut failure = None;
        while !self.state.should_stop() {
            match run_one_job(ctx) {
                Ok(false) => break,
                Ok(true) => {}
                Err(_) if self.state.over.get() => break,
                Err(error) => {
                    // Several jobs (e.g. Promise.all) can fail one request.
                    // Let the other jobs settle before deciding which to fail.
                    failure.get_or_insert_with(|| exception_text(&error));
                }
            }
            ran = true;
        }
        (ran, failure)
    }

    fn fail_job(&mut self, message: &str, results: &mut Vec<(u64, Result<serde_json::Value, String>)>) {
        let owner = self.state.current.get();
        if self.fail_request(owner, message, results) {
            return;
        }
        // A nonzero owner may have finished in an earlier turn. A shared
        // promise can also resume another request. QuickJS gives us no
        // request id for the failed job. Only fail a single waiter with
        // no host reply or timer of its own still to come.
        if owner != 0 {
            let mut waiting = self.requests.iter().filter(|r| !self.state.has_pending_work(r.req_id));
            let Some(request) = waiting.next() else { return };
            if waiting.next().is_none() {
                self.fail_request(request.req_id, message, results);
                return;
            }
        }
        if out_of_memory(message) {
            self.poison.get_or_insert(Poison::NoMemory);
        }
    }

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

    fn drop_leftover_jobs(ctx: &Ctx<'_>) -> bool {
        let until = Instant::now() + LEFTOVER_JOBS;
        // Even a job stopped by the interrupt consumed a slot in the queue.
        let step = || run_one_job(ctx).unwrap_or(true);
        while Instant::now() < until {
            if !step() {
                return false;
            }
        }
        step()
    }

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

const OUT_OF_MEMORY: &str = "out of memory: the extension used all the memory it may";

fn out_of_memory(text: &str) -> bool {
    text.contains("out of memory") || text == "null" || text.contains("Allocation failed")
}

fn reject_call<'js>(ctx: &Ctx<'js>, reject: Persistent<Function<'static>>, message: &str) -> rquickjs::Result<()> {
    let reject = reject.restore(ctx)?;
    match Exception::from_message(ctx.clone(), message) {
        Ok(error) => reject.call::<_, ()>((error,)),
        Err(_) => reject.call::<_, ()>((Value::new_null(ctx.clone()),)),
    }
}

fn load_error(ctx: &Ctx<'_>, state: &State, e: rquickjs::Error) -> String {
    let text = describe(ctx, e);
    if state.over.get() || text.contains("interrupted") {
        return format!("its modules took longer than {ACTIVATE_BUDGET:?} to load");
    }
    text
}

fn wait_loaded<'js>(ctx: &Ctx<'js>, state: &State, value: Value<'js>) -> Result<(), String> {
    loop {
        match settled(ctx, value.clone()) {
            Some(Ok(_)) => return Ok(()),
            Some(Err(e)) => {
                return Err(if state.over.get() { format!("its modules took longer than {ACTIVATE_BUDGET:?} to load") } else { e })
            }
            None if state.should_stop() => return Err(format!("its modules took longer than {ACTIVATE_BUDGET:?} to load")),
            None if !run_one_job(ctx).map_err(|e| load_error(ctx, state, ctx.throw(e)))? => {
                return Err("its modules wait for something while they load (a host call cannot be awaited there)".into())
            }
            None => {}
        }
    }
}

#[cfg(test)]
#[path = "persistent_tests.rs"]
mod tests;
