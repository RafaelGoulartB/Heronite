//! Reading and signalling processes, behind a trait so Steam tracking can be tested without real
//! processes.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Mutex;

use heronite_data::steam_roots::SteamKind;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub(crate) use linux::is_interpreter;
#[cfg(target_os = "linux")]
pub use linux::{boot_ticks_now, processes_matching, ticks_age, ticks_ago, SystemProcs};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{boot_ticks_now, processes_matching, ticks_age, ticks_ago, SystemProcs};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sig {
    Term,
    Kill,
}

pub trait Procs: Send + Sync {
    /// Platform client detection beyond Steam's pid files: registry/process on Windows, or the
    /// gamescope session on Linux.
    fn steam_client_running(&self) -> bool {
        false
    }
    /// Whether a Steam client installed as `kind` runs, when several kinds are installed (Linux).
    fn steam_kind_running(&self, kind: SteamKind) -> bool {
        let _ = kind;
        self.steam_client_running()
    }
    /// The Steam app Steam says is running (Windows; one, though several may run). It can still name
    /// one that crashed.
    fn steam_running_app(&self) -> Option<u32> {
        None
    }
    /// Alive and not a zombie.
    fn is_alive(&self, pid: u32) -> bool;
    /// Short command name (`/proc/<pid>/comm`).
    fn comm(&self, pid: u32) -> Option<String>;
    /// Direct children.
    fn children(&self, pid: u32) -> Vec<u32>;
    /// Every live process with its parent, read at once (one pass over `/proc`, where
    /// [`Procs::children`] makes one per process).
    fn parents(&self) -> HashMap<u32, u32>;
    fn signal(&self, pid: u32, sig: Sig);
    /// When the process started, in clock ticks since boot (see [`boot_ticks_now`]).
    fn start_ticks(&self, pid: u32) -> Option<u64>;
    /// Whether any process of group `pgid` is left.
    fn group_alive(&self, pgid: u32) -> bool;
    /// The processes left of group `pgid`; on Windows, of the job of a game started here.
    fn group_pids(&self, pgid: u32) -> Vec<u32>;
    /// The full path of the program `pid` runs: a Windows path under Wine too.
    fn program_path(&self, pid: u32) -> Option<String>;
    /// The programs started with the variable `name` set to `mark` that may be a game's (Linux): not
    /// the system's, nor what Wine and its containers run beside it.
    fn session_pids(&self, name: &str, mark: &str) -> Vec<u32> {
        let _ = (name, mark);
        Vec::new()
    }
    /// Signals every process of group `pgid`.
    fn signal_group(&self, pgid: u32, sig: Sig);
    /// The leader of the process group `pid` is in (on Windows, of the job of a game started here);
    /// `None` when it is in none, or gone.
    fn pgid(&self, pid: u32) -> Option<u32> {
        let _ = pid;
        None
    }
    /// Whether Heronite started `pid`, or a program it started did (Windows: it is in the job of one).
    fn started_here(&self, pid: u32) -> bool {
        let _ = pid;
        false
    }
    /// The Steam app `pid` runs, when it is the `reaper` Steam starts a game under (Linux): the
    /// game's processes descend from it.
    fn steam_app(&self, pid: u32) -> Option<String> {
        let _ = pid;
        None
    }
    /// The Steam app `pid` runs, when a Flatpak Steam started it (Linux): Flatpak's portal starts
    /// such a game in a sandbox beside Steam's, so it does not descend from the `reaper`.
    fn flatpak_steam_app(&self, pid: u32) -> Option<String> {
        let _ = pid;
        None
    }
    /// This boot's id (`/proc/sys/kernel/random/boot_id`): pids and start ticks mean nothing across
    /// a reboot.
    fn boot_id(&self) -> Option<String>;
    /// Processes of a game started by another program: running a file under `folder`, or a Windows
    /// program (not Wine's own) in `prefix` or from `folder`.
    fn game_pids(&self, prefix: Option<&str>, folder: Option<&str>) -> Vec<u32>;
    /// Processes of the program `target` (a path), or running from it when it is a folder.
    fn chosen_pids(&self, target: &std::path::Path) -> Vec<u32>;
    /// Processes running from the Microsoft Store package of family `family` (`<name>_<publisher
    /// id>`), wherever its folder is.
    fn package_pids(&self, family: &str) -> Vec<u32> {
        let _ = family;
        Vec::new()
    }
    /// The user namespace of a process (`user:[4026531837]`), which tells a sandboxed one (see
    /// [`crate::sandbox::find_sandbox`]).
    fn user_ns(&self, pid: u32) -> Option<String>;
    /// The Windows programs (not Wine's own) running in the Wine prefix
    /// `prefix` or from `folder`.
    fn prefix_programs(&self, prefix: &str, folder: Option<&str>) -> Vec<WinProgram>;
    /// Whether the Linux program `name` (lowercase) runs: the name it was started with, or its file's.
    fn native_running(&self, name: &str) -> bool {
        let _ = name;
        false
    }
    /// The variable `name` of the environment `pid` was started with (Linux).
    fn env_var(&self, pid: u32, name: &str) -> Option<String> {
        let _ = (pid, name);
        None
    }
    /// The processes of a Flatpak Steam, which runs in a sandbox with process ids of its own (the
    /// ones its logs name): each one's pid here, by its pid in the sandbox. Empty when no Flatpak
    /// Steam runs (Linux).
    fn sandboxed_steam_pids(&self) -> HashMap<u32, u32> {
        HashMap::new()
    }
}

