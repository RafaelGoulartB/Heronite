//! The facts of this computer that decide how an emulator can be installed on it, as data: the
//! plan never looks at the machine, so tests and screenshots can ask what any system would offer.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use heronite_launch::probe::{Probe, SystemProbe};
use heronite_launch::system_packages::{self, SystemFacts};

pub use heronite_launch::system_packages::Family;

/// The operating system.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Os {
    #[default]
    Linux,
    Windows,
}

/// Which Flatpak installation has the `flathub` remote.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flathub {
    /// The system's (the default of `flatpak install`).
    System,
    /// Only the user's (`--user`).
    User,
}

/// Flatpak is installed (on the host, when Heronite runs in its own Flatpak).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FlatpakFacts {
    /// Where the `flathub` remote is; `None`: no installation has it yet.
    pub flathub: Option<Flathub>,
}

/// What this computer has, as far as installing an emulator goes. Build it by hand to see what
/// another system would offer; [`System::detect`] reads the real one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct System {
    pub os: Os,
    /// x86-64 programs run here: an x86-64 processor, or Windows on Arm (which emulates them).
    pub runs_x86_64: bool,
    pub family: Family,
    /// The system's name (`PRETTY_NAME`, `Windows`).
    pub name: Option<String>,
    pub flatpak: Option<FlatpakFacts>,
    /// Heronite runs inside its own Flatpak.
    pub in_flatpak: bool,
    /// `pkexec`, which asks for the administrator password.
    pub pkexec: Option<String>,
    /// The AUR helper on `PATH`: `yay` or `paru`.
    pub aur_helper: Option<String>,
    /// What opens the user's terminal running the program that follows (`["kitty"]`,
    /// `["gnome-terminal", "--"]`); `None`: no terminal was found.
    pub terminal: Option<Vec<String>>,
    /// FUSE's `fusermount3` or `fusermount` is there, which an AppImage needs to start.
    pub fuse: bool,
    /// The `winget` program.
    pub winget: Option<String>,
    /// The `scoop` program (`scoop.cmd`).
    pub scoop: Option<String>,
    /// Something here unpacks a 7z archive (7-Zip, `bsdtar`, Windows' `tar.exe`).
    pub seven_zip: bool,
}

/// What [`System::detect`] reads from the machine (replaced in tests).
pub(crate) trait Look {
    fn os(&self) -> Os;
    /// `std::env::consts::ARCH`.
    fn arch(&self) -> &str;
    fn in_flatpak(&self) -> bool;
    /// A small text file; `None` when it cannot be read.
    fn read(&self, path: &str) -> Option<String>;
    /// The path exists (a link that leads nowhere counts: Windows' app aliases are such links).
    fn exists(&self, path: &str) -> bool;
    /// `name` on `PATH` (`.exe`, `.cmd` and `.bat` too on Windows).
    fn which(&self, name: &str) -> Option<String>;
    /// A variable of the environment, `None` when unset or empty.
    fn var(&self, key: &str) -> Option<String>;
    /// What `flatpak remotes --columns=name,options` prints; `None` when it failed or took too long.
    fn flatpak_remotes(&self) -> Option<String>;
    /// Windows' own `tar.exe` reads 7z archives: Windows 11's does, Windows 10's was built without
    /// LZMA and fails on them.
    fn tar_reads_7z(&self) -> bool {
        false
    }
}

/// The real machine.
struct RealLook;

impl Look for RealLook {
    fn os(&self) -> Os {
        if cfg!(windows) {
            Os::Windows
        } else {
            Os::Linux
        }
    }
    fn arch(&self) -> &str {
        std::env::consts::ARCH
    }
    fn in_flatpak(&self) -> bool {
        heronite_platform::flatpak::active()
    }
    fn read(&self, path: &str) -> Option<String> {
        Some(system_packages::read_text(&SystemProbe, path)).filter(|t| !t.is_empty())
    }
    fn exists(&self, path: &str) -> bool {
        std::fs::symlink_metadata(path).is_ok()
    }
    fn which(&self, name: &str) -> Option<String> {
        SystemProbe.which(name)
    }
    fn var(&self, key: &str) -> Option<String> {
        std::env::var(key).ok().filter(|v| !v.is_empty())
    }
    fn flatpak_remotes(&self) -> Option<String> {
        let mut cmd = Command::new("flatpak");
        cmd.args(["remotes", "--columns=name,options"]);
        quick_output(heronite_platform::flatpak::host(cmd), Duration::from_secs(4))
    }
    fn tar_reads_7z(&self) -> bool {
        let mut cmd = Command::new("tar");
        cmd.arg("--version");
        quick_output(cmd, Duration::from_secs(4)).is_some_and(|version| version.contains("liblzma"))
    }
}

