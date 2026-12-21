//! Getting MangoHud onto this computer: the package each family of distributions has, the command
//! that installs it (run as administrator through `pkexec` where Heronite can), or what to type
//! when only the user can (NixOS, image-based systems, Gentoo).

use heronite_i18n::tr;

use crate::probe::Probe;
use crate::system_packages::{self, os_value, Failure, SystemFacts};

/// The MangoHud Vulkan layer of the Flatpak runtime Heronite's Flatpak runs on
/// (`packaging/flatpak`: its `org.freedesktop.Platform` extensions are 26.08).
const FLATPAK_LAYER: &str = "org.freedesktop.Platform.VulkanLayer.MangoHud//26.08";

pub use crate::system_packages::Family;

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
    let shared = system_packages::read_facts(probe);
    let text = |p: &str| system_packages::read_text(probe, p);
    let facts = Facts {
        os_release: shared.os_release,
        image_based: shared.image_based,
        flatpak: shared.flatpak,
        multilib: has_multilib(&text("/etc/pacman.conf")),
        i386: text("/var/lib/dpkg/arch").lines().any(|l| l.trim() == "i386"),
        pkexec: shared.pkexec,
    };
    plan(&facts)
}

/// The family of the system and what installs MangoHud on it.
pub fn plan(f: &Facts) -> Install {
    let family = family(f);
    let system = system_packages::pretty_name(&f.os_release);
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
    let command = match family {
        Family::Gentoo => Some("sudo emerge --ask games-util/mangohud".into()),
        Family::Nix => Some("environment.systemPackages = [ pkgs.mangohud ];".into()),
        Family::Atomic => Some("rpm-ostree install mangohud".into()),
        Family::Flatpak | Family::SteamOs => Some(format!("flatpak install flathub {FLATPAK_LAYER}")),
        _ => system_packages::typed_command(family, &packages),
    };
    // As root through pkexec, without questions: the desktop asks for the password instead.
    let admin = system_packages::admin_argv(family, &packages);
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
    system_packages::family(&SystemFacts {
        os_release: f.os_release.clone(),
        image_based: f.image_based,
        flatpak: f.flatpak,
        pkexec: f.pkexec.clone(),
    })
}

/// Whether `pacman.conf` turns on the `[multilib]` repository (a line of its own, not commented).
fn has_multilib(pacman_conf: &str) -> bool {
    pacman_conf.lines().any(|l| l.trim() == "[multilib]")
}

/// Runs `install.run` and waits (blocking): `Ok` once it finished well. `line` hears what it
/// prints, a line at a time.
pub fn run(install: &Install, line: &(dyn Fn(String) + Sync)) -> Result<(), String> {
    let Some((program, args)) = install.run.as_ref().and_then(|r| r.split_first()) else {
        return Err(tr!("Heronite cannot install it here: run the command in a terminal.").into());
    };
    if install.needs_admin {
        line(tr!("Waiting for the administrator password\u{2026}").into());
    }
    let mut cmd = std::process::Command::new(program);
    cmd.args(args);
    system_packages::run(cmd, install.needs_admin, &[], &|| false, line).map_err(|e| match e {
        Failure::Failed(message) => message,
        Failure::Cancelled => tr!("Cancelled").into(),
    })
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
