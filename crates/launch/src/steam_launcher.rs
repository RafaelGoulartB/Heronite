//! Which Steam client a `steam://` URI goes to when the desktop could not hand it over (see
//! `SystemSpawner::open_uri`).

use std::path::{Path, PathBuf};

use heronite_data::steam_roots::{self, SteamKind};

use crate::probe::Probe;
use crate::steam::{find_steam_binary, FLATPAK_STEAM_ID};

/// A kind of Steam client that runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunningSteam {
    /// Steam's own install, at this folder (`steam.sh` in it).
    Native(PathBuf),
    Flatpak,
    Snap,
}

/// What one of this user's running processes says about itself: its name (`/proc/<pid>/comm`), its
/// cgroup (`/proc/<pid>/cgroup`) and its program (`/proc/<pid>/exe`, when it can be read).
#[derive(Debug, Clone, Default)]
pub struct ProcessInfo {
    pub comm: String,
    pub cgroup: String,
    pub exe: Option<PathBuf>,
}

fn in_flatpak_steam(cgroup: &str) -> bool {
    steam_roots::kind_of_cgroup(cgroup) == SteamKind::Flatpak
}

fn in_snap_steam(cgroup: &str) -> bool {
    steam_roots::kind_of_cgroup(cgroup) == SteamKind::Snap
}

fn native_root(exe: &Path) -> Option<PathBuf> {
    if exe.file_name()? != "steam" {
        return None;
    }
    let dir = exe.parent()?;
    if !matches!(dir.file_name()?.to_str()?, "ubuntu12_32" | "ubuntu12_64" | "steamrt64") {
        return None;
    }
    let text = exe.to_string_lossy();
    if text.contains(&format!("/.var/app/{FLATPAK_STEAM_ID}/")) || text.starts_with("/snap/") || text.contains("/snap/steam/") {
        return None;
    }
    dir.parent().map(Path::to_path_buf)
}

/// Whether any process in `processes` is a live native, Flatpak, or Snap Steam client (unlike
/// [`running_steam`], stays true when more than one kind runs).
pub fn has_running_steam(processes: &[ProcessInfo]) -> bool {
    processes
        .iter()
        .filter(|p| p.comm == "steam")
        .any(|p| in_flatpak_steam(&p.cgroup) || in_snap_steam(&p.cgroup) || p.exe.as_deref().and_then(native_root).is_some())
}

/// Whether a Steam client installed as `kind` is among `processes`.
pub fn has_running_kind(processes: &[ProcessInfo], kind: SteamKind) -> bool {
    processes.iter().filter(|p| p.comm == "steam").any(|p| match steam_roots::kind_of_cgroup(&p.cgroup) {
        SteamKind::Native => kind == SteamKind::Native && p.exe.as_deref().and_then(native_root).is_some(),
        sandboxed => kind == sandboxed,
    })
}

/// The one kind of Steam client running among `processes`; `None` when none is seen, or more than
/// one (then nothing tells which got the URI wrong).
pub fn running_steam(processes: &[ProcessInfo]) -> Option<RunningSteam> {
    let clients: Vec<&ProcessInfo> = processes.iter().filter(|p| p.comm == "steam").collect();
    let flatpak = clients.iter().any(|p| in_flatpak_steam(&p.cgroup));
    let snap = clients.iter().any(|p| in_snap_steam(&p.cgroup));
    let mut native: Vec<PathBuf> = clients
        .iter()
        .filter(|p| !in_flatpak_steam(&p.cgroup) && !in_snap_steam(&p.cgroup))
        .filter_map(|p| p.exe.as_deref().and_then(native_root))
        .collect();
    native.sort();
    native.dedup();
    match (flatpak, snap, native.len()) {
        (true, false, 0) => Some(RunningSteam::Flatpak),
        (false, true, 0) => Some(RunningSteam::Snap),
        (false, false, 1) => native.pop().map(RunningSteam::Native),
        _ => None,
    }
}

