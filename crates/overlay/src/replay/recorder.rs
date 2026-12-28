//! The recorder process while a game runs.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use heronite_data::proc::Run;
use heronite_i18n::tr;

use super::info::{Info, Screen};
#[cfg(target_os = "linux")]
use super::ipc::save_replay;
use super::plan::{AudioSources, Plan};
use super::routes::{self, Routes};

const FLATPAK_ID: &str = "com.dec05eba.gpu_screen_recorder";
const BINARY: &str = "gpu-screen-recorder";
/// Running this long, it is taken as recording (it only exits early on errors).
const READY_AFTER: Duration = Duration::from_secs(2);
const AUDIO_CHECK: Duration = Duration::from_secs(2);
const MIN_RUN: Duration = Duration::from_secs(5);
const RESTART_AFTER: [Duration; 3] = [Duration::from_secs(2), Duration::from_secs(5), Duration::from_secs(10)];
const HEALTHY_AFTER: Duration = Duration::from_secs(120);
const STOP_GRACE: Duration = Duration::from_secs(5);

/// Numbers the sockets: each recorder has its own, so one that ends late
/// never takes the next one's away.
static NEXT_SOCKET: AtomicU64 = AtomicU64::new(1);

/// How gpu-screen-recorder is installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Program {
    Native(PathBuf),
    Flatpak,
}

impl Program {
    /// The installed one: the system's first, else the Flatpak. Blocking.
    pub fn find() -> Option<Program> {
        if let Some(path) = in_path(BINARY) {
            return Some(Program::Native(path));
        }
        in_path("flatpak")?;
        let mut cmd = Command::new("flatpak");
        cmd.args(["info", FLATPAK_ID]);
        let found = Run::new().timeout(Duration::from_secs(5)).run(&mut cmd).is_ok_and(|o| o.success());
        found.then_some(Program::Flatpak)
    }

    fn command(&self, properties: Option<&str>) -> Command {
        match self {
            Program::Native(path) => {
                let mut cmd = Command::new(path);
                if let Some(properties) = properties {
                    cmd.env("PULSE_PROP", properties);
                }
                cmd
            }
            Program::Flatpak => {
                let mut cmd = Command::new("flatpak");
                cmd.arg("run");
                if let Some(properties) = properties {
                    cmd.arg(format!("--env=PULSE_PROP={properties}"));
                }
                cmd.args([&format!("--command={BINARY}"), FLATPAK_ID]);
                cmd
            }
        }
    }

    /// What it can do here (`--info`). Blocking.
    pub fn info(&self) -> Result<Info, String> {
        let mut cmd = self.command(None);
        cmd.arg("--info");
        clean_env(&mut cmd);
        let out = Run::new().timeout(Duration::from_secs(15)).run(&mut cmd).map_err(|e| e.to_string())?;
        if !out.success() {
            let err = out.stderr_text();
            return Err(err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("--info failed").trim().to_string());
        }
        Ok(Info::parse(&out.stdout_text()))
    }

    /// Connected monitors only (`--list-monitors`): much faster than `--info`
    /// when codecs and vendor are already cached. Blocking.
    pub fn monitors(&self) -> Result<Vec<Screen>, String> {
        let mut cmd = self.command(None);
        cmd.arg("--list-monitors");
        clean_env(&mut cmd);
        let out = Run::new().timeout(Duration::from_secs(5)).run(&mut cmd).map_err(|e| e.to_string())?;
        if !out.success() {
            let err = out.stderr_text();
            return Err(err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("--list-monitors failed").trim().to_string());
        }
        Ok(Info::parse_monitors(&out.stdout_text()))
    }

    /// Source IDs visible to this installation, including output monitors.
    /// A sandboxed recorder may see fewer devices than the host.
    pub fn audio_devices(&self) -> Result<Vec<String>, String> {
        let mut cmd = self.command(None);
        cmd.arg("--list-audio-devices");
        clean_env(&mut cmd);
        let out = Run::new().timeout(Duration::from_secs(5)).run(&mut cmd).map_err(|e| e.to_string())?;
        if !out.success() {
            return Err(tr!("The audio source was not found").into());
        }
        Ok(out.stdout_text().lines().filter_map(|l| l.split_once('|')).map(|(id, _)| id.to_owned()).collect())
    }

