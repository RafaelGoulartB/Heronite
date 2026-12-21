//! Getting MangoHud onto this computer: the package each family of distributions has, the command
//! that installs it (run as administrator through `pkexec` where Heronite can), or what to type
//! when only the user can (NixOS, image-based systems, Gentoo).

use heronite_i18n::tr;

use crate::diagnose::Distro;
use crate::probe::Probe;

/// The MangoHud Vulkan layer of the Flatpak runtime Heronite's Flatpak runs on
/// (`packaging/flatpak`: its `org.freedesktop.Platform` extensions are 26.08).
const FLATPAK_LAYER: &str = "org.freedesktop.Platform.VulkanLayer.MangoHud//26.08";

/// The family of the system, as far as installing MangoHud goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
    /// layers it and it shows after a restart.
    Atomic,
    /// SteamOS: its image ships MangoHud.
    SteamOs,
    /// Heronite runs as a Flatpak: games see the runtime's Vulkan layer.
    Flatpak,
    Unknown,
}

/// What installs MangoHud here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Install {
    pub family: Family,
    /// The system's name (`PRETTY_NAME`), for the card.
    pub system: Option<String>,
    /// What to type in a terminal (or add to the system's configuration); `None`: nothing known.
    pub command: Option<String>,
    /// What Heronite runs to install it (`[program, args...]`); `None`: only the user can.
    pub run: Option<Vec<String>>,
    /// The package manager asks for the administrator password first (`pkexec`).
    pub needs_admin: bool,
    /// Heronite must start again to see it (a Flatpak extension shows in a sandbox started after it).
    pub restart: bool,
}

/// The facts [`plan`] needs, read from the system by [`detect`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Facts {
    pub os_release: String,
    /// `/run/ostree-booted` exists.
    pub image_based: bool,
    pub flatpak: bool,
    /// Arch's 32-bit repository (`[multilib]` in `/etc/pacman.conf`) is on.
    pub multilib: bool,
    /// Debian's 32-bit packages (`i386` in dpkg's foreign architectures) are on.
    pub i386: bool,
    /// `pkexec`, which asks for the administrator password.
    pub pkexec: Option<String>,
}

/// Reads the [`Facts`] of this computer (a few small files).
pub fn detect(probe: &dyn Probe) -> Install {
    let text = |p: &str| probe.read_head(p, 1 << 16).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    let mut os_release = text("/etc/os-release");
    if os_release.is_empty() {
        os_release = text("/usr/lib/os-release");
    }
    let facts = Facts {
        os_release,
        image_based: probe.exists("/run/ostree-booted"),
        flatpak: heronite_platform::flatpak::active(),
        multilib: has_multilib(&text("/etc/pacman.conf")),
        i386: text("/var/lib/dpkg/arch").lines().any(|l| l.trim() == "i386"),
        pkexec: ["/run/wrappers/bin/pkexec", "/usr/bin/pkexec", "/bin/pkexec"]
            .into_iter()
            .find(|p| probe.is_executable(p))
            .map(String::from),
    };
    plan(&facts)
}

