//! [`Procs`] from `/proc`.

use std::collections::HashMap;

use heronite_data::steam_roots::{self, SteamKind};

use super::{program_matches, same_prefix, Procs, Sig, WinProgram, WINE_SERVICES};

fn under(path: &std::path::Path, folder: &str) -> bool {
    let folder = folder.trim_end_matches('/');
    !folder.is_empty() && path.starts_with(folder)
}

/// The name of the Windows program `argv0` is, if it is one. Windows takes both separators, and Wine
/// keeps the ones a launcher used.
fn windows_file_name(argv0: &str) -> Option<String> {
    let b = argv0.as_bytes();
    if b.len() < 3 || !b[0].is_ascii_alphabetic() || b[1] != b':' || !matches!(b[2], b'\\' | b'/') {
        return None;
    }
    argv0.rsplit(['\\', '/']).next().filter(|n| !n.is_empty()).map(str::to_lowercase)
}

/// Whether `argv0` runs scripts: an editor with one open does not.
pub(crate) fn is_interpreter(argv0: &str) -> bool {
    let name = argv0.rsplit('/').next().unwrap_or_default().trim_start_matches('-');
    let name = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    ["sh", "bash", "dash", "zsh", "ksh", "fish", "python", "perl", "ruby", "lua", "node", "java", "mono"].contains(&name)
}

/// Whether `argv0`, the path of a Windows program, can be `path`: whichever folder its drive is.
fn is_windows_path_of(argv0: &str, path: &std::path::Path) -> bool {
    if windows_file_name(argv0).is_none() {
        return false;
    }
    let below_drive = argv0[2..].replace('\\', "/").to_lowercase();
    path.to_string_lossy().to_lowercase().ends_with(&below_drive)
}

/// What Wine, umu and the containers run beside a game, and Heronite's own wrappers.
const BESIDE_A_GAME: &[&str] = &[
    "wineserver",
    "wine",
    "wine64",
    "wine-preloader",
    "wine64-preloader",
    "reaper",
    "gamescope",
    "gamescopereaper",
    "mangoapp",
    "heronite",
];

/// Whether the Linux program at `exe` may be a game: not one of the system's, nor of
/// [`BESIDE_A_GAME`].
fn may_be_a_game(exe: &std::path::Path) -> bool {
    const SYSTEM: &[&str] = &["/usr", "/bin", "/sbin", "/lib", "/lib64", "/nix/store", "/snap", "/app"];
    let name = exe.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    !SYSTEM.iter().any(|dir| exe.starts_with(dir))
        && !BESIDE_A_GAME.contains(&name.as_str())
        && !["pv-", "srt-", "pressure-vessel"].iter().any(|p| name.starts_with(p))
}

fn program_names(comm: &str, cmdline: &[u8]) -> Vec<String> {
    let mut names = vec![comm.trim().to_string()];
    for word in cmdline.split(|b| *b == 0).filter(|w| !w.is_empty()).take(2) {
        let word = String::from_utf8_lossy(word);
        if let Some(name) = word.rsplit(['/', '\\']).next().filter(|n| !n.is_empty()) {
            names.push(name.to_string());
        }
    }
    names
}

fn parse_start_ticks(stat: &str) -> Option<u64> {
    let end = stat.rfind(')')?;
    // Field 22 of stat; the fields after the comm start at field 3.
    stat[end + 1..].split_whitespace().nth(19)?.parse().ok()
}

fn clock_ticks_per_second() -> u64 {
    // SAFETY: sysconf has no preconditions.
    let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    if hz > 0 {
        hz as u64
    } else {
        100
    }
}

/// Now, in the clock `/proc/<pid>/stat` measures start times with (ticks since boot), minus a
/// second of slack.
pub fn boot_ticks_now() -> u64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: clock_gettime writes into the timespec we own.
    if unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut ts) } != 0 {
        return 0;
    }
    let hz = clock_ticks_per_second();
    (ts.tv_sec as u64).saturating_sub(1) * hz + ts.tv_nsec as u64 * hz / 1_000_000_000
}

