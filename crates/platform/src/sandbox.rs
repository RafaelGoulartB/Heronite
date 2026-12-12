//! Process isolation for untrusted helper binaries (such as `heronite-ext-host`):
//! no network access, no home directory, and bounded lifetime / memory.
//!
//! * **Linux (inside Flatpak):** wraps with `flatpak-spawn --sandbox --no-network
//!   --die-with-parent` (bubblewrap cannot make namespaces inside Flatpak's
//!   own sandbox). When that subsandbox cannot be made (no Flatpak portal),
//!   the helper is not started: [`build_isolated_command`] fails saying why.
//! * **Linux (outside Flatpak):** wraps with bubblewrap (`bwrap --unshare-all
//!   --die-with-parent`) exposing only read-only system libraries and the
//!   helper binary itself, with an empty environment. Falls back to a direct
//!   command with `env_clear()` (logging a warning) if `bwrap` or unprivileged
//!   user namespaces are unavailable.
//! * **Windows:** starts the helper with `CREATE_NO_WINDOW` and attaches a Win32
//!   Job Object ([`attach_job_object`]) with `KILL_ON_JOB_CLOSE` and an optional
//!   per-process memory cap.

use std::io;
use std::path::PathBuf;
use std::process::{Child, Command};

/// Specification for launching an isolated helper binary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostSandboxSpec {
    pub binary: PathBuf,
    pub args: Vec<String>,
    /// Optional per-process memory cap in bytes (enforced by a Job Object on
    /// Windows and polled via [`process_rss_bytes`] by the supervisor).
    pub memory_limit_bytes: Option<u64>,
}

/// Builds a [`Command`] configured to run `spec.binary` with as much OS-level
/// isolation as the current environment supports.
pub fn build_isolated_command(spec: &HostSandboxSpec) -> io::Result<Command> {
    if spec.binary.as_os_str().is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "sandbox binary path must not be empty"));
    }
    sys::build_isolated_command(spec)
}

/// Keeps a child process bound to its sandbox job object on Windows. Dropping
/// the guard closes the job handle and terminates all processes in the job.
/// A no-op on Unix (where `--die-with-parent` handles child lifetime).
#[derive(Debug)]
pub struct JobGuard {
    /// Held only to be closed when the guard drops.
    _job: sys::JobHandle,
}

/// Attaches `child` to a new job object configured with `KILL_ON_JOB_CLOSE`
/// and an optional `memory_limit_bytes` cap on Windows. A no-op on Unix.
pub fn attach_job_object(child: &Child, memory_limit_bytes: Option<u64>) -> io::Result<JobGuard> {
    sys::attach_job_object(child, memory_limit_bytes).map(|job| JobGuard { _job: job })
}

/// Resident set size (working set on Windows) of `pid` in bytes, or `None` if
/// unavailable or the process is gone.
pub fn process_rss_bytes(pid: u32) -> Option<u64> {
    if pid == 0 {
        return None;
    }
    sys::process_rss_bytes(pid)
}

#[cfg(target_os = "linux")]
fn parse_statm_rss_bytes(statm: &str, page_size: u64) -> Option<u64> {
    let resident_pages: u64 = statm.split_whitespace().nth(1)?.parse().ok()?;
    resident_pages.checked_mul(page_size)
}

#[cfg(target_os = "linux")]
mod sys {
    use super::{parse_statm_rss_bytes, HostSandboxSpec};
    use std::io;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::sync::OnceLock;

    #[derive(Debug)]
    pub(super) struct JobHandle;

    pub(super) fn attach_job_object(_child: &Child, _memory_limit_bytes: Option<u64>) -> io::Result<JobHandle> {
        Ok(JobHandle)
    }

    pub(super) fn build_isolated_command(spec: &HostSandboxSpec) -> io::Result<Command> {
        if crate::flatpak::active() {
            return match flatpak_subsandbox() {
                Ok(()) => Ok(flatpak_spawn_command(spec)),
                Err(why) => Err(io::Error::new(io::ErrorKind::Unsupported, why.clone())),
            };
        }
        if let Some(bwrap) = available_bwrap() {
            return Ok(bwrap_command(bwrap, spec));
        }
        log::warn!("sandbox: bubblewrap with --unshare-all is unavailable; launching {} without OS sandbox", spec.binary.display());
        Ok(direct_command(spec))
    }

