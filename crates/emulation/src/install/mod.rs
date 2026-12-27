//! Installing an emulator of the catalog from inside Heronite: what this computer can install it
//! with ([`options`]), then the install itself and the emulator added ([`install`]).
//!
//! Everything here blocks: run it off the UI thread.

pub mod download;
mod files;
mod plan;
pub mod prefs;
mod register;
pub mod release;
mod run;
pub mod sources;
mod system;
mod unpack;

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::Result;
use heronite_data::DataPaths;
use heronite_i18n::tr;
use heronite_launch::emulators::UserEmulator;
use heronite_launch::net::{Net, SystemNet};

use crate::catalog::emulator_definition;
use crate::detect::{DetectEnv, SystemEnv};
use plan::Action;
use register::Found;
use run::{RealRunner, Runner};

pub use plan::{options, options_for, InstallOption, Method};
pub use system::{Family, Flathub, FlatpakFacts, Os, System};

/// How an install goes, for the UI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Progress {
    /// Asking GitHub which file to download.
    Resolving,
    /// Bytes received so far, and the size when known.
    Downloading {
        received: u64,
        total: Option<u64>,
    },
    Unpacking,
    /// A line the package manager printed (not translated).
    Line(String),
    /// The desktop asks for the administrator password (`pkexec`).
    WaitingForPassword,
    /// The installation runs in the user's terminal; Heronite waits for it to end.
    WaitingForTerminal,
    /// Adding the emulator.
    Registering,
}

/// The emulator an install added.
#[derive(Clone, Debug)]
pub struct Installed {
    /// The emulator, as configured now; `None`: it was installed but could not be found (see
    /// `note`).
    pub emulator: Option<UserEmulator>,
    /// It was configured already (the same program or Flatpak): nothing was added.
    pub already_added: bool,
    /// Something the user should know (translated): RetroArch needs its cores, it was not found.
    pub note: Option<String>,
}

/// Why an install did not finish.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstallError {
    /// `cancel` said stop: nothing half-installed was left.
    Cancelled,
    /// What went wrong, translated.
    Failed(String),
}

impl fmt::Display for InstallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            InstallError::Cancelled => f.write_str(tr!("Cancelled")),
            InstallError::Failed(e) => f.write_str(e),
        }
    }
}

impl std::error::Error for InstallError {}

/// What an install touches, replaced in tests.
pub(crate) struct Machine<'a> {
    pub net: &'a dyn Net,
    pub runner: &'a dyn Runner,
    pub env: &'a dyn DetectEnv,
    pub os: Os,
    /// Where the files of a terminal install go (a folder of its own is made inside).
    pub temp: PathBuf,
}