/// How long ago a process with this [`Procs::start_ticks`] started.
pub fn ticks_age(ticks: u64) -> std::time::Duration {
    let hz = clock_ticks_per_second();
    std::time::Duration::from_millis((boot_ticks_now() + hz).saturating_sub(ticks) * 1000 / hz)
}

/// The [`Procs::start_ticks`] of a process that started `ago`.
pub fn ticks_ago(ago: std::time::Duration) -> u64 {
    boot_ticks_now().saturating_sub(ago.as_millis() as u64 * clock_ticks_per_second() / 1000)
}

/// Our processes started at or after `since` (see [`boot_ticks_now`]) whose program
/// [`program_matches`] `pattern`.
pub fn processes_matching(pattern: &str, since: u64) -> Vec<u32> {
    let Ok(rd) = std::fs::read_dir("/proc") else { return Vec::new() };
    let me = std::process::id();
    let mut out = Vec::new();
    for e in rd.flatten() {
        let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
        if pid <= 1 || pid == me {
            continue;
        }
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else { continue };
        if parse_start_ticks(&stat).is_none_or(|t| t < since) {
            continue;
        }
        let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
        let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
        if program_names(&comm, &cmdline).iter().any(|n| program_matches(n, pattern)) {
            out.push(pid);
        }
    }
    out
}

/// `/proc` on Linux.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemProcs;

fn parse_stat(stat: &str) -> Option<(char, u32)> {
    // "pid (comm with spaces) S ppid ..."; comm may contain ')'.
    let end = stat.rfind(')')?;
    let mut it = stat[end + 1..].split_whitespace();
    let state = it.next()?.chars().next()?;
    let ppid = it.next()?.parse().ok()?;
    Some((state, ppid))
}

fn parse_pgid(stat: &str) -> Option<u32> {
    let end = stat.rfind(')')?;
    stat[end + 1..].split_whitespace().nth(2)?.parse().ok()
}

fn reaper_app(cmdline: &[u8]) -> Option<String> {
    let mut args = cmdline.split(|b| *b == 0);
    if args.next()?.rsplit(|b| *b == b'/').next() != Some(b"reaper".as_slice()) {
        return None;
    }
    // Before `--`: the game's own command follows it.
    let ours: Vec<&[u8]> = args.take_while(|a| *a != b"--").collect();
    if !ours.contains(&b"SteamLaunch".as_slice()) {
        return None;
    }
    let id = ours.iter().find_map(|a| a.strip_prefix(b"AppId="))?;
    (!id.is_empty() && id.iter().all(u8::is_ascii_digit)).then(|| String::from_utf8_lossy(id).into_owned())
}

impl Procs for SystemProcs {
    fn steam_client_running(&self) -> bool {
        // In Steam Deck game mode Steam is the session; elsewhere look for a
        // live native, Flatpak, or Snap Steam client in `/proc`.
        std::env::var("XDG_CURRENT_DESKTOP").as_deref() == Ok("gamescope")
            || crate::steam_launcher::has_running_steam(&crate::steam_launcher::steam_processes())
    }

    fn steam_kind_running(&self, kind: SteamKind) -> bool {
        crate::steam_launcher::has_running_kind(&crate::steam_launcher::steam_processes(), kind)
    }

