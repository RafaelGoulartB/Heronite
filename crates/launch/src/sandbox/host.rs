//! The machine's side of the sandbox: finding bubblewrap and whether it can make sandboxes here,
//! finding the sandbox of a running game and joining it.

use std::collections::HashMap;
use std::process::{Command as Process, Stdio};
use std::sync::Mutex;

use crate::plan::Command;
use crate::procs::{Procs, SystemProcs};

/// First bubblewrap with `--overlay-src` / `--tmp-overlay` (Winetricks' downloads, see `mounts`).
pub const OVERLAY_VERSION: (u32, u32, u32) = (0, 10, 0);
/// First bubblewrap with `--[ro-]bind-fd`, which pins an opened path and closes the
/// validation-to-mount race for configured filesystem grants.
pub const BIND_FD_VERSION: (u32, u32, u32) = (0, 10, 0);
const MIN_VERSION: (u32, u32, u32) = (0, 5, 0);

/// bubblewrap on this machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bwrap {
    pub path: String,
    pub version: (u32, u32, u32),
    /// Why a test sandbox failed (user namespaces turned off...), if it did.
    pub error: Option<String>,
    /// `--tmp-overlay` works (see [`OVERLAY_VERSION`]; the kernel must also allow overlays in user
    /// namespaces, from 5.11).
    pub overlay: bool,
}

impl Bwrap {
    pub fn supported(&self) -> bool {
        self.version >= MIN_VERSION
    }

    /// Whether throwaway layers work (see [`Bwrap::overlay`]).
    pub fn overlay(&self) -> bool {
        self.overlay && self.version >= OVERLAY_VERSION
    }

    pub fn bind_fd_supported(&self) -> bool {
        self.version >= BIND_FD_VERSION
    }

    pub fn version_text(&self) -> String {
        let (a, b, c) = self.version;
        format!("{a}.{b}.{c}")
    }
}

/// bubblewrap, looked at until it works (it runs it up to three times: a few milliseconds), then
/// kept for this run of the app.
pub fn detect() -> Option<Bwrap> {
    static CACHE: Mutex<Option<Bwrap>> = Mutex::new(None);
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if cache.is_none() {
        let found = detect_now();
        if found.as_ref().is_some_and(|b| b.supported() && b.error.is_none()) {
            *cache = found;
        } else {
            return found;
        }
    }
    cache.clone()
}

fn detect_now() -> Option<Bwrap> {
    let path = crate::probe::Probe::which(&crate::probe::SystemProbe, "bwrap")?;
    let out = Process::new(&path).arg("--version").stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    let version = parse_version(&String::from_utf8_lossy(&out.stdout)).unwrap_or((0, 0, 0));
    let mut b = Bwrap { path, version, error: None, overlay: false };
    if b.supported() {
        b.error = trial(&b, false);
        b.overlay = b.error.is_none() && version >= OVERLAY_VERSION && trial(&b, true).is_none();
    }
    Some(b)
}

fn parse_version(text: &str) -> Option<(u32, u32, u32)> {
    let word = text.split_whitespace().find(|w| w.starts_with(|c: char| c.is_ascii_digit()))?;
    let mut parts = word.split('.').map(|p| p.trim_matches(|c: char| !c.is_ascii_digit()).parse::<u32>().unwrap_or(0));
    Some((parts.next()?, parts.next().unwrap_or(0), parts.next().unwrap_or(0)))
}

fn trial(b: &Bwrap, overlay: bool) -> Option<String> {
    let mut args: Vec<&str> = vec!["--unshare-user", "--unshare-pid", "--unshare-net", "--ro-bind", "/", "/", "--proc", "/proc"];
    args.extend(["--dev", "/dev", "--tmpfs", "/tmp"]);
    if overlay {
        args.extend(["--overlay-src", "/usr", "--tmp-overlay", "/tmp/usr"]);
    }
    args.push("true");
    match Process::new(&b.path).args(&args).stdin(Stdio::null()).stdout(Stdio::null()).output() {
        Ok(o) if o.status.success() => None,
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr);
            Some(err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("failed").trim().to_string())
        }
        Err(e) => Some(e.to_string()),
    }
}

/// The first process of the sandbox `root` runs in: the first one below it (or itself) in another
/// user namespace than this app.
pub fn find_sandbox(procs: &dyn Procs, root: u32) -> Option<u32> {
    let own = procs.user_ns(std::process::id())?;
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for (pid, parent) in procs.parents() {
        children.entry(parent).or_default().push(pid);
    }
    // Breadth first: the sandbox's first process before the ones it started.
    let mut level = vec![root];
    for _ in 0..64 {
        level.sort_unstable();
        if let Some(p) = level.iter().find(|p| procs.user_ns(**p).is_some_and(|ns| ns != own)) {
            return Some(*p);
        }
        level = level.iter().flat_map(|p| children.get(p).into_iter().flatten().copied()).collect();
        if level.is_empty() {
            break;
        }
    }
    None
}

