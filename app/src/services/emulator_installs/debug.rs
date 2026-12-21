//! Debug switches of the emulator installs, for screenshots and manual checks:
//!
//! - `HERONITE_DEBUG_EMU_INSTALL_SYSTEM=<name>`: a hand-built computer instead of this one:
//!   `arch` (pacman, `pkexec`, yay, a terminal, FUSE, no Flatpak), `arch-flatpak`, `ubuntu`
//!   (Flatpak with Flathub, apt), `ubuntu-noflathub`, `fedora`, `silverblue`, `steamos`,
//!   `nixos`, `flatpak` (Heronite's own Flatpak), `windows` (winget, Scoop, 7-Zip),
//!   `windows-bare` (none of them).
//! - `HERONITE_DEBUG_EMU_INSTALL=<id>:<state>[,<id>:<state>...]`: jobs shown without running
//!   anything; states `resolving`, `downloading` (43%, 51 of 118 MB), `unpacking`, `password`,
//!   `line` (a package manager's line), `terminal`, `registering`, `done`, `done-note` (the
//!   RetroArch cores note), `notfound`, `failed`.
//! - `HERONITE_DEBUG_EMU_INSTALL_FAKE=ok|fail`: Install pretends (a few timed steps) instead of
//!   installing.
//! - `HERONITE_DEBUG_EMU_INSTALL_DIR=<path>`: "Install emulators" picks `<path>` for downloads
//!   when it opens, as Change… does (checked, then saved in the config folder of the data folder
//!   in use; a path that fails the check shows its error); `default` goes back to the default.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use heronite_emulation::emulator_definitions;
use heronite_emulation::install::{Family, Flathub, FlatpakFacts, InstallError, InstallOption, Installed, Method, Os, Progress, System};
use heronite_i18n::tr;
use heronite_launch::emulators::UserEmulator;

use super::{Job, JobState};

const JOBS: &str = "HERONITE_DEBUG_EMU_INSTALL";

/// The computer `HERONITE_DEBUG_EMU_INSTALL_SYSTEM` names.
pub(super) fn system() -> Option<System> {
    system_named(&crate::env::value("HERONITE_DEBUG_EMU_INSTALL_SYSTEM")?)
}

fn system_named(name: &str) -> Option<System> {
    let flathub = |at: Option<Flathub>| Some(FlatpakFacts { flathub: at });
    let linux = |family: Family, pretty: &str| System {
        os: Os::Linux,
        runs_x86_64: true,
        family,
        name: Some(pretty.into()),
        pkexec: Some("/usr/bin/pkexec".into()),
        terminal: Some(vec!["gnome-terminal".into(), "--".into()]),
        fuse: true,
        seven_zip: true,
        ..Default::default()
    };
    let arch = || System { aur_helper: Some("yay".into()), terminal: Some(vec!["kitty".into()]), ..linux(Family::Arch, "Arch Linux") };
    let windows = || System { os: Os::Windows, runs_x86_64: true, name: Some("Windows".into()), ..Default::default() };
    Some(match name {
        "arch" => arch(),
        "arch-flatpak" => System { flatpak: flathub(Some(Flathub::System)), ..arch() },
        "ubuntu" => System { flatpak: flathub(Some(Flathub::System)), ..linux(Family::Debian, "Ubuntu 24.04.1 LTS") },
        "ubuntu-noflathub" => System { flatpak: flathub(None), ..linux(Family::Debian, "Ubuntu 24.04.1 LTS") },
        "fedora" => System { flatpak: flathub(Some(Flathub::System)), ..linux(Family::Fedora, "Fedora Linux 41 (Workstation Edition)") },
        "silverblue" => System { flatpak: flathub(Some(Flathub::System)), ..linux(Family::Atomic, "Fedora Linux 41 (Silverblue)") },
        "steamos" => System { flatpak: flathub(Some(Flathub::User)), pkexec: None, ..linux(Family::SteamOs, "SteamOS") },
        "nixos" => System { pkexec: Some("/run/wrappers/bin/pkexec".into()), ..linux(Family::Nix, "NixOS 24.11 (Vicuna)") },
        "flatpak" => System {
            family: Family::Flatpak,
            name: Some("Freedesktop SDK 24.08 (Flatpak runtime)".into()),
            flatpak: flathub(Some(Flathub::System)),
            in_flatpak: true,
            pkexec: None,
            terminal: None,
            ..linux(Family::Flatpak, "")
        },
        "windows" => System { winget: Some("winget".into()), scoop: Some("scoop.cmd".into()), seven_zip: true, ..windows() },
        "windows-bare" => windows(),
        _ => return None,
    })
}

/// `id` is one of the jobs `HERONITE_DEBUG_EMU_INSTALL` shows.
pub(super) fn is_shown_only(id: &str) -> bool {
    crate::env::value(JOBS).is_some_and(|v| v.split(',').any(|p| p.split_once(':').is_some_and(|(i, _)| i.trim() == id)))
}

