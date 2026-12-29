//! Catalog emulator installation and registration (all operations block).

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Progress {
    Resolving,
    Downloading { received: u64, total: Option<u64> },
    Unpacking,
    Line(String),
    WaitingForPassword,
    WaitingForTerminal,
    Registering,
}

#[derive(Clone, Debug)]
pub struct Installed {
    /// `None` if installed but not auto-located (details in `note`).
    pub emulator: Option<UserEmulator>,
    pub already_added: bool,
    pub note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstallError {
    Cancelled,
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

pub(crate) struct Machine<'a> {
    pub net: &'a dyn Net,
    pub runner: &'a dyn Runner,
    pub env: &'a dyn DetectEnv,
    pub os: Os,
    pub temp: PathBuf,
}

/// Installs `definition_id` via `option` and registers it (blocking); downloads go into `downloads/<definition_id>`.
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

pub fn managed_folder(emulator: &UserEmulator) -> Option<PathBuf> {
    (emulator.launch_kind != "flatpak").then(|| register::managed_folder(&emulator.executable)).flatten()
}

pub fn is_managed(emulator: &UserEmulator) -> bool {
    managed_folder(emulator).is_some()
}

/// Deletes Heronite-managed build files if no other configured emulator shares the folder, preserving user files.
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

pub fn is_build_folder(folder: &Path) -> bool {
    download::read_record(folder).is_some()
}

pub fn has_build(folder: &Path) -> bool {
    download::read_record(folder).is_some_and(|r| r.has_build())
}

pub fn remove_build(folder: &Path, program: &Path) -> std::io::Result<()> {
    files::remove_build(folder, program)
}

#[cfg(test)]
#[path = "install_tests.rs"]
mod tests;
