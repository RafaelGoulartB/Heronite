//! The processes general extensions run in: one `heronite-ext-host` per
//! active extension, started when it is first needed and stopped after a
//! minute with nothing to do.
//!
//! Processes start under the OS sandbox with an empty environment and receive
//! their checked modules over the pipe. Host calls to modules the manifest does
//! not grant are refused before the [`HostBroker`]. A turn whose heartbeat is
//! late past its budget plus [`SupervisorConfig::grace`] is killed. Failures back
//! off exponentially and, after [`SupervisorConfig::max_failures`] in a row,
//! stop the extension until the user re-enables it. Every method blocks: never
//! call them from the UI thread.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use heronite_data::proc::Cancel;
use heronite_ext_runtime::proto::{self, GuestToHost, HostToGuest, MAX_LINE};
use heronite_ext_runtime::{Limit, ACTIVATE_BUDGET, DEFAULT_TURN_BUDGET, GRACE};
use heronite_platform::sandbox::{attach_job_object, build_isolated_command, process_rss_bytes, HostSandboxSpec, JobGuard};
use parking_lot::{Condvar, Mutex};
use serde_json::Value;

use crate::package::ExtPackage;
use crate::permissions::granted_modules;
use crate::ExtError;

/// Answers what extensions ask the host for.
pub trait HostBroker: Send + Sync {
    fn handle_call(&self, ext_id: &str, op: &str, args: Value) -> Result<Value, String>;

    fn handle_call_in(&self, ext_id: &str, op: &str, args: Value, invocation: u64) -> Result<Value, String> {
        let _ = invocation;
        self.handle_call(ext_id, op, args)
    }

    /// A call made while resolving a signed download. Its data, including
    /// any exception or log message, must stay out of diagnostics.
    fn handle_private_call_in(&self, ext_id: &str, op: &str, args: Value, invocation: u64) -> Result<Value, String> {
        self.handle_call_in(ext_id, op, args, invocation)
    }

    fn invocation_ended(&self, ext_id: &str, invocation: u64) {
        let _ = (ext_id, invocation);
    }

    /// A process of `ext_id` goes away (turned off, removed, stopped, killed,
    /// ended): what its calls wait for from the user (a question, a file
    /// chooser, a permission) ends now, unanswered, so they return before
    /// the process's threads are joined.
    fn dismiss_user_waits(&self, ext_id: &str) {
        let _ = ext_id;
    }
}

static INVOCATIONS: AtomicU64 = AtomicU64::new(0);

/// A new invocation id (never `0`): one per request to an extension.
pub fn next_invocation() -> u64 {
    INVOCATIONS.fetch_add(1, Ordering::SeqCst) + 1
}

/// How long each running invocation has waited for the user (a file
/// chooser, a permission prompt, a question), and whether it waits now.
static USER_WAITS: Mutex<BTreeMap<u64, UserWait>> = Mutex::new(BTreeMap::new());

/// While a request waits for the user, its time limit is checked this often.
const USER_WAIT_POLL: Duration = Duration::from_millis(250);

#[derive(Default)]
struct UserWait {
    waited: Duration,
    /// When the oldest wait still open began.
    since: Option<Instant>,
    open: usize,
}

/// Held while a host call of `invocation` waits for the user's answer: that
/// time does not count against the invocation's time limit (the user may
/// take a minute to choose a folder). Invocation `0` (calls of no request)
/// has no limit to keep.
pub struct WaitingForUser(u64);

/// Starts a wait of `invocation` for the user; it ends when the guard drops.
pub fn waiting_for_user(invocation: u64) -> WaitingForUser {
    if invocation != 0 {
        let mut waits = USER_WAITS.lock();
        let wait = waits.entry(invocation).or_default();
        if wait.open == 0 {
            wait.since = Some(Instant::now());
        }
        wait.open += 1;
    }
    WaitingForUser(invocation)
}

impl Drop for WaitingForUser {
    fn drop(&mut self) {
        let mut waits = USER_WAITS.lock();
        let Some(wait) = waits.get_mut(&self.0) else { return };
        wait.open = wait.open.saturating_sub(1);
        if wait.open == 0 {
            if let Some(since) = wait.since.take() {
                wait.waited += since.elapsed();
            }
        }
    }
}

/// How long `invocation` has waited for the user so far, and whether it
/// waits now.
fn user_waited(invocation: u64) -> (Duration, bool) {
    USER_WAITS
        .lock()
        .get(&invocation)
        .map_or((Duration::ZERO, false), |w| (w.waited + w.since.map_or(Duration::ZERO, |s| s.elapsed()), w.open > 0))
}

fn forget_user_wait(invocation: u64) {
    USER_WAITS.lock().remove(&invocation);
}