    /// A new socket path both sides see (a Flatpak shares only its own
    /// folder of the runtime directory with the host).
    pub fn socket_path(&self) -> PathBuf {
        let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let dir = match self {
            Program::Native(_) => runtime.join("heronite"),
            Program::Flatpak => runtime.join("app").join(FLATPAK_ID),
        };
        let _ = std::fs::create_dir_all(&dir);
        let n = NEXT_SOCKET.fetch_add(1, Ordering::Relaxed);
        dir.join(format!("heronite-replay-{}-{n}.sock", std::process::id()))
    }
}

fn in_path(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(name)).find(|p| p.is_file())
}

/// Variables of the app's own packaging (an AppImage's libraries) or of a
/// game's tools that must not reach the recorder.
fn clean_env(cmd: &mut Command) {
    const EXACT: [&str; 6] = ["LD_LIBRARY_PATH", "LD_PRELOAD", "LD_AUDIT", "APPIMAGE", "APPDIR", "OWD"];
    const PREFIX: [&str; 6] = ["MANGOHUD", "ENABLE_VKBASALT", "OBS_VKCAPTURE", "DXVK_", "VKD3D_", "PROTON_"];
    for (key, _) in std::env::vars_os() {
        let Some(k) = key.to_str() else { continue };
        if EXACT.contains(&k) || PREFIX.iter().any(|p| k.starts_with(p)) {
            cmd.env_remove(&key);
        }
    }
}

/// Low-overhead runtime environment for the recorder process:
/// - Disables all Vulkan layers (`~all~`: Steam Overlay, MangoHud, OBS vkcapture, Mesa device-select, etc.).
/// - Caps glibc malloc arenas to limit RSS drift over long sessions.
/// - On native Linux builds when both `--info` reports NVIDIA and the captured
///   monitor is physically wired to an NVIDIA GPU, pins NVIDIA's Vulkan ICD &
///   EGL vendor (avoiding Mesa/LLVM/RADV mapping on dual-GPU systems) and
///   disables NVIDIA's extra GL worker thread and busy-spin sync wait (`__GL_YIELD=USLEEP`).
fn tune_env(cmd: &mut Command, program: &Program, screen_name: &str, nvidia_gpu: bool) {
    cmd.env("VK_LOADER_LAYERS_DISABLE", "~all~");
    cmd.env("MALLOC_ARENA_MAX", "2");
    #[cfg(target_os = "linux")]
    if nvidia_gpu && matches!(program, Program::Native(_)) && connector_is_nvidia(screen_name) {
        const NV_VK_ICD: &str = "/usr/share/vulkan/icd.d/nvidia_icd.json";
        const NV_EGL_VENDOR: &str = "/usr/share/glvnd/egl_vendor.d/10_nvidia.json";
        if Path::new(NV_VK_ICD).is_file() {
            cmd.env("VK_DRIVER_FILES", NV_VK_ICD);
            cmd.env("VK_ICD_FILENAMES", NV_VK_ICD);
        }
        if Path::new(NV_EGL_VENDOR).is_file() {
            cmd.env("__EGL_VENDOR_LIBRARY_FILENAMES", NV_EGL_VENDOR);
        }
        cmd.env("__GL_THREADED_OPTIMIZATIONS", "0");
        cmd.env("__GL_YIELD", "USLEEP");
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (program, screen_name, nvidia_gpu);
}

/// Whether the DRM connector `screen_name` (e.g. `DP-1`) belongs to an NVIDIA
/// GPU (`0x10de`), checked via `/sys/class/drm/card*-<name>`.
#[cfg(target_os = "linux")]
fn connector_is_nvidia(screen_name: &str) -> bool {
    let Ok(entries) = std::fs::read_dir("/sys/class/drm") else { return false };
    let suffix = format!("-{screen_name}");
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(card) = name.strip_suffix(&suffix) else { continue };
        if !card.starts_with("card") || !card[4..].bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let vendor_path = Path::new("/sys/class/drm").join(card).join("device/vendor");
        if std::fs::read_to_string(vendor_path).is_ok_and(|v| v.trim().eq_ignore_ascii_case("0x10de")) {
            return true;
        }
    }
    false
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Starting,
    WaitingForAudio(String),
    Recording { vulkan: bool },
    Failed(String),
    Stopped,
}

