//! The processes general extensions run in: one `heronite-ext-host` per
//! active extension, started when it is first needed and stopped after a
//! minute with nothing to do.
//!
//! - **Starting**: under the OS sandbox (`heronite_platform::sandbox`:
//!   bubblewrap or a Flatpak subsandbox without network, a job object on
//!   Windows), with an empty environment; at most
//!   [`SupervisorConfig::max_spawning`] start at once. The package's
//!   checked modules go over the pipe ([`HostToGuest::Activate`]); nothing
//!   is read from disk by the process.
//! - **Host calls**: what the script asks ([`GuestToHost::Call`]) is
//!   answered on worker threads by the [`HostBroker`] (the network, files,
//!   the library... each checked there against the manifest). A call to a
//!   module the manifest does not grant is refused before it reaches it.
//! - **Watchdog**: the process answers every line with a heartbeat after
//!   its turn. A turn whose heartbeat does not come within its budget and
//!   [`SupervisorConfig::grace`] is a process stuck where nothing can
//!   interrupt it: it is killed (`SIGKILL` / `TerminateProcess`) and
//!   [`Limit::Stuck`] recorded. Its resident memory is checked too (the
//!   engine's limit and [`RSS_HEADROOM`]).
//! - **Failures**: a crash, a kill, a request that went over its time,
//!   start failing: each counts (a turn over its budget is known by the
//!   process saying so, never by its error's text); the extension is not
//!   started again before an exponential backoff, and after
//!   [`SupervisorConfig::max_failures`] in a row it is stopped until the
//!   user enables it again ([`ExtensionSupervisor::reenable`]). Who keeps the
//!   count across restarts hears each failure and stop
//!   ([`ExtensionSupervisor::set_failure_hook`]).
//! - **Requests**: each has an invocation id ([`next_invocation`]); the
//!   host calls it makes carry it to the [`HostBroker`], which keeps a
//!   user's gesture and a call budget per invocation.
//! - **Activity** ([`ActivityStats`]): when it last ran, its host calls by
//!   operation, its requests by host, its recent errors, its status.
//!
//! Every method blocks (a request waits for its answer): call them from a
//! worker thread, never from the interface's.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use heronite_ext_runtime::proto::{self, GuestToHost, HostToGuest, MAX_LINE};
use heronite_ext_runtime::{Limit, ACTIVATE_BUDGET, DEFAULT_TURN_BUDGET, GRACE};
use heronite_platform::sandbox::{attach_job_object, build_isolated_command, process_rss_bytes, HostSandboxSpec, JobGuard};
use parking_lot::{Condvar, Mutex};
use serde_json::Value;

use crate::package::ExtPackage;
use crate::permissions::granted_modules;
use crate::ExtError;

/// Answers what extensions ask the host for. Each implementation checks
/// the call against the extension's manifest and grants.
pub trait HostBroker: Send + Sync {
    /// Called on a worker thread for `op` (`library.get`, `http.get`...)
    /// of extension `ext_id`; the error is the message the script sees.
    fn handle_call(&self, ext_id: &str, op: &str, args: Value) -> Result<Value, String>;

    /// [`Self::handle_call`] for a call that belongs to request `invocation`
    /// (see [`next_invocation`]; `0`: none): what a broker keeps per
    /// request, a user's gesture and its call budget, is looked up by it.
    fn handle_call_in(&self, ext_id: &str, op: &str, args: Value, invocation: u64) -> Result<Value, String> {
        let _ = invocation;
        self.handle_call(ext_id, op, args)
    }

    /// Request `invocation` of `ext_id` is over: whatever was kept for it can go.
    fn invocation_ended(&self, ext_id: &str, invocation: u64) {
        let _ = (ext_id, invocation);
    }
}

static INVOCATIONS: AtomicU64 = AtomicU64::new(0);

/// A new invocation id (never `0`): one per request to an extension. A
/// caller that needs the broker to know something about a request before
/// it runs (a user's gesture) takes one, tells the broker, and passes it
/// to [`ExtensionSupervisor::invoke_as`].
pub fn next_invocation() -> u64 {
    INVOCATIONS.fetch_add(1, Ordering::SeqCst) + 1
}

/// What the supervisor tells whoever persists the circuit breaker
/// ([`ExtensionSupervisor::set_failure_hook`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailureNote {
    /// One line, addresses without their queries.
    pub reason: String,
    /// What kind of failure it was.
    pub kind: FailureKind,
    /// Failures in a row, this one included.
    pub in_a_row: u32,
    /// It failed too often: stopped until the user enables it again.
    pub stopped: bool,
}

/// Why a request or a process failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureKind {
    /// A turn went over its time budget, or a request over its timeout.
    Time,
    /// The process used more memory than it may.
    Memory,
    /// The process stopped answering and was killed.
    Stuck,
    /// The process ended by itself or could not start.
    Crash,
}

/// A broker that refuses everything.
pub struct DenyAll;

impl HostBroker for DenyAll {
    fn handle_call(&self, _: &str, op: &str, _: Value) -> Result<Value, String> {
        Err(format!("{op}: no host operation is available"))
    }
}

/// The turn budget of a menu, a search, a step of the interface.
pub const TURN_BUDGET_UI: Duration = Duration::from_millis(50);
/// The turn budget of an event or a job.
pub const TURN_BUDGET_EVENT: Duration = Duration::from_millis(500);
/// How long an event may take to settle, its host calls included.
pub const TIMEOUT_EVENT: Duration = Duration::from_secs(3);
pub const TIMEOUT_COMMAND: Duration = Duration::from_secs(30);
/// A step of a dialog or wizard.
pub const TIMEOUT_INTERACTIVE: Duration = Duration::from_secs(120);
/// A background job or a store's sync.
pub const TIMEOUT_JOB: Duration = Duration::from_secs(300);
/// A process with nothing to do for this long is stopped.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
/// The resident memory a process may use beyond its engine's limit.
pub const RSS_HEADROOM: u64 = 64 * 1024 * 1024;
/// Errors kept in [`ActivityStats::errors`].
pub const ERROR_LOG: usize = 50;

/// How long a request may take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvokeOptions {
    /// The most one turn of its script may take (the engine interrupts it).
    pub turn_budget: Duration,
    /// The most the request may take to settle, its host calls included.
    pub timeout: Duration,
}