/// Waits on `rx` for at most `timeout`, plus whatever time `invocation`
/// spends waiting for the user meanwhile.
fn recv_within<T>(
    rx: &mpsc::Receiver<T>,
    timeout: Duration,
    invocation: u64,
    cancel: Option<&Cancel>,
) -> Result<T, mpsc::RecvTimeoutError> {
    let started = Instant::now();
    loop {
        if cancel.is_some_and(Cancel::is_requested) {
            return Err(mpsc::RecvTimeoutError::Timeout);
        }
        let (waited, waiting) = user_waited(invocation);
        let left = (timeout + waited).saturating_sub(started.elapsed());
        let left = if waiting { left.max(USER_WAIT_POLL) } else { left };
        let left = if cancel.is_some() { left.min(USER_WAIT_POLL) } else { left };
        match rx.recv_timeout(left) {
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let (waited, waiting) = user_waited(invocation);
                if !waiting && started.elapsed() >= timeout + waited {
                    return Err(mpsc::RecvTimeoutError::Timeout);
                }
            }
            other => return other,
        }
    }
}

/// What the supervisor tells whoever persists the circuit breaker
/// ([`ExtensionSupervisor::set_failure_hook`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailureNote {
    pub reason: String,
    pub kind: FailureKind,
    pub in_a_row: u32,
    pub stopped: bool,
}

/// Why a request or a process failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureKind {
    Time,
    Memory,
    Stuck,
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
    pub turn_budget: Duration,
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
    pub files: BTreeMap<String, String>,
    pub entry: String,
    pub memory_limit: u64,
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
    pub host_binary: PathBuf,
    /// Under the OS sandbox (off only for tests and debugging).
    pub sandboxed: bool,
    pub max_spawning: usize,
    pub idle_timeout: Duration,
    pub grace: Duration,
    pub rss_headroom: u64,
    pub max_failures: u32,
    pub backoff_base: Duration,
    pub backoff_max: Duration,
    pub call_workers: usize,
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
    #[default]
    Idle,
    Starting,
    Running,
    Backoff {
        until: Instant,
    },
    Stopped {
        reason: String,
    },
}

/// One error of the activity log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErrorEntry {
    pub at: SystemTime,
    pub message: String,
}

/// What an extension did lately (the Activity tab).
#[derive(Debug, Clone, Default)]
pub struct ActivityStats {
    pub status: ExtStatus,
    pub last_run: Option<SystemTime>,
    pub invocations: u64,
    pub events: u64,
    pub calls_by_op: BTreeMap<String, u64>,
    pub requests_by_host: BTreeMap<String, u64>,
    pub errors: VecDeque<ErrorEntry>,
    pub failures_in_a_row: u32,
    pub kills: u32,
    pub last_limit: Option<Limit>,
    pub spawns: u32,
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

#[derive(Debug, Clone)]
enum Failure {
    Script(String),
    Budget(String),
    Stuck,
    Memory,
    ShuttingDown,
    Ended,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Death {
    Stuck,
    Memory,
    Shutdown,
}

struct Watchdog {
    turns: VecDeque<(Duration, bool)>,
    front_since: Instant,
}

#[derive(Clone, Copy)]
struct Invocation {
    id: u64,
    budget: Duration,
    private: bool,
}

type Job = (u64, String, Value, Option<Invocation>);

struct HostProcess {
    ext_id: String,
    pid: u32,
    spec: Arc<LaunchSpec>,
    child: Mutex<Child>,
    stdin: Mutex<Option<ChildStdin>>,
    pending: Mutex<HashMap<u64, mpsc::Sender<Result<Value, Failure>>>>,
    invocations: Mutex<HashMap<u64, Invocation>>,
    ready: Mutex<Option<mpsc::Sender<Result<(Vec<String>, usize), String>>>>,
    next_req: AtomicU64,
    watchdog: Mutex<Watchdog>,
    last_activity: Mutex<Instant>,
    inflight_calls: AtomicUsize,
    ended: AtomicBool,
    death: Mutex<Option<Death>>,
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