/// The first process of a sandbox running programs in the Wine prefix `prefix`, if one runs.
pub fn running_in_prefix(prefix: &str) -> Option<u32> {
    let procs = SystemProcs;
    let own = procs.user_ns(std::process::id())?;
    let inside = |pid: u32| procs.user_ns(pid).is_some_and(|ns| ns != own);
    let mark = format!("{}=1", super::ENV_INSIDE);
    let parents = procs.parents();
    let mut pids: Vec<u32> = parents.keys().copied().collect();
    pids.sort_unstable();
    for pid in pids {
        if !inside(pid) {
            continue;
        }
        let Ok(environ) = std::fs::read(format!("/proc/{pid}/environ")) else { continue };
        let vars: Vec<&[u8]> = environ.split(|b| *b == 0).collect();
        let marked = vars.contains(&mark.as_bytes());
        let here = vars
            .iter()
            .filter_map(|v| v.strip_prefix(b"WINEPREFIX="))
            .any(|v| crate::procs::same_prefix(&String::from_utf8_lossy(v), prefix));
        if !(marked && here) {
            continue;
        }
        // Up to the sandbox's first process (a program may run a sandbox
        // of its own inside it).
        let mut top = pid;
        for _ in 0..64 {
            match parents.get(&top) {
                Some(&p) if inside(p) => top = p,
                _ => return Some(top),
            }
        }
    }
    None
}

/// Whether `path` exists inside the running sandbox of `pid`.
pub fn visible_in(pid: u32, path: &str) -> bool {
    let target = pid.to_string();
    let args = ["--target", &target, "--user", "--mount", "--preserve-credentials", "--", "test", "-e", path];
    Process::new("nsenter").args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

/// `cmd` run inside the running sandbox whose first process is `pid`, with the same view, network
/// and processes (`nsenter`, from util-linux).
pub fn join(cmd: &Command, pid: u32) -> Command {
    let mut args: Vec<String> = vec!["--target".into(), pid.to_string()];
    args.extend(["--user", "--mount", "--pid", "--net", "--uts", "--preserve-credentials"].map(String::from));
    // `--wd` would name a folder outside (`--wdns` is too recent): `cd` inside.
    let cwd = cmd.cwd.as_deref().filter(|d| !d.is_empty()).unwrap_or("/");
    args.extend(["--", "/bin/sh", "-c", r#"cd -- "$0" && exec env "$@""#].map(String::from));
    args.push(cwd.to_string());
    for var in super::script::UNSET.map(String::from).into_iter().chain(super::mounts::sensitive_env(Some(&cmd.env))) {
        args.extend(["-u".into(), var]);
    }
    args.push(format!("{}=1", super::ENV_INSIDE));
    args.push(super::script::NO_SESSION_BUS.join("="));
    args.push(cmd.program.clone());
    args.extend(cmd.args.iter().cloned());
    Command { program: "nsenter".into(), args, env: cmd.env.clone(), cwd: None }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::procs::FakeProcs;

    #[test]
    fn the_sandbox_is_the_first_process_in_another_user_namespace() {
        let procs = FakeProcs::new();
        // Keep fake process IDs away from the test process itself, since unknown
        // IDs in FakeProcs fall back to the host namespace.
        let root = std::process::id().saturating_add(100_000);
        let first = root + 1;
        let sandbox = root + 2;
        let child = root + 3;
        let other = root + 10;
        procs.start(root, "gamescope", None);
        procs.start(first, "bwrap", Some(root));
        procs.start(sandbox, "bwrap", Some(first));
        procs.start(child, "sh", Some(sandbox));
        procs.set_user_ns(sandbox, "user:[2]");
        procs.set_user_ns(child, "user:[2]");
        assert_eq!(find_sandbox(&procs, root), Some(sandbox));
        assert_eq!(find_sandbox(&procs, first), Some(sandbox));
        procs.start(other, "game", None);
        assert_eq!(find_sandbox(&procs, other), None, "not sandboxed");
    }

    #[test]
    fn joining_runs_the_command_through_nsenter_with_a_clean_environment() {
        let mut cmd =
            Command { program: "/p/GE/proton".into(), args: vec!["runinprefix".into(), "/t/trainer.exe".into()], ..Default::default() };
        cmd.cwd = Some("/t".into());
        cmd.env.insert("PROTON_VERB".into(), "runinprefix".into());
        cmd.env.insert("EXAMPLE_API_TOKEN".into(), "private".into());
        let j = join(&cmd, 4242);
        assert_eq!(j.program, "nsenter");
        assert_eq!(j.args[..8], ["--target", "4242", "--user", "--mount", "--pid", "--net", "--uts", "--preserve-credentials"]);
        assert_eq!(j.args[8..13], ["--", "/bin/sh", "-c", r#"cd -- "$0" && exec env "$@""#, "/t"]);
        assert!(j.args.windows(2).any(|w| w == ["-u", "DBUS_SESSION_BUS_ADDRESS"]));
        assert!(j.args.iter().any(|a| a == "DBUS_SESSION_BUS_ADDRESS=unix:path=/dev/null/bus"));
        assert_eq!(j.args[j.args.len() - 3..], ["/p/GE/proton", "runinprefix", "/t/trainer.exe"]);
        assert!(j.args.windows(2).any(|w| w == ["-u", "EXAMPLE_API_TOKEN"]));
        assert_eq!(j.env["PROTON_VERB"], "runinprefix");
    }
}