/// A Windows program running in a Wine prefix, or on Windows (see [`Procs::prefix_programs`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WinProgram {
    pub pid: u32,
    /// Lowercase file name (`game.exe`).
    pub name: String,
    /// The Windows path Wine gives it (`C:\games\Game.exe`), or its program's path on Windows
    /// (empty when it cannot be read).
    pub path: String,
    /// Its working folder (Linux) or its program (Windows) is in the folder asked for.
    pub from_folder: bool,
}

/// Whether the Windows path `win` of a program in `prefix` is inside the Linux folder `folder`:
/// `C:` is the prefix's drive (`pfx/drive_c` with Proton), `Z:` the root, as Wine sets them up.
pub fn windows_path_under(win: &str, prefix: &str, folder: &str) -> bool {
    let b = win.as_bytes();
    if b.len() < 3 || b[1] != b':' || !matches!(b[2], b'\\' | b'/') {
        return false;
    }
    let rest = win[3..].replace('\\', "/").to_lowercase();
    let prefix = prefix.trim_end_matches('/');
    let roots: Vec<String> = match b[0].to_ascii_lowercase() {
        b'c' => vec![format!("{prefix}/pfx/drive_c"), format!("{prefix}/drive_c")],
        b'z' => vec![String::new()],
        _ => return false,
    };
    let folder = format!("{}/", folder.trim_end_matches('/').to_lowercase());
    roots.iter().any(|root| format!("{}/{rest}", root.to_lowercase()).starts_with(&folder))
}

/// Wine's own programs, running in every prefix in use, and Proton's `steam.exe`, which starts the
/// game and stays after it.
#[cfg(target_os = "linux")]
pub(crate) const WINE_SERVICES: &[&str] = &[
    "steam.exe",
    "services.exe",
    "winedevice.exe",
    "plugplay.exe",
    "svchost.exe",
    "explorer.exe",
    "rpcss.exe",
    "conhost.exe",
    "tabtip.exe",
    "wineboot.exe",
    "winemenubuilder.exe",
    "start.exe",
    // Proton's accessibility helper (`PROTON_USE_XALIA`).
    "xalia.exe",
];

/// Whether the Wine prefix variable of a process (`WINEPREFIX`) is `prefix` (Proton keeps the Wine
/// prefix in `<prefix>/pfx`).
pub(crate) fn same_prefix(wineprefix: &str, prefix: &str) -> bool {
    let a = wineprefix.trim_end_matches('/');
    let b = prefix.trim_end_matches('/');
    !b.is_empty() && (a == b || a.strip_prefix(b).is_some_and(|rest| rest == "/pfx"))
}

/// Whether a program name (`/proc` comm, or the file name of a command's first words) is what a
/// stop pattern names: the pattern, maybe followed by a version, an extension or a variant
/// (`pcsx2-qt`, `Game.exe`, `PPSSPPSDL`).
pub fn program_matches(name: &str, pattern: &str) -> bool {
    let (name, pattern) = (name.as_bytes(), pattern.as_bytes());
    if pattern.is_empty() || name.len() < pattern.len() || !name[..pattern.len()].eq_ignore_ascii_case(pattern) {
        return false;
    }
    match name.get(pattern.len()) {
        None => true,
        Some(c) => !c.is_ascii_alphanumeric() || c.is_ascii_uppercase(),
    }
}

/// Milliseconds of a clock that survives a restart of the app (same boot only):
/// `heronite_platform::process::monotonic_ms`.
pub fn monotonic_ms() -> u64 {
    heronite_platform::process::monotonic_ms()
}

