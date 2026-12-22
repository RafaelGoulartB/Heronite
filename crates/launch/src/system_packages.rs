//! Installing packages with the system's package manager: the family of the distribution (from
//! `os-release`), the command a user types and the one Heronite runs as administrator through
//! `pkexec`, and a runner that streams what the package manager prints and explains how it ended.
//! Used by MangoHud's installer and the emulator installer.

use std::io::{BufRead, BufReader, Read};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use heronite_i18n::tr;

use crate::diagnose::Distro;
use crate::probe::Probe;

/// The family of the system, as far as installing packages goes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Family {
    /// pacman (Arch, CachyOS, Manjaro, EndeavourOS...).
    Arch,
    /// apt (Debian, Ubuntu, Mint, Pop!_OS...).
    Debian,
    /// dnf (Fedora, Nobara...).
    Fedora,
    /// zypper (openSUSE).
    Suse,
    /// xbps (Void Linux).
    Void,
    /// eopkg (Solus).
    Solus,
    /// Portage: compiled, so only by hand.
    Gentoo,
    /// NixOS: the system's configuration lists its packages.
    Nix,
    /// Booted from an image (Fedora Silverblue and Kinoite, Bazzite, Bluefin...): `rpm-ostree`
    /// layers a package and it shows after a restart.
    Atomic,
    /// SteamOS: a read-only image.
    SteamOs,
    /// Heronite runs as a Flatpak.
    Flatpak,
    #[default]
    Unknown,
}

/// What [`family`] and the installers read from this computer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SystemFacts {
    pub os_release: String,
    /// `/run/ostree-booted` exists.
    pub image_based: bool,
    /// Heronite runs inside its Flatpak.
    pub flatpak: bool,
    /// `pkexec`, which asks for the administrator password.
    pub pkexec: Option<String>,
}

/// Reads the [`SystemFacts`] of this computer (a few small files).
pub fn read_facts(probe: &dyn Probe) -> SystemFacts {
    let mut os_release = read_text(probe, "/etc/os-release");
    if os_release.is_empty() {
        os_release = read_text(probe, "/usr/lib/os-release");
    }
    SystemFacts {
        os_release,
        image_based: probe.exists("/run/ostree-booted"),
        flatpak: heronite_platform::flatpak::active(),
        pkexec: ["/run/wrappers/bin/pkexec", "/usr/bin/pkexec", "/bin/pkexec"]
            .into_iter()
            .find(|p| probe.is_executable(p))
            .map(String::from),
    }
}

/// A small text file, empty when it cannot be read.
pub fn read_text(probe: &dyn Probe, path: &str) -> String {
    probe.read_head(path, 1 << 16).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default()
}

/// The system's name (`PRETTY_NAME`, else `NAME`).
pub fn pretty_name(os_release: &str) -> Option<String> {
    os_value(os_release, "PRETTY_NAME").or_else(|| os_value(os_release, "NAME"))
}

/// The family of the system: Heronite's Flatpak, SteamOS and image-based systems first, then by
/// `ID` and `ID_LIKE`.
pub fn family(f: &SystemFacts) -> Family {
    if f.flatpak {
        return Family::Flatpak;
    }
    let id = os_value(&f.os_release, "ID").unwrap_or_default().to_ascii_lowercase();
    if id == "steamos" {
        return Family::SteamOs;
    }
    if f.image_based {
        return Family::Atomic;
    }
    match Distro::parse(&f.os_release, false) {
        Distro::Arch => return Family::Arch,
        Distro::Debian => return Family::Debian,
        Distro::Fedora => return Family::Fedora,
        Distro::Suse => return Family::Suse,
        Distro::Other => {}
    }
    let like = os_value(&f.os_release, "ID_LIKE").unwrap_or_default().to_ascii_lowercase();
    let is = |name: &str| id == name || like.split_whitespace().any(|l| l == name);
    if is("void") {
        Family::Void
    } else if is("solus") {
        Family::Solus
    } else if is("gentoo") {
        Family::Gentoo
    } else if is("nixos") {
        Family::Nix
    } else {
        Family::Unknown
    }
}

/// A `KEY=value` of `os-release`, quotes removed; `None` when missing or empty.
pub fn os_value(os_release: &str, key: &str) -> Option<String> {
    os_release
        .lines()
        .find_map(|l| l.trim().strip_prefix(key)?.strip_prefix('='))
        .map(|v| v.trim().trim_matches('"').trim_matches('\'').to_string())
        .filter(|v| !v.is_empty())
}