struct Shared {
    socket: PathBuf,
    routes: Mutex<Option<Arc<Routes>>>,
    cancel: AtomicBool,
    #[cfg(target_os = "linux")]
    wake_fd: Option<std::os::fd::OwnedFd>,
    #[cfg(not(target_os = "linux"))]
    run_cancel: Arc<heronite_data::proc::Cancel>,
    pause_lock: Mutex<bool>,
    pause_cv: Condvar,
    state: Mutex<State>,
    on_state: Box<dyn Fn(&State) + Send + Sync>,
}

impl Shared {
    fn new(socket: PathBuf, on_state: impl Fn(&State) + Send + Sync + 'static) -> Self {
        Self {
            socket,
            routes: Mutex::default(),
            cancel: AtomicBool::new(false),
            #[cfg(target_os = "linux")]
            wake_fd: create_eventfd(),
            #[cfg(not(target_os = "linux"))]
            run_cancel: heronite_data::proc::Cancel::new(),
            pause_lock: Mutex::new(false),
            pause_cv: Condvar::new(),
            state: Mutex::new(State::Starting),
            on_state: Box::new(on_state),
        }
    }

    fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    fn request_cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
        #[cfg(target_os = "linux")]
        if let Some(fd) = &self.wake_fd {
            use std::os::fd::AsRawFd;
            let one: u64 = 1;
            // SAFETY: writing an 8-byte counter increment to a non-blocking eventfd.
            unsafe {
                let _ = libc::write(fd.as_raw_fd(), (&one as *const u64).cast(), std::mem::size_of::<u64>());
            }
        }
        #[cfg(not(target_os = "linux"))]
        self.run_cancel.request();
        let mut stopped = self.pause_lock.lock().unwrap();
        *stopped = true;
        self.pause_cv.notify_all();
    }

    fn set(&self, state: State) {
        let mut current = self.state.lock().unwrap();
        if *current != state {
            *current = state.clone();
            drop(current);
            (self.on_state)(&state);
        }
    }

    fn pause(&self, d: Duration) -> bool {
        let stopped = self.pause_lock.lock().unwrap();
        if *stopped || self.is_cancelled() {
            return true;
        }
        let (guard, _) = self.pause_cv.wait_timeout_while(stopped, d, |s| !*s).unwrap();
        *guard || self.is_cancelled()
    }
}

/// A running recorder.
pub struct Recorder {
    shared: Arc<Shared>,
    custom_audio: bool,
    out_dir: PathBuf,
    thread: Option<JoinHandle<()>>,
}

impl Recorder {
    /// Starts recording; `on_state` hears every change (from the recorder's
    /// thread).
    pub fn start(program: Program, plan: Plan, on_state: impl Fn(&State) + Send + Sync + 'static) -> std::io::Result<Self> {
        let custom_audio = matches!(plan.audio, AudioSources::Custom(_));
        let out_dir = plan.out_dir.clone();
        let shared = Arc::new(Shared::new(plan.socket.clone(), on_state));
        let s = shared.clone();
        let thread = std::thread::Builder::new().name("replay-recorder".into()).spawn(move || supervise(&s, &program, plan))?;
        Ok(Self { shared, custom_audio, out_dir, thread: Some(thread) })
    }

    pub fn state(&self) -> State {
        self.shared.state.lock().unwrap().clone()
    }

    /// Saves the last `seconds` into the plan's folder and returns the file.
    pub fn save(&self, seconds: u32) -> Result<PathBuf, String> {
        match self.state() {
            State::Failed(why) | State::WaitingForAudio(why) => return Err(why),
            // Simple modes can still let the IPC client wait for the socket.
            State::Starting | State::Stopped if self.custom_audio => return Err(tr!("Still starting: try again in a moment").into()),
            _ => {}
        }
        self.checked_save(|| save_replay(&self.shared.socket, seconds))
    }

    // Manual and achievement saves must both reject a device change during IPC.
    fn checked_save(&self, save: impl FnOnce() -> Result<PathBuf, String>) -> Result<PathBuf, String> {
        let routes = self.shared.routes.lock().unwrap().clone();
        if routes.as_ref().is_some_and(|r| !r.intact()) {
            return Err(routes::unavailable());
        }
        let path = save()?;
        // A disconnect during IPC invalidates the staged file too.
        if routes.as_ref().is_some_and(|r| !r.intact()) {
            if path.parent() == Some(&self.out_dir) {
                let _ = std::fs::remove_file(&path);
            }
            return Err(routes::unavailable());
        }
        Ok(path)
    }