/// All descendants of `root` (children before parents), `root` excluded, but `left_open` and theirs.
fn descendants(procs: &dyn Procs, root: u32, left_open: &dyn Fn(u32) -> bool) -> Vec<u32> {
    let mut order = Vec::new();
    let mut seen = HashSet::new();
    seen.insert(root);
    let mut stack = vec![root];
    while let Some(p) = stack.pop() {
        for c in procs.children(p) {
            if !left_open(c) && seen.insert(c) {
                order.push(c);
                stack.push(c);
            }
        }
    }
    order.reverse();
    order
}

/// Signals `root` and everything below it.
pub fn signal_tree(procs: &dyn Procs, root: u32, sig: Sig) {
    signal_tree_but(procs, root, sig, &|_| false);
}

/// [`signal_tree`] without the processes `left_open` names, nor anything below them.
pub fn signal_tree_but(procs: &dyn Procs, root: u32, sig: Sig, left_open: &dyn Fn(u32) -> bool) {
    let me = std::process::id();
    let mut all = descendants(procs, root, left_open);
    all.push(root);
    for pid in all {
        if pid > 1 && pid != me {
            procs.signal(pid, sig);
        }
    }
}

/// Scriptable process table for tests.
#[derive(Debug, Default)]
pub struct FakeProcs {
    inner: Mutex<FakeState>,
}

#[derive(Debug, Default)]
struct FakeState {
    alive: BTreeSet<u32>,
    comms: HashMap<u32, String>,
    parents: HashMap<u32, u32>,
    signals: Vec<(u32, Sig)>,
    group_signals: Vec<(u32, Sig)>,
    ticks: HashMap<u32, u64>,
    groups: HashMap<u32, u32>,
    boot: Option<String>,
    game: Vec<(u32, Option<String>)>,
    running_app: Option<u32>,
    paths: HashMap<u32, String>,
    scans: usize,
    packages: HashMap<String, Vec<u32>>,
    user_ns: HashMap<u32, String>,
    programs: Vec<WinProgram>,
    steam_apps: HashMap<u32, String>,
    flatpak_apps: HashMap<u32, String>,
    env: HashMap<(u32, String), String>,
    steam_sandbox: HashMap<u32, u32>,
    steams: Vec<SteamKind>,
}

impl FakeProcs {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn start(&self, pid: u32, comm: &str, parent: Option<u32>) {
        let mut s = self.inner.lock().unwrap();
        s.alive.insert(pid);
        s.comms.insert(pid, comm.to_string());
        if let Some(p) = parent {
            s.parents.insert(pid, p);
        }
    }
    pub fn exit(&self, pid: u32) {
        self.inner.lock().unwrap().alive.remove(&pid);
    }
    pub fn signals(&self) -> Vec<(u32, Sig)> {
        self.inner.lock().unwrap().signals.clone()
    }
    /// The processes [`Procs::game_pids`] finds (while alive), whatever it is asked for.
    pub fn set_game_pids(&self, pids: &[u32]) {
        self.inner.lock().unwrap().game = pids.iter().map(|pid| (*pid, None)).collect();
    }
    /// One more process [`Procs::game_pids`] finds, only when asked for `folder` or one around it.
    pub fn add_game_pid_in(&self, folder: &str, pid: u32) {
        self.inner.lock().unwrap().game.push((pid, Some(folder.to_string())));
    }
    /// What [`Procs::steam_running_app`] answers.
    pub fn set_steam_running_app(&self, app: Option<u32>) {
        self.inner.lock().unwrap().running_app = app;
    }
    /// How many times every process was looked through ([`Procs::parents`], [`Procs::game_pids`]).
    pub fn scans(&self) -> usize {
        self.inner.lock().unwrap().scans
    }
    /// What [`Procs::program_path`] answers for `pid`.
    pub fn set_program_path(&self, pid: u32, path: &str) {
        self.inner.lock().unwrap().paths.insert(pid, path.to_string());
    }
    /// Puts `pid` in the process group `pgid`.
    pub fn set_group(&self, pid: u32, pgid: u32) {
        self.inner.lock().unwrap().groups.insert(pid, pgid);
    }
    pub fn set_start_ticks(&self, pid: u32, ticks: u64) {
        self.inner.lock().unwrap().ticks.insert(pid, ticks);
    }
    /// Makes `pid` the `reaper` Steam runs the game `app_id` under.
    pub fn set_steam_app(&self, pid: u32, app_id: &str) {
        self.inner.lock().unwrap().steam_apps.insert(pid, app_id.to_string());
    }
    pub fn group_signals(&self) -> Vec<(u32, Sig)> {
        self.inner.lock().unwrap().group_signals.clone()
    }
    /// Puts `pid` in another user namespace (a sandbox).
    pub fn set_user_ns(&self, pid: u32, ns: &str) {
        self.inner.lock().unwrap().user_ns.insert(pid, ns.to_string());
    }
    /// The programs [`Procs::prefix_programs`] finds, whatever the prefix (while alive), each
    /// running from the folder asked for.
    pub fn set_prefix_programs(&self, programs: &[(u32, &str)]) {
        let programs = programs
            .iter()
            .map(|(pid, name)| WinProgram { pid: *pid, name: name.to_string(), path: format!("C:\\games\\{name}"), from_folder: true })
            .collect();
        self.set_win_programs(programs);
    }
    /// What [`Procs::flatpak_steam_app`] answers for `pid`.
    pub fn set_flatpak_steam_app(&self, pid: u32, app: &str) {
        self.inner.lock().unwrap().flatpak_apps.insert(pid, app.to_string());
    }
    /// What [`Procs::env_var`] answers for `pid`.
    pub fn set_env_var(&self, pid: u32, name: &str, value: &str) {
        self.inner.lock().unwrap().env.insert((pid, name.to_string()), value.to_string());
    }
    /// The kinds of Steam client that run ([`Procs::steam_kind_running`]).
    pub fn set_running_steams(&self, kinds: &[SteamKind]) {
        self.inner.lock().unwrap().steams = kinds.to_vec();
    }
    /// Puts `pid` in a Flatpak Steam's sandbox, where it is `sandbox_pid` (see
    /// [`Procs::sandboxed_steam_pids`]).
    pub fn set_sandboxed_steam_pid(&self, sandbox_pid: u32, pid: u32) {
        self.inner.lock().unwrap().steam_sandbox.insert(sandbox_pid, pid);
    }
    /// [`set_prefix_programs`](Self::set_prefix_programs) with every detail.
    pub fn set_win_programs(&self, programs: Vec<WinProgram>) {
        self.inner.lock().unwrap().programs = programs;
    }
}

