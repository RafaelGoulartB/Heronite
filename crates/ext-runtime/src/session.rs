//! One-shot sessions: a script compiled once ([`Script`]) and run, for each
//! lookup, in a runtime of its own on a thread of its own ([`session`]): a
//! fresh engine with the memory, stack and time limits of [`Limits`], the
//! bytecode loaded into a context that has no `eval`, no module loader and
//! nothing of the host but the object its [`SessionHost`] makes.

use std::rc::Rc;
use std::sync::mpsc::{sync_channel, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use rquickjs::module::WriteOptions;
use rquickjs::promise::PromiseState;
use rquickjs::{Context, Ctx, Function, Module, Object, Runtime, Value};

use crate::{arrays, convert, describe, Intrinsics, Limits};

const THREAD_STACK: usize = 8 * 1024 * 1024;

/// How long past a call's time limit its caller waits for the thread: the
/// interrupt handler, a request's own timeout and the host's work after it
/// fit in it.
pub const GRACE: Duration = Duration::from_secs(2);
/// Threads of one extension left running past their time; at this many it
/// starts no other session until the app restarts.
pub const MAX_STUCK_PER_EXTENSION: usize = 1;
/// Threads of all extensions left running past their time; at this many
/// no extension starts a session until the app restarts.
pub const MAX_STUCK: usize = 3;

static STUCK: Mutex<Vec<String>> = parking_lot::const_mutex(Vec::new());

/// How many threads of extension `id` are still running past their time.
pub fn stuck(id: &str) -> usize {
    STUCK.lock().iter().filter(|s| *s == id).count()
}

/// Which limit a call went over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limit {
    Time,
    Memory,
    Stack,
    Requests,
    Bytes,
    NeverSettled,
    Size,
    Stuck,
}

/// Why a call of a script gave nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallError {
    Unreachable(String),
    Limit(Limit, String),
    Denied(String),
    Script(String),
    Busy(String),
}

impl CallError {
    /// Whether it counts towards the failures that stop the extension (an
    /// unreachable network or other extensions' stuck threads do not).
    pub fn is_failure(&self) -> bool {
        !matches!(self, Self::Unreachable(_) | Self::Busy(_))
    }
}

impl std::fmt::Display for CallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unreachable(m) => write!(f, "unreachable: {m}"),
            Self::Limit(l, m) => write!(f, "limit ({l:?}): {m}"),
            Self::Denied(m) => write!(f, "denied: {m}"),
            Self::Script(m) => write!(f, "script error: {m}"),
            Self::Busy(m) => write!(f, "not started: {m}"),
        }
    }
}

pub(crate) fn compile_module(name: &str, source: &str) -> Result<Vec<u8>, String> {
    let rt = Runtime::new().map_err(|e| e.to_string())?;
    rt.set_memory_limit(64 * 1024 * 1024);
    let ctx = Context::full(&rt).map_err(|e| e.to_string())?;
    let bytecode = ctx.with(|ctx| {
        let module = Module::declare(ctx.clone(), name, source).map_err(|e| describe(&ctx, e))?;
        module.write(WriteOptions::default()).map_err(|e| describe(&ctx, e))
    });
    drop(ctx);
    drop(rt);
    bytecode
}

/// A compiled script: one ES module, as bytecode, and the functions it
/// exports once known ([`Script::with_exports`]).
#[derive(Clone)]
pub struct Script {
    bytecode: Arc<Vec<u8>>,
    exports: Arc<Vec<String>>,
}

impl Script {
    /// Compiles `source`, a module named `name` (`source.js`), with no
    /// exports known yet: a [`session`] tells them ([`Calls::exports`]).
    pub fn compile(name: &str, source: &str) -> Result<Self, String> {
        Ok(Self { bytecode: Arc::new(compile_module(name, source)?), exports: Arc::new(Vec::new()) })
    }

    /// This script, knowing it exports `exports`.
    pub fn with_exports(mut self, exports: Vec<String>) -> Self {
        self.exports = Arc::new(exports);
        self
    }

    /// Whether it exports a function `name`.
    pub fn exports(&self, name: &str) -> bool {
        self.exports.iter().any(|e| e == name)
    }

    /// The names of the functions it exports.
    pub fn export_names(&self) -> &[String] {
        &self.exports
    }
}

/// The functions a script exports, called one at a time.
pub trait Calls {
    fn exports(&self) -> Vec<String>;

    fn call(&mut self, name: &str, arg: Option<serde_json::Value>) -> Result<serde_json::Value, CallError>;

    fn unreachable(&self) -> Option<String>;
}