    pub(super) fn flatpak_spawn_command(spec: &HostSandboxSpec) -> Command {
        let mut cmd = Command::new("flatpak-spawn");
        cmd.args(["--sandbox", "--no-network", "--die-with-parent"]);
        cmd.arg(&spec.binary);
        cmd.args(&spec.args);
        cmd
    }

    /// `bwrap`'s filesystem and namespace setup. Read-only: the system's
    /// programs and libraries, and the Nix store (world-readable on the host,
    /// with network unshared), where a Nix-built program finds its loader and
    /// glibc. Each may be missing (minimal Nix environments can lack `/usr`;
    /// other systems have no `/nix`).
    const SYSTEM: &[&str] = &[
        "--unshare-all",
        "--die-with-parent",
        "--ro-bind-try",
        "/usr",
        "/usr",
        "--ro-bind-try",
        "/lib",
        "/lib",
        "--ro-bind-try",
        "/lib64",
        "/lib64",
        "--ro-bind-try",
        "/bin",
        "/bin",
        "--ro-bind-try",
        "/nix/store",
        "/nix/store",
        "--proc",
        "/proc",
        "--dev",
        "/dev",
        "--tmpfs",
        "/tmp",
    ];

    /// Ends `bwrap`'s options with an empty environment before the program.
    const RUN: &[&str] = &["--clearenv", "--"];

    pub(super) fn bwrap_command(bwrap: &Path, spec: &HostSandboxSpec) -> Command {
        let mut cmd = Command::new(bwrap);
        cmd.args(SYSTEM);
        // The binary alone, not its folder (which may be a home folder, or
        // /tmp with the session's sockets), and after the tmpfs: the
        // AppImage runs from a FUSE mount under /tmp (/tmp/.mount_*), which
        // the tmpfs would otherwise hide. Paths under `/nix/store` are already
        // bound read-only by `SYSTEM` (and may be multicall symlinks). A bare
        // name is looked up on the sandbox's PATH.
        let binary = sandbox_path(&spec.binary);
        if binary.parent().is_some_and(|p| !p.as_os_str().is_empty()) && !binary.starts_with("/nix/store") {
            cmd.arg("--ro-bind").arg(&binary).arg(&binary);
        }
        cmd.args(RUN);
        cmd.arg(&binary);
        cmd.args(&spec.args);
        cmd
    }

    /// `binary` as the sandbox binds and runs it: absolute, without
    /// symlinks (a link's target may be outside what the sandbox shows). When
    /// both `in_store(binary)` and the resolved target stay in `/nix/store`
    /// (already mounted read-only), keep `in_store(binary)` so multicall
    /// symlinks such as coreutils' `true` keep their basename. A bare name
    /// stays as it is.
    fn sandbox_path(binary: &Path) -> PathBuf {
        if binary.parent().is_none_or(|p| p.as_os_str().is_empty()) {
            return binary.to_path_buf();
        }
        let resolved = std::fs::canonicalize(binary).ok();
        let kept = in_store(binary);
        if kept.starts_with("/nix/store") && resolved.as_deref().is_some_and(|r| r.starts_with("/nix/store")) {
            return kept;
        }
        resolved.or_else(|| std::path::absolute(binary).ok()).unwrap_or_else(|| binary.to_path_buf())
    }