impl Procs for FakeProcs {
    fn native_running(&self, name: &str) -> bool {
        let s = self.inner.lock().unwrap();
        s.alive.iter().any(|pid| s.comms.get(pid).is_some_and(|comm| comm.eq_ignore_ascii_case(name)))
    }
    fn steam_client_running(&self) -> bool {
        let s = self.inner.lock().unwrap();
        cfg!(windows) && s.alive.iter().any(|pid| s.comms.get(pid).is_some_and(|name| name.eq_ignore_ascii_case("steam.exe")))
    }
    fn steam_kind_running(&self, kind: SteamKind) -> bool {
        self.inner.lock().unwrap().steams.contains(&kind)
    }
    fn is_alive(&self, pid: u32) -> bool {
        self.inner.lock().unwrap().alive.contains(&pid)
    }
    fn comm(&self, pid: u32) -> Option<String> {
        self.inner.lock().unwrap().comms.get(&pid).cloned()
    }
    fn children(&self, pid: u32) -> Vec<u32> {
        let s = self.inner.lock().unwrap();
        let mut v: Vec<u32> = s.parents.iter().filter(|(c, p)| **p == pid && s.alive.contains(c)).map(|(c, _)| *c).collect();
        v.sort_unstable();
        v
    }
    fn parents(&self) -> HashMap<u32, u32> {
        let mut s = self.inner.lock().unwrap();
        s.scans += 1;
        s.parents.iter().filter(|(c, _)| s.alive.contains(c)).map(|(c, p)| (*c, *p)).collect()
    }
    fn signal(&self, pid: u32, sig: Sig) {
        self.inner.lock().unwrap().signals.push((pid, sig));
    }
    fn start_ticks(&self, pid: u32) -> Option<u64> {
        let s = self.inner.lock().unwrap();
        s.alive.contains(&pid).then(|| s.ticks.get(&pid).copied().unwrap_or(0))
    }
    fn group_alive(&self, pgid: u32) -> bool {
        let s = self.inner.lock().unwrap();
        s.alive.iter().any(|p| s.groups.get(p).copied().unwrap_or(*p) == pgid)
    }
    fn group_pids(&self, pgid: u32) -> Vec<u32> {
        let s = self.inner.lock().unwrap();
        s.alive.iter().copied().filter(|p| s.groups.get(p).copied().unwrap_or(*p) == pgid).collect()
    }
    fn program_path(&self, pid: u32) -> Option<String> {
        self.inner.lock().unwrap().paths.get(&pid).cloned()
    }
    fn session_pids(&self, name: &str, mark: &str) -> Vec<u32> {
        let s = self.inner.lock().unwrap();
        let marked = s.env.iter().filter(|((pid, var), value)| var == name && *value == mark && s.alive.contains(pid));
        marked.map(|((pid, _), _)| *pid).collect()
    }
    fn signal_group(&self, pgid: u32, sig: Sig) {
        self.inner.lock().unwrap().group_signals.push((pgid, sig));
    }
    fn pgid(&self, pid: u32) -> Option<u32> {
        let s = self.inner.lock().unwrap();
        s.alive.contains(&pid).then(|| s.groups.get(&pid).copied().unwrap_or(pid))
    }
    fn steam_app(&self, pid: u32) -> Option<String> {
        self.inner.lock().unwrap().steam_apps.get(&pid).cloned()
    }
    fn flatpak_steam_app(&self, pid: u32) -> Option<String> {
        self.inner.lock().unwrap().flatpak_apps.get(&pid).cloned()
    }
    fn boot_id(&self) -> Option<String> {
        Some(self.inner.lock().unwrap().boot.clone().unwrap_or_else(|| "fake-boot".into()))
    }

