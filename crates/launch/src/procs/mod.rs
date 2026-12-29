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
    /// Platform client detection beyond PID files (registry/process on Windows, gamescope on Linux).
    fn steam_client_running(&self) -> bool {
        false
    }
    fn steam_kind_running(&self, kind: SteamKind) -> bool {
        let _ = kind;
        self.steam_client_running()
    }
    /// Steam's reported running app (Windows; single slot, may lag after a crash).
    fn steam_running_app(&self) -> Option<u32> {
        None
    }
    /// Alive and not a zombie.
    fn is_alive(&self, pid: u32) -> bool;
    fn comm(&self, pid: u32) -> Option<String>;
    fn children(&self, pid: u32) -> Vec<u32>;
    /// Full child->parent map in a single `/proc` pass.
    fn parents(&self) -> HashMap<u32, u32>;
    fn signal(&self, pid: u32, sig: Sig);
    /// Process start time in clock ticks since boot (see [`boot_ticks_now`]).
    fn start_ticks(&self, pid: u32) -> Option<u64>;
    fn group_alive(&self, pgid: u32) -> bool;
    fn group_pids(&self, pgid: u32) -> Vec<u32>;
    /// Full executable path (including Windows paths under Wine).
    fn program_path(&self, pid: u32) -> Option<String>;
    fn session_pids(&self, name: &str, mark: &str) -> Vec<u32> {
        let _ = (name, mark);
        Vec::new()
    }
    fn signal_group(&self, pgid: u32, sig: Sig);
    fn pgid(&self, pid: u32) -> Option<u32> {
        let _ = pid;
        None
    }
    fn started_here(&self, pid: u32) -> bool {
        let _ = pid;
        false
    }
    /// Steam app ID when `pid` is Steam's `reaper` wrapper (Linux).
    fn steam_app(&self, pid: u32) -> Option<String> {
        let _ = pid;
        None
    }
    /// Steam app ID for a Flatpak-portal-launched game (runs outside Steam's `reaper` tree).
    fn flatpak_steam_app(&self, pid: u32) -> Option<String> {
        let _ = pid;
        None
    }
    /// Current boot identifier; PIDs and start ticks are invalid across reboots.
    fn boot_id(&self) -> Option<String>;
    fn game_pids(&self, prefix: Option<&str>, folder: Option<&str>) -> Vec<u32>;
    fn chosen_pids(&self, target: &std::path::Path) -> Vec<u32>;
    fn package_pids(&self, family: &str) -> Vec<u32> {
        let _ = family;
        Vec::new()
    }
    fn user_ns(&self, pid: u32) -> Option<String>;
    fn prefix_programs(&self, prefix: &str, folder: Option<&str>) -> Vec<WinProgram>;
    fn env_var(&self, pid: u32, name: &str) -> Option<String> {
        let _ = (pid, name);
        None
    }
    /// Flatpak Steam sandbox PID -> host PID map (Linux).
    fn sandboxed_steam_pids(&self) -> HashMap<u32, u32> {
        HashMap::new()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WinProgram {
    pub pid: u32,
    /// Lowercase executable file name (`game.exe`).
    pub name: String,
    pub path: String,
    pub from_folder: bool,
}

/// Maps Wine `C:` (prefix `pfx/drive_c` or `drive_c`) and `Z:` (host root) paths to check containment in `folder`.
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

// Wine background services and Proton's `steam.exe` wrapper (not game processes).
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

// Proton stores the actual Wine prefix at `<prefix>/pfx`.
pub(crate) fn same_prefix(wineprefix: &str, prefix: &str) -> bool {
    let a = wineprefix.trim_end_matches('/');
    let b = prefix.trim_end_matches('/');
    !b.is_empty() && (a == b || a.strip_prefix(b).is_some_and(|rest| rest == "/pfx"))
}

/// Matches a process name against a stop pattern at word/separator/case boundaries (`pcsx2-qt`, `PPSSPPSDL`).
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

pub fn monotonic_ms() -> u64 {
    heronite_platform::process::monotonic_ms()
}

// Children before parents so leaves are signalled first.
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

pub fn signal_tree(procs: &dyn Procs, root: u32, sig: Sig) {
    signal_tree_but(procs, root, sig, &|_| false);
}

/// Signals `root` and its descendants, skipping subtrees matched by `left_open`.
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
    pub fn set_game_pids(&self, pids: &[u32]) {
        self.inner.lock().unwrap().game = pids.iter().map(|pid| (*pid, None)).collect();
    }
    pub fn add_game_pid_in(&self, folder: &str, pid: u32) {
        self.inner.lock().unwrap().game.push((pid, Some(folder.to_string())));
    }
    pub fn set_steam_running_app(&self, app: Option<u32>) {
        self.inner.lock().unwrap().running_app = app;
    }
    pub fn scans(&self) -> usize {
        self.inner.lock().unwrap().scans
    }
    pub fn set_program_path(&self, pid: u32, path: &str) {
        self.inner.lock().unwrap().paths.insert(pid, path.to_string());
    }
    pub fn set_group(&self, pid: u32, pgid: u32) {
        self.inner.lock().unwrap().groups.insert(pid, pgid);
    }
    pub fn set_start_ticks(&self, pid: u32, ticks: u64) {
        self.inner.lock().unwrap().ticks.insert(pid, ticks);
    }
    pub fn set_steam_app(&self, pid: u32, app_id: &str) {
        self.inner.lock().unwrap().steam_apps.insert(pid, app_id.to_string());
    }
    pub fn group_signals(&self) -> Vec<(u32, Sig)> {
        self.inner.lock().unwrap().group_signals.clone()
    }
    pub fn set_user_ns(&self, pid: u32, ns: &str) {
        self.inner.lock().unwrap().user_ns.insert(pid, ns.to_string());
    }
    pub fn set_prefix_programs(&self, programs: &[(u32, &str)]) {
        let programs = programs
            .iter()
            .map(|(pid, name)| WinProgram { pid: *pid, name: name.to_string(), path: format!("C:\\games\\{name}"), from_folder: true })
            .collect();
        self.set_win_programs(programs);
    }
    pub fn set_flatpak_steam_app(&self, pid: u32, app: &str) {
        self.inner.lock().unwrap().flatpak_apps.insert(pid, app.to_string());
    }
    pub fn set_env_var(&self, pid: u32, name: &str, value: &str) {
        self.inner.lock().unwrap().env.insert((pid, name.to_string()), value.to_string());
    }
    pub fn set_running_steams(&self, kinds: &[SteamKind]) {
        self.inner.lock().unwrap().steams = kinds.to_vec();
    }
    pub fn set_sandboxed_steam_pid(&self, sandbox_pid: u32, pid: u32) {
        self.inner.lock().unwrap().steam_sandbox.insert(sandbox_pid, pid);
    }
    pub fn set_win_programs(&self, programs: Vec<WinProgram>) {
        self.inner.lock().unwrap().programs = programs;
    }
}

impl Procs for FakeProcs {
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