/// The family of the system and what installs MangoHud on it.
pub fn plan(f: &Facts) -> Install {
    let family = family(f);
    let system = os_value(&f.os_release, "PRETTY_NAME").or_else(|| os_value(&f.os_release, "NAME"));
    let words = |w: &[&str]| w.iter().map(|s| s.to_string()).collect::<Vec<String>>();
    let like = os_value(&f.os_release, "ID_LIKE").unwrap_or_default().to_ascii_lowercase();
    // RHEL and its rebuilds (Alma, Rocky) have no 32-bit MangoHud, and dnf fails on a missing one.
    let rhel = like.split_whitespace().any(|l| l == "rhel" || l == "centos");
    let packages: Vec<&str> = match family {
        // The 32-bit layer too where it can be installed: 32-bit games load that one.
        Family::Arch if f.multilib => vec!["mangohud", "lib32-mangohud"],
        Family::Debian if f.i386 => vec!["mangohud", "mangohud:i386"],
        Family::Fedora if !rhel => vec!["mangohud", "mangohud.i686"],
        Family::Void => vec!["MangoHud"],
        Family::Arch | Family::Debian | Family::Fedora | Family::Suse | Family::Solus => vec!["mangohud"],
        _ => Vec::new(),
    };
    let list = packages.join(" ");
    let command = match family {
        Family::Arch => Some(format!("sudo pacman -S --needed {list}")),
        Family::Debian => Some(format!("sudo apt install {list}")),
        Family::Fedora => Some(format!("sudo dnf install {list}")),
        Family::Suse => Some(format!("sudo zypper install {list}")),
        Family::Void => Some(format!("sudo xbps-install -S {list}")),
        Family::Solus => Some(format!("sudo eopkg install {list}")),
        Family::Gentoo => Some("sudo emerge --ask games-util/mangohud".into()),
        Family::Nix => Some("environment.systemPackages = [ pkgs.mangohud ];".into()),
        Family::Atomic => Some("rpm-ostree install mangohud".into()),
        Family::Flatpak | Family::SteamOs => Some(format!("flatpak install flathub {FLATPAK_LAYER}")),
        Family::Unknown => None,
    };
    // As root through pkexec, without questions: the desktop asks for the password instead.
    let admin = match family {
        Family::Arch => Some([words(&["pacman", "-S", "--needed", "--noconfirm"]), words(&packages)].concat()),
        Family::Debian => {
            Some(words(&["/bin/sh", "-c", &format!("apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y {list}")]))
        }
        Family::Fedora => Some([words(&["dnf", "install", "-y"]), words(&packages)].concat()),
        Family::Suse => Some([words(&["zypper", "--non-interactive", "install"]), words(&packages)].concat()),
        Family::Void => Some([words(&["xbps-install", "-Sy"]), words(&packages)].concat()),
        Family::Solus => Some([words(&["eopkg", "install", "-y"]), words(&packages)].concat()),
        _ => None,
    };
    let (run, needs_admin) = match (family, admin, &f.pkexec) {
        // The host's flatpak, into the installation that has Flathub (it asks for a password itself).
        (Family::Flatpak, _, _) => {
            (Some(words(&["flatpak-spawn", "--host", "flatpak", "install", "-y", "--noninteractive", "flathub", FLATPAK_LAYER])), false)
        }
        (_, Some(args), Some(pkexec)) => (Some([vec![pkexec.clone()], args].concat()), true),
        _ => (None, false),
    };
    Install { family, system, command, run, needs_admin, restart: family == Family::Flatpak }
}