    /// Whether `flatpak-spawn --sandbox` works here (it needs the Flatpak
    /// portal on the host), found out once; else why not, logged once.
    fn flatpak_subsandbox() -> Result<(), &'static String> {
        static PROBE: OnceLock<Result<(), String>> = OnceLock::new();
        PROBE
            .get_or_init(|| {
                let probe = Command::new("flatpak-spawn")
                    .args(["--sandbox", "--no-network", "--die-with-parent", "true"])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped())
                    .output();
                let result = match probe {
                    Ok(out) if out.status.success() => Ok(()),
                    Ok(out) => {
                        Err(format!("flatpak-spawn --sandbox failed ({}): {}", out.status, String::from_utf8_lossy(&out.stderr).trim()))
                    }
                    Err(e) => Err(format!("flatpak-spawn cannot be started: {e}")),
                };
                if let Err(why) = &result {
                    log::error!("sandbox: {why}; sandboxed helpers are not started inside Flatpak without it");
                }
                result
            })
            .as_ref()
            .map(|_| ())
    }

    pub(super) fn direct_command(spec: &HostSandboxSpec) -> Command {
        let mut cmd = Command::new(&spec.binary);
        cmd.args(&spec.args);
        cmd.env_clear();
        cmd
    }

    fn available_bwrap() -> Option<&'static Path> {
        static BWRAP: OnceLock<Option<PathBuf>> = OnceLock::new();
        BWRAP.get_or_init(probe_bwrap).as_deref()
    }

    fn probe_bwrap() -> Option<PathBuf> {
        let path = find_in_path("bwrap")?;
        let status = Command::new(&path)
            .args(SYSTEM)
            .args(RUN)
            .arg(true_bin()?)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .ok()?;
        status.success().then_some(path)
    }

    fn find_in_path(name: &str) -> Option<PathBuf> {
        crate::fs::find_on_path(name, std::env::var_os("PATH").as_deref())
    }

    /// `true`, as the sandbox can run it. NixOS has no `/usr/bin/true`: the
    /// one on `PATH` is a link into the Nix store
    /// (`/run/current-system/sw/bin/true`), and `/run` is not in the sandbox.
    pub(super) fn true_bin() -> Option<PathBuf> {
        let usual = ["/usr/bin/true", "/bin/true"].into_iter().map(PathBuf::from).find(|p| p.is_file());
        usual.or_else(|| find_in_path("true").map(|p| in_store(&p)))
    }

    /// `found` with its folder's links resolved but its own name kept:
    /// nixpkgs' coreutils is one program, linked as `true`, `env`..., that
    /// reads its job from the name it is started by.
    pub(super) fn in_store(found: &Path) -> PathBuf {
        match (found.parent().and_then(|d| std::fs::canonicalize(d).ok()), found.file_name()) {
            (Some(dir), Some(name)) => dir.join(name),
            _ => found.to_path_buf(),
        }
    }

    pub(super) fn process_rss_bytes(pid: u32) -> Option<u64> {
        let text = std::fs::read_to_string(format!("/proc/{pid}/statm")).ok()?;
        // SAFETY: sysconf(_SC_PAGESIZE) has no preconditions.
        let raw_page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        let page_size = u64::try_from(raw_page).ok().filter(|&p| p > 0).unwrap_or(4096);
        parse_statm_rss_bytes(&text, page_size)
    }
}