/// The jobs `HERONITE_DEBUG_EMU_INSTALL` asks for.
pub(super) fn jobs() -> BTreeMap<String, Job> {
    let Some(value) = crate::env::value(JOBS) else { return BTreeMap::new() };
    let mut jobs = BTreeMap::new();
    for part in value.split(',') {
        let Some((id, state)) = part.split_once(':') else { continue };
        let Some(def) = emulator_definitions().iter().find(|d| d.id == id.trim()) else { continue };
        let running = |p: Progress| JobState::Running { progress: Some(p), cancel: Arc::new(AtomicBool::new(false)) };
        let emulator = || UserEmulator {
            id: format!("debug-{}", def.id),
            definition_id: def.id.clone(),
            name: def.name.clone(),
            ..Default::default()
        };
        let state = match state.trim() {
            "resolving" => running(Progress::Resolving),
            "downloading" => running(Progress::Downloading { received: 51 << 20, total: Some(118 << 20) }),
            "unpacking" => running(Progress::Unpacking),
            "password" => running(Progress::WaitingForPassword),
            "line" => running(Progress::Line(format!("(2/3) installing {}          [##############------] 68%", def.id))),
            "terminal" => running(Progress::WaitingForTerminal),
            "registering" => running(Progress::Registering),
            "done" => JobState::Done(Box::new(Installed { emulator: Some(emulator()), already_added: false, note: None })),
            "done-note" => JobState::Done(Box::new(Installed {
                emulator: Some(emulator()),
                already_added: false,
                note: Some(tr!("RetroArch has no cores yet: download them in RetroArch, under Online Updater → Core Downloader.").into()),
            })),
            "notfound" => JobState::Done(Box::new(Installed {
                emulator: None,
                already_added: false,
                note: Some(tr!("It was installed, but Heronite could not find it: use Detect emulators.").into()),
            })),
            "failed" => {
                JobState::Failed(tr!("GitHub's hourly limit for this network was reached. Try again later, or use another method.").into())
            }
            _ => continue,
        };
        let (method, label) = match state {
            JobState::Running { progress: Some(Progress::WaitingForPassword | Progress::Line(_)), .. } => (Method::Pacman, "pacman"),
            JobState::Running { progress: Some(Progress::WaitingForTerminal), .. } => (Method::Aur, "AUR (yay)"),
            _ => (Method::Download, "AppImage"),
        };
        jobs.insert(def.id.clone(), Job { name: def.name.clone(), method, label: label.into(), state });
    }
    jobs
}

/// `HERONITE_DEBUG_EMU_INSTALL_DIR`: `Some(None)` for `default`.
pub(super) fn downloads_pick() -> Option<Option<PathBuf>> {
    let value = crate::env::value("HERONITE_DEBUG_EMU_INSTALL_DIR")?;
    Some((value != "default").then(|| PathBuf::from(value)))
}

/// `HERONITE_DEBUG_EMU_INSTALL_FAKE`: `ok` or `fail`.
pub(super) fn fake() -> Option<String> {
    crate::env::value("HERONITE_DEBUG_EMU_INSTALL_FAKE")
}

/// An install that only says how it goes: `outcome` `fail` ends with an error.
pub(super) fn pretend(
    outcome: &str,
    id: &str,
    option: &InstallOption,
    cancel: &AtomicBool,
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<Installed, InstallError> {
    let pause = |ms: u64| {
        std::thread::sleep(Duration::from_millis(ms));
        if cancel.load(Ordering::Relaxed) {
            Err(InstallError::Cancelled)
        } else {
            Ok(())
        }
    };
    if option.in_terminal {
        progress(Progress::WaitingForTerminal);
        pause(3000)?;
    } else if option.needs_admin {
        progress(Progress::WaitingForPassword);
        pause(1500)?;
        for line in ["resolving dependencies...", "downloading packages...", "(1/1) installing"] {
            progress(Progress::Line(line.into()));
            pause(1000)?;
        }
    } else {
        progress(Progress::Resolving);
        pause(800)?;
        let total = 118 << 20;
        for step in 0..=20u64 {
            progress(Progress::Downloading { received: total * step / 20, total: Some(total) });
            pause(200)?;
        }
        progress(Progress::Unpacking);
        pause(800)?;
    }
    if outcome == "fail" {
        return Err(InstallError::Failed(tr!("The download failed: {error}", error = "connection reset by peer")));
    }
    progress(Progress::Registering);
    pause(500)?;
    let def = emulator_definitions().iter().find(|d| d.id == id);
    let name = def.map(|d| d.name.clone()).unwrap_or_default();
    let emulator = UserEmulator { id: format!("debug-{id}"), definition_id: id.into(), name, ..Default::default() };
    Ok(Installed { emulator: Some(emulator), already_added: false, note: None })
}