    fn is_alive(&self, pid: u32) -> bool {
        if pid <= 1 {
            return false;
        }
        match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            Ok(stat) => parse_stat(&stat).map(|(s, _)| s != 'Z' && s != 'X').unwrap_or(false),
            Err(_) => false,
        }
    }

    fn comm(&self, pid: u32) -> Option<String> {
        std::fs::read_to_string(format!("/proc/{pid}/comm")).ok().map(|s| s.trim().to_string())
    }

    fn children(&self, pid: u32) -> Vec<u32> {
        let Ok(rd) = std::fs::read_dir("/proc") else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for e in rd.flatten() {
            let Some(child) = e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else {
                continue;
            };
            if let Ok(stat) = std::fs::read_to_string(format!("/proc/{child}/stat")) {
                if parse_stat(&stat).map(|(_, ppid)| ppid == pid).unwrap_or(false) {
                    out.push(child);
                }
            }
        }
        out
    }

    fn parents(&self) -> HashMap<u32, u32> {
        let Ok(rd) = std::fs::read_dir("/proc") else {
            return HashMap::new();
        };
        rd.flatten()
            .filter_map(|e| {
                let pid = e.file_name().to_str()?.parse::<u32>().ok()?;
                let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
                parse_stat(&stat).map(|(_, ppid)| (pid, ppid))
            })
            .collect()
    }

    fn signal(&self, pid: u32, sig: Sig) {
        if pid <= 1 {
            return;
        }
        let s = match sig {
            Sig::Term => libc::SIGTERM,
            Sig::Kill => libc::SIGKILL,
        };
        // SAFETY: plain kill(2) on a pid we were asked to signal.
        unsafe {
            libc::kill(pid as libc::pid_t, s);
        }
    }

    fn start_ticks(&self, pid: u32) -> Option<u64> {
        if pid <= 1 {
            return None;
        }
        parse_start_ticks(&std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)
    }

    fn group_alive(&self, pgid: u32) -> bool {
        if pgid <= 1 {
            return false;
        }
        // SAFETY: signal 0 only checks that the group exists.
        let r = unsafe { libc::kill(-(pgid as libc::pid_t), 0) };
        r == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }

    fn group_pids(&self, pgid: u32) -> Vec<u32> {
        let Ok(rd) = std::fs::read_dir("/proc") else { return Vec::new() };
        let of_group = |pid: &u32| self.pgid(*pid) == Some(pgid) && self.is_alive(*pid);
        rd.flatten().filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok()).filter(of_group).collect()
    }

    fn program_path(&self, pid: u32) -> Option<String> {
        let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
        let argv0 = String::from_utf8_lossy(cmdline.split(|b| *b == 0).next().unwrap_or_default()).into_owned();
        if windows_file_name(&argv0).is_some() {
            return Some(argv0);
        }
        std::fs::read_link(format!("/proc/{pid}/exe")).ok().map(|p| p.to_string_lossy().into_owned())
    }

    fn session_pids(&self, name: &str, mark: &str) -> Vec<u32> {
        let me = std::process::id();
        let Ok(rd) = std::fs::read_dir("/proc") else { return Vec::new() };
        let pids = rd.flatten().filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok());
        pids.filter(|pid| *pid != me && self.env_var(*pid, name).as_deref() == Some(mark) && self.is_alive(*pid))
            .filter(|pid| {
                self.program_path(*pid).is_some_and(|path| match windows_file_name(&path) {
                    Some(name) => !WINE_SERVICES.contains(&name.as_str()),
                    None => may_be_a_game(std::path::Path::new(&path)),
                })
            })
            .collect()
    }

    fn signal_group(&self, pgid: u32, sig: Sig) {
        if pgid <= 1 {
            return;
        }
        let s = match sig {
            Sig::Term => libc::SIGTERM,
            Sig::Kill => libc::SIGKILL,
        };
        // SAFETY: kill(2) on a process group we were asked to signal.
        unsafe {
            libc::kill(-(pgid as libc::pid_t), s);
        }
    }

    fn pgid(&self, pid: u32) -> Option<u32> {
        if pid <= 1 {
            return None;
        }
        parse_pgid(&std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)
    }

    fn steam_app(&self, pid: u32) -> Option<String> {
        if self.comm(pid).as_deref() != Some("reaper") {
            return None;
        }
        reaper_app(&std::fs::read(format!("/proc/{pid}/cmdline")).ok()?)
    }

    fn flatpak_steam_app(&self, pid: u32) -> Option<String> {
        let cgroup = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?;
        if steam_roots::kind_of_cgroup(&cgroup) != steam_roots::SteamKind::Flatpak {
            return None;
        }
        self.env_var(pid, "SteamAppId")
    }

    fn boot_id(&self) -> Option<String> {
        std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
    }

    fn game_pids(&self, prefix: Option<&str>, folder: Option<&str>) -> Vec<u32> {
        if prefix.is_none() && folder.is_none() {
            return Vec::new();
        }
        let me = std::process::id();
        let Ok(rd) = std::fs::read_dir("/proc") else { return Vec::new() };
        let mut out = Vec::new();
        for e in rd.flatten() {
            let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
            if pid == me || !self.is_alive(pid) {
                continue;
            }
            let link = |what: &str| std::fs::read_link(format!("/proc/{pid}/{what}")).ok();
            if let Some(folder) = folder {
                if link("exe").is_some_and(|exe| under(&exe, folder)) {
                    out.push(pid);
                    continue;
                }
            }
            let Ok(cmdline) = std::fs::read(format!("/proc/{pid}/cmdline")) else { continue };
            let argv0 = String::from_utf8_lossy(cmdline.split(|b| *b == 0).next().unwrap_or_default()).into_owned();
            let Some(name) = windows_file_name(&argv0) else { continue };
            if WINE_SERVICES.contains(&name.as_str()) {
                continue;
            }
            let from_folder = folder.is_some_and(|f| link("cwd").is_some_and(|cwd| under(&cwd, f)));
            if from_folder || prefix.is_some_and(|prefix| in_wine_prefix(pid, prefix)) {
                out.push(pid);
            }
        }
        out
    }

    fn chosen_pids(&self, target: &std::path::Path) -> Vec<u32> {
        if target.is_dir() {
            return self.game_pids(None, Some(&target.to_string_lossy()));
        }
        let real = std::fs::canonicalize(target).unwrap_or_else(|_| target.to_path_buf());
        let me = std::process::id();
        let Ok(rd) = std::fs::read_dir("/proc") else { return Vec::new() };
        let is_it = |pid: &u32| {
            if std::fs::read_link(format!("/proc/{pid}/exe")).is_ok_and(|exe| exe == real) {
                return true;
            }
            let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
            let mut words = cmdline.split(|b| *b == 0).map(String::from_utf8_lossy);
            let is_target = |word: &str| [target, &real].contains(&std::path::Path::new(word));
            let Some(program) = words.next() else { return false };
            // Its own name (a Windows program), or the script an interpreter runs.
            is_target(&program)
                || is_windows_path_of(&program, target)
                || is_windows_path_of(&program, &real)
                || (is_interpreter(&program) && words.find(|w| !w.starts_with('-')).is_some_and(|script| is_target(&script)))
        };
        let pids = rd.flatten().filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok());
        pids.filter(|pid| *pid != me && is_it(pid) && self.is_alive(*pid)).collect()
    }

    fn user_ns(&self, pid: u32) -> Option<String> {
        std::fs::read_link(format!("/proc/{pid}/ns/user")).ok().map(|l| l.to_string_lossy().into_owned())
    }

    fn prefix_programs(&self, prefix: &str, folder: Option<&str>) -> Vec<WinProgram> {
        let me = std::process::id();
        let Ok(rd) = std::fs::read_dir("/proc") else { return Vec::new() };
        let mut out = Vec::new();
        for e in rd.flatten() {
            let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
            if pid == me {
                continue;
            }
            let Ok(cmdline) = std::fs::read(format!("/proc/{pid}/cmdline")) else { continue };
            let argv0 = String::from_utf8_lossy(cmdline.split(|b| *b == 0).next().unwrap_or_default()).into_owned();
            let Some(name) = windows_file_name(&argv0).filter(|n| !WINE_SERVICES.contains(&n.as_str())) else { continue };
            let from_folder = folder.is_some_and(|f| std::fs::read_link(format!("/proc/{pid}/cwd")).is_ok_and(|cwd| under(&cwd, f)));
            if (from_folder || in_wine_prefix(pid, prefix)) && self.is_alive(pid) {
                out.push(WinProgram { pid, name, path: argv0, from_folder });
            }
        }
        out
    }

    fn native_running(&self, name: &str) -> bool {
        // Not `comm`: it keeps 15 characters, and is a wrapped program's own.
        let called = |path: &std::path::Path| path.file_name().is_some_and(|n| crate::epic_launcher::is_named(&n.to_string_lossy(), name));
        let Ok(rd) = std::fs::read_dir("/proc") else { return false };
        rd.flatten().filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok()).any(|pid| {
            let started = || {
                let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
                let argv0 = String::from_utf8_lossy(cmdline.split(|b| *b == 0).next()?).into_owned();
                Some(called(std::path::Path::new(&argv0)))
            };
            let file = || std::fs::read_link(format!("/proc/{pid}/exe")).is_ok_and(|exe| called(&exe));
            (started() == Some(true) || file()) && self.is_alive(pid)
        })
    }

    fn env_var(&self, pid: u32, name: &str) -> Option<String> {
        let env = std::fs::read(format!("/proc/{pid}/environ")).ok()?;
        let value = env.split(|b| *b == 0).find_map(|kv| kv.strip_prefix(name.as_bytes())?.strip_prefix(b"="))?;
        Some(String::from_utf8_lossy(value).into_owned())
    }

    fn sandboxed_steam_pids(&self) -> HashMap<u32, u32> {
        flatpak_steam_client().map(namespace_pids).unwrap_or_default()
    }
}