    fn overdue(&self, grace: Duration) -> bool {
        let wd = self.watchdog.lock();
        wd.turns.front().is_some_and(|(budget, _)| wd.front_since.elapsed() > *budget + grace)
    }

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

fn teardown(procs: &[Arc<HostProcess>], graceful: bool, broker: &dyn HostBroker) {
    if procs.is_empty() {
        return;
    }
    // A call waiting for the user would hold the join below for minutes.
    // The extension's id names them: another process of it that starts
    // meanwhile has its questions closed too.
    for p in procs {
        broker.dismiss_user_waits(&p.ext_id);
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
            teardown(&retired, false, &*self.broker);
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
            teardown(&[p], true, &*self.broker);
        }
        self.notify(id);
        result
    }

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
            // At least two: a worker waiting for an `ext.run` (one at a time
            // per extension) leaves another for the calls of the command
            // another extension runs here meanwhile.
            for i in 0..cfg.call_workers.max(2) {
                let (p, rx, broker) = (proc.clone(), call_rx.clone(), self.broker.clone());
                threads
                    .push(spawn_counted(&self.threads_alive, format!("ext-{}-call{i}", spec.id), move || answer_calls(&p, &rx, &*broker))?);
            }
            Ok(())
        })();
        proc.threads.lock().extend(threads);
        if let Err(e) = spawned {
            teardown(&[proc], false, &*self.broker);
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
            teardown(&[proc], false, &*self.broker);
            return Err(ExtError::Runtime(format!("cannot activate it: {e}")));
        }
        match ready_rx.recv_timeout(ACTIVATE_BUDGET + cfg.grace) {
            Ok(Ok((exports, heap))) => Ok((proc, exports, heap)),
            Ok(Err(message)) => {
                teardown(&[proc], false, &*self.broker);
                Err(ExtError::Script(heronite_package::net::scrub(&message)))
            }
            Err(_) => {
                proc.kill(Death::Stuck);
                teardown(&[proc], false, &*self.broker);
                Err(ExtError::Stuck(format!("it did not get ready within {} s", (ACTIVATE_BUDGET + cfg.grace).as_secs())))
            }
        }
    }

    fn note(&self, id: &str, f: impl FnOnce(&mut ActivityStats)) {
        if let Some(e) = self.state.lock().exts.get_mut(id) {
            f(&mut e.stats);
        }
    }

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
        teardown(&killed, false, &*self.broker);
        teardown(&idle, true, &*self.broker);
        for id in changed {
            self.notify(&id);
        }
    }
}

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
                if request.is_some() {
                    p.inflight_calls.fetch_add(1, Ordering::SeqCst);
                }
                if calls.send((call_id, op, args, request)).is_err() && request.is_some() {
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

fn answer_calls(p: &Arc<HostProcess>, rx: &Mutex<mpsc::Receiver<Job>>, broker: &dyn HostBroker) {
    loop {
        let job = rx.lock().recv();
        let Ok((call_id, op, args, request)) = job else { return };
        let result = if p.spec.allows(&op) {
            std::panic::catch_unwind(AssertUnwindSafe(|| match request {
                Some(i) if i.private => broker.handle_private_call_in(&p.ext_id, &op, args, i.id),
                _ => broker.handle_call_in(&p.ext_id, &op, args, request.map_or(0, |i| i.id)),
            }))
            .unwrap_or_else(|_| Err(format!("{op}: the host failed")))
        } else {
            Err(format!("{op}: not granted by the extension's manifest"))
        };
        let budget = request.map_or(DEFAULT_TURN_BUDGET, |i| i.budget);
        let _ = p.send_as(&HostToGuest::CallReply { call_id, result }, budget, request.is_some());
        if request.is_some() {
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

    /// Makes `spec` the extension to run under its id.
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
        teardown(&old.into_iter().collect::<Vec<_>>(), true, &*self.inner.broker);
    }

    /// Forgets `id`, stopping its process.
    pub fn unregister(&self, id: &str) {
        let old = self.inner.state.lock().exts.remove(id).and_then(|e| e.process);
        teardown(&old.into_iter().collect::<Vec<_>>(), true, &*self.inner.broker);
        self.inner.changed.notify_all();
    }

    pub fn is_registered(&self, id: &str) -> bool {
        self.inner.state.lock().exts.contains_key(id)
    }

    /// Whether `id` was stopped after failing too often (until
    /// [`Self::reenable`]).
    pub fn is_stopped(&self, id: &str) -> bool {
        self.inner.state.lock().exts.get(id).is_some_and(|e| e.stopped.is_some())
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

    /// [`Self::invoke`] as request `invocation` (from [`next_invocation`]).
    pub fn invoke_as(&self, id: &str, handler: &str, args: Value, opts: InvokeOptions, invocation: u64) -> Result<Value, ExtError> {
        self.invoke_request(id, handler, args, opts, invocation, None)
    }

    /// Stop a queued operation without ending other work in the same guest.
    pub(crate) fn invoke_cancellable(
        &self,
        id: &str,
        handler: &str,
        args: Value,
        opts: InvokeOptions,
        cancel: &Cancel,
    ) -> Result<Value, ExtError> {
        self.invoke_request(id, handler, args, opts, next_invocation(), Some(cancel))
    }

    fn invoke_request(
        &self,
        id: &str,
        handler: &str,
        args: Value,
        opts: InvokeOptions,
        invocation: u64,
        cancel: Option<&Cancel>,
    ) -> Result<Value, ExtError> {
        self.request(id, opts, Some(handler), invocation, cancel, |req_id, turn_budget_ms| HostToGuest::Invoke {
            req_id,
            handler: handler.to_owned(),
            args,
            turn_budget_ms,
        })
    }

    /// Delivers event `name` to the listeners `id` registered; waits until
    /// they settle.
    pub fn event(&self, id: &str, name: &str, payload: Value, opts: InvokeOptions) -> Result<(), ExtError> {
        self.request(id, opts, None, next_invocation(), None, |req_id, turn_budget_ms| HostToGuest::Event {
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
        handler: Option<&str>,
        invocation: u64,
        cancel: Option<&Cancel>,
        make: impl FnOnce(u64, u64) -> HostToGuest,
    ) -> Result<Value, ExtError> {
        let proc = self.inner.ensure_running(id)?;
        let (tx, rx) = mpsc::channel();
        let req_id = proc.next_req.fetch_add(1, Ordering::SeqCst) + 1;
        proc.pending.lock().insert(req_id, tx);
        let private = handler == Some(crate::store_pc::RESOLVE_INSTALL);
        proc.invocations.lock().insert(req_id, Invocation { id: invocation, budget: opts.turn_budget, private });
        // However this ends, the invocation's host calls stop being its own.
        let _ended = InvocationEnd { proc: proc.clone(), req_id, broker: self.inner.broker.clone(), invocation };
        if proc.has_ended() {
            proc.pending.lock().remove(&req_id);
            return Err(ExtError::Runtime("the extension process ended".into()));
        }
        self.inner.note(id, |s| {
            s.last_run = Some(SystemTime::now());
            if handler.is_none() {
                s.events += 1;
            } else {
                s.invocations += 1;
            }
        });
        if let Err(e) = proc.send(&make(req_id, millis(opts.turn_budget)), opts.turn_budget) {
            proc.pending.lock().remove(&req_id);
            return Err(ExtError::Runtime(format!("cannot reach the extension process: {e}")));
        }
        // The time a host call spends waiting for the user is not counted.
        let mut outcome = recv_within(&rx, opts.timeout, invocation, cancel);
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
            // A paused download does not count against the circuit breaker.
            if cancel.is_some_and(Cancel::is_requested) {
                return Err(ExtError::Runtime("cancelled".into()));
            }
        }
        // What to count, and the answer.
        // A resolver exception can contain a signed path or other credentials
        // even after ordinary URL query scrubbing. Keep it out of Activity
        // and of the persistent record of a stopped extension.
        let script_error = |message: &str| {
            if private {
                "The store could not resolve the game download.".to_owned()
            } else {
                heronite_package::net::scrub(message)
            }
        };
        type Counted = (String, FailureKind, Option<Limit>);
        let (failure, answer): (Option<Counted>, Result<Value, ExtError>) = match outcome {
            Ok(Ok(value)) => (None, Ok(value)),
            Ok(Err(Failure::Budget(message))) => {
                let message = script_error(&message);
                (Some((message.clone(), FailureKind::Time, Some(Limit::Time))), Err(ExtError::Script(message)))
            }
            Ok(Err(Failure::Script(message))) => {
                let message = script_error(&message);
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
                teardown(&[p], true, &*self.inner.broker);
                self.inner.changed.notify_all();
            }
            self.inner.notify(id);
        }
        answer
    }

    /// Hears every failure the circuit breaker counts (and the stop it
    /// ends in): where it is made to last across restarts.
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
            teardown(std::slice::from_ref(proc), false, &*self.inner.broker);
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
        teardown(&old.into_iter().collect::<Vec<_>>(), true, &*self.inner.broker);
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
        teardown(&procs, true, &*self.inner.broker);
        self.inner.changed.notify_all();
    }

    /// Threads of the supervisor running now (its watchdog, and each
    /// process's reader and call workers): what a test checks nothing
    /// leaked by.
    pub fn live_threads(&self) -> usize {
        self.inner.threads_alive.load(Ordering::SeqCst)
    }
}

/// `ext.run` runs the command as the palette does: `onCommand`, with a
/// command's limits, counted for the extension that runs it.
impl crate::broker::ExtRunner for ExtensionSupervisor {
    fn run_command(&self, ext_id: &str, payload: Value, invocation: u64) -> Result<Value, ExtError> {
        self.invoke_as(ext_id, "onCommand", payload, InvokeOptions::command(), invocation)
    }

    fn is_stopped(&self, ext_id: &str) -> bool {
        ExtensionSupervisor::is_stopped(self, ext_id)
    }
}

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
        forget_user_wait(self.invocation);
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