/// The Steam folder of the one client running among `processes` ([`running_steam`]).
pub fn running_steam_root(processes: &[ProcessInfo], home: &Path) -> Option<PathBuf> {
    let first_install = |roots: &[PathBuf]| roots.iter().find(|r| steam_roots::is_valid_install_dir(r)).or(roots.first()).cloned();
    match running_steam(processes)? {
        RunningSteam::Native(root) => Some(root),
        RunningSteam::Flatpak => first_install(&[steam_roots::flatpak_steam_root(home), steam_roots::flatpak_steam_data_root(home)]),
        RunningSteam::Snap => first_install(&[steam_roots::snap_steam_root(home), home.join("snap/steam/common/.steam/steam")]),
    }
}

fn is_sandboxed_launcher(path: &str) -> bool {
    path.starts_with("/snap/") || path.ends_with(&format!("/{FLATPAK_STEAM_ID}")) || path == FLATPAK_STEAM_ID
}

/// The command (program and arguments, the URI goes last) that hands a URI to `steam`, when its
/// launcher is there and can be run.
pub fn launcher_for(steam: &RunningSteam, probe: &dyn Probe) -> Option<Vec<String>> {
    let home = probe.home();
    match steam {
        RunningSteam::Flatpak => {
            let exports = [
                format!("{}/.local/share/flatpak/exports/bin/{FLATPAK_STEAM_ID}", home.trim_end_matches('/')),
                format!("/var/lib/flatpak/exports/bin/{FLATPAK_STEAM_ID}"),
            ];
            probe
                .which(FLATPAK_STEAM_ID)
                .into_iter()
                .chain(exports)
                .find(|p| probe.is_executable(p))
                .map(|p| vec![p])
                .or_else(|| probe.which("flatpak").map(|f| vec![f, "run".into(), FLATPAK_STEAM_ID.into()]))
        }
        RunningSteam::Snap => ["/snap/bin/steam".to_string()]
            .into_iter()
            .chain(probe.which("steam").filter(|p| p.starts_with("/snap/")))
            .find(|p| probe.is_executable(p))
            .map(|p| vec![p]),
        RunningSteam::Native(root) => {
            // The system's launcher (the package's `steam`), else the
            // install's own `steam.sh`.
            let on_path = probe.which("steam").filter(|p| !is_sandboxed_launcher(p));
            let script = root.join("steam.sh").to_string_lossy().into_owned();
            on_path
                .into_iter()
                .chain(["/usr/bin/steam".to_string(), "/usr/games/steam".to_string(), script])
                .find(|p| probe.is_executable(p))
                .map(|p| vec![p])
        }
    }
}

/// What kind of Steam install `root` is (Flatpak, Snap, or native).
pub fn kind_of_root(root: &Path) -> RunningSteam {
    match steam_roots::kind_of_root(root) {
        SteamKind::Flatpak => RunningSteam::Flatpak,
        SteamKind::Snap => RunningSteam::Snap,
        SteamKind::Native | SteamKind::Windows => RunningSteam::Native(std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf())),
    }
}

fn host_launchers_for(steam: &RunningSteam, probe: &dyn Probe) -> Vec<Vec<String>> {
    match steam {
        RunningSteam::Flatpak => {
            let mut out = Vec::new();
            let user_export = format!("{}/.local/share/flatpak/exports/bin/{FLATPAK_STEAM_ID}", probe.home().trim_end_matches('/'));
            if probe.is_executable(&user_export) {
                out.push(vec![user_export]);
            }
            out.push(vec!["flatpak".into(), "run".into(), FLATPAK_STEAM_ID.into()]);
            out
        }
        RunningSteam::Snap => vec![vec!["/snap/bin/steam".into()]],
        RunningSteam::Native(root) => {
            let mut out = vec![vec!["steam".into()]];
            let script = root.join("steam.sh").to_string_lossy().into_owned();
            if probe.is_executable(&script) {
                out.push(vec![script]);
            }
            out
        }
    }
}

/// The commands that hand a URI to the Steam client of the install at `root` and to no other;
/// empty when that client has no launcher. A native install's own `steam.sh` does not count: its
/// folder may be what a removed Steam left behind.
pub fn install_commands(probe: &dyn Probe, root: &Path) -> Vec<Vec<String>> {
    install_commands_in(probe, root, heronite_platform::flatpak::active())
}