    /// Like `save`, but only from a running buffer, without a startup grace period.
    pub fn save_now(&self, seconds: u32) -> Result<PathBuf, String> {
        #[cfg(target_os = "linux")]
        if matches!(self.state(), State::Recording { .. }) {
            return self.checked_save(|| super::ipc::save_now(&self.shared.socket, seconds));
        }
        #[cfg(not(target_os = "linux"))]
        let _ = seconds;
        Err("no active replay buffer".into())
    }

    /// Ends it and waits for it.
    pub fn stop(mut self) {
        self.end();
    }

    fn end(&mut self) {
        self.shared.request_cancel();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.end();
    }
}

fn supervise(shared: &Shared, program: &Program, mut plan: Plan) {
    let _ = std::fs::create_dir_all(&plan.out_dir);
    let mut restarts = 0;
    let mut unverified = 0;
    while !shared.is_cancelled() {
        let _ = std::fs::remove_file(&plan.socket);
        let prepared = plan.audio.resolve(program).and_then(|audio| {
            let routes = match &plan.audio {
                AudioSources::Custom(_) => Some(Arc::new(Routes::new(&audio)?)),
                AudioSources::Simple(_) => None,
            };
            Ok((audio, routes))
        });
        let (audio, routes) = match prepared {
            Ok(prepared) => prepared,
            Err(why) => {
                shared.set(State::WaitingForAudio(why));
                shared.pause(AUDIO_CHECK);
                continue;
            }
        };
        shared.set(State::Starting);
        *shared.routes.lock().unwrap() = routes.clone();
        let started = Instant::now();
        let vulkan = plan.encoding.vulkan;
        let mut last_error: Option<String> = None;
        let properties = routes.as_ref().map(|r| r.properties());
        let mut cmd = program.command(properties.as_deref());
        cmd.args(plan.args(&audio));
        clean_env(&mut cmd);
        tune_env(&mut cmd, program, &plan.screen.name, plan.nvidia_gpu);
        log::info!(
            "replay: starting the recorder on {} ({}, {} s in {}, {} kbit/s, sound: {})",
            plan.screen.name,
            plan.codec_arg(),
            plan.buffer_seconds,
            plan.storage.as_str(),
            plan.video_kbps,
            if audio.is_empty() { "none".to_string() } else { audio.join(", ") }
        );
        let out = run_recorder(shared, cmd, vulkan, &mut last_error);
        if shared.is_cancelled() {
            break;
        }
        // An endpoint can disappear after preflight but before GSR opens
        // it. Exit 50 is a missing audio source, even with Vulkan enabled.
        if routes.is_some() && matches!(out, Ok(Some(50))) {
            shared.set(State::WaitingForAudio(routes::unavailable()));
            shared.pause(AUDIO_CHECK);
            continue;
        }
        if let Some(routes) = routes.as_ref().filter(|r| r.lost()) {
            // Never reuse the previous buffer, even after a quick reconnect.
            // Avoid a restart loop on a backend that never exposes our streams.
            unverified = if routes.verified() { 0 } else { unverified + 1 };
            if unverified >= RESTART_AFTER.len() {
                shared.set(State::Failed(tr!("The audio source was not found").into()));
                remove_socket(&plan.socket);
                return;
            }
            shared.set(State::WaitingForAudio(routes::unavailable()));
            shared.pause(AUDIO_CHECK);
            continue;
        }
        let why = match out {
            Ok(code) => describe(code, last_error),
            Err(e) => {
                shared.set(State::Failed(tr!("gpu-screen-recorder could not start: {err}", err = e.to_string())));
                return;
            }
        };
        log::warn!("replay: the recorder ended: {why}");
        let ran = started.elapsed();
        if ran < MIN_RUN && plan.encoding.vulkan {
            // Vulkan video is experimental in gpu-screen-recorder.
            log::warn!("replay: Vulkan video could not record: the card's usual encoder now");
            plan.encoding.vulkan = false;
            continue;
        }
        if ran >= HEALTHY_AFTER {
            restarts = 0;
        }
        if ran < MIN_RUN || restarts >= RESTART_AFTER.len() {
            shared.set(State::Failed(why));
            remove_socket(&plan.socket);
            return;
        }
        if shared.pause(RESTART_AFTER[restarts]) {
            break;
        }
        restarts += 1;
    }
    remove_socket(&plan.socket);
    shared.set(State::Stopped);
}