/// What a user types to install `packages` with the package manager of `family`; `None` for the
/// families without one that installs packages this way.
pub fn typed_command(family: Family, packages: &[&str]) -> Option<String> {
    let list = packages.join(" ");
    match family {
        Family::Arch => Some(format!("sudo pacman -S --needed {list}")),
        Family::Debian => Some(format!("sudo apt install {list}")),
        Family::Fedora => Some(format!("sudo dnf install {list}")),
        Family::Suse => Some(format!("sudo zypper install {list}")),
        Family::Void => Some(format!("sudo xbps-install -S {list}")),
        Family::Solus => Some(format!("sudo eopkg install {list}")),
        _ => None,
    }
}

/// What runs as root (after `pkexec`) to install `packages` without questions: the desktop asks
/// for the password instead. `None` for the families without such a package manager.
pub fn admin_argv(family: Family, packages: &[&str]) -> Option<Vec<String>> {
    let words = |w: &[&str]| w.iter().map(|s| s.to_string()).collect::<Vec<String>>();
    let list = packages.join(" ");
    match family {
        Family::Arch => Some([words(&["pacman", "-S", "--needed", "--noconfirm"]), words(packages)].concat()),
        Family::Debian => {
            Some(words(&["/bin/sh", "-c", &format!("apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y {list}")]))
        }
        Family::Fedora => Some([words(&["dnf", "install", "-y"]), words(packages)].concat()),
        Family::Suse => Some([words(&["zypper", "--non-interactive", "install"]), words(packages)].concat()),
        Family::Void => Some([words(&["xbps-install", "-Sy"]), words(packages)].concat()),
        Family::Solus => Some([words(&["eopkg", "install", "-y"]), words(packages)].concat()),
        _ => None,
    }
}

/// How a run of [`run`] did not succeed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// `cancel` said stop: the program was killed.
    Cancelled,
    /// It could not start or ended badly; translated, for the user.
    Failed(String),
}

/// Runs `cmd` and waits (blocking): `Ok` once it ended with status 0 or one of `ok_codes`.
/// `line` hears what it prints on stdout, a line at a time; `needs_admin`: it is `pkexec`, whose
/// own codes (126, 127) say the password was not given. `cancel` is polled while it runs: when it
/// says stop, the program and its group are killed.
pub fn run(
    mut cmd: Command,
    needs_admin: bool,
    ok_codes: &[i32],
    cancel: &dyn Fn() -> bool,
    line: &(dyn Fn(String) + Sync),
) -> Result<(), Failure> {
    let program = cmd.get_program().to_string_lossy().into_owned();
    heronite_data::proc::guard(&mut cmd);
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = heronite_data::proc::spawn(&mut cmd)
        .map_err(|e| Failure::Failed(tr!("Could not run {program}: {error}", program = program, error = e)))?;
    let pid = child.id();
    let err = child.stderr.take().map(|e| std::thread::spawn(move || read_lines(e, |_| {})));
    let (tx, rx) = mpsc::channel::<String>();
    let out = child.stdout.take().map(|o| {
        std::thread::spawn(move || {
            read_lines(o, |l| {
                let _ = tx.send(l.to_string());
            })
        })
    });
    let mut last = Vec::new();
    let mut cancelled = false;
    let status = loop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(l) => {
                line(l.clone());
                last.push(l);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            // stdout closed: the program is ending.
            Err(mpsc::RecvTimeoutError::Disconnected) => std::thread::sleep(Duration::from_millis(20)),
        }
        if !cancelled && cancel() {
            cancelled = true;
            heronite_platform::process::signal_group(pid, heronite_platform::process::Signal::Kill);
            let _ = child.kill();
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(e) => return Err(Failure::Failed(e.to_string())),
        }
    };
    // What it printed just before ending.
    while let Ok(l) = rx.try_recv() {
        line(l.clone());
        last.push(l);
    }
    // A program it started may keep the pipes open: never wait for them once it was killed.
    let errors = if cancelled { Vec::new() } else { err.and_then(|h| h.join().ok()).unwrap_or_default() };
    if !cancelled {
        if let Some(h) = out {
            let _ = h.join();
        }
        while let Ok(l) = rx.try_recv() {
            line(l.clone());
            last.push(l);
        }
    }
    // A package manager that `pkexec` already started as root cannot be stopped from here: when
    // it finished well all the same, the package is installed.
    if cancelled && !status.success() {
        return Err(Failure::Cancelled);
    }
    match status.code() {
        Some(0) => Ok(()),
        Some(c) if ok_codes.contains(&c) => Ok(()),
        // pkexec: the password prompt was dismissed; not authorised, or no polkit agent to ask.
        Some(126) if needs_admin => Err(Failure::Failed(tr!("The password was not given: nothing was installed.").into())),
        Some(127) if needs_admin => Err(Failure::Failed(tr!("Not authorized (is a polkit agent running?)").into())),
        _ => {
            // What went wrong is on stderr; stdout has the progress.
            let lines: Vec<&String> =
                if errors.iter().any(|l| !l.trim().is_empty()) { errors.iter().collect() } else { last.iter().collect() };
            let lines: Vec<&str> = lines.iter().map(|l| l.trim()).filter(|l| !l.is_empty()).collect();
            let tail = lines[lines.len().saturating_sub(3)..].join(" · ");
            Err(Failure::Failed(tr!("The installation failed ({status}): {output}", status = status, output = tail)))
        }
    }
}