fn family(f: &Facts) -> Family {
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

fn os_value(os_release: &str, key: &str) -> Option<String> {
    os_release
        .lines()
        .find_map(|l| l.trim().strip_prefix(key)?.strip_prefix('='))
        .map(|v| v.trim().trim_matches('"').trim_matches('\'').to_string())
        .filter(|v| !v.is_empty())
}

/// Whether `pacman.conf` turns on the `[multilib]` repository (a line of its own, not commented).
fn has_multilib(pacman_conf: &str) -> bool {
    pacman_conf.lines().any(|l| l.trim() == "[multilib]")
}

/// Runs `install.run` and waits (blocking): `Ok` once it finished well. `line` hears what it
/// prints, a line at a time.
pub fn run(install: &Install, line: &(dyn Fn(String) + Sync)) -> Result<(), String> {
    use std::io::{BufRead, BufReader};
    let Some((program, args)) = install.run.as_ref().and_then(|r| r.split_first()) else {
        return Err(tr!("Heronite cannot install it here: run the command in a terminal.").into());
    };
    if install.needs_admin {
        line(tr!("Waiting for the administrator password\u{2026}").into());
    }
    let mut child = std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| tr!("Could not run {program}: {error}", program = program, error = e))?;
    let err =
        child.stderr.take().map(|e| std::thread::spawn(move || BufReader::new(e).lines().map_while(Result::ok).collect::<Vec<String>>()));
    let mut last = Vec::new();
    if let Some(out) = child.stdout.take() {
        for l in BufReader::new(out).lines().map_while(Result::ok) {
            let l = l.trim().to_string();
            if !l.is_empty() {
                line(l.clone());
                last.push(l);
            }
        }
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    let errors = err.and_then(|h| h.join().ok()).unwrap_or_default();
    match status.code() {
        Some(0) => Ok(()),
        // pkexec: the password prompt was dismissed; not authorised, or no polkit agent to ask.
        Some(126) if install.needs_admin => Err(tr!("The password was not given: nothing was installed.").into()),
        Some(127) if install.needs_admin => Err(tr!("Not authorized (is a polkit agent running?)").into()),
        _ => {
            // What went wrong is on stderr; stdout has the progress.
            let lines: Vec<&String> =
                if errors.iter().any(|l| !l.trim().is_empty()) { errors.iter().collect() } else { last.iter().collect() };
            let lines: Vec<&str> = lines.iter().map(|l| l.trim()).filter(|l| !l.is_empty()).collect();
            let tail = lines[lines.len().saturating_sub(3)..].join(" · ");
            Err(tr!("The installation failed ({status}): {output}", status = status, output = tail))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(os_release: &str) -> Facts {
        Facts { os_release: os_release.into(), pkexec: Some("/usr/bin/pkexec".into()), ..Default::default() }
    }

    #[test]
    fn arch_installs_the_32_bit_layer_when_multilib_is_on() {
        let mut f = facts("NAME=\"Omarchy\"\nID=omarchy\nID_LIKE=arch\n");
        f.multilib = true;
        let i = plan(&f);
        assert_eq!(i.family, Family::Arch);
        assert_eq!(i.system.as_deref(), Some("Omarchy"));
        assert_eq!(i.command.as_deref(), Some("sudo pacman -S --needed mangohud lib32-mangohud"));
        assert_eq!(
            i.run.unwrap(),
            ["/usr/bin/pkexec", "pacman", "-S", "--needed", "--noconfirm", "mangohud", "lib32-mangohud"].map(String::from)
        );
        assert!(i.needs_admin);
        f.multilib = false;
        assert_eq!(plan(&f).command.as_deref(), Some("sudo pacman -S --needed mangohud"));
    }

    #[test]
    fn each_family_has_its_package_manager() {
        let cmd = |os: &str| plan(&facts(os)).command.unwrap_or_default();
        assert_eq!(cmd("ID=ubuntu\nID_LIKE=debian\n"), "sudo apt install mangohud");
        assert_eq!(cmd("ID=fedora\n"), "sudo dnf install mangohud mangohud.i686");
        assert_eq!(cmd("ID=opensuse-tumbleweed\nID_LIKE=\"opensuse suse\"\n"), "sudo zypper install mangohud");
        assert_eq!(cmd("ID=void\n"), "sudo xbps-install -S MangoHud");
        assert_eq!(cmd("ID=solus\n"), "sudo eopkg install mangohud");
        assert_eq!(cmd("ID=gentoo\n"), "sudo emerge --ask games-util/mangohud");
        assert_eq!(cmd("ID=nixos\n"), "environment.systemPackages = [ pkgs.mangohud ];");
        let mut debian = facts("ID=debian\n");
        debian.i386 = true;
        let i = plan(&debian);
        assert_eq!(i.command.as_deref(), Some("sudo apt install mangohud mangohud:i386"));
        assert!(i.run.unwrap()[3].contains("apt-get install -y mangohud mangohud:i386"));
    }

    #[test]
    fn only_the_user_installs_it_on_image_based_systems_nixos_and_gentoo() {
        let mut silverblue = facts("ID=fedora\nVARIANT_ID=silverblue\n");
        silverblue.image_based = true;
        let i = plan(&silverblue);
        assert_eq!(i.family, Family::Atomic);
        assert_eq!(i.command.as_deref(), Some("rpm-ostree install mangohud"));
        assert_eq!(i.run, None);
        for os in ["ID=nixos\n", "ID=gentoo\n", "ID=slackware\n"] {
            assert_eq!(plan(&facts(os)).run, None, "{os}");
        }
        assert_eq!(plan(&facts("ID=slackware\n")).command, None);
        assert_eq!(plan(&facts("ID=steamos\nID_LIKE=arch\n")).family, Family::SteamOs);
    }

    #[test]
    fn without_pkexec_the_command_is_shown_but_not_run() {
        let mut f = facts("ID=arch\n");
        f.pkexec = None;
        let i = plan(&f);
        assert!(i.command.is_some());
        assert_eq!(i.run, None);
        assert!(!i.needs_admin);
    }

    #[test]
    fn the_flatpak_installs_the_runtime_layer_then_heronite_restarts() {
        let mut f = facts("ID=org.gnome.platform\n");
        f.flatpak = true;
        let i = plan(&f);
        assert_eq!(i.family, Family::Flatpak);
        assert!(!i.needs_admin);
        assert!(i.restart);
        let run = i.run.unwrap();
        assert_eq!(run[..3], ["flatpak-spawn", "--host", "flatpak"].map(String::from));
        assert!(run.last().unwrap().starts_with("org.freedesktop.Platform.VulkanLayer.MangoHud//"));
    }

    #[test]
    fn rhel_and_its_rebuilds_get_no_32_bit_package() {
        let rocky = plan(&facts("ID=rocky\nID_LIKE=\"rhel centos fedora\"\n"));
        assert_eq!(rocky.family, Family::Fedora);
        assert_eq!(rocky.command.as_deref(), Some("sudo dnf install mangohud"));
    }

    #[test]
    fn the_flatpak_layer_matches_the_runtime_of_heronites_flatpak() {
        let manifest =
            std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../packaging/flatpak/app.heronite.Heronite.yml")).unwrap();
        let branch = FLATPAK_LAYER.rsplit("//").next().unwrap();
        let i386 = manifest.split("org.freedesktop.Platform.Compat.i386:").nth(1).unwrap();
        let version = i386.lines().find_map(|l| l.trim().strip_prefix("version:")).unwrap().trim().trim_matches('\'');
        assert_eq!(branch, version, "FLATPAK_LAYER must follow packaging/flatpak's freedesktop runtime");
    }

    #[cfg(unix)]
    #[test]
    fn running_it_streams_its_lines_and_explains_a_failure() {
        let install = |script: &str| Install {
            family: Family::Arch,
            system: None,
            command: None,
            run: Some(["/bin/sh", "-c", script].map(String::from).to_vec()),
            needs_admin: false,
            restart: false,
        };
        let lines = std::sync::Mutex::new(Vec::new());
        let line = |l: String| lines.lock().unwrap().push(l);
        assert_eq!(run(&install("echo resolving; echo '(1/1) installing mangohud'"), &line), Ok(()));
        assert_eq!(*lines.lock().unwrap(), ["resolving", "(1/1) installing mangohud"]);
        let err = run(&install("echo downloading; echo 'error: target not found: mangohud' >&2; exit 1"), &line).unwrap_err();
        assert!(err.contains("error: target not found: mangohud") && !err.contains("downloading"), "stderr says what went wrong: {err}");
        let no_runner = Install { run: None, ..install("true") };
        assert!(run(&no_runner, &line).is_err());
    }

    #[test]
    fn multilib_must_be_a_line_of_its_own() {
        assert!(has_multilib("[core]\nInclude = x\n\n[multilib]\nInclude = /etc/pacman.d/mirrorlist\n"));
        assert!(!has_multilib("#[multilib]\n#Include = /etc/pacman.d/mirrorlist\n"));
    }
}