fn install_commands_in(probe: &dyn Probe, root: &Path, in_flatpak: bool) -> Vec<Vec<String>> {
    if cfg!(windows) {
        return Vec::new();
    }
    let steam = kind_of_root(root);
    let mut commands = if in_flatpak { host_launchers_for(&steam, probe) } else { launcher_for(&steam, probe).into_iter().collect() };
    commands.retain(|c| !c[0].ends_with("/steam.sh"));
    commands
}

fn push_unique(out: &mut Vec<Vec<String>>, cmd: Vec<String>) {
    let dup = if cfg!(windows) {
        out.iter().any(|existing| existing.len() == cmd.len() && existing.iter().zip(&cmd).all(|(a, b)| a.eq_ignore_ascii_case(b)))
    } else {
        out.contains(&cmd)
    };
    if !dup {
        out.push(cmd);
    }
}

/// The commands that hand a URI to the Steam client, to try in order: the running client's own
/// launcher when exactly one kind of Steam runs and its launcher is found, then
/// [`find_steam_binary`]'s (what is used when nothing is sure, or the first one cannot be started).
pub fn client_commands(probe: &dyn Probe, processes: &[ProcessInfo]) -> Vec<Vec<String>> {
    client_commands_for(probe, processes, None)
}

/// Like [`client_commands`], preferring the client of `preferred_root` when no running client
/// already identifies which install to use (such as a cold silent launch when more than one Steam
/// install exists on disk).
pub fn client_commands_for(probe: &dyn Probe, processes: &[ProcessInfo], preferred_root: Option<&Path>) -> Vec<Vec<String>> {
    client_commands_in(probe, processes, preferred_root, heronite_platform::flatpak::active())
}