    fn game_pids(&self, _prefix: Option<&str>, folder: Option<&str>) -> Vec<u32> {
        let mut s = self.inner.lock().unwrap();
        s.scans += 1;
        let within = |runs_from: &str| folder.is_some_and(|f| std::path::Path::new(runs_from).starts_with(f));
        let found = s.game.iter().filter(|(pid, runs_from)| s.alive.contains(pid) && runs_from.as_deref().is_none_or(within));
        found.map(|(pid, _)| *pid).collect()
    }

    fn chosen_pids(&self, target: &std::path::Path) -> Vec<u32> {
        let s = self.inner.lock().unwrap();
        s.alive.iter().copied().filter(|pid| s.paths.get(pid).is_some_and(|p| std::path::Path::new(p).starts_with(target))).collect()
    }

    fn steam_running_app(&self) -> Option<u32> {
        self.inner.lock().unwrap().running_app
    }

    fn package_pids(&self, family: &str) -> Vec<u32> {
        let s = self.inner.lock().unwrap();
        s.packages.get(family).into_iter().flatten().copied().filter(|p| s.alive.contains(p)).collect()
    }

    fn user_ns(&self, pid: u32) -> Option<String> {
        Some(self.inner.lock().unwrap().user_ns.get(&pid).cloned().unwrap_or_else(|| "host".into()))
    }

    fn prefix_programs(&self, _prefix: &str, _folder: Option<&str>) -> Vec<WinProgram> {
        let s = self.inner.lock().unwrap();
        s.programs.iter().filter(|p| s.alive.contains(&p.pid)).cloned().collect()
    }

    fn env_var(&self, pid: u32, name: &str) -> Option<String> {
        self.inner.lock().unwrap().env.get(&(pid, name.to_string())).cloned()
    }

    fn sandboxed_steam_pids(&self) -> HashMap<u32, u32> {
        let s = self.inner.lock().unwrap();
        s.steam_sandbox.iter().filter(|(_, pid)| s.alive.contains(pid)).map(|(a, b)| (*a, *b)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tree_signalling_goes_leaves_first() {
        let p = FakeProcs::new();
        p.start(100, "sh", None);
        p.start(101, "wine", Some(100));
        p.start(102, "game", Some(101));
        signal_tree(&p, 100, Sig::Term);
        let order: Vec<u32> = p.signals().iter().map(|(pid, _)| *pid).collect();
        assert_eq!(order, vec![102, 101, 100]);
    }

    #[test]
    fn stop_patterns_name_programs_not_substrings() {
        for (name, pattern) in [
            ("pcsx2-qt", "pcsx2"),
            ("Game.exe", "game.exe"),
            ("Calluna.exe", "Calluna"),
            ("PPSSPPSDL", "PPSSPP"),
            ("retroarch", "RetroArch"),
            ("pcsx2-v2.8.2.AppImage", "pcsx2"),
        ] {
            assert!(program_matches(name, pattern), "{name} / {pattern}");
        }
        for (name, pattern) in [("gamescope", "game"), ("runuser", "run"), ("steam", "steamwebhelper"), ("x", "")] {
            assert!(!program_matches(name, pattern), "{name} / {pattern}");
        }
    }
}