/// The pids of a process in each pid namespace it is in, ours first and its own last (the `NSpid`
/// line of `/proc/<pid>/status`).
fn parse_ns_pids(status: &str) -> Vec<u32> {
    let Some(line) = status.lines().find_map(|l| l.strip_prefix("NSpid:")) else { return Vec::new() };
    line.split_whitespace().map_while(|n| n.parse().ok()).collect()
}

fn pid_namespace(pid: u32) -> Option<std::path::PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/ns/pid")).ok()
}

/// This user's Flatpak Steam client process (`steam` in the Flatpak's cgroup).
fn flatpak_steam_client() -> Option<u32> {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: geteuid has no preconditions and cannot fail.
    let me = unsafe { libc::geteuid() };
    let rd = std::fs::read_dir("/proc").ok()?;
    rd.flatten().filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok()).find(|pid| {
        std::fs::metadata(format!("/proc/{pid}")).is_ok_and(|m| m.uid() == me)
            && std::fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|c| c.trim() == "steam")
            && std::fs::read_to_string(format!("/proc/{pid}/cgroup")).is_ok_and(|c| steam_roots::kind_of_cgroup(&c) == SteamKind::Flatpak)
    })
}

/// Every process in the pid namespace of `member`, by its pid there, mapped to its pid here. Empty
/// when `member` is in ours, or gone.
fn namespace_pids(member: u32) -> HashMap<u32, u32> {
    let mut out = HashMap::new();
    let Some(theirs) = pid_namespace(member) else { return out };
    if pid_namespace(std::process::id()).as_ref() == Some(&theirs) {
        return out;
    }
    let Ok(rd) = std::fs::read_dir("/proc") else { return out };
    for e in rd.flatten() {
        let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
        let Ok(status) = std::fs::read_to_string(format!("/proc/{pid}/status")) else { continue };
        let ids = parse_ns_pids(&status);
        if let [_, .., inside] = ids[..] {
            if pid_namespace(pid).as_ref() == Some(&theirs) {
                out.insert(inside, pid);
            }
        }
    }
    out
}