impl InvokeOptions {
    pub const fn new(turn_budget: Duration, timeout: Duration) -> Self {
        Self { turn_budget, timeout }
    }
    pub const fn ui() -> Self {
        Self::new(TURN_BUDGET_UI, TIMEOUT_COMMAND)
    }
    pub const fn event() -> Self {
        Self::new(TURN_BUDGET_EVENT, TIMEOUT_EVENT)
    }
    pub const fn command() -> Self {
        Self::new(TURN_BUDGET_EVENT, TIMEOUT_COMMAND)
    }
    pub const fn interactive() -> Self {
        Self::new(TURN_BUDGET_UI, TIMEOUT_INTERACTIVE)
    }
    pub const fn job() -> Self {
        Self::new(TURN_BUDGET_EVENT, TIMEOUT_JOB)
    }
}

/// What starting an extension's process takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchSpec {
    pub id: String,
    /// The package's modules: path → text, as checked.
    pub files: BTreeMap<String, String>,
    pub entry: String,
    /// The engine's memory limit, bytes.
    pub memory_limit: u64,
    /// The `heronite:<module>` names it may import (and call).
    pub granted_modules: Vec<String>,
}

impl LaunchSpec {
    pub fn from_package(pkg: &ExtPackage) -> Self {
        Self {
            id: pkg.manifest.id.clone(),
            files: pkg.scripts.clone(),
            entry: pkg.manifest.main.clone(),
            memory_limit: pkg.manifest.memory,
            granted_modules: granted_modules(&pkg.manifest),
        }
    }

    /// Whether host call `op` is in a module it was granted
    /// ([`crate::ops::allowed`]).
    pub fn allows(&self, op: &str) -> bool {
        crate::ops::allowed(&self.granted_modules, op)
    }
}

/// How the supervisor runs processes.
#[derive(Debug, Clone)]
pub struct SupervisorConfig {
    /// `heronite-ext-host`.
    pub host_binary: PathBuf,
    /// Under the OS sandbox (off only for tests and debugging).
    pub sandboxed: bool,
    /// Processes starting at once.
    pub max_spawning: usize,
    pub idle_timeout: Duration,
    /// What a turn may take past its budget before the process is killed.
    pub grace: Duration,
    pub rss_headroom: u64,
    /// Failures in a row before it is stopped.
    pub max_failures: u32,
    /// The first backoff, doubled at each failure in a row.
    pub backoff_base: Duration,
    pub backoff_max: Duration,
    /// Threads answering each process's host calls.
    pub call_workers: usize,
    /// How often the watchdog looks.
    pub tick: Duration,
}

impl SupervisorConfig {
    pub fn new(host_binary: impl Into<PathBuf>) -> Self {
        Self {
            host_binary: host_binary.into(),
            sandboxed: true,
            max_spawning: 2,
            idle_timeout: IDLE_TIMEOUT,
            grace: GRACE,
            rss_headroom: RSS_HEADROOM,
            max_failures: 5,
            backoff_base: Duration::from_secs(1),
            backoff_max: Duration::from_secs(5 * 60),
            call_workers: 4,
            tick: Duration::from_millis(50),
        }
    }

    /// `heronite-ext-host` beside the running program.
    pub fn default_host_binary() -> PathBuf {
        let name = format!("heronite-ext-host{}", std::env::consts::EXE_SUFFIX);
        std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join(&name))).unwrap_or_else(|| PathBuf::from(name))
    }

    /// The wait before starting again after `failures` in a row.
    pub fn backoff(&self, failures: u32) -> Duration {
        if failures == 0 {
            return Duration::ZERO;
        }
        let factor = 1u32.checked_shl(failures.saturating_sub(1).min(20)).unwrap_or(u32::MAX);
        self.backoff_base.saturating_mul(factor).min(self.backoff_max)
    }
}

/// Where an extension is.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ExtStatus {
    /// Not running; started when needed.
    #[default]
    Idle,
    Starting,
    Running,
    /// Failed lately: not started again before this.
    Backoff {
        until: Instant,
    },
    /// Failed too often in a row: not started until enabled again.
    Stopped {
        reason: String,
    },
}

/// One error of the activity log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErrorEntry {
    pub at: SystemTime,
    /// One line, addresses without their queries.
    pub message: String,
}

/// What an extension did lately (the Activity tab).
#[derive(Debug, Clone, Default)]
pub struct ActivityStats {
    pub status: ExtStatus,
    /// When a request last went to it.
    pub last_run: Option<SystemTime>,
    pub invocations: u64,
    pub events: u64,
    /// Host calls, by operation.
    pub calls_by_op: BTreeMap<String, u64>,
    /// Requests to the network, by host ([`ExtensionSupervisor::record_request`]).
    pub requests_by_host: BTreeMap<String, u64>,
    /// The latest last, at most [`ERROR_LOG`].
    pub errors: VecDeque<ErrorEntry>,
    pub failures_in_a_row: u32,
    /// Processes killed (stuck or over their memory).
    pub kills: u32,
    pub last_limit: Option<Limit>,
    pub spawns: u32,
    /// The functions its entry module exports (once started).
    pub exports: Vec<String>,
    pub heap_bytes: usize,
    pub rss_bytes: Option<u64>,
}

impl ActivityStats {
    fn error(&mut self, message: &str) {
        let message = heronite_package::net::scrub(&heronite_package::id::one_line(&message.chars().take(500).collect::<String>()));
        if self.errors.len() >= ERROR_LOG {
            self.errors.pop_front();
        }
        self.errors.push_back(ErrorEntry { at: SystemTime::now(), message });
    }
}

// ---------------------------------------------------------------------------
// One process.

/// Why a request got no result.
#[derive(Debug, Clone)]
enum Failure {
    /// What the script threw.
    Script(String),
    /// A turn went over its budget (the process said so, not its text).
    Budget(String),
    Stuck,
    Memory,
    ShuttingDown,
    Ended,
}

/// Why the supervisor ended a process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Death {
    Stuck,
    Memory,
    Shutdown,
}

struct Watchdog {
    /// The budget of each line sent and not yet answered by a heartbeat,
    /// and whether a request in flight owns it.
    turns: VecDeque<(Duration, bool)>,
    /// When the first of them started (the turn before it ended).
    front_since: Instant,
}

/// A host call to answer: its id, operation, arguments, request, and the
/// turn budget its answer runs with (`None`: no request in flight owns it,
/// and its answer has the guest's default).
type Job = (u64, String, Value, u64, Option<Duration>);

