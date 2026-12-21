//! What this computer can install an emulator with, best first: a pure function of the
//! emulator's sources and the [`System`]'s facts.

use heronite_i18n::tr;
use heronite_launch::system_packages;

use super::sources::{self, Channel, Download, Package, Sources};
use super::system::{Family, Flathub, Os, System};

/// A way to install an emulator.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Method {
    /// The project's own build from its GitHub releases, kept in Heronite's data folder.
    Download,
    Flatpak,
    Pacman,
    Aur,
    Apt,
    Dnf,
    Zypper,
    Winget,
    Scoop,
}

/// One way this computer can install the emulator, ready to show and to run with
/// [`install`](super::install).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallOption {
    pub method: Method,
    /// Short: "AppImage", "Flatpak", "pacman", "AUR (yay)", "winget", "Scoop", "Portable"...
    pub label: String,
    /// One line: where it comes from, where it goes, what it asks for. Translated.
    pub detail: String,
    /// What a user could type to do the same; for a download, the page of its releases.
    pub command: Option<String>,
    /// Heronite can run it here.
    pub available: bool,
    /// Why it cannot (translated), when it cannot.
    pub unavailable: Option<String>,
    /// It asks for the administrator password (`pkexec`).
    pub needs_admin: bool,
    /// It runs in the user's terminal, where its questions are answered (the AUR).
    pub in_terminal: bool,
    pub(crate) action: Action,
}

/// What [`install`](super::install) does for an option.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Download(Download),
    Flatpak {
        app: String,
        remote: Remote,
    },
    /// `pkexec` and the package manager's arguments.
    Admin(Vec<String>),
    Aur {
        terminal: Vec<String>,
        helper: String,
        package: String,
    },
    Winget {
        program: String,
        id: String,
    },
    Scoop {
        program: String,
        bucket: String,
        app: String,
    },
}

/// Where the Flatpak is installed from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Remote {
    /// The system's `flathub`.
    System,
    /// The user's `flathub`.
    User,
    /// No `flathub` yet: added for the user first.
    AddForUser,
}

pub(crate) const FLATHUB_REPO: &str = "https://dl.flathub.org/repo/flathub.flatpakrepo";

/// What this computer can install the catalog emulator `definition_id` with: the recommended
/// option first, the ones that cannot run here last. Empty when Heronite knows no source for it
/// here (only its website remains).
pub fn options(definition_id: &str, system: &System) -> Vec<InstallOption> {
    sources::sources(definition_id).map(|s| options_for(s, system)).unwrap_or_default()
}

/// [`options`] for explicit sources.
pub fn options_for(sources: &Sources, system: &System) -> Vec<InstallOption> {
    let mut list: Vec<(InstallOption, bool)> = match system.os {
        Os::Linux => linux(sources, system),
        Os::Windows => windows(sources, system),
    };
    // Stable: the usable ones in their order, the discouraged ones after, the unusable last.
    list.sort_by_key(|(o, discouraged)| if !o.available { 2 } else { *discouraged as u8 });
    list.into_iter().map(|(o, _)| o).collect()
}

fn option(method: Method, label: String, detail: String, command: Option<String>, action: Action) -> InstallOption {
    InstallOption { method, label, detail, command, available: true, unavailable: None, needs_admin: false, in_terminal: false, action }
}

fn unavailable(mut o: InstallOption, why: Option<String>) -> InstallOption {
    if let Some(why) = why {
        o.available = false;
        o.unavailable = Some(why);
    }
    o
}

fn linux(s: &Sources, system: &System) -> Vec<(InstallOption, bool)> {
    let mut out = Vec::new();
    // NixOS does not start programs built for other distributions as they are.
    if let Some(d) = s.linux.filter(|_| system.runs_x86_64 && system.family != Family::Nix) {
        let appimage = d.is_appimage();
        let label = if appimage { "AppImage".to_string() } else { tr!("Official build").to_string() };
        let no_fuse = appimage && !system.fuse;
        let detail = if no_fuse {
            tr!("This computer lacks FUSE (fusermount), which an AppImage needs to start.").to_string()
        } else {
            tr!("The project's own build from GitHub, kept in the downloads folder. No password needed.").to_string()
        };
        let o = option(Method::Download, label, detail, Some(releases_page(&d)), Action::Download(d));
        out.push((unavailable(o, unpack_problem(&d, system)), no_fuse));
    }
    if let Some(app) = s.flatpak {
        out.push((flatpak(app, system), false));
    }
    let package = match system.family {
        Family::Arch => s.pacman.map(|p| (Method::Pacman, "pacman", p)),
        Family::Debian => s.apt.map(|p| (Method::Apt, "apt", p)),
        Family::Fedora => s.dnf.map(|p| (Method::Dnf, "dnf", p)),
        Family::Suse => s.zypper.map(|p| (Method::Zypper, "zypper", p)),
        _ => None,
    };
    if let Some((method, label, package)) = package {
        let argv = system_packages::admin_argv(system.family, &[package]).unwrap_or_default();
        let run = [system.pkexec.clone().unwrap_or_default()].into_iter().chain(argv).collect();
        let detail = tr!("From your distribution's repositories. Asks for the administrator password.").to_string();
        let mut o = option(method, label.into(), detail, system_packages::typed_command(system.family, &[package]), Action::Admin(run));
        o.needs_admin = true;
        let why = system.pkexec.is_none().then(|| tr!("pkexec is not installed: type the command in a terminal.").to_string());
        out.push((unavailable(o, why), false));
    }
    if let Some(package) = s.aur.filter(|_| system.family == Family::Arch) {
        let helper = system.aur_helper.clone();
        let label = match &helper {
            Some(h) => format!("AUR ({h})"),
            None => "AUR".into(),
        };
        let typed = helper.as_deref().unwrap_or("yay");
        let detail = tr!("Built by {helper} in your terminal, where it asks its questions and your password.", helper = typed).to_string();
        let action = Action::Aur { terminal: system.terminal.clone().unwrap_or_default(), helper: typed.into(), package: package.into() };
        let mut o = option(Method::Aur, label, detail, Some(format!("{typed} -S --needed {package}")), action);
        o.in_terminal = true;
        let why = if helper.is_none() {
            Some(tr!("No AUR helper (yay or paru) is installed.").to_string())
        } else if system.terminal.is_none() {
            Some(tr!("No terminal was found to run it in.").to_string())
        } else {
            None
        };
        out.push((unavailable(o, why), false));
    }
    out
}