/// The stdout of a short command that succeeded, waiting `limit` at most (it is killed then).
pub(crate) fn quick_output(mut cmd: Command, limit: Duration) -> Option<String> {
    use std::io::Read;
    heronite_platform::process::new_helper_group(&mut cmd);
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let mut out = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = out.read_to_string(&mut text);
        text
    });
    let deadline = Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let text = reader.join().ok()?;
                return status.success().then_some(text);
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

impl System {
    /// Reads this computer's facts: a few small files, `PATH` lookups and, when Flatpak is there,
    /// `flatpak remotes` (a few seconds at most). Blocking; never hangs.
    pub fn detect() -> Self {
        Self::detect_with(&RealLook)
    }

    pub(crate) fn detect_with(look: &dyn Look) -> Self {
        match look.os() {
            Os::Windows => windows(look),
            Os::Linux => linux(look),
        }
    }
}

fn linux(look: &dyn Look) -> System {
    let os_release = look.read("/etc/os-release").or_else(|| look.read("/usr/lib/os-release")).unwrap_or_default();
    let in_flatpak = look.in_flatpak();
    // Inside the sandbox nothing of the host's is on `PATH`: only the host's Flatpak is used.
    let pkexec = if in_flatpak {
        None
    } else {
        ["/run/wrappers/bin/pkexec", "/usr/bin/pkexec", "/bin/pkexec"].into_iter().find(|p| look.exists(p)).map(String::from)
    };
    let facts = SystemFacts { os_release, image_based: look.exists("/run/ostree-booted"), flatpak: in_flatpak, pkexec: pkexec.clone() };
    let family = system_packages::family(&facts);
    let flatpak = (in_flatpak || look.which("flatpak").is_some())
        .then(|| FlatpakFacts { flathub: look.flatpak_remotes().and_then(|text| flathub_in(&text)) });
    let has = |name: &str| look.which(name).is_some();
    System {
        os: Os::Linux,
        runs_x86_64: look.arch() == "x86_64",
        family,
        name: system_packages::pretty_name(&facts.os_release),
        flatpak,
        in_flatpak,
        pkexec,
        aur_helper: if family == heronite_launch::system_packages::Family::Arch {
            ["yay", "paru"].into_iter().find(|h| has(h)).map(String::from)
        } else {
            None
        },
        terminal: if in_flatpak { None } else { terminal_command(&has, look.var("TERMINAL").as_deref()) },
        // The host's FUSE cannot be seen from the sandbox; most systems have it.
        fuse: in_flatpak || has("fusermount3") || has("fusermount"),
        winget: None,
        scoop: None,
        seven_zip: ["7z", "7zz", "7za", "bsdtar"].into_iter().any(has),
    }
}

fn windows(look: &dyn Look) -> System {
    let local = look.var("LOCALAPPDATA");
    // `winget.exe` is an app alias: a link `PATH` lookups that open the file do not see.
    let winget = look.which("winget").or_else(|| {
        let alias = Path::new(local.as_deref()?).join(r"Microsoft\WindowsApps\winget.exe").to_string_lossy().into_owned();
        look.exists(&alias).then_some(alias)
    });
    let scoop_root =
        look.var("SCOOP").or_else(|| look.var("USERPROFILE").map(|h| Path::new(&h).join("scoop").to_string_lossy().into_owned()));
    let scoop = look.which("scoop").or_else(|| {
        let shim = Path::new(scoop_root.as_deref()?).join(r"shims\scoop.cmd").to_string_lossy().into_owned();
        look.exists(&shim).then_some(shim)
    });
    let program_files_7z = look
        .var("ProgramFiles")
        .map(|p| Path::new(&p).join(r"7-Zip\7z.exe").to_string_lossy().into_owned())
        .is_some_and(|p| look.exists(&p));
    System {
        os: Os::Windows,
        runs_x86_64: matches!(look.arch(), "x86_64" | "aarch64"),
        family: Family::Unknown,
        name: Some("Windows".into()),
        winget,
        scoop,
        seven_zip: ["7z", "7zz", "7za"].into_iter().any(|n| look.which(n).is_some()) || program_files_7z || look.tar_reads_7z(),
        ..Default::default()
    }
}