struct HostProcess {
    ext_id: String,
    pid: u32,
    spec: Arc<LaunchSpec>,
    child: Mutex<Child>,
    stdin: Mutex<Option<ChildStdin>>,
    pending: Mutex<HashMap<u64, mpsc::Sender<Result<Value, Failure>>>>,
    /// The invocation and turn budget of each request in flight, by
    /// request id.
    invocations: Mutex<HashMap<u64, (u64, Duration)>>,
    ready: Mutex<Option<mpsc::Sender<Result<(Vec<String>, usize), String>>>>,
    next_req: AtomicU64,
    watchdog: Mutex<Watchdog>,
    last_activity: Mutex<Instant>,
    inflight_calls: AtomicUsize,
    /// Its output ended (it exited or was killed).
    ended: AtomicBool,
    death: Mutex<Option<Death>>,
    /// The code it exited with, when it ended by itself.
    exit_code: Mutex<Option<i32>>,
    heap_bytes: AtomicUsize,
    threads: Mutex<Vec<JoinHandle<()>>>,
    memory_cap: u64,
    _job: Mutex<Option<JobGuard>>,
}

impl HostProcess {
    fn send(&self, message: &HostToGuest, budget: Duration) -> Result<(), String> {
        self.send_as(message, budget, true)
    }

    /// Sends `message`, a turn of `budget`. A turn no request in flight
    /// owns (`owned` false: a cancelled request's work, a stray timer's)
    /// neither counts as activity nor keeps the process busy, so a process
    /// left with only such work is stopped when idle.
    fn send_as(&self, message: &HostToGuest, budget: Duration, owned: bool) -> Result<(), String> {
        let line = proto::encode(message);
        let mut stdin = self.stdin.lock();
        let Some(w) = stdin.as_mut() else { return Err("its input is closed".into()) };
        {
            let mut wd = self.watchdog.lock();
            if wd.turns.is_empty() {
                wd.front_since = Instant::now();
            }
            wd.turns.push_back((budget, owned));
        }
        if owned {
            *self.last_activity.lock() = Instant::now();
        }
        w.write_all(line.as_bytes()).and_then(|()| w.write_all(b"\n")).and_then(|()| w.flush()).map_err(|e| e.to_string())
    }

    fn turn_ended(&self) {
        let mut wd = self.watchdog.lock();
        let owned = wd.turns.pop_front().is_none_or(|(_, owned)| owned);
        wd.front_since = Instant::now();
        drop(wd);
        if owned {
            *self.last_activity.lock() = Instant::now();
        }
    }

    /// Whether its oldest turn went past its budget and `grace`.
    fn overdue(&self, grace: Duration) -> bool {
        let wd = self.watchdog.lock();
        wd.turns.front().is_some_and(|(budget, _)| wd.front_since.elapsed() > *budget + grace)
    }

    /// Whether a request in flight, or work one owns, is under way.
    fn busy(&self) -> bool {
        !self.pending.lock().is_empty()
            || self.watchdog.lock().turns.iter().any(|(_, owned)| *owned)
            || self.inflight_calls.load(Ordering::SeqCst) > 0
    }

    fn idle_for(&self) -> Duration {
        self.last_activity.lock().elapsed()
    }

    fn has_ended(&self) -> bool {
        self.ended.load(Ordering::SeqCst)
    }

    fn kill(&self, death: Death) {
        {
            let mut d = self.death.lock();
            if d.is_none() {
                *d = Some(death);
            }
        }
        let _ = self.child.lock().kill();
    }
}