/// Installs the catalog emulator `definition_id` with `option` (one of [`options`]), then adds it
/// to the user's emulators. A download goes into `downloads` ([`prefs::downloads_dir`]), in a
/// `<catalog id>` folder of its own. Blocking: from seconds to many minutes (a download, a package
/// manager, the user's terminal). `cancel` is polled throughout; once it is set the install stops,
/// leaves nothing half-installed and returns [`InstallError::Cancelled`]. `progress` hears how it
/// goes, from the same thread.
pub fn install(
    paths: &DataPaths,
    definition_id: &str,
    option: &InstallOption,
    downloads: &Path,
    cancel: &AtomicBool,
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<Installed, InstallError> {
    let runner = RealRunner::default();
    let machine = Machine {
        net: &SystemNet,
        runner: &runner,
        env: &SystemEnv,
        os: if cfg!(windows) { Os::Windows } else { Os::Linux },
        temp: std::env::temp_dir(),
    };
    install_with(&machine, paths, definition_id, option, downloads, cancel, progress)
}

pub(crate) fn install_with(
    m: &Machine,
    paths: &DataPaths,
    definition_id: &str,
    option: &InstallOption,
    downloads: &Path,
    cancel: &AtomicBool,
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<Installed, InstallError> {
    if let Some(why) = option.unavailable.as_ref().filter(|_| !option.available) {
        return Err(InstallError::Failed(why.clone()));
    }
    let Some(def) = emulator_definition(definition_id) else {
        return Err(InstallError::Failed(tr!("Emulator not found.").into()));
    };
    let found = match &option.action {
        Action::Download(download) => {
            progress(Progress::Resolving);
            let release = release::resolve(m.net, download, None).map_err(InstallError::Failed)?;
            if cancel.load(Ordering::Relaxed) {
                return Err(InstallError::Cancelled);
            }
            let windows_binary = (m.os == Os::Windows).then(|| def.binaries.first().map(String::as_str)).flatten();
            let dir = downloads.join(definition_id);
            let program = download::fetch(m.net, &dir, download, &release, &def.name, windows_binary, cancel, progress)?;
            Found::Executable(program.to_string_lossy().into_owned())
        }
        Action::Flatpak { app, remote } => {
            run::flatpak(m.runner, app, *remote, cancel, progress)?;
            Found::Flatpak(app.clone())
        }
        Action::Admin(argv) => {
            run::admin(m.runner, argv, cancel, progress)?;
            Found::Search { winget: None }
        }
        Action::Aur { terminal, helper, package } => {
            let work = m.temp.join(format!("heronite-aur-{}", uuid::Uuid::new_v4()));
            run::aur(m.runner, terminal, helper, package, &work, cancel, progress)?;
            Found::Search { winget: None }
        }
        Action::Winget { program, id } => {
            run::winget(m.runner, program, id, cancel, progress)?;
            Found::Search { winget: Some(id.clone()) }
        }
        Action::Scoop { program, bucket, app } => {
            run::scoop(m.runner, program, bucket, app, cancel, progress)?;
            Found::Search { winget: None }
        }
    };
    // Installed: a cancel that comes now is too late, and the emulator is added all the same.
    progress(Progress::Registering);
    register::register(paths, m.env, definition_id, found, m.os)
        .map_err(|e| InstallError::Failed(tr!("It was installed, but adding it failed: {error}", error = e)))
}

/// The folder of the build Heronite downloaded that `emulator` runs from, wherever the downloads
/// went then (the folder is known by the record Heronite left in it). Reads a few small files.
pub fn managed_folder(emulator: &UserEmulator) -> Option<PathBuf> {
    (emulator.launch_kind != "flatpak").then(|| register::managed_folder(&emulator.executable)).flatten()
}

/// `emulator` runs from a build Heronite downloaded.
pub fn is_managed(emulator: &UserEmulator) -> bool {
    managed_folder(emulator).is_some()
}

/// Deletes the downloaded build `emulator` runs from when it is managed and no other configured
/// emulator runs from the same folder: `true` when it was deleted. Only what Heronite put there
/// goes; the folder stays with what else is in it (saves, settings). For the "Remove
/// emulator" confirmation; works the same before or after the emulator is removed from the list.
pub fn remove_managed_files(paths: &DataPaths, emulator: &UserEmulator) -> Result<bool> {
    let Some(folder) = managed_folder(emulator) else {
        return Ok(false);
    };
    let others = crate::store::list_user_emulators(paths)?;
    let in_use = others.iter().any(|e| e.id != emulator.id && e.launch_kind != "flatpak" && Path::new(&e.executable).starts_with(&folder));
    if in_use {
        return Ok(false);
    }
    files::remove_build(&folder, Path::new(&emulator.executable))?;
    Ok(true)
}

/// Whether a build Heronite downloaded is, or was, in `folder`.
pub fn is_build_folder(folder: &Path) -> bool {
    download::read_record(folder).is_some()
}

/// Whether a build Heronite downloaded or took over is in `folder` now.
pub fn has_build(folder: &Path) -> bool {
    download::read_record(folder).is_some_and(|r| r.has_build())
}

/// Deletes what [`download::place`] put in `folder` for `program`; the folder stays with what else
/// is in it (saves, settings, the user's game files).
pub fn remove_build(folder: &Path, program: &Path) -> std::io::Result<()> {
    files::remove_build(folder, program)
}

/// The release tag of the build Heronite downloaded that `emulator` runs from.
pub fn installed_tag(emulator: &UserEmulator) -> Option<String> {
    download::read_record(&managed_folder(emulator)?).map(|r| r.tag)
}

#[cfg(test)]
#[path = "install_tests.rs"]
mod tests;