/// What a session's host gives: the object a script's functions get after
/// their argument, the state of the call running (time, budgets, why it
/// was stopped), and how an engine error reads.
pub trait SessionHost: 'static {
    /// A new call starts: its own time and budgets.
    fn begin(&self);
    /// The interrupt handler: whether the running script must stop.
    fn should_stop(&self) -> bool;
    fn aborted(&self) -> Option<CallError>;
    fn error(&self, ctx: &Ctx<'_>, e: rquickjs::Error) -> CallError;
    fn time_limit(&self) -> Duration;
    fn unreachable(&self) -> Option<String>;
    fn api<'js>(host: &Rc<Self>, ctx: &Ctx<'js>) -> rquickjs::Result<Object<'js>>
    where
        Self: Sized;
}

/// `value`, or what it settles to when it is a promise: runs the job queue
/// until it settles.
pub(crate) fn settle<'js, H: SessionHost>(host: &H, ctx: &Ctx<'js>, value: Value<'js>) -> Result<Value<'js>, CallError> {
    let Some(promise) = value.as_promise().cloned() else { return Ok(value) };
    loop {
        match promise.state() {
            PromiseState::Resolved | PromiseState::Rejected => {
                return match promise.result::<Value>() {
                    Some(Ok(v)) => Ok(v),
                    Some(Err(e)) => Err(host.error(ctx, e)),
                    None => Err(CallError::Script("the promise did not settle".into())),
                };
            }
            PromiseState::Pending => {
                if let Some(a) = host.aborted() {
                    return Err(a);
                }
                if host.should_stop() {
                    return Err(CallError::Limit(Limit::Time, format!("ran longer than {:?}", host.time_limit())));
                }
                if !ctx.execute_pending_job() {
                    return Err(CallError::Limit(Limit::NeverSettled, "it waits for something that never comes".into()));
                }
            }
        }
    }
}

struct JsCalls<'js, H> {
    ctx: Ctx<'js>,
    namespace: Object<'js>,
    api: Object<'js>,
    host: Rc<H>,
}

impl<H: SessionHost> Calls for JsCalls<'_, H> {
    fn exports(&self) -> Vec<String> {
        let mut out = Vec::new();
        for key in self.namespace.keys::<String>().flatten() {
            if self.namespace.get::<_, Value>(&key).is_ok_and(|v| v.is_function()) {
                out.push(key);
            }
        }
        out
    }

    fn call(&mut self, name: &str, arg: Option<serde_json::Value>) -> Result<serde_json::Value, CallError> {
        let ctx = &self.ctx;
        self.host.begin();
        let func: Function = self
            .namespace
            .get::<_, Option<Function>>(name)
            .ok()
            .flatten()
            .ok_or_else(|| CallError::Script(format!("source.js does not export a function {name}")))?;
        let result = match arg {
            Some(arg) => {
                let arg = convert::from_json(ctx, &arg).map_err(|e| self.host.error(ctx, e))?;
                func.call::<_, Value>((arg, self.api.clone()))
            }
            None => func.call::<_, Value>((self.api.clone(),)),
        };
        let value = result.map_err(|e| self.host.error(ctx, e))?;
        let value = settle(&*self.host, ctx, value)?;
        // A violation the script caught still ends the call.
        if let Some(e) = self.host.aborted() {
            return Err(e);
        }
        convert::to_json(&value).map_err(|m| CallError::Limit(Limit::Size, m))
    }

    fn unreachable(&self) -> Option<String> {
        self.host.unreachable()
    }
}

/// When the call running on a session's thread must end, and whether its
/// caller stopped waiting; shared by the thread and its caller.
pub struct Watch {
    state: Mutex<WatchState>,
}

struct WatchState {
    deadline: Instant,
    done: bool,
    abandoned: bool,
}

impl Watch {
    fn new(deadline: Instant) -> Self {
        Self { state: Mutex::new(WatchState { deadline, done: false, abandoned: false }) }
    }

    /// A new call (or the module's load) starts and must end by `deadline`.
    pub fn set_deadline(&self, deadline: Instant) {
        self.state.lock().deadline = deadline;
    }

    fn deadline(&self) -> Instant {
        self.state.lock().deadline
    }

    fn abandon(&self, id: &str) -> bool {
        let mut state = self.state.lock();
        if state.done {
            return false;
        }
        state.abandoned = true;
        STUCK.lock().push(id.to_owned());
        true
    }
}

struct Finished {
    watch: Arc<Watch>,
    id: String,
}

impl Drop for Finished {
    fn drop(&mut self) {
        let mut state = self.watch.state.lock();
        state.done = true;
        if state.abandoned {
            let mut stuck = STUCK.lock();
            if let Some(i) = stuck.iter().position(|s| *s == self.id) {
                stuck.swap_remove(i);
            }
            log::info!("Extension {}: a call left running past its time has ended", self.id);
        }
    }
}