fn client_commands_in(probe: &dyn Probe, processes: &[ProcessInfo], preferred_root: Option<&Path>, in_flatpak: bool) -> Vec<Vec<String>> {
    let mut out: Vec<Vec<String>> = Vec::new();
    if cfg!(windows) {
        if let Some(exe) = preferred_root.map(|root| root.join("steam.exe").to_string_lossy().into_owned()).filter(|e| probe.exists(e)) {
            push_unique(&mut out, vec![exe]);
        }
    } else {
        let mut add_kind = |steam: &RunningSteam| {
            if in_flatpak {
                for cmd in host_launchers_for(steam, probe) {
                    push_unique(&mut out, cmd);
                }
            } else if let Some(cmd) = launcher_for(steam, probe) {
                push_unique(&mut out, cmd);
            }
        };
        if let Some(steam) = running_steam(processes) {
            add_kind(&steam);
        }
        if let Some(root) = preferred_root {
            add_kind(&kind_of_root(root));
        }
    }
    if let Some(usual) = find_steam_binary(probe).map(|b| vec![b]) {
        push_unique(&mut out, usual);
    }
    if !cfg!(windows) && in_flatpak {
        push_unique(&mut out, vec!["steam".into()]);
        push_unique(&mut out, vec!["flatpak".into(), "run".into(), FLATPAK_STEAM_ID.into()]);
    }
    out
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn without_deleted(exe: PathBuf) -> PathBuf {
    match exe.to_str().and_then(|s| s.strip_suffix(" (deleted)")) {
        Some(s) => PathBuf::from(s),
        None => exe,
    }
}

/// This user's processes named `steam`, read from `/proc` (another user's Steam on the same
/// computer is not this user's).
#[cfg(target_os = "linux")]
pub fn steam_processes() -> Vec<ProcessInfo> {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: geteuid has no preconditions and cannot fail.
    let me = unsafe { libc::geteuid() };
    let Ok(rd) = std::fs::read_dir("/proc") else { return Vec::new() };
    let mut out = Vec::new();
    for e in rd.flatten() {
        let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
        let dir = format!("/proc/{pid}");
        if !std::fs::metadata(&dir).is_ok_and(|m| m.uid() == me) {
            continue;
        }
        let comm = std::fs::read_to_string(format!("{dir}/comm")).unwrap_or_default().trim().to_string();
        if comm != "steam" {
            continue;
        }
        let cgroup = std::fs::read_to_string(format!("{dir}/cgroup")).unwrap_or_default();
        let exe = std::fs::read_link(format!("{dir}/exe")).ok().map(without_deleted);
        out.push(ProcessInfo { comm, cgroup, exe });
    }
    out
}

/// Nothing tells elsewhere than Linux.
#[cfg(not(target_os = "linux"))]
pub fn steam_processes() -> Vec<ProcessInfo> {
    Vec::new()
}

// Detection is for Linux; Windows finds Steam by its folders, not `$PATH`.
#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::probe::FakeProbe;

    fn proc_in(cgroup: &str) -> ProcessInfo {
        ProcessInfo { comm: "steam".into(), cgroup: cgroup.into(), exe: None }
    }

    fn native(exe: &str) -> ProcessInfo {
        ProcessInfo {
            comm: "steam".into(),
            cgroup: "0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-gnome-steam-4242.scope\n".into(),
            exe: Some(exe.into()),
        }
    }

    const FLATPAK_CG: &str =
        "0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-flatpak-com.valvesoftware.Steam-123456.scope\n";
    const SNAP_CG: &str =
        "0::/user.slice/user-1000.slice/user@1000.service/app.slice/snap.steam.steam-0f3c8e5a-1b2c-4d5e-8f90-123456789abc.scope\n";

    #[test]
    fn the_running_kind_is_told_only_when_it_is_one() {
        assert_eq!(running_steam(&[proc_in(FLATPAK_CG), proc_in(FLATPAK_CG)]), Some(RunningSteam::Flatpak));
        assert_eq!(running_steam(&[proc_in(SNAP_CG)]), Some(RunningSteam::Snap));
        assert_eq!(
            running_steam(&[
                native("/home/u/.local/share/Steam/ubuntu12_32/steam"),
                native("/home/u/.local/share/Steam/ubuntu12_32/steam")
            ]),
            Some(RunningSteam::Native("/home/u/.local/share/Steam".into()))
        );
        assert_eq!(
            running_steam(&[native("/home/u/.steam/debian-installation/steamrt64/steam")]),
            Some(RunningSteam::Native("/home/u/.steam/debian-installation".into()))
        );
        assert_eq!(running_steam(&[]), None);
        assert_eq!(running_steam(&[proc_in(FLATPAK_CG), native("/home/u/.local/share/Steam/ubuntu12_32/steam")]), None);
        assert_eq!(running_steam(&[proc_in(FLATPAK_CG), proc_in(SNAP_CG)]), None);
        assert_eq!(
            running_steam(&[native("/home/u/.local/share/Steam/ubuntu12_32/steam"), native("/opt/other/Steam/ubuntu12_32/steam")]),
            None,
            "two native installs"
        );
    }

    #[test]
    fn a_kind_is_seen_running_beside_another() {
        let both = [proc_in(FLATPAK_CG), native("/home/u/.local/share/Steam/ubuntu12_32/steam")];
        assert!(has_running_kind(&both, SteamKind::Flatpak) && has_running_kind(&both, SteamKind::Native));
        assert!(!has_running_kind(&both, SteamKind::Snap));
        assert!(!has_running_kind(&both[1..], SteamKind::Flatpak));
        assert!(!has_running_kind(&both[..1], SteamKind::Native));
    }

    #[test]
    fn an_install_is_asked_through_its_own_launcher_only() {
        let native = Path::new("/home/u/.local/share/Steam");
        let flatpak = Path::new("/home/u/.var/app/com.valvesoftware.Steam/.local/share/Steam");
        let export = "/home/u/.local/share/flatpak/exports/bin/com.valvesoftware.Steam";
        let probe = FakeProbe::new("/home/u").with_bin("steam", "/usr/bin/steam").with_path(export);
        assert_eq!(install_commands_in(&probe, native, false), vec![vec!["/usr/bin/steam"]]);
        assert_eq!(install_commands_in(&probe, flatpak, false), vec![vec![export]]);
        assert_eq!(install_commands_in(&probe, native, true), vec![vec!["steam"]], "the host's, from Heronite's own Flatpak");
        assert_eq!(install_commands_in(&probe, flatpak, true)[0], [export]);
        let leftover = FakeProbe::new("/home/u").with_path("/home/u/.local/share/Steam/steam.sh").with_path(export);
        assert!(install_commands_in(&leftover, native, false).is_empty(), "the folder of a removed Steam");
    }

    #[test]
    fn each_kind_gets_its_own_launcher() {
        let flatpak_export = "/var/lib/flatpak/exports/bin/com.valvesoftware.Steam";
        let probe = FakeProbe::new("/home/u").with_bin("steam", "/usr/bin/steam").with_path(flatpak_export);
        assert_eq!(launcher_for(&RunningSteam::Flatpak, &probe), Some(vec![flatpak_export.to_string()]));
        let probe = FakeProbe::new("/home/u").with_bin("steam", "/usr/bin/steam").with_bin("flatpak", "/usr/bin/flatpak");
        assert_eq!(
            launcher_for(&RunningSteam::Flatpak, &probe),
            Some(vec!["/usr/bin/flatpak".into(), "run".into(), "com.valvesoftware.Steam".into()])
        );
        assert_eq!(launcher_for(&RunningSteam::Flatpak, &FakeProbe::new("/home/u").with_bin("steam", "/usr/bin/steam")), None);

        let probe = FakeProbe::new("/home/u").with_bin("steam", "/usr/bin/steam").with_path("/snap/bin/steam");
        assert_eq!(launcher_for(&RunningSteam::Snap, &probe), Some(vec!["/snap/bin/steam".into()]));
        assert_eq!(launcher_for(&RunningSteam::Snap, &FakeProbe::new("/home/u").with_bin("steam", "/usr/bin/steam")), None);

        let native = RunningSteam::Native(PathBuf::from("/home/u/.local/share/Steam"));
        let probe = FakeProbe::new("/home/u").with_bin("steam", "/snap/bin/steam").with_path("/usr/games/steam");
        assert_eq!(launcher_for(&native, &probe), Some(vec!["/usr/games/steam".into()]));
        let probe = FakeProbe::new("/home/u").with_bin("steam", "/usr/bin/steam");
        assert_eq!(launcher_for(&native, &probe), Some(vec!["/usr/bin/steam".into()]));
        let probe = FakeProbe::new("/home/u").with_path("/home/u/.local/share/Steam/steam.sh");
        assert_eq!(launcher_for(&native, &probe), Some(vec!["/home/u/.local/share/Steam/steam.sh".into()]));
        let probe = FakeProbe::new("/home/u").with_non_executable("/home/u/.local/share/Steam/steam.sh");
        assert_eq!(launcher_for(&native, &probe), None);
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;
    use crate::probe::FakeProbe;

    #[test]
    fn preferred_root_steam_exe_comes_first_on_windows() {
        let custom = Path::new(r"D:\Games\Steam");
        let custom_exe = custom.join("steam.exe").to_string_lossy().into_owned();
        let default_root = PathBuf::from(r"C:\Program Files (x86)\Steam");
        let default_exe = default_root.join("steam.exe").to_string_lossy().into_owned();
        let probe = FakeProbe::new(r"C:\Users\u").with_steam_roots(vec![default_root]).with_path(&custom_exe).with_path(&default_exe);
        assert_eq!(client_commands_for(&probe, &[], Some(custom)), vec![vec![custom_exe], vec![default_exe.clone()]]);
        assert_eq!(client_commands_for(&probe, &[], None), vec![vec![default_exe]]);

        let lower_root = Path::new(r"c:\program files (x86)\steam");
        let lower_exe = lower_root.join("steam.exe").to_string_lossy().into_owned();
        let probe = FakeProbe::new(r"C:\Users\u")
            .with_steam_roots(vec![PathBuf::from(r"C:\Program Files (x86)\Steam")])
            .with_path(&lower_exe)
            .with_path(r"C:\Program Files (x86)\Steam\steam.exe");
        assert_eq!(client_commands_for(&probe, &[], Some(lower_root)), vec![vec![lower_exe]]);
    }
}