fn flatpak(app: &str, system: &System) -> InstallOption {
    let flathub = system.flatpak.as_ref().and_then(|f| f.flathub);
    let (remote, detail, command) = match flathub {
        Some(Flathub::System) => {
            (Remote::System, tr!("From Flathub, for every user of this computer."), format!("flatpak install flathub {app}"))
        }
        Some(Flathub::User) => (Remote::User, tr!("From Flathub, for you only."), format!("flatpak install --user flathub {app}")),
        None => (
            Remote::AddForUser,
            tr!("Adds Flathub for you, then installs from it."),
            format!("flatpak remote-add --user --if-not-exists flathub {FLATHUB_REPO} && flatpak install --user flathub {app}"),
        ),
    };
    let o = option(Method::Flatpak, "Flatpak".into(), detail.to_string(), Some(command), Action::Flatpak { app: app.into(), remote });
    let why = system.flatpak.is_none().then(|| tr!("Flatpak is not installed on this computer.").to_string());
    unavailable(o, why)
}

fn windows(s: &Sources, system: &System) -> Vec<(InstallOption, bool)> {
    let mut out = Vec::new();
    if let Some(d) = s.windows.filter(|_| system.runs_x86_64) {
        let detail = tr!("The project's own build from GitHub, kept in the downloads folder.").to_string();
        let o = option(Method::Download, tr!("Portable").to_string(), detail, Some(releases_page(&d)), Action::Download(d));
        out.push((unavailable(o, unpack_problem(&d, system)), false));
    }
    if let Some(id) = s.winget {
        let detail = tr!("From the Windows Package Manager.").to_string();
        let command = format!("winget install --id {id} -e");
        let action = Action::Winget { program: system.winget.clone().unwrap_or_else(|| "winget".into()), id: id.into() };
        let why = system.winget.is_none().then(|| tr!("winget is not installed on this computer.").to_string());
        out.push((unavailable(option(Method::Winget, "winget".into(), detail, Some(command), action), why), false));
    }
    if let Some(scoop) = s.scoop {
        let detail = tr!("From Scoop's {bucket} bucket.", bucket = scoop.bucket).to_string();
        let command = format!("scoop bucket add {}; scoop install {}/{}", scoop.bucket, scoop.bucket, scoop.app);
        let action = Action::Scoop {
            program: system.scoop.clone().unwrap_or_else(|| "scoop".into()),
            bucket: scoop.bucket.into(),
            app: scoop.app.into(),
        };
        let why = system.scoop.is_none().then(|| tr!("Scoop is not installed on this computer.").to_string());
        out.push((unavailable(option(Method::Scoop, "Scoop".into(), detail, Some(command), action), why), false));
    }
    out
}

/// Why the download cannot be unpacked here (a 7z archive and nothing that opens one).
fn unpack_problem(d: &Download, system: &System) -> Option<String> {
    let seven_zip = matches!(d.package, Package::Archive { .. }) && d.asset.suffix.to_ascii_lowercase().ends_with(".7z");
    (seven_zip && !system.seven_zip).then(|| tr!("Nothing on this computer can unpack a 7z archive: install 7-Zip.").to_string())
}

/// The page of the project's releases on GitHub.
pub(crate) fn releases_page(d: &Download) -> String {
    match d.channel {
        Channel::Latest => format!("https://github.com/{}/releases/latest", d.repo),
        Channel::Newest => format!("https://github.com/{}/releases", d.repo),
        Channel::Tag(tag) => format!("https://github.com/{}/releases/tag/{tag}", d.repo),
    }
}

#[cfg(test)]
#[path = "plan_tests.rs"]
mod tests;