/// Where `flathub` is in the output of `flatpak remotes --columns=name,options` (the system's
/// installation first: it is the one `flatpak install` uses by default). Disabled remotes do not
/// count.
pub(crate) fn flathub_in(remotes: &str) -> Option<Flathub> {
    let mut found = None;
    for line in remotes.lines() {
        let mut words = line.split_whitespace();
        if words.next() != Some("flathub") {
            continue;
        }
        let options: Vec<&str> = words.flat_map(|w| w.split(',')).collect();
        if options.contains(&"disabled") {
            continue;
        }
        if options.contains(&"user") {
            found = found.or(Some(Flathub::User));
        } else {
            return Some(Flathub::System);
        }
    }
    found
}

/// How to open a terminal that runs a program: `xdg-terminal-exec` (the desktop's choice), then
/// `$TERMINAL`, then the usual terminals, each with the flag it wants before the program.
pub(crate) fn terminal_command(has: &dyn Fn(&str) -> bool, terminal_var: Option<&str>) -> Option<Vec<String>> {
    const KNOWN: &[(&str, &[&str])] = &[
        ("kitty", &[]),
        ("alacritty", &["-e"]),
        ("foot", &[]),
        ("wezterm", &["start", "--"]),
        ("ghostty", &["-e"]),
        ("konsole", &["-e"]),
        ("gnome-terminal", &["--"]),
        ("ptyxis", &["--"]),
        ("kgx", &["--"]),
        ("xfce4-terminal", &["-x"]),
        ("terminator", &["-x"]),
        ("xterm", &["-e"]),
    ];
    let with = |program: &str, flags: &[&str]| std::iter::once(program).chain(flags.iter().copied()).map(String::from).collect();
    if has("xdg-terminal-exec") {
        return Some(vec!["xdg-terminal-exec".into()]);
    }
    if let Some(program) = terminal_var.map(str::trim).filter(|t| !t.is_empty() && !t.contains(char::is_whitespace)) {
        if has(program) {
            let base = Path::new(program).file_name().and_then(|n| n.to_str()).unwrap_or(program);
            let flags = KNOWN.iter().find(|(name, _)| *name == base).map(|(_, f)| *f).unwrap_or(&["-e"]);
            return Some(with(program, flags));
        }
    }
    KNOWN.iter().find(|(name, _)| has(name)).map(|(name, flags)| with(name, flags))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};

    #[derive(Default)]
    struct Fake {
        os: Os,
        arch: &'static str,
        in_flatpak: bool,
        files: HashMap<String, String>,
        paths: HashSet<String>,
        bins: HashSet<String>,
        vars: HashMap<String, String>,
        remotes: Option<String>,
    }

    impl Look for Fake {
        fn os(&self) -> Os {
            self.os
        }
        fn arch(&self) -> &str {
            self.arch
        }
        fn in_flatpak(&self) -> bool {
            self.in_flatpak
        }
        fn read(&self, path: &str) -> Option<String> {
            self.files.get(path).cloned()
        }
        fn exists(&self, path: &str) -> bool {
            self.paths.contains(path)
        }
        fn which(&self, name: &str) -> Option<String> {
            self.bins.contains(name).then(|| format!("/usr/bin/{name}"))
        }
        fn var(&self, key: &str) -> Option<String> {
            self.vars.get(key).cloned()
        }
        fn flatpak_remotes(&self) -> Option<String> {
            self.remotes.clone()
        }
    }

    fn arch_with(bins: &[&str]) -> Fake {
        Fake {
            arch: "x86_64",
            files: [("/etc/os-release".to_string(), "NAME=Omarchy\nPRETTY_NAME=\"Omarchy\"\nID=omarchy\nID_LIKE=arch\n".to_string())]
                .into(),
            paths: ["/usr/bin/pkexec".to_string()].into(),
            bins: bins.iter().map(|b| b.to_string()).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn an_arch_system_with_yay_and_no_flatpak() {
        let s = System::detect_with(&arch_with(&["yay", "paru", "kitty", "fusermount3"]));
        assert_eq!(s.family, Family::Arch);
        assert_eq!(s.name.as_deref(), Some("Omarchy"));
        assert_eq!(s.pkexec.as_deref(), Some("/usr/bin/pkexec"));
        assert_eq!(s.aur_helper.as_deref(), Some("yay"));
        assert_eq!(s.terminal, Some(vec!["kitty".to_string()]));
        assert!(s.fuse && s.runs_x86_64 && s.flatpak.is_none() && !s.seven_zip);
    }

    #[test]
    fn flatpak_and_where_flathub_is() {
        let mut look = arch_with(&["flatpak"]);
        look.remotes = Some("flathub\tuser\n".into());
        assert_eq!(System::detect_with(&look).flatpak, Some(FlatpakFacts { flathub: Some(Flathub::User) }));
        look.remotes = None;
        assert_eq!(System::detect_with(&look).flatpak, Some(FlatpakFacts { flathub: None }));
        assert_eq!(flathub_in("fedora\tsystem\nflathub\tuser\nflathub\tsystem\n"), Some(Flathub::System));
        assert_eq!(flathub_in("flathub\tsystem,disabled\n"), None);
        assert_eq!(flathub_in("flathub-beta\tsystem\n"), None);
    }

    #[test]
    fn inside_heronites_flatpak_only_the_hosts_flatpak_is_used() {
        let mut look = arch_with(&["yay", "kitty"]);
        look.in_flatpak = true;
        look.remotes = Some("flathub\tsystem\n".into());
        let s = System::detect_with(&look);
        assert_eq!(s.family, Family::Flatpak);
        assert!(s.in_flatpak && s.pkexec.is_none() && s.aur_helper.is_none() && s.terminal.is_none());
        assert_eq!(s.flatpak, Some(FlatpakFacts { flathub: Some(Flathub::System) }));
    }

    #[test]
    fn windows_finds_winget_scoop_and_7zip() {
        let mut look = Fake { os: Os::Windows, arch: "aarch64", ..Default::default() };
        look.vars.insert("LOCALAPPDATA".into(), r"C:\Users\u\AppData\Local".into());
        look.vars.insert("USERPROFILE".into(), r"C:\Users\u".into());
        look.vars.insert("ProgramFiles".into(), r"C:\Program Files".into());
        let alias = Path::new(r"C:\Users\u\AppData\Local").join(r"Microsoft\WindowsApps\winget.exe").to_string_lossy().into_owned();
        let shim = Path::new(r"C:\Users\u").join("scoop").join(r"shims\scoop.cmd").to_string_lossy().into_owned();
        look.paths.extend([alias.clone(), shim.clone()]);
        let s = System::detect_with(&look);
        assert_eq!((s.os, s.name.as_deref()), (Os::Windows, Some("Windows")));
        assert!(s.runs_x86_64, "Windows on Arm runs x64 programs");
        assert_eq!(s.winget.as_deref(), Some(alias.as_str()));
        assert_eq!(s.scoop.as_deref(), Some(shim.as_str()));
        assert!(!s.seven_zip);
        look.paths.insert(Path::new(r"C:\Program Files").join(r"7-Zip\7z.exe").to_string_lossy().into_owned());
        assert!(System::detect_with(&look).seven_zip);
    }

    #[test]
    fn the_terminal_is_the_desktops_then_the_users_then_a_known_one() {
        let names = |list: &'static [&'static str]| move |n: &str| list.contains(&n);
        assert_eq!(terminal_command(&names(&["xdg-terminal-exec", "kitty"]), Some("foot")), Some(vec!["xdg-terminal-exec".into()]));
        assert_eq!(terminal_command(&names(&["alacritty", "kitty"]), Some("alacritty")), Some(vec!["alacritty".into(), "-e".into()]));
        assert_eq!(terminal_command(&names(&["myterm"]), Some("myterm")), Some(vec!["myterm".into(), "-e".into()]));
        assert_eq!(terminal_command(&names(&["gnome-terminal"]), Some("missing")), Some(vec!["gnome-terminal".into(), "--".into()]));
        assert_eq!(terminal_command(&names(&["wezterm", "xterm"]), None), Some(["wezterm", "start", "--"].map(String::from).to_vec()));
        assert_eq!(terminal_command(&names(&[]), None), None);
    }
}