/// Ends `procs`: asks each to shut down when `graceful` (waiting up to a
/// second), kills what is left, reaps them and joins their threads.
fn teardown(procs: &[Arc<HostProcess>], graceful: bool) {
    if procs.is_empty() {
        return;
    }
    if graceful {
        for p in procs {
            if !p.has_ended() {
                {
                    let mut death = p.death.lock();
                    if death.is_none() {
                        *death = Some(Death::Shutdown);
                    }
                }
                let _ = p.send(&HostToGuest::Shutdown, GRACE);
            }
        }
        let until = Instant::now() + Duration::from_secs(1);
        for p in procs {
            while Instant::now() < until && matches!(p.child.lock().try_wait(), Ok(None)) {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }
    for p in procs {
        p.kill(Death::Shutdown);
        let _ = p.child.lock().wait();
        p.stdin.lock().take();
    }
    for p in procs {
        let threads = std::mem::take(&mut *p.threads.lock());
        for t in threads {
            let _ = t.join();
        }
        p._job.lock().take();
    }
}

// ---------------------------------------------------------------------------
// The supervisor.

struct Entry {
    id: String,
    spec: Arc<LaunchSpec>,
    process: Option<Arc<HostProcess>>,
    starting: bool,
    backoff_until: Option<Instant>,
    stopped: Option<String>,
    stats: ActivityStats,
}

impl Entry {
    fn status(&self) -> ExtStatus {
        if let Some(reason) = &self.stopped {
            return ExtStatus::Stopped { reason: reason.clone() };
        }
        if self.starting {
            return ExtStatus::Starting;
        }
        if self.process.is_some() {
            return ExtStatus::Running;
        }
        match self.backoff_until {
            Some(until) if until > Instant::now() => ExtStatus::Backoff { until },
            _ => ExtStatus::Idle,
        }
    }
}

#[derive(Default)]
struct State {
    exts: HashMap<String, Entry>,
    spawning: usize,
}

type Listener = Arc<dyn Fn(&str, &ActivityStats) + Send + Sync>;
type FailureHook = Arc<dyn Fn(&str, &FailureNote) + Send + Sync>;
type SuccessHook = Arc<dyn Fn(&str) + Send + Sync>;

struct Inner {
    config: SupervisorConfig,
    broker: Arc<dyn HostBroker>,
    state: Mutex<State>,
    changed: Condvar,
    threads_alive: Arc<AtomicUsize>,
    stop: AtomicBool,
    listener: Mutex<Option<Listener>>,
    failure_hook: Mutex<Option<FailureHook>>,
    success_hook: Mutex<Option<SuccessHook>>,
}

/// Counts a thread for [`ExtensionSupervisor::live_threads`] while it runs.
struct Counted(Arc<AtomicUsize>);

impl Drop for Counted {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn spawn_counted(counter: &Arc<AtomicUsize>, name: String, f: impl FnOnce() + Send + 'static) -> std::io::Result<JoinHandle<()>> {
    counter.fetch_add(1, Ordering::SeqCst);
    let guard = Counted(counter.clone());
    std::thread::Builder::new().name(name).spawn(move || {
        let _guard = guard;
        f();
    })
}

fn millis(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX).max(1)
}

impl Inner {
    fn notify(&self, id: &str) {
        let listener = self.listener.lock().clone();
        if let Some(listener) = listener {
            if let Some(stats) = self.stats(id) {
                listener(id, &stats);
            }
        }
    }

    fn stats(&self, id: &str) -> Option<ActivityStats> {
        let st = self.state.lock();
        let e = st.exts.get(id)?;
        let mut stats = e.stats.clone();
        stats.status = e.status();
        if let Some(p) = &e.process {
            stats.heap_bytes = p.heap_bytes.load(Ordering::Relaxed);
        }
        Some(stats)
    }

    /// Counts a failure of `e`: the backoff, or stopped at the limit.
    /// Returns whether it is now stopped. The failure hook hears of it.
    fn fail(&self, e: &mut Entry, kind: FailureKind, reason: &str, limit: Option<Limit>) -> bool {
        e.stats.error(reason);
        e.stats.failures_in_a_row = e.stats.failures_in_a_row.saturating_add(1);
        if limit.is_some() {
            e.stats.last_limit = limit;
        }
        let stopped = e.stats.failures_in_a_row >= self.config.max_failures;
        let shown = e.stats.errors.back().map_or_else(|| reason.to_owned(), |x| x.message.clone());
        if stopped {
            e.stopped = Some(shown.clone());
        } else {
            e.backoff_until = Some(Instant::now() + self.config.backoff(e.stats.failures_in_a_row));
        }
        let hook = self.failure_hook.lock().clone();
        if let Some(hook) = hook {
            hook(&e.id, &FailureNote { reason: shown, kind, in_a_row: e.stats.failures_in_a_row, stopped });
        }
        stopped
    }

    /// Counts the end of process `p` of `e`, which ended by itself, once:
    /// by the code it exited with. Whether `e` is stopped now.
    fn count_end(&self, e: &mut Entry, p: &HostProcess) -> bool {
        match *p.exit_code.lock() {
            // Counted already, with the request whose turn ran over.
            Some(proto::EXIT_POISONED_COUNTED) => {
                e.stats.error("it left work that does not end, and was started again");
                false
            }
            Some(proto::EXIT_POISONED) => {
                self.fail(e, FailureKind::Time, "it left work that does not end (a promise chain that feeds itself)", Some(Limit::Time))
            }
            Some(proto::EXIT_OUT_OF_MEMORY) => {
                self.fail(e, FailureKind::Memory, "it ran out of memory where it could not go on", Some(Limit::Memory))
            }
            Some(proto::EXIT_OVERRUN) => {
                self.fail(e, FailureKind::Stuck, "a turn ran on past its budget where it could not be stopped", Some(Limit::Stuck))
            }
            _ => self.fail(e, FailureKind::Crash, "the extension process ended unexpectedly", None),
        }
    }

    /// A request went well (or the user enabled `e` again): the failures
    /// in a row start again.
    fn succeed(&self, e: &mut Entry) {
        let had_failures = e.stats.failures_in_a_row > 0 || e.stopped.is_some();
        e.stats.failures_in_a_row = 0;
        e.backoff_until = None;
        if had_failures {
            let hook = self.success_hook.lock().clone();
            if let Some(hook) = hook {
                hook(&e.id);
            }
        }
    }

    /// The running process of `id`, started if need be.
    fn ensure_running(self: &Arc<Self>, id: &str) -> Result<Arc<HostProcess>, ExtError> {
        let mut retired = Vec::new();
        let picked = {
            let mut st = self.state.lock();
            loop {
                let max = self.config.max_spawning.max(1);
                let spawning = st.spawning;
                let Some(e) = st.exts.get_mut(id) else { break Err(ExtError::NotInstalled(id.to_owned())) };
                if let Some(reason) = &e.stopped {
                    break Err(ExtError::Stopped(reason.clone()));
                }
                if let Some(p) = e.process.clone() {
                    if !p.has_ended() {
                        break Ok(Err(p));
                    }
                    // Ended before the watchdog saw it.
                    e.process = None;
                    let stopped = self.count_end(e, &p);
                    retired.push(p);
                    if stopped {
                        break Err(ExtError::Stopped(e.stopped.clone().unwrap_or_default()));
                    }
                }
                if e.starting || spawning >= max {
                    self.changed.wait(&mut st);
                    continue;
                }
                if let Some(until) = e.backoff_until {
                    let now = Instant::now();
                    if until > now {
                        break Err(ExtError::Backoff(until - now));
                    }
                }
                e.starting = true;
                let spec = e.spec.clone();
                st.spawning += 1;
                break Ok(Ok(spec));
            }
        };
        if !retired.is_empty() {
            teardown(&retired, false);
            self.notify(id);
        }
        let spec = match picked? {
            Err(running) => return Ok(running),
            Ok(spec) => spec,
        };
        let started = self.spawn(&spec);
        let mut discard = None;
        let result = {
            let mut st = self.state.lock();
            st.spawning -= 1;
            let outcome = match st.exts.get_mut(id) {
                Some(e) => {
                    e.starting = false;
                    match started {
                        Ok((p, exports, heap)) if Arc::ptr_eq(&e.spec, &spec) => {
                            e.stats.spawns += 1;
                            e.stats.exports = exports;
                            e.stats.heap_bytes = heap;
                            e.process = Some(p.clone());
                            Ok(p)
                        }
                        Ok((p, _, _)) => {
                            // Registered again while it started: not this one.
                            discard = Some(p);
                            Err(ExtError::Runtime("the extension changed while it started".into()))
                        }
                        Err(err) => {
                            let limit = match &err {
                                ExtError::Stuck(_) => Some(Limit::Stuck),
                                _ => None,
                            };
                            if limit.is_some() {
                                e.stats.kills += 1;
                            }
                            let kind = if limit.is_some() { FailureKind::Stuck } else { FailureKind::Crash };
                            if self.fail(e, kind, &err.to_string(), limit) {
                                Err(ExtError::Stopped(err.to_string()))
                            } else {
                                Err(err)
                            }
                        }
                    }
                }
                None => {
                    discard = started.ok().map(|(p, _, _)| p);
                    Err(ExtError::NotInstalled(id.to_owned()))
                }
            };
            self.changed.notify_all();
            outcome
        };
        if let Some(p) = discard {
            teardown(&[p], true);
        }
        self.notify(id);
        result
    }

    /// Starts a process for `spec` and activates it.
    fn spawn(self: &Arc<Self>, spec: &Arc<LaunchSpec>) -> Result<(Arc<HostProcess>, Vec<String>, usize), ExtError> {
        let cfg = &self.config;
        let cap = spec.memory_limit.saturating_add(cfg.rss_headroom);
        let mut cmd = if cfg.sandboxed {
            build_isolated_command(&HostSandboxSpec { binary: cfg.host_binary.clone(), args: Vec::new(), memory_limit_bytes: Some(cap) })
                .map_err(|e| ExtError::Runtime(format!("cannot sandbox {}: {e}", cfg.host_binary.display())))?
        } else {
            let mut c = Command::new(&cfg.host_binary);
            c.env_clear();
            c
        };
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        let mut child = cmd.spawn().map_err(|e| ExtError::Runtime(format!("cannot start {}: {e}", cfg.host_binary.display())))?;
        let job = match attach_job_object(&child, Some(cap)) {
            Ok(j) => Some(j),
            Err(e) => {
                log::warn!("extensions: {}: no job object ({e})", spec.id);
                None
            }
        };
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(ExtError::Runtime("its pipes could not be opened".into()));
        };
        let proc = Arc::new(HostProcess {
            ext_id: spec.id.clone(),
            pid: child.id(),
            spec: spec.clone(),
            child: Mutex::new(child),
            stdin: Mutex::new(Some(stdin)),
            pending: Mutex::new(HashMap::new()),
            invocations: Mutex::new(HashMap::new()),
            ready: Mutex::new(None),
            next_req: AtomicU64::new(0),
            watchdog: Mutex::new(Watchdog { turns: VecDeque::new(), front_since: Instant::now() }),
            last_activity: Mutex::new(Instant::now()),
            inflight_calls: AtomicUsize::new(0),
            ended: AtomicBool::new(false),
            death: Mutex::new(None),
            exit_code: Mutex::new(None),
            heap_bytes: AtomicUsize::new(0),
            threads: Mutex::new(Vec::new()),
            memory_cap: cap,
            _job: Mutex::new(job),
        });
        let (ready_tx, ready_rx) = mpsc::channel();
        *proc.ready.lock() = Some(ready_tx);
        let (call_tx, call_rx) = mpsc::channel::<Job>();
        let call_rx = Arc::new(Mutex::new(call_rx));
        let mut threads = Vec::new();
        let spawned = (|| -> std::io::Result<()> {
            let (p, weak) = (proc.clone(), Arc::downgrade(self));
            threads.push(spawn_counted(&self.threads_alive, format!("ext-{}-out", spec.id), move || {
                read_output(&p, stdout, &call_tx, &weak)
            })?);
            for i in 0..cfg.call_workers.max(1) {
                let (p, rx, broker) = (proc.clone(), call_rx.clone(), self.broker.clone());
                threads
                    .push(spawn_counted(&self.threads_alive, format!("ext-{}-call{i}", spec.id), move || answer_calls(&p, &rx, &*broker))?);
            }
            Ok(())
        })();
        proc.threads.lock().extend(threads);
        if let Err(e) = spawned {
            teardown(&[proc], false);
            return Err(ExtError::Runtime(format!("cannot start its threads: {e}")));
        }
        let activate = HostToGuest::Activate {
            files: spec.files.clone(),
            entry: spec.entry.clone(),
            memory_limit: usize::try_from(spec.memory_limit).unwrap_or(usize::MAX),
            granted_modules: spec.granted_modules.clone(),
            ops: crate::ops::ops_for(&spec.granted_modules),
        };
        if let Err(e) = proc.send(&activate, ACTIVATE_BUDGET) {
            teardown(&[proc], false);
            return Err(ExtError::Runtime(format!("cannot activate it: {e}")));
        }
        match ready_rx.recv_timeout(ACTIVATE_BUDGET + cfg.grace) {
            Ok(Ok((exports, heap))) => Ok((proc, exports, heap)),
            Ok(Err(message)) => {
                teardown(&[proc], false);
                Err(ExtError::Script(heronite_package::net::scrub(&message)))
            }
            Err(_) => {
                proc.kill(Death::Stuck);
                teardown(&[proc], false);
                Err(ExtError::Stuck(format!("it did not get ready within {} s", (ACTIVATE_BUDGET + cfg.grace).as_secs())))
            }
        }
    }

    fn note(&self, id: &str, f: impl FnOnce(&mut ActivityStats)) {
        if let Some(e) = self.state.lock().exts.get_mut(id) {
            f(&mut e.stats);
        }
    }

    /// One look of the watchdog.
    fn check(&self, check_rss: bool) {
        let grace = self.config.grace;
        let mut killed = Vec::new();
        let mut idle = Vec::new();
        let mut changed = Vec::new();
        {
            let mut st = self.state.lock();
            for (id, e) in st.exts.iter_mut() {
                let Some(p) = e.process.clone() else { continue };
                if p.has_ended() {
                    e.process = None;
                    self.count_end(e, &p);
                    killed.push(p);
                    changed.push(id.clone());
                } else if p.overdue(grace) {
                    p.kill(Death::Stuck);
                    e.process = None;
                    e.stats.kills += 1;
                    let budget = p.watchdog.lock().turns.front().map(|(b, _)| *b).unwrap_or_default();
                    let why = format!("a turn of {} ms got no answer within {} ms more (stuck)", budget.as_millis(), grace.as_millis());
                    self.fail(e, FailureKind::Stuck, &why, Some(Limit::Stuck));
                    killed.push(p);
                    changed.push(id.clone());
                } else if check_rss {
                    let rss = process_rss_bytes(p.pid);
                    e.stats.rss_bytes = rss;
                    if rss.is_some_and(|r| r > p.memory_cap) {
                        p.kill(Death::Memory);
                        e.process = None;
                        e.stats.kills += 1;
                        let why = format!("it used {} MB, more than {} MB", rss.unwrap_or(0) >> 20, p.memory_cap >> 20);
                        self.fail(e, FailureKind::Memory, &why, Some(Limit::Memory));
                        killed.push(p);
                        changed.push(id.clone());
                    }
                }
                if let Some(p) = e.process.clone() {
                    if !p.busy() && p.idle_for() >= self.config.idle_timeout {
                        e.process = None;
                        idle.push(p);
                        changed.push(id.clone());
                    }
                }
            }
            if !changed.is_empty() {
                self.changed.notify_all();
            }
        }
        teardown(&killed, false);
        teardown(&idle, true);
        for id in changed {
            self.notify(&id);
        }
    }
}

/// Reads what process `p` sends until its output ends.
fn read_output(p: &Arc<HostProcess>, out: ChildStdout, calls: &mpsc::Sender<Job>, inner: &Weak<Inner>) {
    let note = |f: &dyn Fn(&mut ActivityStats)| {
        if let Some(inner) = inner.upgrade() {
            inner.note(&p.ext_id, f);
        }
    };
    let mut reader = BufReader::new(out);
    loop {
        let mut line = Vec::new();
        match (&mut reader).take(MAX_LINE as u64 + 1).read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) if line.len() > MAX_LINE => {
                note(&|s| s.error("it sent a message longer than the protocol allows"));
                p.kill(Death::Shutdown);
                break;
            }
            Ok(_) => {}
        }
        let Ok(text) = std::str::from_utf8(&line) else { continue };
        if text.trim().is_empty() {
            continue;
        }
        let message = match proto::decode::<GuestToHost>(text) {
            Ok(m) => m,
            Err(e) => {
                note(&|s| s.error(&e));
                continue;
            }
        };
        match message {
            GuestToHost::Ready { exports, heap_bytes } => {
                p.turn_ended();
                p.heap_bytes.store(heap_bytes, Ordering::Relaxed);
                if let Some(tx) = p.ready.lock().take() {
                    let _ = tx.send(Ok((exports, heap_bytes)));
                }
            }
            GuestToHost::Error { message } => {
                let waiting = p.ready.lock().take();
                match waiting {
                    Some(tx) => {
                        p.turn_ended();
                        let _ = tx.send(Err(message));
                    }
                    None => note(&|s| s.error(&message)),
                }
            }
            GuestToHost::Call { call_id, op, args, req_id } => {
                note(&|s| *s.calls_by_op.entry(op.clone()).or_default() += 1);
                // The request it belongs to, if it is still running: its
                // answer runs with that request's budget, as the guest's
                // turn does. Else it is ownerless (see `send_as`).
                let request = p.invocations.lock().get(&req_id).copied();
                let (invocation, budget) = request.map_or((0, None), |(i, b)| (i, Some(b)));
                if budget.is_some() {
                    p.inflight_calls.fetch_add(1, Ordering::SeqCst);
                }
                if calls.send((call_id, op, args, invocation, budget)).is_err() && budget.is_some() {
                    p.inflight_calls.fetch_sub(1, Ordering::SeqCst);
                }
            }
            GuestToHost::InvokeResult { req_id, result, heap_bytes, over_budget } => {
                p.heap_bytes.store(heap_bytes, Ordering::Relaxed);
                if let Some(tx) = p.pending.lock().remove(&req_id) {
                    let _ = tx.send(result.map_err(|m| if over_budget { Failure::Budget(m) } else { Failure::Script(m) }));
                }
            }
            GuestToHost::Heartbeat { heap_bytes } => {
                p.heap_bytes.store(heap_bytes, Ordering::Relaxed);
                p.turn_ended();
            }
        }
    }
    if p.death.lock().is_none() {
        *p.exit_code.lock() = exit_code(p);
    }
    p.ended.store(true, Ordering::SeqCst);
    let why = match *p.death.lock() {
        Some(Death::Stuck) => Failure::Stuck,
        Some(Death::Memory) => Failure::Memory,
        Some(Death::Shutdown) => Failure::ShuttingDown,
        None => Failure::Ended,
    };
    for (_, tx) in p.pending.lock().drain() {
        let _ = tx.send(Err(why.clone()));
    }
    if let Some(tx) = p.ready.lock().take() {
        let _ = tx.send(Err("the process ended before it was ready".into()));
    }
}