#[cfg(target_os = "linux")]
fn create_eventfd() -> Option<std::os::fd::OwnedFd> {
    use std::os::fd::FromRawFd;
    // SAFETY: creates a private non-blocking close-on-exec eventfd.
    let fd = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
    if fd < 0 {
        None
    } else {
        // SAFETY: fd was just returned by eventfd(2).
        Some(unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) })
    }
}

/// Linux supervisor. Once ready, sleep in `poll(2)` until cancellation
/// (eventfd) or process exit (pidfd). Only custom mixes need a deadline
/// to detect displaced streams while the rolling buffer is being recorded.
#[cfg(target_os = "linux")]
fn run_recorder(shared: &Shared, mut cmd: Command, vulkan: bool, last_error: &mut Option<String>) -> std::io::Result<Option<i32>> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::process::CommandExt;
    use std::process::Stdio;

    let mut pipe_fds = [0 as libc::c_int; 2];
    // SAFETY: pipe2 initializes two valid fds on success.
    if unsafe { libc::pipe2(pipe_fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: both descriptors were just created by pipe2(2).
    let read_fd = unsafe { OwnedFd::from_raw_fd(pipe_fds[0]) };
    let write_fd = unsafe { OwnedFd::from_raw_fd(pipe_fds[1]) };
    let write_err = write_fd.try_clone()?;

    // Non-blocking reads so draining the pipe inside the poll loop never stalls.
    unsafe {
        let flags = libc::fcntl(read_fd.as_raw_fd(), libc::F_GETFL);
        if flags >= 0 {
            libc::fcntl(read_fd.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK);
        }
    }

    heronite_data::proc::guard(&mut cmd);
    cmd.stdin(Stdio::null()).stdout(Stdio::from(write_fd)).stderr(Stdio::from(write_err));
    // SAFETY: only async-signal-safe syscalls between fork and exec.
    unsafe {
        cmd.pre_exec(|| {
            const IOPRIO_WHO_PROCESS: libc::c_int = 1;
            const IOPRIO_CLASS_BE: libc::c_int = 2;
            const IOPRIO_CLASS_SHIFT: libc::c_int = 13;
            const IOPRIO_BE_LOWEST: libc::c_int = 7;
            // Gentle CPU niceness (+5) and lowest best-effort I/O priority: the
            // game wins CPU/disk contention without starving disk replay buffers.
            let _ = libc::setpriority(libc::PRIO_PROCESS, 0, 5);
            let _ = libc::syscall(libc::SYS_ioprio_set, IOPRIO_WHO_PROCESS, 0, (IOPRIO_CLASS_BE << IOPRIO_CLASS_SHIFT) | IOPRIO_BE_LOWEST);
            Ok(())
        });
    }

    let mut child = heronite_data::proc::spawn(&mut cmd)?;
    // Drop `cmd` immediately so the parent closes both pipe write ends;
    // otherwise `read_fd` never receives EOF/POLLHUP when the child exits.
    drop(cmd);
    let pid = child.id() as libc::pid_t;
    let pidfd = open_pidfd(pid);

    let routes = shared.routes.lock().unwrap().clone();
    let mut next_check = Some(Instant::now() + READY_AFTER);
    let mut first_probe = true;
    let mut ready = false;
    let mut term_sent_at: Option<Instant> = None;
    let mut pipe_open = true;
    let mut line_buf: Vec<u8> = Vec::with_capacity(256);
    let mut read_buf = [0u8; 4096];

    loop {
        if term_sent_at.is_none() && !shared.is_cancelled() && next_check.is_some_and(|at| Instant::now() >= at) {
            // GSR may still be waiting for the user's portal permission.
            let verified = match &routes {
                Some(_) if !ready && !shared.socket.exists() => false,
                Some(routes) => routes.probe(std::mem::take(&mut first_probe)),
                None => true,
            };
            if verified && !ready && !shared.is_cancelled() {
                ready = true;
                shared.set(State::Recording { vulkan });
            }
            next_check = routes.as_ref().map(|_| Instant::now() + AUDIO_CHECK);
        }
        if shared.is_cancelled() || routes.as_ref().is_some_and(|r| r.lost()) {
            match term_sent_at {
                None => {
                    if !shared.is_cancelled() {
                        // End this process without cancelling the supervisor.
                        shared.set(State::WaitingForAudio(routes::unavailable()));
                    }
                    term_sent_at = Some(Instant::now());
                    // SAFETY: `guard` placed the child in its own process group.
                    unsafe {
                        libc::kill(-pid, libc::SIGTERM);
                    }
                }
                Some(at) if at.elapsed() >= STOP_GRACE => unsafe {
                    libc::kill(-pid, libc::SIGKILL);
                },
                _ => {}
            }
        }

        if let Some(status) = child.try_wait()? {
            drain_pipe(read_fd.as_raw_fd(), &mut read_buf, &mut line_buf, last_error);
            flush_line(&mut line_buf, last_error);
            unsafe {
                libc::kill(-pid, libc::SIGKILL);
            }
            return Ok(status.code());
        }

        // With both notification fds, ordinary recording has no timer.
        let no_notify = pidfd.is_none() || shared.wake_fd.is_none();
        let timeout_ms: libc::c_int = if let Some(at) = term_sent_at {
            let rem = STOP_GRACE.saturating_sub(at.elapsed()).as_millis().clamp(1, i32::MAX as u128) as libc::c_int;
            if pidfd.is_none() {
                rem.min(100)
            } else {
                rem
            }
        } else if let Some(check_at) = next_check {
            let rem = check_at.saturating_duration_since(Instant::now()).as_millis().clamp(1, i32::MAX as u128) as libc::c_int;
            if no_notify {
                rem.min(100)
            } else {
                rem
            }
        } else if no_notify {
            100
        } else {
            -1
        };

        let mut pfds: [libc::pollfd; 3] = [
            libc::pollfd { fd: if pipe_open { read_fd.as_raw_fd() } else { -1 }, events: libc::POLLIN, revents: 0 },
            libc::pollfd {
                fd: if term_sent_at.is_none() { shared.wake_fd.as_ref().map_or(-1, AsRawFd::as_raw_fd) } else { -1 },
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd { fd: pidfd.as_ref().map_or(-1, AsRawFd::as_raw_fd), events: libc::POLLIN, revents: 0 },
        ];

        // SAFETY: pfds points to 3 valid pollfd structs.
        let rc = unsafe { libc::poll(pfds.as_mut_ptr(), pfds.len() as libc::nfds_t, timeout_ms) };
        if rc < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err);
        }

        if pfds[0].revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0
            && !drain_pipe(read_fd.as_raw_fd(), &mut read_buf, &mut line_buf, last_error)
        {
            pipe_open = false;
        }
        if pfds[1].revents & libc::POLLIN != 0 {
            if let Some(fd) = &shared.wake_fd {
                let mut val: u64 = 0;
                unsafe {
                    let _ = libc::read(fd.as_raw_fd(), (&mut val as *mut u64).cast(), std::mem::size_of::<u64>());
                }
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn open_pidfd(pid: libc::pid_t) -> Option<std::os::fd::OwnedFd> {
    use std::os::fd::FromRawFd;
    // SAFETY: SYS_pidfd_open returns a close-on-exec pidfd on Linux >= 5.3.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0 as libc::c_uint) } as libc::c_int;
    if fd < 0 {
        None
    } else {
        Some(unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) })
    }
}

/// Reads all currently available bytes from a non-blocking pipe fd. Returns
/// `false` once EOF or an unrecoverable error is reached.
#[cfg(target_os = "linux")]
fn drain_pipe(fd: libc::c_int, buf: &mut [u8], line_buf: &mut Vec<u8>, last_error: &mut Option<String>) -> bool {
    loop {
        // SAFETY: reading into valid slice from non-blocking pipe fd.
        let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
        if n > 0 {
            for &b in &buf[..n as usize] {
                if b == b'\n' || b == b'\r' {
                    flush_line(line_buf, last_error);
                } else if line_buf.len() < 4096 {
                    line_buf.push(b);
                }
            }
        } else if n == 0 {
            return false;
        } else {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::WouldBlock {
                return true;
            }
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return false;
        }
    }
}

#[cfg(target_os = "linux")]
fn flush_line(line_buf: &mut Vec<u8>, last_error: &mut Option<String>) {
    if !line_buf.is_empty() {
        log_line(&String::from_utf8_lossy(line_buf), last_error);
        line_buf.clear();
    }
}

#[cfg(not(target_os = "linux"))]
fn run_recorder(shared: &Shared, mut cmd: Command, vulkan: bool, last_error: &mut Option<String>) -> std::io::Result<Option<i32>> {
    let started = Instant::now();
    let ready = AtomicBool::new(false);
    let poll = || {
        if !ready.load(Ordering::Relaxed) && started.elapsed() >= READY_AFTER {
            ready.store(true, Ordering::Relaxed);
            shared.set(State::Recording { vulkan });
        }
        false
    };
    let mut on_line = |line: &str| log_line(line, last_error);
    let out = Run::new().cancel(&shared.run_cancel).poll(&poll).on_line(&mut on_line).grace(STOP_GRACE).no_capture().run(&mut cmd)?;
    Ok(out.code)
}

#[cfg(not(target_os = "linux"))]
fn save_replay(_socket: &Path, _seconds: u32) -> Result<PathBuf, String> {
    Err(tr!("gpu-screen-recorder is not installed").into())
}

fn remove_socket(socket: &Path) {
    let _ = std::fs::remove_file(socket);
}

fn log_line(line: &str, last_error: &mut Option<String>) {
    let line = line.trim();
    if line.is_empty() {
        return;
    }
    if let Some(e) = line.strip_prefix("gsr error:") {
        log::warn!("replay: {line}");
        *last_error = Some(e.trim().to_string());
    } else if line.starts_with("gsr warning:") {
        log::warn!("replay: {line}");
    } else {
        log::info!("replay: {line}");
    }
}

fn describe(code: Option<i32>, last_error: Option<String>) -> String {
    let known = match code {
        Some(2) => Some(tr!("No graphics card it can record with was found")),
        Some(3) => Some(tr!("The screen could not be captured")),
        Some(22) => Some(tr!("The graphics libraries could not be loaded")),
        Some(50) => Some(tr!("The audio source was not found")),
        Some(51) => Some(tr!("The monitor was not found")),
        Some(52) | Some(54) => Some(tr!("The graphics card cannot encode this video format")),
        Some(53) => Some(tr!("The graphics card cannot encode video this large")),
        Some(126) | Some(127) => Some(tr!("No permission to capture the screen (gsr-kms-server)")),
        _ => None,
    };
    match (known, last_error) {
        (Some(k), _) => k.to_string(),
        (None, Some(e)) => e,
        (None, None) => match code {
            Some(c) => tr!("gpu-screen-recorder exited with code {code}", code = c),
            None => tr!("gpu-screen-recorder was stopped by a signal").into(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_automatic_save_never_waits_for_a_recorder_to_start_or_recover() {
        let dir = tempfile::tempdir().unwrap();
        let shared = Arc::new(Shared::new(dir.path().join("inactive.sock"), |_| {}));
        let recorder = Recorder { shared, custom_audio: true, out_dir: dir.path().to_owned(), thread: None };
        for state in [State::Starting, State::WaitingForAudio("unplugged".into()), State::Failed("disconnected".into()), State::Stopped] {
            recorder.shared.set(state);
            assert_eq!(recorder.save_now(30), Err("no active replay buffer".into()));
        }
    }

    #[test]
    fn exit_codes_say_why() {
        assert_eq!(describe(Some(51), Some("x".into())), "The monitor was not found");
        assert_eq!(describe(Some(1), Some("Failed to open window".into())), "Failed to open window");
        assert_eq!(describe(Some(9), None), "gpu-screen-recorder exited with code 9");
        let mut last = None;
        log_line("gsr error: no codec", &mut last);
        log_line("gsr info: fine", &mut last);
        assert_eq!(last.as_deref(), Some("no codec"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn cancel_wakes_zero_poll_supervisor_immediately() {
        let shared = Arc::new(Shared::new(PathBuf::from("/tmp/unused.sock"), |_| {}));
        let s = shared.clone();
        let t = std::thread::spawn(move || {
            let mut cmd = Command::new("/bin/sh");
            cmd.args(["-c", "sleep 30"]);
            let mut last = None;
            run_recorder(&s, cmd, false, &mut last)
        });
        std::thread::sleep(Duration::from_millis(80));
        let start = Instant::now();
        shared.request_cancel();
        let res = t.join().unwrap();
        assert!(res.is_ok());
        assert!(start.elapsed() < Duration::from_secs(2), "cancel took {:?}", start.elapsed());
    }
}