/// Runs `f` with the exported functions of `script` of extension `id`, in a
/// fresh runtime with `limits` on a thread of its own (see the module
/// docs), its host made there by `host`.
pub fn session<T, H>(
    script: &Script,
    id: &str,
    limits: &Limits,
    host: impl FnOnce(Arc<Watch>) -> H + Send + 'static,
    f: impl FnOnce(&mut dyn Calls) -> T + Send + 'static,
) -> Result<T, CallError>
where
    T: Send + 'static,
    H: SessionHost,
{
    {
        let stuck = STUCK.lock();
        let own = stuck.iter().filter(|s| **s == id).count();
        if own >= MAX_STUCK_PER_EXTENSION {
            return Err(CallError::Limit(
                Limit::Stuck,
                "a call of it that ran past its time limit is still running; it is not started again until the app restarts".into(),
            ));
        }
        if stuck.len() >= MAX_STUCK {
            return Err(CallError::Busy(format!("{} calls of extensions are still running past their time limit", stuck.len())));
        }
    }
    let watch = Arc::new(Watch::new(Instant::now() + limits.time));
    let (tx, rx) = sync_channel(1);
    let (script, thread_id, thread_limits, thread_watch) = (script.clone(), id.to_owned(), limits.clone(), watch.clone());
    std::thread::Builder::new()
        .name(format!("ext:{id}"))
        .stack_size(THREAD_STACK)
        .spawn(move || {
            let _finished = Finished { watch: thread_watch.clone(), id: thread_id };
            let host = Rc::new(host(thread_watch));
            let _ = tx.send(run(&script, &thread_limits, host, f));
        })
        .map_err(|e| CallError::Script(format!("could not start the engine: {e}")))?;
    loop {
        let until = watch.deadline() + GRACE;
        match rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
            Ok(out) => return out,
            Err(RecvTimeoutError::Disconnected) => return Err(CallError::Script("the engine stopped unexpectedly".into())),
            // A later call of the session moved the deadline on.
            Err(RecvTimeoutError::Timeout) if Instant::now() < watch.deadline() + GRACE => {}
            Err(RecvTimeoutError::Timeout) => {
                if !watch.abandon(id) {
                    return rx.recv().unwrap_or_else(|_| Err(CallError::Script("the engine stopped unexpectedly".into())));
                }
                log::warn!("Extension {id}: a call ran past its time limit and could not be stopped; its thread is left running");
                return Err(CallError::Limit(
                    Limit::Stuck,
                    format!(
                        "it ran past its time limit ({:?}) inside the script engine and could not be stopped; that call keeps using a processor core until it ends or the app restarts",
                        limits.time
                    ),
                ));
            }
        }
    }
}

fn run<T, H: SessionHost>(script: &Script, limits: &Limits, host: Rc<H>, f: impl FnOnce(&mut dyn Calls) -> T) -> Result<T, CallError> {
    let engine = |e: rquickjs::Error| CallError::Script(format!("engine: {e}"));
    // Declared before the runtime so it is dropped after it: the module is
    // read with `JS_READ_OBJ_ROM_DATA`, which keeps pointing into the buffer.
    let bytecode = script.bytecode.clone();
    let rt = Runtime::new().map_err(engine)?;
    rt.set_memory_limit(limits.memory);
    rt.set_max_stack_size(limits.stack);
    let stop = host.clone();
    rt.set_interrupt_handler(Some(Box::new(move || stop.should_stop())));
    let context = Context::custom::<Intrinsics>(&rt).map_err(engine)?;
    let out = context.with(|ctx| -> Result<T, CallError> {
        host.begin();
        let guarded = arrays::guard(&ctx).map_err(|e| host.error(&ctx, e))?;
        settle(&*host, &ctx, guarded.into_value())?;
        // SAFETY: the bytes are what `Script::compile` wrote with this
        // build's engine, never read from disk or from the extension.
        let module = unsafe { Module::load(ctx.clone(), &bytecode) }.map_err(|e| host.error(&ctx, e))?;
        let (module, done) = module.eval().map_err(|e| host.error(&ctx, e))?;
        settle(&*host, &ctx, done.into_value())?;
        if let Some(e) = host.aborted() {
            return Err(e);
        }
        let namespace = module.namespace().map_err(|e| host.error(&ctx, e))?;
        let api = H::api(&host, &ctx).map_err(|e| host.error(&ctx, e))?;
        let mut calls = JsCalls { ctx: ctx.clone(), namespace, api, host: host.clone() };
        Ok(f(&mut calls))
    });
    drop(context);
    drop(rt);
    out
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