/// The code process `p` exited with, once its output ended (it may take a
/// moment to exit after that); `None` when it does not tell.
fn exit_code(p: &HostProcess) -> Option<i32> {
    for _ in 0..40 {
        // Not held while it sleeps: teardown may want the child meanwhile.
        let status = p.child.lock().try_wait();
        match status {
            Ok(Some(status)) => return status.code(),
            Ok(None) => std::thread::sleep(Duration::from_millis(5)),
            Err(_) => return None,
        }
    }
    None
}

/// Answers host calls of process `p` until its output ends.
fn answer_calls(p: &Arc<HostProcess>, rx: &Mutex<mpsc::Receiver<Job>>, broker: &dyn HostBroker) {
    loop {
        let job = rx.lock().recv();
        let Ok((call_id, op, args, invocation, budget)) = job else { return };
        let result = if p.spec.allows(&op) {
            std::panic::catch_unwind(AssertUnwindSafe(|| broker.handle_call_in(&p.ext_id, &op, args, invocation)))
                .unwrap_or_else(|_| Err(format!("{op}: the host failed")))
        } else {
            Err(format!("{op}: not granted by the extension's manifest"))
        };
        let owned = budget.is_some();
        let _ = p.send_as(&HostToGuest::CallReply { call_id, result }, budget.unwrap_or(DEFAULT_TURN_BUDGET), owned);
        if owned {
            p.inflight_calls.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

/// Runs general extensions' processes (see the module docs).
pub struct ExtensionSupervisor {
    inner: Arc<Inner>,
    monitor: Option<JoinHandle<()>>,
}

impl ExtensionSupervisor {
    pub fn new(config: SupervisorConfig, broker: Arc<dyn HostBroker>) -> Self {
        let inner = Arc::new(Inner {
            config,
            broker,
            state: Mutex::new(State::default()),
            changed: Condvar::new(),
            threads_alive: Arc::new(AtomicUsize::new(0)),
            stop: AtomicBool::new(false),
            listener: Mutex::new(None),
            failure_hook: Mutex::new(None),
            success_hook: Mutex::new(None),
        });
        let weak = Arc::downgrade(&inner);
        let monitor = spawn_counted(&inner.threads_alive, "ext-watchdog".into(), move || {
            let rss_every = Duration::from_millis(500);
            let mut last_rss = Instant::now();
            loop {
                let Some(inner) = weak.upgrade() else { return };
                if inner.stop.load(Ordering::SeqCst) {
                    return;
                }
                let check_rss = last_rss.elapsed() >= rss_every;
                if check_rss {
                    last_rss = Instant::now();
                }
                inner.check(check_rss);
                let tick = inner.config.tick;
                drop(inner);
                std::thread::sleep(tick);
            }
        })
        .ok();
        Self { inner, monitor }
    }

    pub fn config(&self) -> &SupervisorConfig {
        &self.inner.config
    }

    /// Called (on whichever thread) when an extension starts, fails, is
    /// stopped or enabled again.
    pub fn set_listener(&self, listener: impl Fn(&str, &ActivityStats) + Send + Sync + 'static) {
        *self.inner.listener.lock() = Some(Arc::new(listener));
    }

    /// Makes `spec` the extension to run under its id. A process running an
    /// earlier version is stopped (the next request starts the new one).
    pub fn register(&self, spec: LaunchSpec) {
        let id = spec.id.clone();
        let old = {
            let mut st = self.inner.state.lock();
            match st.exts.get_mut(&id) {
                Some(e) if *e.spec == spec => None,
                Some(e) => {
                    e.spec = Arc::new(spec);
                    e.process.take()
                }
                None => {
                    st.exts.insert(
                        id.clone(),
                        Entry {
                            id,
                            spec: Arc::new(spec),
                            process: None,
                            starting: false,
                            backoff_until: None,
                            stopped: None,
                            stats: ActivityStats::default(),
                        },
                    );
                    None
                }
            }
        };
        teardown(&old.into_iter().collect::<Vec<_>>(), true);
    }

    /// Forgets `id`, stopping its process.
    pub fn unregister(&self, id: &str) {
        let old = self.inner.state.lock().exts.remove(id).and_then(|e| e.process);
        teardown(&old.into_iter().collect::<Vec<_>>(), true);
        self.inner.changed.notify_all();
    }

    pub fn is_registered(&self, id: &str) -> bool {
        self.inner.state.lock().exts.contains_key(id)
    }

    pub fn is_running(&self, id: &str) -> bool {
        self.inner.state.lock().exts.get(id).and_then(|e| e.process.as_ref()).is_some_and(|p| !p.has_ended())
    }

    /// The process id of `id`'s running process (the sandbox's when it is
    /// sandboxed), for diagnostics.
    pub fn pid(&self, id: &str) -> Option<u32> {
        self.inner.state.lock().exts.get(id).and_then(|e| e.process.as_ref()).map(|p| p.pid)
    }

    /// Starts `id` if it is not running (an activation event such as
    /// `startup`); returns its exports.
    pub fn activate(&self, id: &str) -> Result<Vec<String>, ExtError> {
        self.inner.ensure_running(id)?;
        Ok(self.inner.stats(id).map(|s| s.exports).unwrap_or_default())
    }

    /// Calls `handler` (an export of its entry module) with `args`; waits
    /// for what it settles to, within `opts.timeout`.
    pub fn invoke(&self, id: &str, handler: &str, args: Value, opts: InvokeOptions) -> Result<Value, ExtError> {
        self.invoke_as(id, handler, args, opts, next_invocation())
    }

    /// [`Self::invoke`] as request `invocation` (from [`next_invocation`]):
    /// the host calls the handler makes reach the broker with it, so what
    /// the caller told the broker about it (a gesture) applies to them
    /// alone.
    pub fn invoke_as(&self, id: &str, handler: &str, args: Value, opts: InvokeOptions, invocation: u64) -> Result<Value, ExtError> {
        self.request(id, opts, false, invocation, |req_id, turn_budget_ms| HostToGuest::Invoke {
            req_id,
            handler: handler.to_owned(),
            args,
            turn_budget_ms,
        })
    }

    /// Delivers event `name` to the listeners `id` registered; waits until
    /// they settle.
    pub fn event(&self, id: &str, name: &str, payload: Value, opts: InvokeOptions) -> Result<(), ExtError> {
        self.request(id, opts, true, next_invocation(), |req_id, turn_budget_ms| HostToGuest::Event {
            req_id,
            name: name.to_owned(),
            payload,
            turn_budget_ms,
        })
        .map(|_| ())
    }

    fn request(
        &self,
        id: &str,
        opts: InvokeOptions,
        event: bool,
        invocation: u64,
        make: impl FnOnce(u64, u64) -> HostToGuest,
    ) -> Result<Value, ExtError> {
        let proc = self.inner.ensure_running(id)?;
        let (tx, rx) = mpsc::channel();
        let req_id = proc.next_req.fetch_add(1, Ordering::SeqCst) + 1;
        proc.pending.lock().insert(req_id, tx);
        proc.invocations.lock().insert(req_id, (invocation, opts.turn_budget));
        // However this ends, the invocation's host calls stop being its own.
        let _ended = InvocationEnd { proc: proc.clone(), req_id, broker: self.inner.broker.clone(), invocation };
        if proc.has_ended() {
            proc.pending.lock().remove(&req_id);
            return Err(ExtError::Runtime("the extension process ended".into()));
        }
        self.inner.note(id, |s| {
            s.last_run = Some(SystemTime::now());
            if event {
                s.events += 1;
            } else {
                s.invocations += 1;
            }
        });
        if let Err(e) = proc.send(&make(req_id, millis(opts.turn_budget)), opts.turn_budget) {
            proc.pending.lock().remove(&req_id);
            return Err(ExtError::Runtime(format!("cannot reach the extension process: {e}")));
        }
        let mut outcome = rx.recv_timeout(opts.timeout);
        if outcome.is_err() {
            proc.pending.lock().remove(&req_id);
            // A result the reader sent before the entry went still counts.
            if let Ok(late) = rx.try_recv() {
                outcome = Ok(late);
            }
        }
        if matches!(outcome, Err(mpsc::RecvTimeoutError::Timeout)) {
            // The guest forgets it too: a request whose work was stopped
            // mid-way never settles, and would stay there.
            let _ = proc.send_as(&HostToGuest::Cancel { req_id }, opts.turn_budget, false);
        }
        // What to count, and the answer.
        type Counted = (String, FailureKind, Option<Limit>);
        let (failure, answer): (Option<Counted>, Result<Value, ExtError>) = match outcome {
            Ok(Ok(value)) => (None, Ok(value)),
            Ok(Err(Failure::Budget(message))) => {
                let message = heronite_package::net::scrub(&message);
                (Some((message.clone(), FailureKind::Time, Some(Limit::Time))), Err(ExtError::Script(message)))
            }
            Ok(Err(Failure::Script(message))) => {
                let message = heronite_package::net::scrub(&message);
                self.inner.note(id, |s| s.error(&message));
                return Err(ExtError::Script(message));
            }
            // Counted by the watchdog when it killed it.
            Ok(Err(Failure::Stuck)) => return Err(ExtError::Stuck("its process stopped answering and was killed".into())),
            Ok(Err(Failure::Memory)) => return Err(ExtError::Memory("its process used more memory than it may".into())),
            Ok(Err(Failure::ShuttingDown)) => return Err(ExtError::Runtime("the extension was stopped".into())),
            Ok(Err(Failure::Ended)) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                self.retire_crashed(id, &proc);
                return Err(ExtError::Runtime("the extension process ended".into()));
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let why = format!("it did not finish within {} s", opts.timeout.as_secs_f32());
                (Some((why.clone(), FailureKind::Time, Some(Limit::Time))), Err(ExtError::Runtime(why)))
            }
        };
        let mut stop = None;
        {
            let mut st = self.inner.state.lock();
            if let Some(e) = st.exts.get_mut(id) {
                match &failure {
                    None => self.inner.succeed(e),
                    Some((why, kind, limit)) => {
                        if self.inner.fail(e, *kind, why, *limit) {
                            stop = e.process.take();
                        }
                    }
                }
            }
        }
        if failure.is_some() {
            if let Some(p) = stop {
                teardown(&[p], true);
                self.inner.changed.notify_all();
            }
            self.inner.notify(id);
        }
        answer
    }

    /// Hears every failure the circuit breaker counts (and the stop it
    /// ends in): where it is made to last across restarts. Called on
    /// whichever thread noticed, with the supervisor's state held: it must
    /// be quick and must not call back into the supervisor.
    pub fn set_failure_hook(&self, hook: impl Fn(&str, &FailureNote) + Send + Sync + 'static) {
        *self.inner.failure_hook.lock() = Some(Arc::new(hook));
    }

    /// Hears that an extension that had failures (or was stopped) went well
    /// or was enabled again. Same rules as [`Self::set_failure_hook`].
    pub fn set_success_hook(&self, hook: impl Fn(&str) + Send + Sync + 'static) {
        *self.inner.success_hook.lock() = Some(Arc::new(hook));
    }

    /// Starts `id`'s failures in a row at `n`: what an earlier run persisted
    /// (call after [`Self::register`]), so the limit counts across restarts.
    pub fn seed_failures(&self, id: &str, n: u32) {
        if let Some(e) = self.inner.state.lock().exts.get_mut(id) {
            e.stats.failures_in_a_row = n;
        }
    }

    /// Counts the crash of `proc` (the process of `id` that ended under a
    /// request) unless the watchdog already did.
    fn retire_crashed(&self, id: &str, proc: &Arc<HostProcess>) {
        let retired = {
            let mut st = self.inner.state.lock();
            match st.exts.get_mut(id) {
                Some(e) if e.process.as_ref().is_some_and(|p| Arc::ptr_eq(p, proc)) => {
                    e.process = None;
                    self.inner.count_end(e, proc);
                    true
                }
                _ => false,
            }
        };
        if retired {
            teardown(std::slice::from_ref(proc), false);
            self.inner.changed.notify_all();
            self.inner.notify(id);
        }
    }

    /// Notes a request extension `id` sent to `host` (the network broker
    /// calls it).
    pub fn record_request(&self, id: &str, host: &str) {
        let host = host.to_ascii_lowercase();
        self.inner.note(id, |s| *s.requests_by_host.entry(host).or_default() += 1);
    }

    /// Notes an error of extension `id` outside a request (a broker's).
    pub fn record_error(&self, id: &str, message: &str) {
        self.inner.note(id, |s| s.error(message));
    }

    pub fn stats(&self, id: &str) -> Option<ActivityStats> {
        self.inner.stats(id)
    }

    /// Stops `id`'s process (not a failure).
    pub fn stop(&self, id: &str) {
        let old = self.inner.state.lock().exts.get_mut(id).and_then(|e| e.process.take());
        teardown(&old.into_iter().collect::<Vec<_>>(), true);
        self.inner.changed.notify_all();
        self.inner.notify(id);
    }

    /// Enables `id` again after it was stopped: no failures, no backoff.
    pub fn reenable(&self, id: &str) {
        if let Some(e) = self.inner.state.lock().exts.get_mut(id) {
            e.stopped = None;
            self.inner.succeed(e);
        }
        self.inner.changed.notify_all();
        self.inner.notify(id);
    }

    /// Stops every process (they get a moment to shut down).
    pub fn shutdown_all(&self) {
        let procs: Vec<_> = self.inner.state.lock().exts.values_mut().filter_map(|e| e.process.take()).collect();
        teardown(&procs, true);
        self.inner.changed.notify_all();
    }

    /// Threads of the supervisor running now (its watchdog, and each
    /// process's reader and call workers): what a test checks nothing
    /// leaked by.
    pub fn live_threads(&self) -> usize {
        self.inner.threads_alive.load(Ordering::SeqCst)
    }
}

/// Ends a request's invocation when the request's call returns, however it
/// returns.
struct InvocationEnd {
    proc: Arc<HostProcess>,
    req_id: u64,
    broker: Arc<dyn HostBroker>,
    invocation: u64,
}

impl Drop for InvocationEnd {
    fn drop(&mut self) {
        self.proc.invocations.lock().remove(&self.req_id);
        self.broker.invocation_ended(&self.proc.ext_id, self.invocation);
    }
}

impl Drop for ExtensionSupervisor {
    fn drop(&mut self) {
        self.inner.stop.store(true, Ordering::SeqCst);
        if let Some(m) = self.monitor.take() {
            let _ = m.join();
        }
        self.shutdown_all();
    }
}

#[cfg(test)]
#[path = "supervisor_tests.rs"]
mod tests;