fn in_wine_prefix(pid: u32, prefix: &str) -> bool {
    std::fs::read(format!("/proc/{pid}/environ")).is_ok_and(|env| {
        env.split(|b| *b == 0).filter_map(|kv| kv.strip_prefix(b"WINEPREFIX=")).any(|v| same_prefix(&String::from_utf8_lossy(v), prefix))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_processes_are_matched_to_their_prefix() {
        assert_eq!(windows_file_name("C:\\windows\\system32\\services.exe").as_deref(), Some("services.exe"));
        assert_eq!(windows_file_name("Z:\\games\\My Game\\Game.EXE").as_deref(), Some("game.exe"));
        assert_eq!(windows_file_name("Z:/games/My Game/Game.exe").as_deref(), Some("game.exe"));
        assert_eq!(windows_file_name("Z:/games\\My Game/Game.exe").as_deref(), Some("game.exe"));
        assert_eq!(windows_file_name("/usr/bin/wineserver"), None);
        assert_eq!(windows_file_name("C:"), None);
        assert_eq!(windows_file_name("C:/"), None);
        assert!(same_prefix("/p/game/pfx/", "/p/game") && same_prefix("/p/game", "/p/game/"));
        assert!(!same_prefix("/p/game2", "/p/game") && !same_prefix("/p/game/other", "/p/game") && !same_prefix("/x", ""));
    }

    #[test]
    fn reads_the_pids_of_each_namespace() {
        let status = "Name:\tsteam\nPid:\t81234\nNSpid:\t81234\t57\nNSpgid:\t81200\t3\n";
        assert_eq!(parse_ns_pids(status), vec![81234, 57]);
        assert_eq!(parse_ns_pids("Name:\tbash\nNSpid:\t4242\n"), vec![4242]);
        assert_eq!(parse_ns_pids("Name:\told kernel\n"), Vec::<u32>::new());
    }

    /// A real pid namespace (`unshare`, when this system lets a user make one): its processes are
    /// found by the pids they have in it.
    #[test]
    fn processes_of_another_pid_namespace_are_found_by_their_pid_there() {
        let spawned = std::process::Command::new("unshare")
            .args(["--user", "--map-root-user", "--pid", "--fork", "--mount-proc", "sh", "-c", "sleep 30 & wait"])
            .spawn();
        let Ok(mut unshare) = spawned else { return };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let inside = loop {
            let shell = SystemProcs.children(unshare.id()).first().copied();
            if let Some(shell) = shell {
                if let Some(sleep) = SystemProcs.children(shell).first().copied() {
                    break Some((shell, sleep));
                }
            }
            if std::time::Instant::now() >= deadline || unshare.try_wait().ok().flatten().is_some() {
                break None;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        let found = inside.map(|(shell, _)| namespace_pids(shell));
        // The namespace ends with its first process.
        match inside {
            Some((shell, _)) => SystemProcs.signal(shell, Sig::Kill),
            None => {
                let _ = unshare.kill();
            }
        }
        let _ = unshare.wait();
        let (Some((shell, sleep)), Some(found)) = (inside, found) else { return };
        assert_eq!(found, HashMap::from([(1, shell), (2, sleep)]));
        assert!(namespace_pids(std::process::id()).is_empty(), "our own namespace needs no lookup");
    }

    #[test]
    fn programs_that_run_beside_a_game_are_not_it() {
        for exe in ["/usr/lib/firefox/firefox", "/home/u/proton/files/bin/wineserver", "/home/u/umu/pv-adverb", "/usr/bin/bash"] {
            assert!(!may_be_a_game(std::path::Path::new(exe)), "{exe}");
        }
        for exe in ["/home/u/Games/Celeste/Celeste.bin.x86_64", "/mnt/games/hookshot/bin/hookshot", "/opt/celeste/game"] {
            assert!(may_be_a_game(std::path::Path::new(exe)), "{exe}");
        }
    }

    #[test]
    fn parses_stat_with_odd_comm() {
        assert_eq!(parse_stat("42 (my (weird) app) S 7 42 42 0"), Some(('S', 7)));
        assert_eq!(parse_stat("42 (x) Z 1 0"), Some(('Z', 1)));
    }

    #[test]
    fn processes_started_before_the_game_are_never_matched() {
        let me = std::fs::read_to_string("/proc/self/stat").unwrap();
        assert!(parse_start_ticks(&me).is_some_and(|t| t <= boot_ticks_now() + clock_ticks_per_second()));
        assert_eq!(parse_start_ticks("42 (a b) S 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 777 9"), Some(777));
        let mut child = std::process::Command::new("sleep").arg("5").spawn().unwrap();
        assert!(processes_matching("sleep", boot_ticks_now() + 10 * clock_ticks_per_second()).is_empty());
        assert!(processes_matching("sleep", 0).contains(&child.id()));
        let _ = child.kill();
        let _ = child.wait();
    }
}