#[cfg(windows)]
mod sys {
    use super::HostSandboxSpec;
    use std::io;
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command};
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_PROCESS_MEMORY,
    };
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows_sys::Win32::System::Threading::{OpenProcess, CREATE_NO_WINDOW, PROCESS_QUERY_LIMITED_INFORMATION};

    #[derive(Debug)]
    pub(super) struct JobHandle(HANDLE);

    // SAFETY: a Win32 job handle may be moved across threads and closed from any thread.
    unsafe impl Send for JobHandle {}

    impl Drop for JobHandle {
        fn drop(&mut self) {
            // SAFETY: the handle is owned by this guard and closed once.
            unsafe { CloseHandle(self.0) };
        }
    }

    pub(super) fn build_isolated_command(spec: &HostSandboxSpec) -> io::Result<Command> {
        let mut cmd = Command::new(&spec.binary);
        cmd.args(&spec.args);
        cmd.creation_flags(CREATE_NO_WINDOW);
        Ok(cmd)
    }

    pub(super) fn attach_job_object(child: &Child, memory_limit_bytes: Option<u64>) -> io::Result<JobHandle> {
        // SAFETY: anonymous job object with default security descriptor; null indicates failure.
        let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        let guard = JobHandle(raw);

        // SAFETY: zeroed is a valid initial state for this plain Win32 C struct.
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if let Some(limit) = memory_limit_bytes.filter(|&b| b > 0) {
            info.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_PROCESS_MEMORY;
            info.ProcessMemoryLimit = usize::try_from(limit).unwrap_or(usize::MAX);
        }

        // SAFETY: `guard.0` is an open job handle and `info` matches `JobObjectExtendedLimitInformation`.
        let ok = unsafe {
            SetInformationJobObject(
                guard.0,
                JobObjectExtendedLimitInformation,
                (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }

        // SAFETY: both handles are open; `child`'s raw handle stays valid for the call.
        if unsafe { AssignProcessToJobObject(guard.0, child.as_raw_handle() as HANDLE) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(guard)
    }

    pub(super) fn process_rss_bytes(pid: u32) -> Option<u64> {
        // SAFETY: OpenProcess has no preconditions; null indicates failure.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            return None;
        }
        let mut counters = PROCESS_MEMORY_COUNTERS { cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32, ..Default::default() };
        // SAFETY: `handle` is open and `counters` is sized via `cb`.
        let ok = unsafe { K32GetProcessMemoryInfo(handle, &mut counters, counters.cb) };
        // SAFETY: closed once.
        unsafe { CloseHandle(handle) };
        (ok != 0).then_some(counters.WorkingSetSize as u64)
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
mod sys {
    use super::HostSandboxSpec;
    use std::io;
    use std::process::{Child, Command};

    #[derive(Debug)]
    pub(super) struct JobHandle;

    pub(super) fn attach_job_object(_child: &Child, _memory_limit_bytes: Option<u64>) -> io::Result<JobHandle> {
        Ok(JobHandle)
    }

    pub(super) fn build_isolated_command(spec: &HostSandboxSpec) -> io::Result<Command> {
        log::warn!("sandbox: OS process isolation is unavailable on this platform; launching {} directly", spec.binary.display());
        let mut cmd = Command::new(&spec.binary);
        cmd.args(&spec.args);
        cmd.env_clear();
        Ok(cmd)
    }

    pub(super) fn process_rss_bytes(_pid: u32) -> Option<u64> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(binary: &str, args: &[&str]) -> HostSandboxSpec {
        HostSandboxSpec {
            binary: PathBuf::from(binary),
            args: args.iter().map(|s| s.to_string()).collect(),
            memory_limit_bytes: Some(256 * 1024 * 1024),
        }
    }

    #[test]
    fn empty_binary_is_rejected() {
        let err = build_isolated_command(&spec("", &[])).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn flatpak_and_bwrap_commands_carry_expected_isolation_flags() {
        let s = spec("/opt/heronite/heronite-ext-host", &["--stdio"]);

        let fp = sys::flatpak_spawn_command(&s);
        assert_eq!(fp.get_program(), "flatpak-spawn");
        let fp_args: Vec<&str> = fp.get_args().map(|a| a.to_str().unwrap()).collect();
        assert_eq!(fp_args, ["--sandbox", "--no-network", "--die-with-parent", "/opt/heronite/heronite-ext-host", "--stdio"]);

        let bw = sys::bwrap_command(std::path::Path::new("/usr/bin/bwrap"), &s);
        assert_eq!(bw.get_program(), "/usr/bin/bwrap");
        let bw_args: Vec<&str> = bw.get_args().map(|a| a.to_str().unwrap()).collect();
        assert_eq!(
            bw_args,
            [
                "--unshare-all",
                "--die-with-parent",
                "--ro-bind-try",
                "/usr",
                "/usr",
                "--ro-bind-try",
                "/lib",
                "/lib",
                "--ro-bind-try",
                "/lib64",
                "/lib64",
                "--ro-bind-try",
                "/bin",
                "/bin",
                "--ro-bind-try",
                "/nix/store",
                "/nix/store",
                "--proc",
                "/proc",
                "--dev",
                "/dev",
                "--tmpfs",
                "/tmp",
                "--ro-bind",
                "/opt/heronite/heronite-ext-host",
                "/opt/heronite/heronite-ext-host",
                "--clearenv",
                "--",
                "/opt/heronite/heronite-ext-host",
                "--stdio",
            ]
        );

        let direct = sys::direct_command(&s);
        assert_eq!(direct.get_program(), "/opt/heronite/heronite-ext-host");
        let direct_args: Vec<&str> = direct.get_args().map(|a| a.to_str().unwrap()).collect();
        assert_eq!(direct_args, ["--stdio"]);
    }

    /// NixOS's `/run/current-system/sw/bin/true`: the folder becomes the
    /// store's, the name stays `true` (coreutils reads it).
    #[cfg(target_os = "linux")]
    #[test]
    fn a_program_on_path_is_run_from_where_its_folder_points() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path().join("store/system-path/bin");
        std::fs::create_dir_all(&store).unwrap();
        std::os::unix::fs::symlink("coreutils", store.join("true")).unwrap();
        let sw = dir.path().join("sw");
        std::os::unix::fs::symlink(dir.path().join("store/system-path"), &sw).unwrap();
        let store = std::fs::canonicalize(&store).unwrap();
        assert_eq!(sys::in_store(&sw.join("bin/true")), store.join("true"));
        assert_eq!(sys::in_store(std::path::Path::new("true")), PathBuf::from("true"), "a bare name is kept");

        // A binary in `/nix/store` is already exposed by `SYSTEM` and needs no extra `--ro-bind`.
        let nix_spec = spec("/nix/store/abc-heronite/bin/heronite-ext-host", &["--stdio"]);
        let bw = sys::bwrap_command(std::path::Path::new("/usr/bin/bwrap"), &nix_spec);
        let bw_args: Vec<&str> = bw.get_args().map(|a| a.to_str().unwrap()).collect();
        assert!(!bw_args.contains(&"--ro-bind"), "store binaries need no redundant bind: {bw_args:?}");
        assert_eq!(bw_args[bw_args.len() - 2..], ["/nix/store/abc-heronite/bin/heronite-ext-host", "--stdio"]);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn statm_parsing_converts_resident_pages_to_bytes() {
        assert_eq!(parse_statm_rss_bytes("12345 1000 500 10 0 800 0\n", 4096), Some(4_096_000));
        assert_eq!(parse_statm_rss_bytes("invalid", 4096), None);
        assert_eq!(parse_statm_rss_bytes("", 4096), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn build_isolated_command_runs_true_cleanly() {
        let true_bin = sys::true_bin().unwrap();
        let mut cmd = build_isolated_command(&spec(true_bin.to_str().unwrap(), &[])).unwrap();
        let status = cmd.status().unwrap();
        assert!(status.success(), "isolated command failed: {status}");
    }

    /// A helper under /tmp, like the AppImage's (its FUSE mount is
    /// /tmp/.mount_*), is not hidden by the sandbox's own /tmp, and the rest
    /// of its folder stays out of the sandbox.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_helper_under_tmp_runs_and_its_folder_stays_hidden() {
        let sh = ["/usr/bin/sh", "/bin/sh"].into_iter().find(|p| std::path::Path::new(p).is_file()).unwrap();
        let dir = tempfile::Builder::new().prefix(".mount_test").tempdir_in("/tmp").unwrap();
        let helper = dir.path().join("helper");
        std::fs::copy(sh, &helper).unwrap();
        std::fs::write(dir.path().join("secret"), "x").unwrap();
        let mut script = format!("test -x {}/helper", dir.path().display());
        let probe = build_isolated_command(&spec(helper.to_str().unwrap(), &[])).unwrap();
        if probe.get_program().to_string_lossy().ends_with("bwrap") {
            script += &format!(" && ! test -e {}/secret", dir.path().display());
        }
        let mut cmd = build_isolated_command(&spec(helper.to_str().unwrap(), &["-c", &script])).unwrap();
        let status = cmd.status().unwrap();
        assert!(status.success(), "isolated helper under /tmp failed: {status}");
    }

    #[test]
    fn process_rss_bytes_reports_current_process_and_rejects_zero() {
        assert_eq!(process_rss_bytes(0), None);
        #[cfg(any(target_os = "linux", windows))]
        {
            let rss = process_rss_bytes(std::process::id()).expect("current process RSS");
            assert!(rss > 0, "expected positive RSS, got {rss}");
        }
    }
}