/// The non-empty lines of `pipe`, trimmed (text that is not UTF-8 is read lossily, so a stray
/// byte never stops the reading and leaves the program blocked on a full pipe).
fn read_lines(pipe: impl Read, mut each: impl FnMut(&str)) -> Vec<String> {
    let mut reader = BufReader::new(pipe);
    let mut buf = Vec::new();
    let mut all = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                let l = String::from_utf8_lossy(&buf).trim().to_string();
                if !l.is_empty() {
                    each(&l);
                    all.push(l);
                }
            }
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(os_release: &str) -> SystemFacts {
        SystemFacts { os_release: os_release.into(), ..Default::default() }
    }

    #[test]
    fn families_come_from_os_release() {
        let f = |os: &str| family(&facts(os));
        assert_eq!(f("ID=omarchy\nID_LIKE=arch\n"), Family::Arch);
        assert_eq!(f("ID=ubuntu\nID_LIKE=debian\n"), Family::Debian);
        assert_eq!(f("ID=fedora\n"), Family::Fedora);
        assert_eq!(f("ID=opensuse-tumbleweed\nID_LIKE=\"opensuse suse\"\n"), Family::Suse);
        assert_eq!(f("ID=nixos\n"), Family::Nix);
        assert_eq!(f("ID=steamos\nID_LIKE=arch\n"), Family::SteamOs);
        assert_eq!(f("ID=slackware\n"), Family::Unknown);
        let silverblue = SystemFacts { image_based: true, ..facts("ID=fedora\n") };
        assert_eq!(family(&silverblue), Family::Atomic);
        let flatpak = SystemFacts { flatpak: true, ..facts("ID=org.freedesktop.platform\n") };
        assert_eq!(family(&flatpak), Family::Flatpak);
        assert_eq!(pretty_name("NAME=Arch\nPRETTY_NAME=\"Arch Linux\"\n").as_deref(), Some("Arch Linux"));
    }

    #[test]
    fn commands_for_a_list_of_packages() {
        assert_eq!(typed_command(Family::Arch, &["a", "b"]).as_deref(), Some("sudo pacman -S --needed a b"));
        assert_eq!(typed_command(Family::Nix, &["a"]), None);
        assert_eq!(admin_argv(Family::Fedora, &["a"]).unwrap(), ["dnf", "install", "-y", "a"]);
        assert_eq!(admin_argv(Family::Debian, &["a"]).unwrap()[2], "apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y a");
        assert_eq!(admin_argv(Family::Atomic, &["a"]), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_run_is_cancelled_by_killing_it() {
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "echo started; sleep 30"]);
        let lines = std::sync::Mutex::new(Vec::new());
        let started = std::time::Instant::now();
        let cancel = || !lines.lock().unwrap().is_empty();
        let res = run(cmd, false, &[], &cancel, &|l| lines.lock().unwrap().push(l));
        assert_eq!(res, Err(Failure::Cancelled));
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[cfg(unix)]
    #[test]
    fn extra_codes_count_as_success_and_pkexec_codes_are_explained() {
        let sh = |script: &str| {
            let mut c = Command::new("/bin/sh");
            c.args(["-c", script]);
            c
        };
        assert_eq!(run(sh("exit 3"), false, &[3], &|| false, &|_| {}), Ok(()));
        let Err(Failure::Failed(e)) = run(sh("exit 126"), true, &[], &|| false, &|_| {}) else { panic!() };
        assert!(e.contains("password"), "{e}");
        let Err(Failure::Failed(e)) = run(Command::new("/nonexistent/program"), false, &[], &|| false, &|_| {}) else { panic!() };
        assert!(e.contains("/nonexistent/program"), "{e}");
    }
}
